use std::{path::Path, process::Command};

fn command(root: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_whychanged"));
    command
        .args(args)
        .current_dir(root)
        .env("WHICHANGED_DATA_DIR", root.join("history"))
        .env("WHICHANGED_KEY_BACKEND", "file")
        .env("WHICHANGED_OFFLINE", "1")
        .env("TERM", "xterm-256color")
        .env_remove("NO_COLOR")
        .env("CLICOLOR_FORCE", "1");
    command
}

#[test]
fn redirected_output_is_plain_even_with_force_color_set() {
    let root = tempfile::tempdir().unwrap();
    for (args, code) in [
        (&["init"][..], 0),
        (&["deinit"][..], 0),
        (&["doctor"][..], 0),
        (&["show", "999"][..], 2),
        (&["--help"][..], 0),
        (&["invalid-command"][..], 2),
        (&["shell", "init", "zsh"][..], 0),
    ] {
        let output = command(root.path(), args).output().unwrap();
        assert_eq!(output.status.code(), Some(code), "{args:?}");
        assert!(!output.stdout.contains(&0x1b), "{args:?}");
        assert!(!output.stderr.contains(&0x1b), "{args:?}");
    }
}

#[cfg(unix)]
fn terminal_output(command: &mut Command, stderr: bool) -> (i32, Vec<u8>, Vec<u8>) {
    use std::{
        fs::File,
        io::{ErrorKind, Read},
        os::fd::{AsRawFd, FromRawFd},
        process::Stdio,
    };

    let mut master = -1;
    let mut slave = -1;
    // SAFETY: openpty writes two owned descriptors on success. The optional
    // name, terminal settings, and window size are omitted.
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
    // SAFETY: Both descriptors were returned by openpty and are distinct.
    let (mut master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
    if stderr {
        command.stderr(Stdio::from(slave));
    } else {
        command.stdout(Stdio::from(slave));
    }
    let output = command.output().unwrap();
    // Keep the slave open while reading because macOS can discard unread bytes
    // on hangup. Output from these commands fits in the PTY buffer.
    // SAFETY: The master descriptor is open and F_SETFL takes an integer flag.
    assert_eq!(
        unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) },
        0
    );
    let mut bytes = Vec::new();
    assert_eq!(
        master.read_to_end(&mut bytes).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    let bytes = String::from_utf8(bytes)
        .unwrap()
        .replace("\r\n", "\n")
        .into_bytes();
    let (stdout, stderr) = if stderr {
        (output.stdout, bytes)
    } else {
        (bytes, output.stderr)
    };
    (output.status.code().unwrap(), stdout, stderr)
}

#[cfg(unix)]
#[test]
fn capable_terminal_uses_semantic_colors() {
    let root = tempfile::tempdir().unwrap();
    let (code, stdout, stderr) = terminal_output(&mut command(root.path(), &["init"]), false);
    assert_eq!(code, 0);
    assert!(stderr.is_empty());
    let stdout = String::from_utf8(stdout).unwrap();
    assert!(stdout.contains("\x1b[32mInitialized\x1b[0m"));
    assert!(stdout.contains("\x1b[1m\x1b[36mWhyChanged\x1b[0m"));

    let (code, stdout, stderr) = terminal_output(&mut command(root.path(), &["deinit"]), false);
    assert_eq!(code, 0);
    assert!(stderr.is_empty());
    assert!(
        String::from_utf8(stdout)
            .unwrap()
            .contains("\x1b[32mRemoved\x1b[0m")
    );

    let (code, stdout, _) = terminal_output(
        command(root.path(), &["doctor"]).env("WHICHANGED_KEY_BACKEND", "invalid"),
        false,
    );
    assert_eq!(code, 0);
    assert!(String::from_utf8(stdout).unwrap().contains("\x1b[33m"));

    let (code, stdout, stderr) =
        terminal_output(&mut command(root.path(), &["init", "--help"]), false);
    assert_eq!(code, 0);
    assert!(stderr.is_empty());
    assert!(
        String::from_utf8(stdout)
            .unwrap()
            .contains("\x1b[36mUsage:")
    );

    let (code, stdout, stderr) = terminal_output(&mut command(root.path(), &["show", "999"]), true);
    assert_eq!(code, 2);
    assert!(stdout.is_empty());
    assert!(
        String::from_utf8(stderr)
            .unwrap()
            .contains("\x1b[31mwhychanged:\x1b[0m")
    );
}

#[cfg(unix)]
#[test]
fn terminal_fallbacks_and_json_stay_plain() {
    let root = tempfile::tempdir().unwrap();
    assert!(
        command(root.path(), &["init"])
            .output()
            .unwrap()
            .status
            .success()
    );

    let plain = command(root.path(), &["doctor"]).output().unwrap().stdout;
    for (name, value) in [("NO_COLOR", ""), ("TERM", "dumb"), ("TERM", "vt100")] {
        let (code, stdout, stderr) =
            terminal_output(command(root.path(), &["doctor"]).env(name, value), false);
        assert_eq!(code, 0);
        assert_eq!(stdout, plain);
        assert!(stderr.is_empty());
    }

    let args = ["doctor", "--json"];
    let plain_json = command(root.path(), &args).output().unwrap().stdout;
    let (code, stdout, stderr) = terminal_output(&mut command(root.path(), &args), false);
    assert_eq!(code, 0);
    assert!(stderr.is_empty());
    assert_eq!(stdout, plain_json);
    assert!(!stdout.contains(&0x1b));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&stdout).unwrap()["storage"],
        "available"
    );

    for run_id in ["999", "not-an-id"] {
        let (code, stdout, stderr) =
            terminal_output(&mut command(root.path(), &["show", run_id, "--json"]), true);
        assert_eq!(code, 2);
        assert!(stdout.is_empty());
        assert!(!stderr.is_empty());
        assert!(!stderr.contains(&0x1b));
    }
}
