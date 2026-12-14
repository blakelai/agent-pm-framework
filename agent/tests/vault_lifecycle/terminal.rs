use super::*;
use std::{
    io::{Read, Write},
    os::fd::FromRawFd,
    ptr::null_mut,
};

fn apply_in_terminal(vault: &Path, args: &[&str]) -> (Output, String) {
    terminal(vault, args, b"y\nyes\n", None)
}

fn terminal(vault: &Path, args: &[&str], input: &[u8], editor: Option<&Path>) -> (Output, String) {
    let mut master = -1;
    let mut slave = -1;
    // openpty provides two owned descriptors on success.
    let opened =
        unsafe { libc::openpty(&mut master, &mut slave, null_mut(), null_mut(), null_mut()) };
    assert_eq!(opened, 0, "{}", std::io::Error::last_os_error());
    let mut master = unsafe { fs::File::from_raw_fd(master) };
    let slave = unsafe { fs::File::from_raw_fd(slave) };
    master.write_all(input).unwrap();

    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Err(err) = master.read_to_end(&mut bytes) {
            assert_eq!(err.raw_os_error(), Some(libc::EIO));
        }
        bytes
    });
    let mut command = Command::new(env!("CARGO_BIN_EXE_pm-agent"));
    if let Some(editor) = editor {
        command.env("VISUAL", editor);
    }
    let output = command
        .arg("--vault")
        .arg(vault)
        .args(["vault", "upgrade", "--apply"])
        .args(args)
        .stdin(slave.try_clone().unwrap())
        .stderr(slave)
        .output()
        .unwrap();
    drop(command);
    let transcript = reader.join().unwrap();
    (output, String::from_utf8(transcript).unwrap())
}

#[test]
fn terminal_only_prompts_without_an_expected_plan() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let vault = root.join("vault");
    result(cli(root, &vault, &["vault", "init"]));
    fs::remove_file(vault.join(MARKER)).unwrap();
    let path = "80_Templates/PBI.md";
    let file = vault.join(path);
    let bundled = fs::read_to_string(&file).unwrap();
    let local = format!("{bundled}\n<!-- local edit -->\n");
    fs::write(&file, &local).unwrap();
    let preview = result(cli(root, &vault, &["vault", "upgrade"]));
    assert_eq!(action(&preview, path), "conflict");
    let hash = preview["plan_sha256"].as_str().unwrap();

    let (exact, transcript) = apply_in_terminal(&vault, &["--expect", hash]);
    assert!(!exact.status.success());
    assert!(
        transcript.contains("Resolve all Vault upgrade conflicts"),
        "{transcript}"
    );
    assert!(!transcript.contains("[y/N/e/q]"), "{transcript}");
    assert_eq!(fs::read_to_string(&file).unwrap(), local);
    assert!(!vault.join(MARKER).exists());

    let (interactive, transcript) = apply_in_terminal(&vault, &[]);
    assert!(transcript.contains("[y/N/e/q]"), "{transcript}");
    assert!(interactive.status.success(), "{transcript}");
    let applied = result(interactive);
    assert_eq!(applied["status"], "upgraded");
    assert_eq!(fs::read_to_string(&file).unwrap(), bundled);
}

#[test]
fn edited_candidate_is_reviewed_before_install_and_cancel_keeps_mode_and_contents() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let vault = root.join("classroom");
    result(cli(root, &vault, &["vault", "init"]));
    fs::remove_file(vault.join(MARKER)).unwrap();
    let file = vault.join("80_Templates/PBI.md");
    let bundled = fs::read_to_string(&file).unwrap();
    fs::write(&file, format!("{bundled}\n<!-- local -->\n")).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    let editor = root.join("editor");
    fs::write(
        &editor,
        "#!/bin/sh\nprintf '\\n<!-- reviewed classroom -->\\n' >> \"$1\"\n",
    )
    .unwrap();
    fs::set_permissions(&editor, fs::Permissions::from_mode(0o700)).unwrap();
    let before = fs::read(&file).unwrap();
    let (cancel, log) = terminal(&vault, &[], b"e\ny\nno\n", Some(&editor));
    assert!(
        log.contains("+<!-- reviewed classroom -->") && !cancel.status.success(),
        "{log}"
    );
    assert_eq!(fs::read(&file).unwrap(), before);
    assert!(!vault.join(MARKER).exists() && !vault.join(".pm-agent").exists());
    let (ok, log) = terminal(&vault, &[], b"e\ny\nyes\n", Some(&editor));
    assert!(ok.status.success(), "{log}");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        format!("{bundled}\n<!-- reviewed classroom -->\n")
    );
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o640
    );
    let applied = result(ok);
    assert!(vault.join(applied["backup"].as_str().unwrap()).is_file());
}
