use super::*;

#[derive(Clone, Copy)]
enum Grant {
    File,
    Directory,
    Inherited,
}

#[cfg(target_os = "macos")]
mod fixture {
    use super::*;

    pub(super) fn set(path: &Path, grant: Grant) {
        let permissions = match grant {
            Grant::File => "read",
            Grant::Directory => "list,search",
            Grant::Inherited => "list,search,file_inherit,directory_inherit,only_inherit",
        };
        // The named system account is separate from the test runner and its group.
        let entry = format!("user:_www allow {permissions}");
        let output = Command::new("/bin/chmod")
            .args(["+a", &entry])
            .arg(path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    pub(super) fn snapshot(path: &Path, _grant: Grant) -> Vec<u8> {
        let stdout = Command::new("/bin/ls")
            .args(["-lde"])
            .arg(path)
            .output()
            .unwrap();
        assert!(stdout.status.success());
        let text = String::from_utf8(stdout.stdout).unwrap();
        let entries = text.lines().skip(1).collect::<Vec<_>>().join("\n");
        assert!(entries.contains("allow"), "{text}");
        entries.into_bytes()
    }

    pub(super) fn clear(path: &Path) {
        assert!(
            Command::new("/bin/chmod")
                .arg("-N")
                .arg(path)
                .status()
                .unwrap()
                .success()
        );
    }
}

#[cfg(target_os = "linux")]
mod fixture {
    use super::*;
    use std::{ffi::CStr, io, os::fd::AsRawFd};

    fn attribute(grant: Grant) -> &'static CStr {
        match grant {
            Grant::Inherited => c"system.posix_acl_default",
            Grant::File | Grant::Directory => c"system.posix_acl_access",
        }
    }

    pub(super) fn set(path: &Path, grant: Grant) {
        let file = fs::File::open(path).unwrap();
        let (owner, named) = match grant {
            Grant::File => (6_u16, 4_u16),
            Grant::Directory | Grant::Inherited => (7_u16, 5_u16),
        };
        let uid = fs::metadata(path).unwrap().uid();
        let named_uid = if uid == 65534 { 65533 } else { 65534 };
        // The Linux POSIX ACL xattr encodes version 2 and ordered ACL entries.
        // GROUP_OBJ has no permissions, so the named grant is independent of the group.
        let mut bytes = 2_u32.to_le_bytes().to_vec();
        for (tag, permissions, id) in [
            (0x01_u16, owner, u32::MAX),
            (0x02, named, named_uid),
            (0x04, 0, u32::MAX),
            (0x10, named, u32::MAX),
            (0x20, 0, u32::MAX),
        ] {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(permissions.to_le_bytes());
            bytes.extend(id.to_le_bytes());
        }
        // Both the descriptor and serialized ACL are valid for the syscall.
        let result = unsafe {
            libc::fsetxattr(
                file.as_raw_fd(),
                attribute(grant).as_ptr(),
                bytes.as_ptr().cast(),
                bytes.len(),
                0,
            )
        };
        assert_eq!(result, 0, "{}", io::Error::last_os_error());
    }

    pub(super) fn snapshot(path: &Path, grant: Grant) -> Vec<u8> {
        let file = fs::File::open(path).unwrap();
        let mut bytes = vec![0_u8; 128];
        // The synthetic ACL fits within this initialized buffer.
        let size = unsafe {
            libc::fgetxattr(
                file.as_raw_fd(),
                attribute(grant).as_ptr(),
                bytes.as_mut_ptr().cast(),
                bytes.len(),
            )
        };
        assert!(size > 0, "{}", io::Error::last_os_error());
        bytes.truncate(size as usize);
        bytes
    }

    pub(super) fn clear(path: &Path) {
        let file = fs::File::open(path).unwrap();
        // This test only clears the named file ACL it added.
        let result =
            unsafe { libc::fremovexattr(file.as_raw_fd(), attribute(Grant::File).as_ptr()) };
        assert_eq!(result, 0, "{}", io::Error::last_os_error());
    }
}

fn legacy(root: &Path) -> std::path::PathBuf {
    let vault = root.join("legacy");
    result(cli(root, &vault, &["vault", "init"]));
    fs::remove_file(vault.join(MARKER)).unwrap();
    fs::write(vault.join(HISTORICAL_PATH), HISTORICAL_BYTES).unwrap();
    fs::set_permissions(
        vault.join(HISTORICAL_PATH),
        fs::Permissions::from_mode(0o640),
    )
    .unwrap();
    vault
}

#[test]
fn init_refuses_existing_directories_with_named_or_inheritable_acl() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    for (name, grant) in [("named", Grant::Directory), ("inherited", Grant::Inherited)] {
        let vault = root.join(name);
        fs::create_dir(&vault).unwrap();
        fixture::set(&vault, grant);
        let before = fixture::snapshot(&vault, grant);
        rejected(cli(root, &vault, &["vault", "init"]), "ACL");
        assert_eq!(fixture::snapshot(&vault, grant), before);
        assert_eq!(fs::read_dir(&vault).unwrap().count(), 0);
    }
}

