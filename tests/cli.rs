use std::{
    fs,
    io::Write,
    process::{Command, Output},
};

fn invoke_input(
    data_dir: &std::path::Path,
    cwd: &std::path::Path,
    args: &[&str],
    input: &[u8],
) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_whychanged"))
        .args(args)
        .current_dir(cwd)
        .env("WHICHANGED_DATA_DIR", data_dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn invoke(data_dir: &std::path::Path, cwd: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_whychanged"))
        .args(args)
        .current_dir(cwd)
        .env("WHICHANGED_DATA_DIR", data_dir)
        .env(
            "DATABASE_URL",
            "postgres://user:whychanged-test-database-secret@example.invalid/db",
        )
        .output()
        .unwrap()
}

#[test]
fn shell_two_phase_is_opt_in_private_and_preserves_supplied_status() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    fs::create_dir_all(&root).unwrap();
    assert!(
        invoke_input(&data, &root, &["shell", "begin"], b"cargo test")
            .status
            .code()
            .unwrap()
            != 0
    );
    assert!(invoke(&data, &root, &["init"]).status.success());
    assert!(invoke(&data, &root, &["enable"]).status.success());
    let secret = "credential=unique-test-secret";
    let begin = invoke_input(
        &data,
        &root,
        &["shell", "begin"],
        format!("cargo test -- {secret}").as_bytes(),
    );
    assert!(begin.status.success());
    let id = String::from_utf8(begin.stdout).unwrap().trim().to_owned();
    assert_eq!(id.len(), 48);
    assert!(
        !data
            .join("pending")
            .join(&id)
            .to_string_lossy()
            .contains(secret)
    );
    assert!(
        invoke(&data, &root, &["shell", "finish", &id, "37"])
            .status
            .success()
    );
    let status = invoke(&data, &root, &["status", "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(report["latest"]["execution"]["exit_code"], 37);
    let db = fs::read(data.join("whychanged.sqlite3")).unwrap();
    assert!(!db.windows(secret.len()).any(|x| x == secret.as_bytes()));
    assert!(!data.join("pending").join(id).exists());
}

#[cfg(unix)]
#[test]
fn init_run_preserve_output_and_exit_status_then_expose_json_history() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    fs::create_dir_all(&root).unwrap();
    let script = root.join("tracked.sh");
    fs::write(&script, "#!/bin/sh\necho child-output\nexit 0\n").unwrap();

    let initialized = invoke(&data, &root, &["init"]);
    assert!(
        initialized.status.success(),
        "{}",
        String::from_utf8_lossy(&initialized.stderr)
    );
    assert!(root.join(".whychanged/project").is_file());

    let first = invoke(
        &data,
        &root,
        &[
            "run",
            "--",
            "sh",
            "tracked.sh",
            "DATABASE_PASSWORD=whychanged-test-argument-secret",
        ],
    );
    assert!(first.status.success());
    assert!(String::from_utf8_lossy(&first.stdout).contains("child-output"));
    let status = invoke(&data, &root, &["status", "--json"]);
    let value: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(value["successful_baseline_available"], true);

    fs::write(&script, "#!/bin/sh\necho child-failed\nexit 7\n").unwrap();
    let failed = invoke(
        &data,
        &root,
        &[
            "run",
            "--",
            "sh",
            "tracked.sh",
            "DATABASE_PASSWORD=whychanged-test-argument-secret",
        ],
    );
    assert_eq!(failed.status.code(), Some(7));
    let stdout = String::from_utf8_lossy(&failed.stdout);
    assert!(stdout.contains("child-failed"));
    assert!(stdout.contains("Latest run: failed (exit 7)"));

    let status = invoke(&data, &root, &["status", "--json"]);
    assert!(status.status.success());
    let value: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(value["latest"]["execution"]["command_label"], "sh");
    assert_eq!(value["latest"]["execution"]["exit_code"], 7);

    let diff = invoke(&data, &root, &["diff", "--json"]);
    assert!(diff.status.success());
    let value: serde_json::Value = serde_json::from_slice(&diff.stdout).unwrap();
    assert!(value["baseline"].is_object());
    assert!(value["changes"].is_array());

    let timeline = invoke(&data, &root, &["timeline", "--json"]);
    assert!(timeline.status.success());
    let value: serde_json::Value = serde_json::from_slice(&timeline.stdout).unwrap();
    assert_eq!(value.as_array().unwrap().len(), 2);

    let doctor = invoke(&data, &root, &["doctor", "--json"]);
    assert!(doctor.status.success());
    let value: serde_json::Value = serde_json::from_slice(&doctor.stdout).unwrap();
    assert_eq!(value["storage"], "available");
    assert_eq!(value["project_initialized"], true);

    for suffix in ["", "-wal"] {
        let path = data.join(format!("whychanged.sqlite3{suffix}"));
        if let Ok(bytes) = fs::read(path) {
            assert!(
                !bytes
                    .windows(b"whychanged-test-argument-secret".len())
                    .any(|part| part == b"whychanged-test-argument-secret")
            );
            assert!(
                !bytes
                    .windows(b"whychanged-test-database-secret".len())
                    .any(|part| part == b"whychanged-test-database-secret")
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn storage_failure_does_not_block_child_command_and_secret_values_are_not_saved() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());

    let blocked_data = temp.path().join("not-a-directory");
    fs::write(&blocked_data, "occupied").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_whychanged"))
        .args(["run", "--", "sh", "-c", "printf fail-open; exit 9"])
        .current_dir(&root)
        .env("WHICHANGED_DATA_DIR", &blocked_data)
        .env(
            "DATABASE_URL",
            "postgres://user:highly-sensitive-test-value@example.invalid/db",
        )
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(9));
    assert!(String::from_utf8_lossy(&output.stdout).contains("fail-open"));

    let db = fs::read(data.join("whychanged.sqlite3")).unwrap();
    assert!(
        !db.windows(b"highly-sensitive-test-value".len())
            .any(|part| part == b"highly-sensitive-test-value")
    );
    assert!(
        !db.windows(b"printf fail-open".len())
            .any(|part| part == b"printf fail-open")
    );

    let health = invoke(&blocked_data, &root, &["doctor", "--json"]);
    assert_eq!(health.status.code(), Some(1));
    let value: serde_json::Value = serde_json::from_slice(&health.stdout).unwrap();
    assert_eq!(value["storage"], "unavailable");
}

#[cfg(unix)]
#[test]
fn first_failed_execution_reports_missing_baseline() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    let output = invoke(&data, &root, &["run", "--", "sh", "-c", "exit 4"]);
    assert_eq!(output.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&output.stderr).contains("no successful baseline"));
    let diff = invoke(&data, &root, &["diff", "--json"]);
    let value: serde_json::Value = serde_json::from_slice(&diff.stdout).unwrap();
    assert!(value["latest"].is_object());
    assert!(value["baseline"].is_null());
}

