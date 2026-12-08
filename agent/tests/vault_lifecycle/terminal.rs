use super::*;
use std::{
    io::{ErrorKind, Read, Write},
    os::fd::{AsRawFd, FromRawFd},
    ptr::null_mut,
};

fn apply_in_terminal(vault: &Path, args: &[&str]) -> (Output, String) {
    let mut master = -1;
    let mut slave = -1;
    // openpty provides two owned descriptors on success.
    let opened =
        unsafe { libc::openpty(&mut master, &mut slave, null_mut(), null_mut(), null_mut()) };
    assert_eq!(opened, 0, "{}", std::io::Error::last_os_error());
    let mut master = unsafe { fs::File::from_raw_fd(master) };
    let slave = unsafe { fs::File::from_raw_fd(slave) };
    master.write_all(b"y\nq\n").unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_pm-agent"))
        .arg("--vault")
        .arg(vault)
        .args(["vault", "upgrade", "--apply"])
        .args(args)
        .stdin(slave.try_clone().unwrap())
        .stderr(slave.try_clone().unwrap())
        .output()
        .unwrap();
    // Keep the slave open while reading buffered terminal output without blocking.
    let flags = unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
    assert_ne!(flags, -1, "{}", std::io::Error::last_os_error());
    let mut transcript = Vec::new();
    if let Err(error) = master.read_to_end(&mut transcript) {
        assert_eq!(error.kind(), ErrorKind::WouldBlock);
    }
    drop(slave);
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
    assert!(!transcript.contains("[y/N/q]"), "{transcript}");
    assert_eq!(fs::read_to_string(&file).unwrap(), local);
    assert!(!vault.join(MARKER).exists());

    let (interactive, transcript) = apply_in_terminal(&vault, &[]);
    assert!(transcript.contains("[y/N/q]"), "{transcript}");
    assert!(interactive.status.success(), "{transcript}");
    let applied = result(interactive);
    assert_eq!(applied["status"], "upgraded");
    assert_eq!(fs::read_to_string(&file).unwrap(), bundled);
}