#[test]
fn init_at_a_new_path_inherits_the_parent_acl() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    fixture::set(root, Grant::Inherited);
    let before = fixture::snapshot(root, Grant::Inherited);
    let vault = root.join("new");
    assert_eq!(
        result(cli(root, &vault, &["vault", "init"]))["status"],
        "initialized"
    );
    assert_eq!(fixture::snapshot(root, Grant::Inherited), before);
    assert!(!fixture::snapshot(&vault.join("AGENTS.md"), Grant::File).is_empty());
}

#[test]
fn upgrade_reports_a_named_file_acl_before_writing_a_journal_or_changing_files() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let vault = legacy(root);
    let original = vault.join(HISTORICAL_PATH);
    let earlier = result(cli(root, &vault, &["vault", "upgrade"]));
    assert_eq!(earlier["can_apply"], true);
    fixture::set(&original, Grant::File);
    let before = fixture::snapshot(&original, Grant::File);
    let preview = result(cli(root, &vault, &["vault", "upgrade"]));
    assert_eq!(preview["can_apply"], false);
    assert!(preview["acl_blockers"][HISTORICAL_PATH].is_string());
    for plan in [earlier, preview] {
        rejected(
            cli(
                root,
                &vault,
                &[
                    "vault",
                    "upgrade",
                    "--apply",
                    "--expect",
                    plan["plan_sha256"].as_str().unwrap(),
                ],
            ),
            "Vault upgrade blocked by ACLs",
        );
    }
    assert_eq!(fs::read(&original).unwrap(), HISTORICAL_BYTES);
    assert_eq!(fixture::snapshot(&original, Grant::File), before);
    assert!(!vault.join(MARKER).exists());
    assert!(!vault.join(".pm-agent").exists());
}

#[test]
fn upgrade_checks_inheritance_and_leaves_untouched_acls_in_place() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let vault = legacy(root);
    let parent = vault.join("90_Agent");
    fixture::set(&parent, Grant::Inherited);
    let before = fixture::snapshot(&parent, Grant::Inherited);
    let preview = result(cli(root, &vault, &["vault", "upgrade"]));
    assert_eq!(preview["can_apply"], false);
    assert!(
        preview["acl_blockers"][HISTORICAL_PATH]
            .as_str()
            .unwrap()
            .contains("Inheritable ACL")
    );
    assert_eq!(fixture::snapshot(&parent, Grant::Inherited), before);

    // Use a separate fixture to show that ACLs outside the plan's write set are allowed.
    let separate = tempfile::tempdir().unwrap();
    let root = separate.path();
    let vault = legacy(root);
    let template = vault.join("80_Templates/PBI.md");
    fixture::set(&template, Grant::File);
    let before = fixture::snapshot(&template, Grant::File);
    fixture::set(&vault.join("90_Agent"), Grant::Directory);
    let preview = result(cli(root, &vault, &["vault", "upgrade"]));
    assert_eq!(preview["can_apply"], true);
    result(cli(
        root,
        &vault,
        &[
            "vault",
            "upgrade",
            "--apply",
            "--expect",
            preview["plan_sha256"].as_str().unwrap(),
        ],
    ));
    assert_eq!(fixture::snapshot(&template, Grant::File), before);
}

#[test]
fn recovery_keeps_an_acl_added_after_upgrade_interruption() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let vault = legacy(root);
    let preview = result(cli(root, &vault, &["vault", "upgrade"]));
    let applied = result(cli(
        root,
        &vault,
        &[
            "vault",
            "upgrade",
            "--apply",
            "--expect",
            preview["plan_sha256"].as_str().unwrap(),
        ],
    ));
    let pending = vault.join(".pm-agent/vault-upgrade.json");
    fs::copy(vault.join(applied["backup"].as_str().unwrap()), &pending).unwrap();
    fs::remove_file(vault.join(MARKER)).unwrap();

    let path = vault.join(HISTORICAL_PATH);
    let installed = fs::read(&path).unwrap();
    fixture::set(&path, Grant::File);
    let before = fixture::snapshot(&path, Grant::File);
    rejected(cli(root, &vault, &["vault", "recover"]), "ACL");
    assert_eq!(fs::read(&path).unwrap(), installed);
    assert_eq!(fixture::snapshot(&path, Grant::File), before);
    assert!(pending.is_file());
    assert!(!vault.join(MARKER).exists());

    fixture::clear(&path);
    assert_eq!(
        result(cli(root, &vault, &["vault", "recover"]))["status"],
        "rolled_back"
    );
    assert_eq!(fs::read(&path).unwrap(), HISTORICAL_BYTES);
    assert!(!pending.exists());
}
