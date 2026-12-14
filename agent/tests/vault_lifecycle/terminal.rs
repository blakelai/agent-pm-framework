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

#[test]
fn archived_hash_marker_merges_disjoint_edits_and_requires_clean_overlap_review() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    let vault = root.join("classroom");
    result(cli(root, &vault, &["vault", "init"]));
    let key = "tools/README.md";
    let path = vault.join(key);
    let upstream = fs::read_to_string(&path).unwrap();
    let markers: Vec<Value> =
        serde_json::from_str(include_str!("../../framework/releases.json")).unwrap();
    let legacy = markers
        .iter()
        .find(|r| {
            r["version"]
                == "sha256:df0aaa6e82e69ea2eebba7bd9fcca59f333b61774781db5e46971e3f883ca961"
        })
        .unwrap();
    let history = result(cli(root, &vault, &["vault", "history"]));
    let Some(archived) = history["previous"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| &e["release"])
        .find(|r| r["managed"] == legacy["managed"])
    else {
        // This migration case applies while its original baseline is retained.
        return;
    };
    let data = result(cli(
        root,
        &vault,
        &[
            "vault",
            "history",
            "--version",
            archived["version"].as_str().unwrap(),
            "--path",
            key,
        ],
    ));
    let old =
        String::from_utf8(STANDARD.decode(data["base64"].as_str().unwrap()).unwrap()).unwrap();
    let local = format!("{old}\nLocal classroom appendix.\n");
    fs::write(&path, &local).unwrap();
    let marker = vault.join(MARKER);
    let unarchived = markers
        .iter()
        .find(|r| {
            r["managed"][key] == legacy["managed"][key]
                && r["managed"] != legacy["managed"]
                && !history["previous"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|e| e["release"]["managed"] == r["managed"])
        })
        .unwrap();
    fs::write(&marker, serde_json::to_vec(unarchived).unwrap()).unwrap();
    let preview = result(cli(root, &vault, &["vault", "upgrade"]));
    assert_eq!(action(&preview, key), "conflict");
    let marker_bytes = serde_json::to_vec(legacy).unwrap();
    fs::write(&marker, &marker_bytes).unwrap();
    let preview = result(cli(root, &vault, &["vault", "upgrade"]));
    assert_eq!(
        planned_file(&preview, key).unwrap()["reason"],
        "three_way_merge"
    );
    let overlap = old
        .lines()
        .map(|line| {
            if line.starts_with("Run `pm-agent --vault PATH vault upgrade`") {
                "Local classroom upgrade policy."
            } else if line.starts_with("For an exact-plan upgrade,") {
                "Local exact-plan policy."
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let literal = "Classroom appendix\r\n=======\r\nExamples end in >>>>>>> theirs\r\n";
    let overlap = overlap + literal;
    fs::write(&path, &overlap).unwrap();
    let editor = root.join("editor");
    let inspect = "#!/bin/sh\nset -eu\ngrep -q '^<<<<<<< ours' \"$1\"\ngrep -q '^Local classroom upgrade policy' \"$1\"\ngrep -q 'In a terminal,' \"$1\"\ngrep -q '^>>>>>>> theirs' \"$1\"\n";
    for prefix in [
        "<<<<<<< ours",
        "||||||| original",
        "=======",
        ">>>>>>> theirs",
    ] {
        // Return just one generated delimiter. Every kind independently blocks approval.
        let script = format!(
            "{inspect}grep -F '{prefix} [pm-agent-conflict:' \"$1\" > leftover && mv leftover \"$1\"\n"
        );
        fs::write(&editor, script).unwrap();
        fs::set_permissions(&editor, fs::Permissions::from_mode(0o700)).unwrap();
        let (bad, log) = terminal(&vault, &[], b"e\ny\nq\n", Some(&editor));
        assert!(
            !bad.status.success() && log.contains("Unresolved merge markers"),
            "{log}"
        );
        assert_eq!(fs::read(&marker).unwrap(), marker_bytes);
        assert_eq!(fs::read_to_string(&path).unwrap(), overlap);
        assert!(!vault.join(".pm-agent").exists());
    }
    // The first editor visit resolves one hunk. The second verifies every partial byte.
    let saved = root.join("partial");
    let script = format!(
        r##"#!/bin/sh
set -eu
if test -f '{saved}'; then
    cmp '{saved}' "$1"
    awk '/^<<<<<<< ours / {{ print "# Resolved second policy"; skip=1 }} !skip; /^>>>>>>> theirs / {{ skip=0 }}' "$1" > resolved
else
    test "$(grep -c '^<<<<<<< ours ' "$1")" -eq 2
    awk '/^<<<<<<< ours / && !done {{ print "# Resolved first policy"; skip=1 }} !skip; /^>>>>>>> theirs / && skip {{ skip=0; done=1 }}' "$1" > resolved
    cp resolved '{saved}'
fi
mv resolved "$1"
"##,
        saved = saved.display()
    );
    fs::write(&editor, script).unwrap();
    for confirm in [false, true] {
        let input = if confirm {
            b"e\ny\ne\ny\nyes\n".as_slice()
        } else {
            b"e\ny\ne\ny\nno\n"
        };
        let (out, log) = terminal(&vault, &[], input, Some(&editor));
        assert!(log.matches("approval is unavailable").count() >= 2, "{log}");
        assert!(
            log.contains("+# Resolved first policy") && log.contains("+# Resolved second policy"),
            "{log}"
        );
        assert_eq!(out.status.success(), confirm, "{log}");
        fs::remove_file(&saved).unwrap();
        if !confirm {
            assert_eq!(fs::read(&marker).unwrap(), marker_bytes);
            assert_eq!(fs::read_to_string(&path).unwrap(), overlap);
            assert!(!vault.join(".pm-agent").exists());
        }
    }
    let installed = fs::read_to_string(&path).unwrap();
    assert!(
        installed.contains("# Resolved first policy")
            && installed.contains("# Resolved second policy")
    );
    assert!(installed.contains(literal));
    assert_ne!(old, upstream);

    fs::write(&marker, &marker_bytes).unwrap();
    fs::write(&path, &overlap).unwrap();
    let (kept, log) = terminal(&vault, &[], b"e\nn\nyes\n", Some(&editor));
    assert!(
        kept.status.success() && log.contains("approval is unavailable"),
        "{log}"
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), overlap);
}
