use std::process::{Command, Stdio};

#[test]
fn redirected_tui_exits_before_touching_storage_or_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing");
    let output = Command::new(env!("CARGO_BIN_EXE_whychanged"))
        .arg("tui")
        .env("CI", "true")
        .env("WHICHANGED_DATA_DIR", &path)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("interactive terminal"));
    assert!(!output.stderr.contains(&0x1b));
    assert!(!path.exists());
}
