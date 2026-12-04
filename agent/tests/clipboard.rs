//! Explicit opt-in only: run under a disposable Xvfb server, never a user's desktop.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "Requires a disposable X11 clipboard: xvfb-run -a cargo test --test clipboard -- --ignored"]
fn isolated_x11_paste_and_cross_process_transcript_copy() {
    use pm_agent::chat_images::{self, ClipboardContent, ClipboardWriter};
    use std::borrow::Cow;
    use std::process::Command;

    const TEXT: &str = "Rendered text\n繁中 👩‍💻 e\u{301}";
    const READ_COPY: &str = "PM_TEST_READ_TRANSCRIPT_COPY";
    assert_eq!(
        std::env::var("PM_TEST_ISOLATED_CLIPBOARD").as_deref(),
        Ok("1")
    );
    if std::env::var_os(READ_COPY).is_some() {
        match chat_images::clipboard().unwrap() {
            ClipboardContent::Text(text) => assert_eq!(text, TEXT),
            ClipboardContent::Image(_) => panic!("Expected the copied transcript text"),
        }
        return;
    }

    let mut owner = arboard::Clipboard::new().unwrap();
    owner
        .set_image(arboard::ImageData {
            width: 2,
            height: 1,
            bytes: Cow::Owned(vec![255, 0, 0, 255, 0, 255, 0, 255]),
        })
        .unwrap();
    match chat_images::clipboard().unwrap() {
        ClipboardContent::Image(image) => assert_eq!((image.width, image.height), (2, 1)),
        ClipboardContent::Text(_) => panic!("Image paste became text"),
    }
    owner.set_text("Synthetic clipboard\n中文").unwrap();
    match chat_images::clipboard().unwrap() {
        ClipboardContent::Text(text) => assert_eq!(text, "Synthetic clipboard\n中文"),
        ClipboardContent::Image(_) => panic!("Old image survived clipboard replacement"),
    }
    drop(owner);

    let mut owner = ClipboardWriter::default();
    owner.set_text(TEXT.into()).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "isolated_x11_paste_and_cross_process_transcript_copy",
        ])
        .env(READ_COPY, "1")
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && report.contains("1 passed"),
        "{report}"
    );
}
