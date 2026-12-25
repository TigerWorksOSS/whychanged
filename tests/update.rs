use std::process::Command;

#[test]
fn update_preferences_persist_without_project_or_network() {
    let temp = tempfile::tempdir().unwrap();
    let invoke = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_whychanged"))
            .current_dir(temp.path())
            .env("WHICHANGED_DATA_DIR", temp.path().join("data"))
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
        assert!(output.stderr.is_empty());
        String::from_utf8(output.stdout).unwrap()
    };
    assert!(invoke(&["update", "status"]).contains("enabled"));
    assert!(!temp.path().join("data").exists());
    std::fs::create_dir_all(temp.path().join("data")).unwrap();
    std::fs::write(temp.path().join("data/legacy"), "existing data").unwrap();
    assert!(invoke(&["update", "status"]).contains("enabled"));
    assert!(invoke(&["update", "disable"]).contains("disabled"));
    assert!(invoke(&["update", "status"]).contains("disabled"));
    assert!(invoke(&["update", "enable"]).contains("enabled"));
    assert!(invoke(&["update", "status"]).contains("enabled"));
    assert!(!temp.path().join("data/updates/cache-v1.json").exists());
}

#[cfg(unix)]
#[test]
fn tracked_runs_preserve_status_and_show_cached_notices_only_on_a_terminal() {
    use std::{
        fs::{self, File},
        io::Read,
        os::fd::FromRawFd,
        process::Stdio,
        time::{SystemTime, UNIX_EPOCH},
    };

    let temp = tempfile::tempdir().unwrap();
    let updates = temp.path().join("data/updates");
    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_whychanged"));
        command
            .current_dir(temp.path())
            .env("WHICHANGED_DATA_DIR", temp.path().join("data"))
            .env("WHICHANGED_KEY_BACKEND", "file")
            .env("TERM", "xterm")
            .env_remove("CI")
            .env_remove("GITHUB_ACTIONS")
            .env_remove("WHICHANGED_OFFLINE");
        command
    };
    assert!(command().arg("init").output().unwrap().status.success());

    let in_terminal = |ci: bool| {
        let (mut master, mut slave) = (-1, -1);
        assert_eq!(
            unsafe {
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            },
            0
        );
        assert_ne!(
            unsafe { libc::fcntl(master, libc::F_SETFL, libc::O_NONBLOCK) },
            -1
        );
        let mut master = unsafe { File::from_raw_fd(master) };
        let slave = unsafe { File::from_raw_fd(slave) };
        let mut child = command();
        if ci {
            child.env("CI", "true");
        }
        let status = child
            .args([
                "run",
                "--",
                "/bin/sh",
                "-c",
                "printf 'child output\\n'; exit 23",
            ])
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave))
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(23));
        let mut output = Vec::new();
        // Keep the slave open until the output is drained. macOS can discard
        // unread output when the last slave descriptor closes.
        let error = master.read_to_end(&mut output).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
        drop(child);
        String::from_utf8(output).unwrap()
    };

    assert!(
        command()
            .args(["update", "disable"])
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(in_terminal(false).contains("child output"));
    assert!(!updates.join("cache-v1.json").exists());
    assert!(
        command()
            .args(["update", "enable"])
            .output()
            .unwrap()
            .status
            .success()
    );

    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    fs::write(
        updates.join("cache-v1.json"),
        serde_json::json!({
            "next_auto": now + 3600,
            "release": "v99.0.0"
        })
        .to_string(),
    )
    .unwrap();
    assert!(!in_terminal(true).contains("update available"));
    let piped = command()
        .args(["run", "--", "/bin/sh", "-c", "printf child; exit 23"])
        .output()
        .unwrap();
    assert_eq!(piped.status.code(), Some(23));
    assert_eq!(piped.stdout, b"child");
    assert!(!String::from_utf8_lossy(&piped.stderr).contains("update available"));
    let output = in_terminal(false);
    assert!(output.contains("child output"));
    assert!(output.contains(&format!(
        "WhyChanged update available: v{} → v99.0.0",
        env!("CARGO_PKG_VERSION")
    )));
    assert!(output.contains("https://github.com/TigerWorksOSS/whychanged/releases/tag/v99.0.0"));
    assert!(!in_terminal(false).contains("update available"));

    let status = command().args(["status", "--json"]).output().unwrap();
    assert!(status.status.success());
    serde_json::from_slice::<serde_json::Value>(&status.stdout).unwrap();
    assert!(!String::from_utf8_lossy(&status.stderr).contains("update available"));
}