#[cfg(unix)]
#[test]
fn child_signal_status_is_returned_as_128_plus_signal() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    let output = invoke(&data, &root, &["run", "--", "sh", "-c", "kill -TERM $$"]);
    assert_eq!(output.status.code(), Some(143));
}

#[cfg(unix)]
#[test]
fn parent_interrupt_is_forwarded_and_recorded_before_wrapper_returns() {
    use std::{
        os::unix::process::CommandExt,
        process::Stdio,
        time::{Duration, Instant},
    };

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let ready = temp.path().join("child-ready");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());

    let script = root.join("wait.sh");
    fs::write(
        &script,
        "#!/bin/sh\n: > \"$WHICHANGED_TEST_READY\"\nexec sleep 30\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    }

    let mut command = Command::new(env!("CARGO_BIN_EXE_whychanged"));
    command
        .args(["run", "--"])
        .arg(&script)
        .current_dir(&root)
        .env("WHICHANGED_DATA_DIR", &data)
        .env("WHICHANGED_TEST_READY", &ready)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = command.spawn().unwrap();
    let ready_deadline = Instant::now() + Duration::from_secs(3);
    while !ready.exists() && Instant::now() < ready_deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
    if !ready.exists() {
        unsafe {
            libc::kill(-(child.id() as i32), libc::SIGKILL);
        }
        let _ = child.wait();
        panic!("tracked child did not start");
    }

    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGINT) }, 0);
    let exit_deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() >= exit_deadline {
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.wait();
            panic!("WhyChanged did not return after the foreground interrupt");
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(130));

    let timeline = invoke(&data, &root, &["timeline", "--json"]);
    let value: serde_json::Value = serde_json::from_slice(&timeline.stdout).unwrap();
    assert!(
        value.as_array().is_some_and(|items| !items.is_empty()),
        "timeline was empty; stdout={}, stderr={}, tracked stdout={}, tracked stderr={}",
        String::from_utf8_lossy(&timeline.stdout),
        String::from_utf8_lossy(&timeline.stderr),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        value[0]["execution"]["execution"]["exit_code"], 130,
        "{value}"
    );
}

#[test]
fn separate_non_git_projects_get_separate_histories() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    fs::create_dir_all(&first).unwrap();
    fs::create_dir_all(&second).unwrap();
    assert!(invoke(&data, &first, &["init"]).status.success());
    assert!(invoke(&data, &second, &["init"]).status.success());
    assert!(
        invoke(&data, &first, &["run", "--", "rustc", "--version"])
            .status
            .success()
    );
    let status = invoke(&data, &second, &["status", "--json"]);
    assert!(status.status.success());
    let value: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert!(value["latest"].is_null());
}

#[test]
fn help_and_version_are_available_without_project_initialization() {
    let temp = tempfile::tempdir().unwrap();
    let data = temp.path().join("data");
    let help = invoke(&data, temp.path(), &["--help"]);
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("It worked yesterday. What changed?"));
    let version = invoke(&data, temp.path(), &["--version"]);
    assert!(version.status.success());
    assert!(String::from_utf8_lossy(&version.stdout).contains("whychanged 0.1.0"));
}

#[test]
fn doctor_reports_corrupted_storage_without_leaking_database_errors() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("whychanged.sqlite3"), "not a sqlite database").unwrap();
    let doctor = invoke(&data, &root, &["doctor", "--json"]);
    assert_eq!(doctor.status.code(), Some(1));
    let value: serde_json::Value = serde_json::from_slice(&doctor.stdout).unwrap();
    assert_eq!(value["storage"], "unavailable");
    assert!(!String::from_utf8_lossy(&doctor.stdout).contains("not a sqlite database"));
}

#[test]
fn missing_child_executable_returns_127_and_is_recorded() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());

    let output = invoke(
        &data,
        &root,
        &[
            "run",
            "--",
            "whychanged-audit-executable-that-does-not-exist",
        ],
    );
    assert_eq!(output.status.code(), Some(127));
    let timeline = invoke(&data, &root, &["timeline", "--json"]);
    let value: serde_json::Value = serde_json::from_slice(&timeline.stdout).unwrap();
    assert_eq!(value[0]["execution"]["execution"]["exit_code"], 127);
}
