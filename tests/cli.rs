use std::{
    fs,
    io::Write,
    process::{Command, Output},
};

#[cfg(unix)]
use std::process::{ExitStatus, Stdio};

#[cfg(unix)]
static PTY_NAME_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(unix)]
fn interactive_fish(
    data_dir: &std::path::Path,
    cwd: &std::path::Path,
    path: &std::ffi::OsStr,
    commands: &str,
) -> (ExitStatus, Vec<u8>) {
    interactive_fish_with_input_after(data_dir, cwd, path, commands, None)
}

#[cfg(unix)]
fn interactive_fish_with_input_after(
    data_dir: &std::path::Path,
    cwd: &std::path::Path,
    path: &std::ffi::OsStr,
    commands: &str,
    delayed_input: Option<(&std::path::Path, &str)>,
) -> (ExitStatus, Vec<u8>) {
    interactive_fish_with_input_after_and_release(
        data_dir,
        cwd,
        path,
        commands,
        delayed_input,
        None,
    )
}

#[cfg(unix)]
fn interactive_fish_with_input_after_and_release(
    data_dir: &std::path::Path,
    cwd: &std::path::Path,
    path: &std::ffi::OsStr,
    commands: &str,
    delayed_input: Option<(&std::path::Path, &str)>,
    release_after_input: Option<(&std::path::Path, &std::path::Path)>,
) -> (ExitStatus, Vec<u8>) {
    use std::{
        ffi::CStr,
        io::Read,
        os::fd::FromRawFd,
        os::unix::process::CommandExt,
        thread,
        time::{Duration, Instant},
    };

    let master_fd = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) };
    assert!(master_fd >= 0, "could not open a Fish test pseudo-terminal");
    assert_eq!(unsafe { libc::grantpt(master_fd) }, 0);
    assert_eq!(unsafe { libc::unlockpt(master_fd) }, 0);
    let _pty_name_guard = PTY_NAME_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let slave_name_ptr = unsafe { libc::ptsname(master_fd) };
    assert!(!slave_name_ptr.is_null());
    let slave_name = unsafe { CStr::from_ptr(slave_name_ptr) }.to_owned();
    drop(_pty_name_guard);
    let slave_fd = unsafe { libc::open(slave_name.as_ptr(), libc::O_RDWR | libc::O_NOCTTY) };
    assert!(
        slave_fd >= 0,
        "could not open a Fish test pseudo-terminal slave"
    );

    let master_reader = unsafe { std::fs::File::from_raw_fd(master_fd) };
    let master_writer_fd = unsafe { libc::dup(master_fd) };
    assert!(master_writer_fd >= 0);
    let mut master_writer = unsafe { std::fs::File::from_raw_fd(master_writer_fd) };
    let slave = unsafe { std::fs::File::from_raw_fd(slave_fd) };
    let window = libc::winsize {
        ws_row: 24,
        ws_col: 100,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    unsafe {
        libc::ioctl(slave_fd, libc::TIOCSWINSZ as libc::c_ulong, &window);
    }

    let fish_home = tempfile::tempdir().unwrap();
    let mut fish = Command::new("fish");
    fish.args(["--no-config", "--private", "-i"])
        .current_dir(cwd)
        .env("WHICHANGED_KEY_BACKEND", "file")
        .env("WHICHANGED_DATA_DIR", data_dir)
        .env("TERM", "dumb")
        .env("HOME", fish_home.path())
        // This PTY has no terminal emulator to answer capability queries.
        .env("TERM", "dumb")
        .env("XDG_CONFIG_HOME", fish_home.path().join("config"))
        .env("XDG_DATA_HOME", fish_home.path().join("data"))
        .env("XDG_CACHE_HOME", fish_home.path().join("cache"))
        .env_remove("NODE_ENV")
        .env("PATH", path)
        .stdin(Stdio::from(slave.try_clone().unwrap()))
        .stdout(Stdio::from(slave.try_clone().unwrap()))
        .stderr(Stdio::from(slave));
    unsafe {
        fish.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as libc::c_ulong, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = fish.spawn().expect("could not start interactive Fish");
    // Release the parent-side slave handles before waiting for the PTY reader to see EOF.
    drop(fish);
    let reader = thread::spawn(move || {
        let mut output = Vec::new();
        let mut reader = master_reader;
        let _ = reader.read_to_end(&mut output);
        output
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    master_writer.write_all(commands.as_bytes()).unwrap();
    if let Some((ready_path, input)) = delayed_input {
        while !ready_path.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        if !ready_path.exists() {
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.wait();
            panic!("interactive Fish terminal reader was not ready within 20 seconds");
        }
        master_writer.write_all(input.as_bytes()).unwrap();
        if let Some((release_path, receipt_path)) = release_after_input {
            while !receipt_path.exists() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(5));
            }
            if !receipt_path.exists() {
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                let _ = child.wait();
                let output = reader.join().unwrap();
                panic!(
                    "interactive Fish child did not receive terminal input within 20 seconds:\n{}",
                    String::from_utf8_lossy(&output)
                );
            }
            fs::write(release_path, b"release").unwrap();
        }
    }
    drop(master_writer);

    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.wait();
            let output = reader.join().unwrap();
            panic!(
                "interactive Fish regression did not finish within 20 seconds:\n{}",
                String::from_utf8_lossy(&output)
            );
        }
        thread::sleep(Duration::from_millis(10));
    };
    let output = reader.join().unwrap();
    (status, output)
}

#[cfg(unix)]
fn fish_path(fake_bin: &std::path::Path, binary: &str) -> std::ffi::OsString {
    let mut path = fake_bin.as_os_str().to_owned();
    path.push(":");
    path.push(std::path::Path::new(binary).parent().unwrap().as_os_str());
    if let Some(existing) = std::env::var_os("PATH") {
        path.push(":");
        path.push(existing);
    }
    path
}

#[cfg(unix)]
fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'"))
}

#[cfg(unix)]
fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(unix)]
#[test]
fn posix_shell_quote_round_trips_spaces_and_apostrophes() {
    let value = "path with spaces and 'apostrophes'";
    let command = format!("printf '%s' {}", sh_quote(value));
    let output = Command::new("/bin/sh")
        .args(["-c", &command])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, value.as_bytes());
}

fn invoke_input(
    data_dir: &std::path::Path,
    cwd: &std::path::Path,
    args: &[&str],
    input: &[u8],
) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_whychanged"))
        .args(args)
        .current_dir(cwd)
        .env("WHICHANGED_KEY_BACKEND", "file")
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
        .env("WHICHANGED_KEY_BACKEND", "file")
        .env("WHICHANGED_DATA_DIR", data_dir)
        .env(
            "DATABASE_URL",
            "postgres://user:whychanged-test-database-secret@example.invalid/db",
        )
        .output()
        .unwrap()
}

#[test]
fn retention_previews_existing_history_without_writing_and_reports_cleanup() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let data = root.join("data");
    let preview = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_whychanged"))
            .args(args)
            .current_dir(root)
            .env("WHICHANGED_KEY_BACKEND", "file")
            .env("WHICHANGED_DATA_DIR", &data)
            .env("WHICHANGED_RETENTION_DAYS", "1")
            .env("WHICHANGED_MAX_EXECUTIONS", "1")
            .env("WHICHANGED_MAX_TOTAL_EXECUTIONS", "2")
            .output()
            .unwrap()
    };
    let empty = preview(&["retention"]);
    assert!(empty.status.success());
    assert!(String::from_utf8_lossy(&empty.stdout).contains("Cleanup history: unavailable"));
    assert!(!data.exists());

    assert!(invoke(&data, root, &["init"]).status.success());
    // The retained database represents an older installation with its original key.
    fs::write(data.join("fingerprint.key"), [42; 32]).unwrap();
    let db = rusqlite::Connection::open(data.join("whychanged.sqlite3")).unwrap();
    let project = whychanged::project::discover(root).unwrap();
    let now = whychanged::snapshot::now_epoch_seconds();
    db.execute("INSERT INTO projects VALUES ('other', '', 0)", [])
        .unwrap();
    for (project_id, timestamps) in [(&*project.id, [0, now, now]), ("other", [now, now, now])] {
        db.execute(
            "INSERT INTO snapshots(project_id, content_fingerprint, payload, captured_at)
             VALUES (?1, 'fixture', '{}', 0)",
            [project_id],
        )
        .unwrap();
        let snapshot_id = db.last_insert_rowid();
        for timestamp in timestamps {
            db.execute(
                "INSERT INTO executions(project_id, snapshot_id, command_key, command_label,
                 cwd_key, started_at, duration_ms, exit_code)
                 VALUES (?1, ?2, 'key', 'test', 'cwd', ?3, 0, 0)",
                rusqlite::params![project_id, snapshot_id, timestamp],
            )
            .unwrap();
        }
    }
    db.execute_batch(
        "DROP INDEX executions_shell_pending;
         ALTER TABLE executions DROP COLUMN shell_pending_id;
         ALTER TABLE executions DROP COLUMN annotation;
         DROP TABLE retention_cleanup;
         PRAGMA user_version=2;",
    )
    .unwrap();

    let json_preview = || {
        let output = preview(&["retention", "--json"]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let report = json_preview();
    assert_eq!(
        report["limits"],
        serde_json::json!({"retention_days": 1, "max_executions": 1, "max_total_executions": 2})
    );
    assert_eq!(
        report["eligible"],
        serde_json::json!({"age": 1, "project_limit": 1, "total_limit": 2})
    );
    assert_eq!(report["eligible_total"], 4);
    assert!(report["last_cleanup"].is_null());
    let scalar = |sql| db.query_row(sql, [], |row| row.get::<_, i64>(0)).unwrap();
    assert_eq!(scalar("SELECT count(*) FROM executions"), 6);
    assert_eq!(scalar("SELECT count(*) FROM snapshots"), 2);
    assert_eq!(scalar("PRAGMA user_version"), 2);

    #[cfg(unix)]
    let run_args = ["run", "--", "sh", "-c", "exit 0"];
    #[cfg(windows)]
    let run_args = ["run", "--", "cmd.exe", "/C", "exit 0"];
    let run = preview(&run_args);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(scalar("SELECT count(*) FROM executions"), 2);
    let report = json_preview();
    assert_eq!(report["eligible_total"], 0);
    assert_eq!(
        report["last_cleanup"]["removed"],
        serde_json::json!({"age": 1, "project_limit": 2, "total_limit": 2})
    );
    assert!(report["last_cleanup"]["completed_at"].as_i64().unwrap() >= now);
}

#[cfg(windows)]
#[test]
fn windows_batch_files_preserve_quoted_arguments_and_exit_status() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    for extension in ["cmd", "bat"] {
        let script = temp.path().join(format!("batch.{extension}"));
        fs::write(
            &script,
            "@echo off\r\nsetlocal DisableDelayedExpansion\r\nset \"first=%~1\"\r\nset \"second=%~2\"\r\nsetlocal EnableDelayedExpansion\r\necho(!first!^|!second!\r\nexit /b 23\r\n",
        )
        .unwrap();
        let script = script.to_str().unwrap();
        let output = invoke(
            &data,
            &root,
            &["run", "--", script, "space value", "meta&value"],
        );
        assert_eq!(output.status.code(), Some(23));
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            "space value|meta&value"
        );
    }
}

#[test]
fn environment_fingerprints_bind_names_and_skip_legacy_value_comparisons() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let data = tempfile::tempdir().unwrap();
    let data = data.path();
    assert!(invoke(data, root, &["init"]).status.success());
    fs::write(
        root.join(".whychanged/snapshot.json"),
        r#"{"environment":["BUILD_PROFILE","Build_Mode","BUILD_TOKEN"]}"#,
    )
    .unwrap();
    #[cfg(unix)]
    let child = ["/bin/sh", "-c", "test ! -f fail"];
    #[cfg(windows)]
    let child = [
        "cmd.exe",
        "/C",
        "if exist fail (exit /b 1) else (exit /b 0)",
    ];

    let fixture = "wc-identical-fixture";
    let varied = "wc-varied-fixture";
    let run = |lang| {
        Command::new(env!("CARGO_BIN_EXE_whychanged"))
            .args(["run", "--"])
            .args(child)
            .current_dir(root)
            .env("WHICHANGED_KEY_BACKEND", "file")
            .env("WHICHANGED_DATA_DIR", data)
            .env_remove("WHICHANGED_RUNTIMES")
            .env(if cfg!(windows) { "lang" } else { "LANG" }, lang)
            .env("LC_CTYPE", fixture)
            .env("BUILD_PROFILE", fixture)
            .env(
                if cfg!(windows) {
                    "build_mode"
                } else {
                    "Build_Mode"
                },
                fixture,
            )
            .env("BUILD_TOKEN", "wc-excluded-fixture")
            .output()
            .unwrap()
    };
    let show = |id| {
        let output = invoke(data, root, &["show", id, "--json"]);
        assert!(output.status.success());
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let mode = if cfg!(windows) {
        "BUILD_MODE"
    } else {
        "Build_Mode"
    };
    assert!(run(fixture).status.success());
    let first = show("1");
    let environment = first["snapshot"]["state"]["environment"]
        .as_object()
        .unwrap();
    let fingerprints: std::collections::BTreeSet<_> = ["LANG", "LC_CTYPE", "BUILD_PROFILE", mode]
        .map(|name| {
            let (format, digest) = environment[name].as_str().unwrap().split_once(':').unwrap();
            assert_eq!(format, "hmac-sha256-v1");
            assert_eq!(digest.len(), 64);
            assert!(digest.bytes().all(|byte| byte.is_ascii_hexdigit()));
            digest
        })
        .into_iter()
        .collect();
    assert_eq!(fingerprints.len(), 4);
    assert!(!environment.contains_key("BUILD_TOKEN"));
    assert!(!first.to_string().contains(fixture));

    assert!(run(fixture).status.success());
    assert_eq!(
        first["snapshot"]["state"]["environment"],
        show("2")["snapshot"]["state"]["environment"]
    );
    assert!(run(varied).status.success());
    let third = show("3");
    let state = &third["snapshot"]["state"];
    let third_environment = state["environment"].as_object().unwrap();
    assert_eq!(environment.len(), third_environment.len());
    for (name, digest) in environment {
        assert_eq!(digest != &third_environment[name], name == "LANG");
    }

    // Replace the latest successful snapshot with a legacy capture of the same inputs.
    let key = fs::read(data.join("fingerprint.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let mut legacy = state.clone();
    let legacy_env = legacy["environment"].as_object_mut().unwrap();
    for (name, digest) in legacy_env.iter_mut() {
        let value = match name.as_str() {
            "LANG" => std::ffi::OsString::from(varied),
            "LC_CTYPE" | "BUILD_PROFILE" => std::ffi::OsString::from(fixture),
            name if name == mode => std::ffi::OsString::from(fixture),
            name => std::env::var_os(name).unwrap(),
        };
        *digest = blake3::keyed_hash(&key, value.as_encoded_bytes())
            .to_hex()
            .to_string()
            .into();
    }
    let payload = legacy.to_string();
    let content_fingerprint = blake3::keyed_hash(&key, payload.as_bytes())
        .to_hex()
        .to_string();
    let db = rusqlite::Connection::open(data.join("whychanged.sqlite3")).unwrap();
    assert_eq!(
        db.execute(
            "UPDATE snapshots SET payload = ?, content_fingerprint = ? WHERE id = (SELECT snapshot_id FROM executions WHERE id = 3)",
            [payload, content_fingerprint],
        )
        .unwrap(),
        1
    );
    drop(db);
    assert_eq!(show("3")["snapshot"]["state"], legacy);

    fs::write(root.join("fail"), "").unwrap();
    let failed = run(varied);
    assert_eq!(failed.status.code(), Some(1));
    let no_changes = "No recorded changes were found between these runs.";
    let format_warning = "different fingerprint formats";
    let diff = invoke(data, root, &["diff"]);
    let compare = invoke(data, root, &["compare", "3", "4"]);
    assert!(diff.status.success());
    assert!(compare.status.success());
    for output in [failed, diff, compare] {
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains(no_changes));
        assert!(stdout.contains(format_warning));
    }

    for args in [
        &["diff", "--json"][..],
        &["compare", "3", "4", "--json"][..],
    ] {
        let report = invoke(data, root, args);
        assert!(report.status.success());
        let report: serde_json::Value = serde_json::from_slice(&report.stdout).unwrap();
        assert_eq!(report["environment_fingerprint_formats_differ"], true);
        assert_eq!(report["comparison"]["outcome"], "no_recorded_changes");
        assert_eq!(
            report["comparison"]["input_coverage"],
            "recorded_inputs_only"
        );
        assert_eq!(report["changes"], serde_json::json!([]));
    }
}

#[cfg(unix)]
#[test]
fn configured_snapshot_inputs_are_compared_without_persisting_raw_values() {
    let project = tempfile::tempdir().unwrap();
    let root = project.path();
    let data = tempfile::tempdir().unwrap();
    let data = data.path();
    assert!(invoke(data, root, &["init"]).status.success());
    fs::create_dir(root.join("settings")).unwrap();
    fs::write(
        root.join(".whychanged/snapshot.json"),
        r#"{"files":["settings/build.cfg"],"environment":["BUILD_PROFILE","BUILD_TOKEN","BAD=value"]}"#,
    )
    .unwrap();

    let run = |profile, token| {
        Command::new(env!("CARGO_BIN_EXE_whychanged"))
            .args(["run", "--", "sh", "-c", "test ! -f fail"])
            .current_dir(root.join("settings"))
            .env("WHICHANGED_KEY_BACKEND", "file")
            .env("WHICHANGED_DATA_DIR", data)
            .env("BUILD_PROFILE", profile)
            .env("BUILD_TOKEN", token)
            .output()
            .unwrap()
    };
    let settings = root.join("settings/build.cfg");
    fs::write(&settings, "fixture-file-contents-before").unwrap();
    assert!(
        run("fixture-profile-before", "fixture-token-before")
            .status
            .success()
    );
    fs::write(&settings, "fixture-file-contents-after").unwrap();
    fs::write(root.join("settings/fail"), "").unwrap();
    assert_eq!(
        run("fixture-profile-after", "fixture-token-after")
            .status
            .code(),
        Some(1)
    );

    let nested = root.join("settings");
    let diff = invoke(data, &nested, &["diff", "--json"]);
    assert!(diff.status.success());
    let report: serde_json::Value = serde_json::from_slice(&diff.stdout).unwrap();
    let changes = report["changes"].as_array().unwrap();
    for (category, item, detail) in [
        ("dependency/configuration", "settings/build.cfg", "changed"),
        ("environment", "BUILD_PROFILE", "fingerprint changed"),
    ] {
        assert!(changes.iter().any(|change| {
            change["category"] == category && change["item"] == item && change["after"] == detail
        }));
    }

    let environment = report["latest"]["snapshot"]["state"]["environment"]
        .as_object()
        .unwrap();
    assert!(
        environment["BUILD_PROFILE"]
            .as_str()
            .unwrap()
            .starts_with("hmac-sha256-v1:")
    );
    assert!(!environment.contains_key("BUILD_TOKEN"));

    let database = fs::read(data.join("whychanged.sqlite3")).unwrap();
    for output in [&diff.stdout, &database] {
        for raw in [
            "fixture-profile-before",
            "fixture-profile-after",
            "fixture-token-before",
            "fixture-token-after",
            "fixture-file-contents-before",
            "fixture-file-contents-after",
        ] {
            assert!(
                !output
                    .windows(raw.len())
                    .any(|bytes| bytes == raw.as_bytes())
            );
        }
    }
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
    let pending = fs::read(data.join("pending").join(&id)).unwrap();
    assert!(
        !pending
            .windows(secret.len())
            .any(|part| part == secret.as_bytes())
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

#[test]
fn concurrent_shell_finish_records_one_execution_per_pending_id() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    assert!(invoke(&data, &root, &["enable"]).status.success());
    let begin = invoke_input(&data, &root, &["shell", "begin"], b"git status");
    assert!(begin.status.success());
    let id = String::from_utf8(begin.stdout).unwrap().trim().to_owned();

    let finishes = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..5)
            .map(|_| scope.spawn(|| invoke(&data, &root, &["shell", "finish", &id, "0"])))
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert!(
        finishes.iter().all(|finish| finish.status.success()),
        "concurrent retries should all observe the committed result"
    );
    assert!(
        invoke(&data, &root, &["shell", "finish", &id, "0"])
            .status
            .success()
    );

    let timeline: serde_json::Value =
        serde_json::from_slice(&invoke(&data, &root, &["timeline", "--json"]).stdout).unwrap();
    assert_eq!(timeline.as_array().unwrap().len(), 1);
    assert_eq!(
        timeline[0]["execution"]["execution"]["command_label"],
        "git"
    );
}

#[test]
fn shell_pending_ids_are_session_safe_and_stale_records_are_discarded() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    assert!(invoke(&data, &root, &["enable"]).status.success());
    let (a, b) = std::thread::scope(|scope| {
        let left =
            scope.spawn(|| invoke_input(&data, &root, &["shell", "begin"], b"cargo test alpha"));
        let right =
            scope.spawn(|| invoke_input(&data, &root, &["shell", "begin"], b"cargo test beta"));
        (left.join().unwrap(), right.join().unwrap())
    });
    let a = String::from_utf8(a.stdout).unwrap().trim().to_owned();
    let b = String::from_utf8(b.stdout).unwrap().trim().to_owned();
    assert_ne!(a, b, "simultaneous sessions received the same pending ID");

    let pending = data.join("pending");
    let stale = pending.join("a".repeat(48));
    fs::write(&stale, b"incomplete").unwrap();
    assert!(
        Command::new("touch")
            .args(["-t", "202001010000"])
            .arg(&stale)
            .status()
            .unwrap()
            .success()
    );
    let next = invoke_input(&data, &root, &["shell", "begin"], b"cargo test cleanup");
    assert!(next.status.success());
    assert!(!stale.exists(), "stale incomplete record was not removed");
    let c = String::from_utf8(next.stdout).unwrap().trim().to_owned();
    for id in [&a, &b, &c] {
        assert!(
            invoke(&data, &root, &["shell", "finish", id, "130"])
                .status
                .success()
        );
    }
    let timeline: serde_json::Value =
        serde_json::from_slice(&invoke(&data, &root, &["timeline", "--json"]).stdout).unwrap();
    assert_eq!(timeline.as_array().unwrap().len(), 3);
    assert!(
        timeline
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["execution"]["execution"]["exit_code"] == 130)
    );
}

#[cfg(unix)]
#[test]
fn interactive_zsh_tracks_same_command_diff_preserves_hooks_and_avoids_duplicates() {
    if Command::new("zsh").arg("--version").output().is_err() {
        eprintln!("skipping interactive Zsh regression: zsh is unavailable");
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let fake_bin = temp.path().join("bin");
    let hook_log = temp.path().join("existing-hook.log");
    let diff_file = temp.path().join("diff.json");
    let status_file = temp.path().join("previous-status.txt");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&fake_bin).unwrap();
    let fake_build = fake_bin.join("project-build");
    fs::write(
        &fake_build,
        "#!/bin/sh\n[ \"$NODE_ENV\" = changed ] && exit 19\nexit 0\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&fake_build, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    assert!(invoke(&data, &root, &["enable"]).status.success());
    fs::write(root.join(".whychanged/commands"), "project-build\n").unwrap();

    fn quote(s: &str) -> String {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
    let binary = env!("CARGO_BIN_EXE_whychanged");
    let commands = format!(
        "function precmd {{ print -r -- called >> {}; return 0 }}\n\
         eval \"$({} shell init zsh)\"\n\
         eval \"$({} shell init zsh)\"\n\
         cd {}\n\
         project-build test\n\
         command  project-build test\n\
         export NODE_ENV=changed\n\
         project-build test\n\
         print -r -- $? > {}\n\
         whychanged diff --json > {}\n\
         whychanged run -- project-build test\n\
         exit\n",
        quote(&hook_log.display().to_string()),
        quote(binary),
        quote(binary),
        quote(&root.display().to_string()),
        quote(&status_file.display().to_string()),
        quote(&diff_file.display().to_string())
    );
    let mut path = fake_bin.as_os_str().to_owned();
    path.push(":");
    path.push(std::path::Path::new(binary).parent().unwrap().as_os_str());
    path.push(":/usr/bin:/bin");
    let mut zsh = Command::new("zsh")
        .args(["-f", "-i", "+Z"])
        .current_dir(&root)
        .env("PATH", path)
        .env("WHICHANGED_KEY_BACKEND", "file")
        .env("WHICHANGED_DATA_DIR", &data)
        .env_remove("NODE_ENV")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    zsh.stdin
        .take()
        .unwrap()
        .write_all(commands.as_bytes())
        .unwrap();
    let output = zsh.wait_with_output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(19),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(status_file).unwrap().trim(),
        "19",
        "precmd changed original status"
    );
    let diff: serde_json::Value = serde_json::from_slice(&fs::read(&diff_file).unwrap()).unwrap();
    assert!(diff["baseline"].is_object());
    assert_eq!(diff["latest"]["execution"]["exit_code"], 19);
    assert!(
        diff["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["category"] == "environment" && c["item"] == "NODE_ENV")
    );
    let timeline: serde_json::Value =
        serde_json::from_slice(&invoke(&data, &root, &["timeline", "--json"]).stdout).unwrap();
    assert_eq!(
        timeline.as_array().unwrap().len(),
        4,
        "repeated init or explicit wrapper caused duplicate tracking"
    );
    assert!(
        fs::read_to_string(hook_log).unwrap().lines().count() >= 5,
        "existing precmd hook was not preserved"
    );
}

#[cfg(unix)]
#[test]
fn interactive_zsh_skips_unsupported_and_disabled_commands_and_survives_storage_failure() {
    if Command::new("zsh").arg("--version").output().is_err() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let bin_dir = temp.path().join("bin");
    let marker = temp.path().join("commands-ran");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&bin_dir).unwrap();
    let fake = bin_dir.join("cargo");
    fs::write(
        &fake,
        format!(
            "#!/bin/sh\necho ran >> {}\nexit 0\n",
            sh_quote(&marker.display().to_string())
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    assert!(invoke(&data, &root, &["enable"]).status.success());
    let binary = env!("CARGO_BIN_EXE_whychanged");
    let commands = format!(
        "eval \"$({} shell init zsh)\"\ncd {}\ncargo test | cat\nwhychanged disable\ncargo test\nexit\n",
        sh_quote(binary),
        sh_quote(&root.display().to_string())
    );
    let mut path = bin_dir.as_os_str().to_owned();
    path.push(":");
    path.push(std::path::Path::new(binary).parent().unwrap().as_os_str());
    path.push(":/usr/bin:/bin");
    let output = Command::new("zsh")
        .args(["-f", "-i", "+Z"])
        .env("PATH", &path)
        .env("WHICHANGED_KEY_BACKEND", "file")
        .env("WHICHANGED_DATA_DIR", &data)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut output = output;
    output
        .stdin
        .take()
        .unwrap()
        .write_all(commands.as_bytes())
        .unwrap();
    assert!(output.wait().unwrap().success());
    let timeline = invoke(&data, &root, &["timeline", "--json"]);
    let records: serde_json::Value = serde_json::from_slice(&timeline.stdout).unwrap();
    assert_eq!(records.as_array().unwrap().len(), 0);
    assert_eq!(
        fs::read_to_string(&marker).unwrap().lines().count(),
        2,
        "unsupported and disabled shell commands should still execute"
    );

    assert!(invoke(&data, &root, &["enable"]).status.success());
    let invalid_data = temp.path().join("not-a-directory");
    fs::write(&invalid_data, b"file").unwrap();
    let commands = format!(
        "eval \"$({} shell init zsh)\"\ncd {}\ncargo test\nexit\n",
        sh_quote(binary),
        sh_quote(&root.display().to_string())
    );
    let mut output = Command::new("zsh")
        .args(["-f", "-i", "+Z"])
        .env("PATH", &path)
        .env("WHICHANGED_KEY_BACKEND", "file")
        .env("WHICHANGED_DATA_DIR", &invalid_data)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    output
        .stdin
        .take()
        .unwrap()
        .write_all(commands.as_bytes())
        .unwrap();
    assert!(
        output.wait().unwrap().success(),
        "storage failure changed shell command outcome"
    );
    assert_eq!(fs::read_to_string(marker).unwrap().lines().count(), 3);

    fs::write(&fake, "#!/bin/sh\nkill -INT $$\n").unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
    let interrupted_status = temp.path().join("interrupted-status");
    let commands = format!(
        "eval \"$({} shell init zsh)\"\ncd {}\ncargo test\nprint -r -- $? > {}\nexit\n",
        sh_quote(binary),
        sh_quote(&root.display().to_string()),
        sh_quote(&interrupted_status.display().to_string())
    );
    let mut output = Command::new("zsh")
        .args(["-f", "-i", "+Z"])
        .env("PATH", &path)
        .env("WHICHANGED_KEY_BACKEND", "file")
        .env("WHICHANGED_DATA_DIR", &data)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    output
        .stdin
        .take()
        .unwrap()
        .write_all(commands.as_bytes())
        .unwrap();
    assert!(output.wait().unwrap().success());
    assert_eq!(
        fs::read_to_string(interrupted_status).unwrap().trim(),
        "130"
    );
    let timeline: serde_json::Value =
        serde_json::from_slice(&invoke(&data, &root, &["timeline", "--json"]).stdout).unwrap();
    assert_eq!(timeline[0]["execution"]["execution"]["exit_code"], 130);
}

#[cfg(unix)]
#[test]
fn interactive_zsh_skips_alias_function_and_env_wrapped_commands() {
    if Command::new("zsh").arg("--version").output().is_err() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let bin = temp.path().join("bin");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&bin).unwrap();
    let fake = bin.join("cargo");
    fs::write(&fake, "#!/bin/sh\nexit 0\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    assert!(invoke(&data, &root, &["enable"]).status.success());
    let binary = env!("CARGO_BIN_EXE_whychanged");
    let commands = format!(
        "eval \"$({} shell init zsh)\"\ncd {}\nalias cargo='command cargo'\ncargo test\nunalias cargo\nfunction cargo {{ command cargo \"$@\" }}\ncargo test\n\"cargo\" test\nunfunction cargo\nenv cargo test\n  cargo test\n\"{}\" test\ncargo test\nexit\n",
        sh_quote(binary),
        sh_quote(&root.display().to_string()),
        fake.display()
    );
    let mut path = bin.as_os_str().to_owned();
    path.push(":");
    path.push(std::path::Path::new(binary).parent().unwrap().as_os_str());
    path.push(":/usr/bin:/bin");
    let mut zsh = Command::new("zsh")
        .args(["-f", "-i", "+Z"])
        .current_dir(&root)
        .env("PATH", path)
        .env("WHICHANGED_KEY_BACKEND", "file")
        .env("WHICHANGED_DATA_DIR", &data)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    zsh.stdin
        .take()
        .unwrap()
        .write_all(commands.as_bytes())
        .unwrap();
    let output = zsh.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let timeline: serde_json::Value =
        serde_json::from_slice(&invoke(&data, &root, &["timeline", "--json"]).stdout).unwrap();
    assert_eq!(
        timeline.as_array().unwrap().len(),
        4,
        "quoted executable, leading whitespace, quoted path, and plain commands should be recorded"
    );
    let key: [u8; 32] = fs::read(data.join("fingerprint.key"))
        .unwrap()
        .try_into()
        .unwrap();
    let expected_command_key = blake3::keyed_hash(&key, b"cargo test").to_hex().to_string();
    assert_eq!(
        timeline[0]["execution"]["execution"]["command_key"].as_str(),
        Some(expected_command_key.as_str()),
        "the Zsh hook must track the exact plain cargo test command"
    );
}

#[cfg(unix)]
#[test]
fn background_resume_keeps_terminal_with_shell_after_child_exits() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let result = temp.path().join("shell-input");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    let binary = env!("CARGO_BIN_EXE_whychanged");
    let commands = format!(
        "{} run -- /bin/sh -c 'kill -TSTP 0; exit 0'\nbg\nsleep 1\nread -l value\nterminal-input\nbuiltin printf '%s' $value > {}\nexit\n",
        shell_quote(binary),
        shell_quote(&result.display().to_string())
    );
    let (status, output) =
        interactive_fish(&data, &root, &fish_path(temp.path(), binary), &commands);
    assert!(status.success(), "{}", String::from_utf8_lossy(&output));
    assert_eq!(fs::read_to_string(result).unwrap(), "terminal-input");
}

#[cfg(unix)]
#[test]
fn background_tracked_job_reads_terminal_after_foregrounding() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let result = temp.path().join("result");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    let binary = env!("CARGO_BIN_EXE_whychanged");
    let script = format!(
        "read value < /dev/tty; printf '%s' \"$value\" > {}",
        sh_quote(&result.display().to_string())
    );
    let commands = format!(
        "{} run -- /bin/sh -c {} &\nsleep 1\nfg\nterminal-input\nexit\n",
        shell_quote(binary),
        shell_quote(&script)
    );
    let (status, output) =
        interactive_fish(&data, &root, &fish_path(temp.path(), binary), &commands);
    assert!(status.success(), "{}", String::from_utf8_lossy(&output));
    assert_eq!(fs::read_to_string(result).unwrap(), "terminal-input");
}

#[cfg(unix)]
#[test]
fn running_background_job_can_be_foregrounded_before_terminal_read() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let result = temp.path().join("result");
    let shell_result = temp.path().join("shell-result");
    let child_pid = temp.path().join("child-pid");
    let release_child = temp.path().join("release-child");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    let binary = env!("CARGO_BIN_EXE_whychanged");
    let script = format!(
        "printf '%s' \"$$\" > {}; i=0; while [ ! -e {} ] && [ \"$i\" -lt 500 ]; do sleep 0.01; i=$((i + 1)); done; [ -e {} ] || exit 9; read value < /dev/tty; printf '%s' \"$value\" > {}",
        sh_quote(&child_pid.display().to_string()),
        sh_quote(&release_child.display().to_string()),
        sh_quote(&release_child.display().to_string()),
        sh_quote(&result.display().to_string())
    );
    let foreground_handshake = format!(
        "i=0; while [ ! -s {} ] && [ \"$i\" -lt 500 ]; do sleep 0.01; i=$((i + 1)); done; pid=$(cat {}); i=0; while [ \"$i\" -lt 500 ]; do pgid=$(ps -o pgid= -p \"$pid\" | tr -d '[:space:]'); tpgid=$(ps -o tpgid= -p \"$pid\" | tr -d '[:space:]'); if [ -n \"$pgid\" ] && [ \"$pgid\" = \"$tpgid\" ]; then touch {}; exit 0; fi; sleep 0.01; i=$((i + 1)); done; exit 10",
        sh_quote(&child_pid.display().to_string()),
        sh_quote(&child_pid.display().to_string()),
        sh_quote(&release_child.display().to_string())
    );
    let wait_for_child = format!(
        "i=0; while [ ! -s {} ] && [ \"$i\" -lt 500 ]; do sleep 0.01; i=$((i + 1)); done; [ -s {} ] || exit 11",
        sh_quote(&child_pid.display().to_string()),
        sh_quote(&child_pid.display().to_string())
    );
    let commands = format!(
        "/bin/sh -c {} &\n{} run -- /bin/sh -c {} &\n/bin/sh -c {}\nfg\nterminal-input\nread -l value\nshell-input\nbuiltin printf '%s' $value > {}\nexit\n",
        sh_quote(&foreground_handshake),
        shell_quote(binary),
        shell_quote(&script),
        sh_quote(&wait_for_child),
        shell_quote(&shell_result.display().to_string())
    );
    let (status, output) =
        interactive_fish(&data, &root, &fish_path(temp.path(), binary), &commands);
    assert!(status.success(), "{}", String::from_utf8_lossy(&output));
    assert_eq!(fs::read_to_string(result).unwrap(), "terminal-input");
    assert_eq!(fs::read_to_string(shell_result).unwrap(), "shell-input");
}

#[cfg(unix)]
#[test]
fn tracked_stopped_job_can_be_resumed_in_foreground() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let result = temp.path().join("resumed");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    let binary = env!("CARGO_BIN_EXE_whychanged");
    let script = format!(
        "kill -TSTP 0; printf resumed > {}",
        sh_quote(&result.display().to_string())
    );
    let commands = format!(
        "{} run -- /bin/sh -c {}\nfg\nexit\n",
        shell_quote(binary),
        shell_quote(&script)
    );
    let (status, output) =
        interactive_fish(&data, &root, &fish_path(temp.path(), binary), &commands);
    assert!(status.success(), "{}", String::from_utf8_lossy(&output));
    assert_eq!(fs::read_to_string(result).unwrap(), "resumed");
}

#[cfg(unix)]
#[test]
fn tracked_pipeline_sibling_can_read_the_controlling_terminal() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let result = temp.path().join("pipeline-result");
    let terminal_reader_ready = temp.path().join("terminal-reader-ready");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    let binary = env!("CARGO_BIN_EXE_whychanged");
    let source = format!(
        "sleep 1; touch {}; head -n 1",
        sh_quote(&terminal_reader_ready.display().to_string())
    );
    let commands = format!(
        "/bin/sh -c {} | {} run -- /usr/bin/wc -c > {}\n",
        sh_quote(&source),
        shell_quote(binary),
        shell_quote(&result.display().to_string())
    );
    let (status, output) = interactive_fish_with_input_after(
        &data,
        &root,
        &fish_path(temp.path(), binary),
        &commands,
        Some((&terminal_reader_ready, "pipeline-input\nexit\n")),
    );
    assert!(status.success(), "{}", String::from_utf8_lossy(&output));
    assert_eq!(fs::read_to_string(result).unwrap().trim(), "15");
}

#[cfg(unix)]
#[test]
fn tracked_command_reads_controlling_terminal_with_redirected_stdin() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let result = temp.path().join("result");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    let binary = env!("CARGO_BIN_EXE_whychanged");
    let script = format!(
        "read value < /dev/tty; printf '%s' \"$value\" > {}",
        sh_quote(&result.display().to_string())
    );
    let commands = format!(
        "{} run -- /bin/sh -c {} < /dev/null\nterminal-input\nexit\n",
        shell_quote(binary),
        shell_quote(&script)
    );
    let (status, output) =
        interactive_fish(&data, &root, &fish_path(temp.path(), binary), &commands);
    assert!(status.success(), "{}", String::from_utf8_lossy(&output));
    assert_eq!(fs::read_to_string(result).unwrap(), "terminal-input");
}

#[cfg(unix)]
#[test]
fn tracked_command_reads_terminal_and_returns_foreground_to_shell() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let result = temp.path().join("terminal-result");
    let after = temp.path().join("shell-after");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    let binary = env!("CARGO_BIN_EXE_whychanged");
    let script = format!(
        "read value; printf '%s' \"$value\" > {}",
        sh_quote(&result.display().to_string())
    );
    let commands = format!(
        "{} run -- /bin/sh -c {}\nterminal-input\nbuiltin printf 'shell-ok' > {}\nexit\n",
        shell_quote(binary),
        shell_quote(&script),
        shell_quote(&after.display().to_string())
    );
    let (status, output) =
        interactive_fish(&data, &root, &fish_path(temp.path(), binary), &commands);
    assert!(status.success(), "{}", String::from_utf8_lossy(&output));
    assert_eq!(fs::read_to_string(result).unwrap(), "terminal-input");
    assert_eq!(fs::read_to_string(after).unwrap(), "shell-ok");
}

#[cfg(unix)]
#[test]
fn interactive_fish_tracks_command_diff_preserves_handlers_status_and_is_idempotent() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let fake_bin = temp.path().join("bin");
    let hook_log = temp.path().join("fish-hooks.log");
    let diff_file = temp.path().join("diff.json");
    let status_file = temp.path().join("status.txt");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&fake_bin).unwrap();
    let fake_build = fake_bin.join("project-build");
    fs::write(
        &fake_build,
        "#!/bin/sh\n[ \"$NODE_ENV\" = changed ] && exit 19\nexit 0\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&fake_build, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    assert!(invoke(&data, &root, &["enable"]).status.success());
    fs::write(root.join(".whychanged/commands"), "project-build\n").unwrap();

    let binary = env!("CARGO_BIN_EXE_whychanged");
    let commands = format!(
        "function existing_pre --on-event fish_preexec\n    builtin printf 'pre\\n' >> {}\nend\n\
         function existing_post --on-event fish_postexec\n    builtin printf 'post\\n' >> {}\nend\n\
         {} shell init fish | source\n\
         {} shell init fish | source\n\
         cd {}\n\
         project-build test\n\
         set -gx NODE_ENV changed\n\
         project-build test\n\
         builtin printf '%s\\n' $status > {}\n\
         {} diff --json > {}\n\
         exit\n",
        shell_quote(&hook_log.display().to_string()),
        shell_quote(&hook_log.display().to_string()),
        shell_quote(binary),
        shell_quote(binary),
        shell_quote(&root.display().to_string()),
        shell_quote(&status_file.display().to_string()),
        shell_quote(binary),
        shell_quote(&diff_file.display().to_string()),
    );
    let (status, output) = interactive_fish(&data, &root, &fish_path(&fake_bin, binary), &commands);
    assert!(
        status.success(),
        "interactive Fish failed: {}",
        String::from_utf8_lossy(&output)
    );
    assert_eq!(fs::read_to_string(status_file).unwrap().trim(), "19");
    let diff: serde_json::Value = serde_json::from_slice(&fs::read(diff_file).unwrap()).unwrap();
    assert_eq!(diff["latest"]["execution"]["exit_code"], 19);
    assert!(diff["baseline"].is_object());
    assert!(
        diff["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| { change["category"] == "environment" && change["item"] == "NODE_ENV" })
    );
    let timeline: serde_json::Value =
        serde_json::from_slice(&invoke(&data, &root, &["timeline", "--json"]).stdout).unwrap();
    assert_eq!(
        timeline.as_array().unwrap().len(),
        2,
        "Fish init tracked twice"
    );
    let existing_events = fs::read_to_string(hook_log).unwrap();
    assert!(
        existing_events.lines().any(|line| line == "pre"),
        "existing Fish preexec handler was not preserved"
    );
    assert!(
        existing_events
            .lines()
            .filter(|line| *line == "post")
            .count()
            >= 5,
        "existing Fish postexec handler was not preserved"
    );
}

#[cfg(unix)]
#[test]
fn interactive_fish_skips_unsupported_identity_and_preserves_simple_baseline() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let fake_bin = temp.path().join("bin");
    let diff_file = temp.path().join("diff.json");
    let status_file = temp.path().join("status.txt");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&fake_bin).unwrap();
    let fake_cargo = fake_bin.join("cargo");
    fs::write(
        &fake_cargo,
        "#!/bin/sh\n[ \"$NODE_ENV\" = changed ] && exit 19\nexit 0\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&fake_cargo, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    assert!(invoke(&data, &root, &["enable"]).status.success());

    let binary = env!("CARGO_BIN_EXE_whychanged");
    let commands = format!(
        "{} shell init fish | source\n\
         cargo test\n\
         FOO=/usr/bin/git cargo test\n\
         cargo test | cat\n\
         cargo test; false\n\
         function cargo\n    set -gx NODE_ENV function\n    return 0\nend\n\
         cargo test\n\
         functions -e cargo\n\
         cargo test \\\\\n    -- --nocapture\n\
         set -gx NODE_ENV changed\n\
         cargo test\n\
         builtin printf '%s\\n' $status > {}\n\
         {} diff --json > {}\n\
         exit\n",
        shell_quote(binary),
        shell_quote(&status_file.display().to_string()),
        shell_quote(binary),
        shell_quote(&diff_file.display().to_string()),
    );
    let (status, output) = interactive_fish(&data, &root, &fish_path(&fake_bin, binary), &commands);
    assert!(
        status.success(),
        "interactive Fish failed: {}",
        String::from_utf8_lossy(&output)
    );
    assert_eq!(fs::read_to_string(status_file).unwrap().trim(), "19");
    let diff: serde_json::Value = serde_json::from_slice(&fs::read(diff_file).unwrap()).unwrap();
    assert_eq!(diff["latest"]["execution"]["exit_code"], 19);
    assert!(diff["baseline"].is_object());
    let changes = diff["changes"].as_array().unwrap();
    assert!(
        changes
            .iter()
            .any(|change| { change["category"] == "environment" && change["item"] == "NODE_ENV" })
    );
    let timeline: serde_json::Value =
        serde_json::from_slice(&invoke(&data, &root, &["timeline", "--json"]).stdout).unwrap();
    assert_eq!(
        timeline.as_array().unwrap().len(),
        2,
        "pipeline, compound, function, or multiline command entered history"
    );
}

#[cfg(unix)]
#[test]
fn interactive_fish_is_opt_in_fails_open_and_skips_explicit_wrapper_double_tracking() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let invalid_data = temp.path().join("storage-is-a-file");
    let fake_bin = temp.path().join("bin");
    let marker = temp.path().join("commands.log");
    let status_file = temp.path().join("status.txt");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&fake_bin).unwrap();
    let fake_cargo = fake_bin.join("cargo");
    fs::write(
        &fake_cargo,
        format!(
            "#!/bin/sh\necho ran >> {}\nexit 23\n",
            sh_quote(&marker.display().to_string())
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&fake_cargo, fs::Permissions::from_mode(0o700)).unwrap();
    let binary = env!("CARGO_BIN_EXE_whychanged");
    let path = fish_path(&fake_bin, binary);

    let uninitialized = format!(
        "{} shell init fish | source\ncargo test\nexit\n",
        shell_quote(binary)
    );
    interactive_fish(&data, &root, &path, &uninitialized);
    assert!(!data.join("pending").exists());
    assert!(invoke(&data, &root, &["init"]).status.success());
    assert!(invoke(&data, &root, &["enable"]).status.success());

    let disabled = format!(
        "{} shell init fish | source\n{} disable\ncargo test\nexit\n",
        shell_quote(binary),
        shell_quote(binary)
    );
    interactive_fish(&data, &root, &path, &disabled);
    let no_records: serde_json::Value =
        serde_json::from_slice(&invoke(&data, &root, &["timeline", "--json"]).stdout).unwrap();
    assert_eq!(no_records.as_array().unwrap().len(), 0);
    assert!(invoke(&data, &root, &["enable"]).status.success());

    fs::write(&invalid_data, b"not a directory").unwrap();
    let storage_failure = format!(
        "{} shell init fish | source\ncargo test\nbuiltin printf '%s\\n' $status > {}\nexit\n",
        shell_quote(binary),
        shell_quote(&status_file.display().to_string())
    );
    let (status, output) = interactive_fish(&invalid_data, &root, &path, &storage_failure);
    assert!(
        status.success(),
        "storage failure changed Fish session: {}",
        String::from_utf8_lossy(&output)
    );
    assert_eq!(fs::read_to_string(&status_file).unwrap().trim(), "23");
    assert_eq!(fs::read_to_string(marker).unwrap().lines().count(), 3);

    fs::write(&fake_cargo, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&fake_cargo, fs::Permissions::from_mode(0o700)).unwrap();
    let wrapper = format!(
        "{} shell init fish | source\ncargo test\nwhychanged run -- cargo test\nexit\n",
        shell_quote(binary)
    );
    interactive_fish(&data, &root, &path, &wrapper);
    let timeline: serde_json::Value =
        serde_json::from_slice(&invoke(&data, &root, &["timeline", "--json"]).stdout).unwrap();
    assert_eq!(
        timeline.as_array().unwrap().len(),
        2,
        "explicit wrapper was also automatically tracked"
    );
}

#[cfg(unix)]
#[test]
fn interactive_fish_sessions_are_concurrent_private_and_never_store_command_text() {
    use std::{
        sync::{Arc, Barrier},
        thread,
        time::{Duration, Instant},
    };

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let fake_bin = temp.path().join("bin");
    let ready_dir = temp.path().join("ready");
    let release_file = temp.path().join("release");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&fake_bin).unwrap();
    fs::create_dir_all(&ready_dir).unwrap();
    let fake_cargo = fake_bin.join("cargo");
    let fake_cargo_script = format!(
        "#!/bin/sh\ntouch {}/\"$2\"\nwhile [ ! -e {} ]; do sleep 0.01; done\nexit 0\n",
        sh_quote(&ready_dir.display().to_string()),
        sh_quote(&release_file.display().to_string()),
    );
    fs::write(&fake_cargo, fake_cargo_script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&fake_cargo, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    assert!(invoke(&data, &root, &["enable"]).status.success());
    let binary = env!("CARGO_BIN_EXE_whychanged");
    let path = fish_path(&fake_bin, binary);
    let first_commands = format!(
        "{} shell init fish | source\ncargo test private-sensitive-value-first\nexit\n",
        shell_quote(binary)
    );
    let second_commands = format!(
        "{} shell init fish | source\ncargo test private-sensitive-value-second\nexit\n",
        shell_quote(binary)
    );
    let barrier = Arc::new(Barrier::new(3));
    let (first, second) = thread::scope(|scope| {
        struct ReleaseGate(std::path::PathBuf);
        impl Drop for ReleaseGate {
            fn drop(&mut self) {
                let _ = fs::write(&self.0, b"release");
            }
        }

        let release_gate = ReleaseGate(release_file.clone());
        let first_barrier = barrier.clone();
        let first_path = path.clone();
        let first_commands = first_commands.clone();
        let first_data = data.clone();
        let first_root = root.clone();
        let first = scope.spawn(move || {
            first_barrier.wait();
            interactive_fish(&first_data, &first_root, &first_path, &first_commands)
        });
        let second_barrier = barrier.clone();
        let second_path = path.clone();
        let second_commands = second_commands.clone();
        let second_data = data.clone();
        let second_root = root.clone();
        let second = scope.spawn(move || {
            second_barrier.wait();
            interactive_fish(&second_data, &second_root, &second_path, &second_commands)
        });
        barrier.wait();
        let ready_first = ready_dir.join("private-sensitive-value-first");
        let ready_second = ready_dir.join("private-sensitive-value-second");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !(ready_first.exists() && ready_second.exists()) {
            assert!(
                Instant::now() < deadline,
                "both Fish commands did not reach the readiness gate"
            );
            thread::sleep(Duration::from_millis(5));
        }
        let pending_files = fs::read_dir(data.join("pending"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>();
        let pending_count = pending_files.len();
        for pending_file in pending_files {
            let bytes = fs::read(&pending_file).unwrap();
            assert!(
                !bytes
                    .windows(b"private-sensitive-value".len())
                    .any(|window| { window == b"private-sensitive-value" })
            );
            assert_eq!(
                fs::metadata(pending_file).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        drop(release_gate);
        let first = first.join().unwrap();
        let second = second.join().unwrap();
        assert_eq!(
            pending_count, 2,
            "sessions did not retain separate pending IDs"
        );
        (first, second)
    });
    assert!(first.0.success(), "first Fish session failed");
    assert!(second.0.success(), "second Fish session failed");
    let timeline: serde_json::Value =
        serde_json::from_slice(&invoke(&data, &root, &["timeline", "--json"]).stdout).unwrap();
    assert_eq!(timeline.as_array().unwrap().len(), 2);
    let secret = b"private-sensitive-value";
    let database = fs::read(data.join("whychanged.sqlite3")).unwrap();
    assert!(
        !database
            .windows(secret.len())
            .any(|window| window == secret)
    );
    assert!(fs::read_dir(data.join("pending")).unwrap().next().is_none());
}

#[cfg(unix)]
#[test]
fn interactive_fish_records_interrupt_status_and_discards_stale_pending_records() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let fake_bin = temp.path().join("bin");
    let status_file = temp.path().join("status.txt");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&fake_bin).unwrap();
    let fake_cargo = fake_bin.join("cargo");
    fs::write(&fake_cargo, "#!/bin/sh\nkill -INT $$\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&fake_cargo, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    assert!(invoke(&data, &root, &["enable"]).status.success());
    let binary = env!("CARGO_BIN_EXE_whychanged");
    let commands = format!(
        "{} shell init fish | source\ncargo test\nbuiltin printf '%s\\n' $status > {}\nexit\n",
        shell_quote(binary),
        shell_quote(&status_file.display().to_string())
    );
    let (status, output) = interactive_fish(&data, &root, &fish_path(&fake_bin, binary), &commands);
    assert!(
        status.success(),
        "interrupted Fish session failed: {}",
        String::from_utf8_lossy(&output)
    );
    assert_eq!(fs::read_to_string(status_file).unwrap().trim(), "130");

    let pending = data.join("pending");
    let stale = pending.join("a".repeat(48));
    fs::write(&stale, b"interrupted").unwrap();
    assert!(
        Command::new("touch")
            .args(["-t", "202001010000"])
            .arg(&stale)
            .status()
            .unwrap()
            .success()
    );
    fs::write(&fake_cargo, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&fake_cargo, fs::Permissions::from_mode(0o700)).unwrap();
    let next = format!(
        "{} shell init fish | source\ncargo test\nexit\n",
        shell_quote(binary)
    );
    interactive_fish(&data, &root, &fish_path(&fake_bin, binary), &next);
    assert!(
        !stale.exists(),
        "Fish tracking did not discard stale pending data"
    );
    let timeline: serde_json::Value =
        serde_json::from_slice(&invoke(&data, &root, &["timeline", "--json"]).stdout).unwrap();
    assert_eq!(timeline.as_array().unwrap().len(), 2);
    assert_eq!(timeline[1]["execution"]["execution"]["exit_code"], 130);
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

    let first_run = &value[1]["execution"];
    let run_id = first_run["execution"]["id"].as_i64().unwrap().to_string();
    let history = invoke(&data, &root, &["timeline"]);
    assert!(String::from_utf8_lossy(&history.stdout).contains(&format!("#{run_id} ")));

    let show = invoke(&data, &root, &["show", &run_id, "--json"]);
    assert!(show.status.success());
    let snapshot: serde_json::Value = serde_json::from_slice(&show.stdout).unwrap();
    assert_eq!(&snapshot, first_run);
    assert_eq!(snapshot["execution"]["exit_code"], 0);
    assert!(!String::from_utf8_lossy(&show.stdout).contains("whychanged-test-argument-secret"));

    let show = invoke(&data, &root, &["show", &run_id]);
    assert!(show.status.success());
    let output = String::from_utf8_lossy(&show.stdout);
    assert!(output.contains(&format!("#{run_id} ")));
    assert!(output.contains("Platform:"));
    assert!(output.contains("Working directory:"));

    let other = temp.path().join("other-project");
    fs::create_dir(&other).unwrap();
    assert!(invoke(&data, &other, &["init"]).status.success());
    for (directory, missing_id) in [(&root, "9223372036854775807"), (&other, run_id.as_str())] {
        let missing = invoke(&data, directory, &["show", missing_id, "--json"]);
        assert_eq!(missing.status.code(), Some(2));
        assert!(missing.stdout.is_empty());
        assert!(String::from_utf8_lossy(&missing.stderr).contains(&format!(
            "Run {missing_id} was not found in this project's retained history"
        )));
    }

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

#[test]
fn deinit_preserves_non_git_history_and_reinitialization_reuses_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let nested = root.join("src/nested");
    let data = temp.path().join("data");
    fs::create_dir_all(&nested).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    assert!(invoke(&data, &root, &["enable"]).status.success());
    assert!(
        invoke(&data, &root, &["run", "--", "sh", "-c", "exit 0"])
            .status
            .success()
    );
    assert!(
        invoke(&data, &root, &["run", "--", "sh", "-c", "exit 0"])
            .status
            .success()
    );
    let before: serde_json::Value =
        serde_json::from_slice(&invoke(&data, &root, &["timeline", "--json"]).stdout).unwrap();
    assert_eq!(before.as_array().unwrap().len(), 2);
    let first_run_id = before[1]["execution"]["execution"]["id"]
        .as_i64()
        .unwrap()
        .to_string();
    let run_id = before[0]["execution"]["execution"]["id"]
        .as_i64()
        .unwrap()
        .to_string();

    let deinitialized = invoke(&data, &nested, &["deinit"]);
    assert!(deinitialized.status.success(), "{deinitialized:?}");
    assert!(!root.join(".whychanged").exists());
    let comparison = invoke(
        &data,
        &nested,
        &["compare", &first_run_id, &run_id, "--json"],
    );
    assert!(comparison.status.success(), "{comparison:?}");

    let missing = invoke(&data, &root, &["timeline", "--json"]);
    assert_eq!(missing.status.code(), Some(2));
    let repeated = invoke(&data, &root, &["deinit"]);
    assert!(repeated.status.success(), "{repeated:?}");

    let reinitialized = invoke(&data, &root, &["init"]);
    assert!(reinitialized.status.success(), "{reinitialized:?}");
    let after: serde_json::Value =
        serde_json::from_slice(&invoke(&data, &root, &["timeline", "--json"]).stdout).unwrap();
    assert_eq!(after.as_array().unwrap().len(), 2);
    assert_eq!(
        after[0]["execution"]["execution"]["id"],
        run_id.parse::<i64>().unwrap()
    );
}

#[test]
fn deinit_keeps_git_projects_discoverable_but_disables_automatic_tracking() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("git-project");
    let nested = root.join("src");
    let data = temp.path().join("data");
    fs::create_dir_all(&nested).unwrap();
    let git_init = Command::new("git")
        .args(["init", "-q", "--template="])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(git_init.status.success());
    assert!(invoke(&data, &nested, &["init"]).status.success());
    assert!(invoke(&data, &nested, &["enable"]).status.success());
    assert!(
        invoke(&data, &nested, &["run", "--", "sh", "-c", "exit 0"])
            .status
            .success()
    );

    let deinitialized = invoke(&data, &nested, &["deinit"]);
    assert!(deinitialized.status.success(), "{deinitialized:?}");
    assert!(!root.join(".whychanged").exists());
    let timeline = invoke(&data, &nested, &["timeline", "--json"]);
    assert!(timeline.status.success(), "{timeline:?}");
    let run_again = invoke(&data, &nested, &["run", "--", "sh", "-c", "exit 0"]);
    assert!(run_again.status.success(), "{run_again:?}");
    let after: serde_json::Value =
        serde_json::from_slice(&invoke(&data, &nested, &["timeline", "--json"]).stdout).unwrap();
    assert_eq!(after.as_array().unwrap().len(), 2);
}

#[test]
fn deinit_reports_noop_when_only_unrecognized_files_remain() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    fs::create_dir_all(root.join(".whychanged")).unwrap();
    fs::write(root.join(".whychanged/user-data"), "preserve\n").unwrap();

    let first = invoke(&data, &root, &["deinit"]);
    assert!(first.status.success(), "{first:?}");
    assert!(
        String::from_utf8_lossy(&first.stdout)
            .contains("No recognized WhyChanged project files were removed.")
    );
    assert!(!String::from_utf8_lossy(&first.stdout).contains("Removed WhyChanged project files"));
    assert_eq!(
        fs::read_to_string(root.join(".whychanged/user-data")).unwrap(),
        "preserve\n"
    );

    let repeated = invoke(&data, &root, &["deinit"]);
    assert!(repeated.status.success(), "{repeated:?}");
    assert!(
        String::from_utf8_lossy(&repeated.stdout)
            .contains("No recognized WhyChanged project files were removed.")
    );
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
        .env("WHICHANGED_KEY_BACKEND", "file")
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
fn diff_selects_an_earlier_success_and_rejects_unavailable_baselines() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    fs::create_dir(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());

    let script = root.join("tracked.sh");
    let run = ["run", "--", "sh", "tracked.sh"];
    fs::write(&script, "exit 0").unwrap();
    assert!(invoke(&data, &root, &run).status.success());
    fs::write(root.join("Cargo.lock"), "changed").unwrap();
    assert!(invoke(&data, &root, &run).status.success());
    assert!(
        invoke(&data, &root, &["run", "--", "sh", "-c", "exit 0"])
            .status
            .success()
    );
    fs::write(&script, "exit 4").unwrap();
    assert_eq!(invoke(&data, &root, &run).status.code(), Some(4));

    let timeline = invoke(&data, &root, &["timeline", "--json"]);
    let history: serde_json::Value = serde_json::from_slice(&timeline.stdout).unwrap();
    let id = |index: usize| {
        history[index]["execution"]["execution"]["id"]
            .as_i64()
            .unwrap()
    };
    let first = id(3).to_string();
    let timeline = invoke(&data, &root, &["timeline"]);
    assert!(String::from_utf8_lossy(&timeline.stdout).contains(&format!("#{first}  ")));

    let default = invoke(&data, &root, &["diff", "--json"]);
    assert!(default.status.success());
    let default: serde_json::Value = serde_json::from_slice(&default.stdout).unwrap();
    assert_eq!(default["baseline"]["execution"]["id"], id(2));

    let selected = invoke(&data, &root, &["diff", "--json", "--baseline", &first]);
    assert!(selected.status.success());
    let selected: serde_json::Value = serde_json::from_slice(&selected.stdout).unwrap();
    assert_eq!(selected["baseline"]["execution"]["id"], id(3));
    assert!(selected["changes"].to_string().contains("Cargo.lock"));
    assert!(!default["changes"].to_string().contains("Cargo.lock"));

    for unavailable in [id(0), id(1), id(0) + 1] {
        let output = invoke(
            &data,
            &root,
            &["diff", "--json", "--baseline", &unavailable.to_string()],
        );
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains(&format!("Baseline run #{unavailable} is unavailable"))
        );
    }
}

#[cfg(unix)]
#[test]
fn unchanged_snapshots_are_quiet_and_changed_inputs_remain_visible() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let marker = temp.path().join("external-failure-marker");
    let no_changes = "No recorded changes were found between these runs. Untracked inputs or external factors may still have changed.";
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"snapshot-comparison-test\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(
        root.join("Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"snapshot-comparison-test\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    let command = format!(
        "test ! -f {} && exit 0 || exit 1",
        sh_quote(marker.to_str().unwrap())
    );
    let run = |data: &std::path::Path, language: Option<&str>| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_whychanged"));
        child
            .args(["run", "--", "sh", "-c", &command])
            .current_dir(&root)
            .env("WHICHANGED_KEY_BACKEND", "file")
            .env("WHICHANGED_DATA_DIR", data)
            .env_remove("WHICHANGED_RUNTIMES");
        if let Some(language) = language {
            child.env("LANG", language);
        }
        child.output().unwrap()
    };
    let diff_report = |data: &std::path::Path| {
        let output = invoke(data, &root, &["diff", "--json"]);
        assert!(output.status.success());
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };

    assert!(run(&data, None).status.success());
    assert!(!marker.exists());
    fs::write(&marker, "temporary failure marker\n").unwrap();
    let unchanged_failure = run(&data, None);
    assert_eq!(unchanged_failure.status.code(), Some(1));
    let report = diff_report(&data);
    assert_eq!(report["comparison"]["outcome"], "no_recorded_changes");
    assert_eq!(
        report["comparison"]["input_coverage"],
        "recorded_inputs_only"
    );
    assert_eq!(report["changes"], serde_json::json!([]));
    let baseline = report["baseline"]["execution"]["id"].as_i64().unwrap();
    let latest = report["latest"]["execution"]["id"].as_i64().unwrap();
    assert!(baseline < latest);
    let diff = invoke(&data, &root, &["diff"]);
    assert!(diff.status.success());
    for output in [unchanged_failure, diff] {
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains(no_changes));
        assert!(stdout.contains(&format!("Last successful run #{baseline}")));
        assert!(stdout.contains(&format!("run #{latest}")));
    }

    let before = baseline.to_string();
    let after = latest.to_string();
    let compare = invoke(&data, temp.path(), &["compare", &before, &after]);
    assert!(compare.status.success());
    let stdout = String::from_utf8(compare.stdout).unwrap();
    assert!(stdout.contains(no_changes));
    assert!(stdout.contains(&format!("Before\n#{before}")));
    assert!(stdout.contains(&format!("After\n#{after}")));
    let compare = invoke(&data, temp.path(), &["compare", &before, &after, "--json"]);
    assert!(compare.status.success());
    let retained: serde_json::Value = serde_json::from_slice(&compare.stdout).unwrap();
    assert_eq!(retained["comparison"], report["comparison"]);
    assert_eq!(retained["changes"], report["changes"]);
    assert_eq!(retained["before"]["execution"]["id"], baseline);
    assert_eq!(retained["after"]["execution"]["id"], latest);

    let fresh_data = temp.path().join("fresh-data");
    let missing = run(&fresh_data, None);
    assert_eq!(missing.status.code(), Some(1));
    assert!(!String::from_utf8_lossy(&missing.stdout).contains(no_changes));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("no successful baseline"));
    let missing_diff = invoke(&fresh_data, &root, &["diff"]);
    assert!(missing_diff.status.success());
    let stdout = String::from_utf8(missing_diff.stdout).unwrap();
    assert!(stdout.contains("No successful baseline"));
    assert!(!stdout.contains(no_changes));
    let missing = diff_report(&fresh_data);
    assert_eq!(missing["comparison"], serde_json::Value::Null);
    assert!(missing["baseline"].is_null());
    assert!(missing["latest"]["execution"]["id"].is_i64());
    assert_eq!(missing["changes"], serde_json::json!([]));
    fs::remove_file(&marker).unwrap();

    assert!(run(&data, None).status.success());
    fs::write(&marker, "temporary failure marker\n").unwrap();
    let language = std::env::var("LANG").unwrap_or_default();
    let changed_language = if language == "WhyChanged-positive-control" {
        "WhyChanged-positive-control-2"
    } else {
        "WhyChanged-positive-control"
    };
    let changed_environment = run(&data, Some(changed_language));
    assert_eq!(changed_environment.status.code(), Some(1));
    let diff = invoke(&data, &root, &["diff"]);
    assert!(diff.status.success());
    for output in [&changed_environment, &diff] {
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("LANG"));
        assert!(!stdout.contains(no_changes));
        assert!(!stdout.contains(changed_language));
    }
    let report = diff_report(&data);
    assert_eq!(report["comparison"]["outcome"], "recorded_changes");
    let changes = report["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["category"], "environment");
    assert_eq!(changes[0]["item"], "LANG");
    fs::remove_file(&marker).unwrap();

    assert!(run(&data, None).status.success());
    fs::write(&marker, "temporary failure marker\n").unwrap();
    let mut lockfile = fs::OpenOptions::new()
        .append(true)
        .open(root.join("Cargo.lock"))
        .unwrap();
    lockfile
        .write_all(b"# intentional content change\n")
        .unwrap();
    let changed_file = run(&data, None);
    assert_eq!(changed_file.status.code(), Some(1));
    let report = diff_report(&data);
    assert_eq!(report["comparison"]["outcome"], "recorded_changes");
    let changes = report["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["category"], "dependency/configuration");
    assert_eq!(changes[0]["item"], "Cargo.lock");

    let combined_failure = run(&data, Some(changed_language));
    assert_eq!(combined_failure.status.code(), Some(1));
    let diff = invoke(&data, &root, &["diff"]);
    assert!(diff.status.success());
    for output in [combined_failure, diff] {
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains("\nEnvironment\n  LANG"));
        assert!(stdout.contains("\nProject files\n  Cargo.lock"));
        assert!(stdout.contains("\n2 changes detected."));
        assert!(!stdout.contains("\nRuntime\n"));
    }
    let report = diff_report(&data);
    assert_eq!(report["comparison"]["outcome"], "recorded_changes");
    let changes = report["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0]["item"], "Cargo.lock");
    assert_eq!(changes[1]["item"], "LANG");
}

#[cfg(unix)]
#[test]
fn repeated_edits_to_an_already_dirty_tracked_file_are_reported_end_to_end() {
    check_repeated_dirty_edits(false);
}

#[cfg(unix)]
#[test]
fn failed_content_probe_reports_changed_metadata_as_possible_change() {
    check_repeated_dirty_edits(true);
}

#[cfg(unix)]
fn check_repeated_dirty_edits(fail_hash: bool) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let global = temp.path().join("git-global-config");
    let template = temp.path().join("git-template");
    let marker = temp.path().join("untracked-failure-marker");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir(&template).unwrap();
    fs::write(&global, "").unwrap();
    fs::write(root.join("tracked.txt"), "original\n").unwrap();

    let git = |args: &[&str]| {
        let output = Command::new("git")
            .args(["-C", root.to_str().unwrap()])
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &global)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let template_arg = format!("--template={}", template.display());
    git(&["init", "-q", &template_arg]);
    git(&["config", "user.name", "WhyChanged Test"]);
    git(&["config", "user.email", "whychanged-test@example.invalid"]);
    git(&["add", "tracked.txt"]);
    git(&["-c", "commit.gpgsign=false", "commit", "-qm", "fixture"]);
    assert!(invoke(&data, &root, &["init"]).status.success());

    let command = format!(
        "test ! -f {} && exit 0 || exit 1",
        sh_quote(marker.to_str().unwrap())
    );
    let mut search_path: Vec<_> =
        std::env::split_paths(&std::env::var_os("PATH").unwrap()).collect();
    if fail_hash {
        use std::os::unix::fs::PermissionsExt;
        let real_git = search_path
            .iter()
            .map(|dir| dir.join("git"))
            .find(|path| path.is_file())
            .unwrap();
        let wrapper = temp.path().join("git");
        fs::write(&wrapper, format!(
            "#!/bin/sh\nfor arg do\n  [ \"$arg\" != hash-object ] || exit 1\ndone\nexec {} \"$@\"\n",
            sh_quote(real_git.to_str().unwrap())
        )).unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o700)).unwrap();
        search_path.insert(0, temp.path().to_owned());
    }
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_whychanged"))
            .args(["run", "--", "sh", "-c", &command])
            .env("PATH", std::env::join_paths(&search_path).unwrap())
            .current_dir(&root)
            .env("WHICHANGED_KEY_BACKEND", "file")
            .env("WHICHANGED_DATA_DIR", &data)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &global)
            .output()
            .unwrap()
    };

    fs::write(root.join("tracked.txt"), "edit aa\n").unwrap();
    assert!(run().status.success());
    fs::write(root.join("tracked.txt"), "edit bb\n").unwrap();
    if fail_hash {
        fs::OpenOptions::new()
            .write(true)
            .open(root.join("tracked.txt"))
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(std::time::SystemTime::UNIX_EPOCH))
            .unwrap();
    }
    fs::write(&marker, "force the second command to fail\n").unwrap();
    let failed = run();
    assert_eq!(failed.status.code(), Some(1));
    let diff = invoke(&data, &root, &["diff", "--json"]);
    assert!(diff.status.success());
    let value: serde_json::Value = serde_json::from_slice(&diff.stdout).unwrap();
    let changes = value["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["category"], "git");
    let expected = if fail_hash {
        "possible working tree change"
    } else {
        "working tree"
    };
    assert_eq!(changes[0]["item"], expected);
    for suffix in ["", "-wal"] {
        let path = data.join(format!("whychanged.sqlite3{suffix}"));
        if let Ok(bytes) = fs::read(path) {
            for contents in [b"edit aa".as_slice(), b"edit bb".as_slice()] {
                assert!(
                    !bytes
                        .windows(contents.len())
                        .any(|window| window == contents),
                    "raw tracked file contents must not be persisted"
                );
            }
        }
    }

    if !fail_hash {
        fs::remove_file(&marker).unwrap();
        git(&["rm", "-f", "tracked.txt"]);
        fs::create_dir_all(root.join(".git/info")).unwrap();
        fs::write(root.join(".git/info/exclude"), "/tracked.txt\n").unwrap();
        fs::write(root.join("tracked.txt"), "ignored first edit\n").unwrap();
        assert!(run().status.success());
        fs::write(root.join("tracked.txt"), "ignored second edit\n").unwrap();
        fs::write(&marker, "fail\n").unwrap();
        assert_eq!(run().status.code(), Some(1));
        let diff = invoke(&data, &root, &["diff", "--json"]);
        assert!(diff.status.success());
        let report: serde_json::Value = serde_json::from_slice(&diff.stdout).unwrap();
        assert!(report["changes"].as_array().unwrap().is_empty());
    }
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
    let wrapper_ready = temp.path().join("wrapper-ready");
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
        .env("WHICHANGED_KEY_BACKEND", "file")
        .env("WHICHANGED_DATA_DIR", &data)
        .env("WHICHANGED_TEST_READY", &ready)
        .env("WHICHANGED_TEST_SIGNAL_READY", &wrapper_ready)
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

    if cfg!(debug_assertions) {
        let handler_deadline = Instant::now() + Duration::from_secs(3);
        while !wrapper_ready.exists() && Instant::now() < handler_deadline {
            std::thread::sleep(Duration::from_millis(2));
        }
        if !wrapper_ready.exists() {
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.wait();
            panic!("WhyChanged did not install SIGINT handler in time");
        }
    } else {
        std::thread::sleep(Duration::from_millis(50));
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

#[cfg(all(unix, debug_assertions))]
#[test]
fn wrapper_directed_signal_reaches_child_with_controlling_terminal() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let child_info = temp.path().join("child-info");
    let grandchild_ready = temp.path().join("grandchild-ready");
    let child_interrupted = temp.path().join("child-interrupted");
    let grandchild_interrupted = temp.path().join("grandchild-interrupted");
    let release_sibling = temp.path().join("release-sibling");
    let sibling_survived = temp.path().join("sibling-survived");
    let wrapper_ready = temp.path().join("wrapper-ready");
    let sibling_script_path = temp.path().join("sibling.sh");
    let child_script_path = temp.path().join("child.sh");
    let grandchild_script_path = temp.path().join("grandchild.sh");
    let status_file = temp.path().join("wrapper-status");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    let binary = env!("CARGO_BIN_EXE_whychanged");
    fs::write(
        &grandchild_script_path,
        format!(
            "trap 'printf grandchild > {}; exit 143' TERM\nprintf ready > {}\nsleep 30 &\nwait\n",
            sh_quote(&grandchild_interrupted.display().to_string()),
            sh_quote(&grandchild_ready.display().to_string()),
        ),
    )
    .unwrap();
    fs::write(
        &child_script_path,
        format!(
            "trap 'printf child > {}; exit 143' TERM\nprintf '%s %s %s' \"$$\" \"$PPID\" \"$(ps -o pgid= -p $$)\" > {}\n/bin/sh {} &\nwait\n",
            sh_quote(&child_interrupted.display().to_string()),
            sh_quote(&child_info.display().to_string()),
            sh_quote(&grandchild_script_path.display().to_string()),
        ),
    )
    .unwrap();
    fs::write(
        &sibling_script_path,
        format!(
            "i=0; while [ ! -e {} ] && [ \"$i\" -lt 500 ]; do sleep 0.01; i=$((i + 1)); done; [ -e {} ] || exit 14; printf survived > {}",
            sh_quote(&release_sibling.display().to_string()),
            sh_quote(&release_sibling.display().to_string()),
            sh_quote(&sibling_survived.display().to_string())
        ),
    )
    .unwrap();
    let ready_assignment = format!("WHICHANGED_TEST_SIGNAL_READY={}", wrapper_ready.display());
    let commands = format!(
        "/bin/sh {} | env {} {} run -- /bin/sh {}\nbuiltin printf '%s' $status > {}\nexit\n",
        shell_quote(&sibling_script_path.display().to_string()),
        shell_quote(&ready_assignment),
        shell_quote(binary),
        shell_quote(&child_script_path.display().to_string()),
        shell_quote(&status_file.display().to_string())
    );

    let sender_child_info = child_info.clone();
    let sender_wrapper_ready = wrapper_ready.clone();
    let sender_grandchild_ready = grandchild_ready.clone();
    let sender_child_interrupted = child_interrupted.clone();
    let sender_grandchild_interrupted = grandchild_interrupted.clone();
    let sender_release_sibling = release_sibling.clone();
    let sender = std::thread::spawn(move || -> Result<(), String> {
        use std::time::{Duration, Instant};

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut wrapper_pid = None;
        let mut process_group = None;
        while Instant::now() < deadline {
            if sender_wrapper_ready.exists()
                && sender_grandchild_ready.exists()
                && let Ok(info) = fs::read_to_string(&sender_child_info)
            {
                let mut fields = info.split_whitespace();
                let _child_pid = fields.next();
                wrapper_pid = fields.next().and_then(|value| value.parse::<i32>().ok());
                process_group = fields.next().and_then(|value| value.parse::<i32>().ok());
                if wrapper_pid.is_some() && process_group.is_some() {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        let Some(wrapper_pid) = wrapper_pid else {
            return Err("tracked wrapper did not become ready".to_owned());
        };
        let process_group = process_group.unwrap();
        if unsafe { libc::kill(wrapper_pid, libc::SIGTERM) } != 0 {
            unsafe {
                libc::kill(-process_group, libc::SIGKILL);
            }
            return Err("could not send SIGTERM to the tracked wrapper".to_owned());
        }

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if sender_child_interrupted.exists() && sender_grandchild_interrupted.exists() {
                fs::write(&sender_release_sibling, b"release").unwrap();
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        unsafe {
            libc::kill(-process_group, libc::SIGKILL);
        }
        Err("wrapper signal forwarding did not interrupt child and grandchild".to_owned())
    });

    let (status, output) =
        interactive_fish(&data, &root, &fish_path(temp.path(), binary), &commands);
    sender
        .join()
        .unwrap()
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(status.success(), "{}", String::from_utf8_lossy(&output));
    assert_eq!(
        fs::read_to_string(status_file).unwrap(),
        "143",
        "child={}, grandchild={}, interactive Fish output: {}",
        fs::read_to_string(&child_interrupted).unwrap_or_default(),
        fs::read_to_string(&grandchild_interrupted).unwrap_or_default(),
        String::from_utf8_lossy(&output)
    );
    assert_eq!(fs::read_to_string(child_interrupted).unwrap(), "child");
    assert_eq!(
        fs::read_to_string(grandchild_interrupted).unwrap(),
        "grandchild"
    );
    assert_eq!(fs::read_to_string(sibling_survived).unwrap(), "survived");

    let timeline: serde_json::Value =
        serde_json::from_slice(&invoke(&data, &root, &["timeline", "--json"]).stdout).unwrap();
    assert_eq!(timeline[0]["execution"]["execution"]["exit_code"], 143);
}

#[cfg(target_os = "macos")]
#[test]
fn terminal_interrupt_is_not_forwarded_twice_on_macos() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let ready = temp.path().join("child-ready");
    let interrupt_count = temp.path().join("interrupt-count");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());

    let binary = env!("CARGO_BIN_EXE_whychanged");
    let script = format!(
        "count=0; interrupted=0; on_int() {{ count=$((count + 1)); interrupted=1; }}; trap on_int INT; touch {}; while [ \"$interrupted\" -eq 0 ]; do :; done; i=0; while [ \"$i\" -lt 300000 ]; do i=$((i + 1)); done; printf '%s' \"$count\" > {}",
        sh_quote(&ready.display().to_string()),
        sh_quote(&interrupt_count.display().to_string())
    );
    let commands = format!(
        "{} run -- /bin/sh -c {}\n",
        shell_quote(binary),
        shell_quote(&script)
    );
    let (status, output) = interactive_fish_with_input_after(
        &data,
        &root,
        &fish_path(temp.path(), binary),
        &commands,
        Some((&ready, "\u{3}exit 0\n")),
    );

    assert!(status.success(), "{}", String::from_utf8_lossy(&output));
    assert_eq!(fs::read_to_string(interrupt_count).unwrap(), "1");
}

#[cfg(all(target_os = "macos", debug_assertions))]
#[test]
fn wrapper_and_terminal_sigint_are_both_preserved_on_macos() {
    use std::time::{Duration, Instant};

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    let child_info = temp.path().join("child-info");
    let wrapper_ready = temp.path().join("wrapper-ready");
    let wrapper_signal_captured = temp.path().join("wrapper-signal-captured");
    let wrapper_signal_sent = temp.path().join("wrapper-signal-sent");
    let release_forwarding = temp.path().join("release-forwarding");
    let terminal_interrupt_received = temp.path().join("terminal-interrupt-received");
    let interrupt_count = temp.path().join("interrupt-count");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());

    let binary = env!("CARGO_BIN_EXE_whychanged");
    let child_script = format!(
        "count=0; on_int() {{ count=$((count + 1)); if [ \"$count\" -eq 1 ]; then printf '%s' first > {}; fi; if [ \"$count\" -ge 2 ]; then printf '%s' \"$count\" > {}; exit 0; fi; }}; trap on_int INT; printf '%s %s' \"$$\" \"$PPID\" > {}; while :; do :; done",
        sh_quote(&terminal_interrupt_received.display().to_string()),
        sh_quote(&interrupt_count.display().to_string()),
        sh_quote(&child_info.display().to_string()),
    );
    let sender_script = format!(
        "i=0; while [ ! -e {} ] && [ \"$i\" -lt 500 ]; do sleep 0.01; i=$((i + 1)); done; [ -e {} ] || exit 14; i=0; while [ \"$i\" -lt 500 ]; do pid=$(awk '{{print $2}}' {}); [ -n \"$pid\" ] && break; sleep 0.01; i=$((i + 1)); done; [ -n \"$pid\" ] || exit 15; kill -INT \"$pid\" || exit 16; touch {}; i=0; while [ ! -e {} ] && [ \"$i\" -lt 500 ]; do sleep 0.01; i=$((i + 1)); done; [ -e {} ] || exit 17",
        sh_quote(&wrapper_ready.display().to_string()),
        sh_quote(&wrapper_ready.display().to_string()),
        sh_quote(&child_info.display().to_string()),
        sh_quote(&wrapper_signal_sent.display().to_string()),
        sh_quote(&wrapper_signal_captured.display().to_string()),
        sh_quote(&wrapper_signal_captured.display().to_string()),
    );
    let ready_assignment = format!("WHICHANGED_TEST_SIGNAL_READY={}", wrapper_ready.display());
    let captured_assignment = format!(
        "WHICHANGED_TEST_SIGNAL_CAPTURED={}",
        wrapper_signal_captured.display()
    );
    let hold_assignment = format!(
        "WHICHANGED_TEST_SIGNAL_HOLD={}",
        release_forwarding.display()
    );
    let commands = format!(
        "/bin/sh -c {} &\nenv {} {} {} {} run -- /bin/sh -c {}\nexit 0\n",
        sh_quote(&sender_script),
        shell_quote(&ready_assignment),
        shell_quote(&captured_assignment),
        shell_quote(&hold_assignment),
        shell_quote(binary),
        sh_quote(&child_script),
    );

    let (status, output) = interactive_fish_with_input_after_and_release(
        &data,
        &root,
        &fish_path(temp.path(), binary),
        &commands,
        Some((&wrapper_signal_sent, "\u{3}exit 0\n")),
        Some((&release_forwarding, &terminal_interrupt_received)),
    );

    assert!(status.success(), "{}", String::from_utf8_lossy(&output));
    let deadline = Instant::now() + Duration::from_secs(2);
    while !interrupt_count.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        fs::read_to_string(interrupt_count).unwrap_or_default(),
        "2",
        "both the terminal SIGINT and the wrapper-directed SIGINT must reach the child; Fish output: {}",
        String::from_utf8_lossy(&output)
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
fn compare_selects_retained_runs_from_different_worktrees() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("checkout");
    let worktree = temp.path().join("worktree");
    let data = temp.path().join("data");
    fs::create_dir(&root).unwrap();
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .current_dir(&root)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", temp.path().join("gitconfig"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "--template="]);
    git(&[
        "-c",
        "user.name=WhyChanged Test",
        "-c",
        "user.email=whychanged-test@example.invalid",
        "commit",
        "--allow-empty",
        "-m",
        "fixture",
    ]);
    git(&["worktree", "add", "--detach", worktree.to_str().unwrap()]);

    let nested = worktree.join("src");
    fs::create_dir(&nested).unwrap();
    fs::write(worktree.join(".node-version"), "24\n").unwrap();
    let record = |cwd| {
        assert!(
            invoke(&data, cwd, &["run", "--", "rustc", "--version"])
                .status
                .success()
        );
        let output = invoke(&data, cwd, &["timeline", "--json"]);
        assert!(output.status.success());
        let history: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(history.as_array().unwrap().len(), 1);
        history[0]["execution"]["execution"]["id"].to_string()
    };
    let checkout_id = record(&root);
    let worktree_id = record(&nested);
    // Select the newer successful run first to check argument order.
    let args = ["compare", &worktree_id, &checkout_id];
    let output = invoke(&data, temp.path(), &args);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let (before, after) = stdout.split_once("\nAfter\n").unwrap();
    let worktree = worktree.canonicalize().unwrap();
    let root = root.canonicalize().unwrap();
    assert!(before.contains(&format!("Before\n#{worktree_id}")));
    assert!(before.contains(worktree.to_str().unwrap()));
    assert!(before.contains("Working directory: src"));
    assert!(after.contains(&format!("#{checkout_id}")));
    assert!(after.contains(root.to_str().unwrap()));
    assert!(after.contains(".node-version"));
    assert!(!stdout.contains("relevant to the failure"));

    let output = invoke(
        &data,
        temp.path(),
        &["compare", &worktree_id, &checkout_id, "--json"],
    );
    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    for (side, id, path, cwd) in [
        ("before", &worktree_id, &worktree, "src"),
        ("after", &checkout_id, &root, ""),
    ] {
        assert_eq!(report[side]["execution"]["id"].to_string(), *id);
        assert_eq!(
            report[side]["snapshot"]["state"]["project_root"],
            path.to_str().unwrap()
        );
        assert_eq!(report[side]["snapshot"]["state"]["working_directory"], cwd);
    }
    let change = report["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|change| change["item"] == ".node-version")
        .unwrap();
    assert!(change["before"].is_string());
    assert!(change["after"].is_null());

    for (before, after, missing) in [
        ("999", checkout_id.as_str(), "Before"),
        (worktree_id.as_str(), "999", "After"),
    ] {
        let output = invoke(&data, temp.path(), &["compare", before, after, "--json"]);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&output.stderr)
                .contains(&format!("{missing} run #999 is unavailable"))
        );
    }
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
    assert!(
        String::from_utf8_lossy(&version.stdout)
            .contains(concat!("whychanged ", env!("CARGO_PKG_VERSION")))
    );
}

#[test]
#[cfg(unix)]
fn doctor_probes_go_and_existing_runtime_tools() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let bin = temp.path().join("bin");
    let data = temp.path().join("data");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&bin).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());

    let tools = [
        ("go", "go version go1.24.2 linux/amd64"),
        ("ruby", "ruby 3.4.1"),
        ("bundle", "Bundler version 2.6.2"),
        ("dotnet", "9.0.101"),
        ("php", "PHP 8.4.2"),
        ("composer", "Composer version 2.8.4"),
    ];
    for (name, version) in tools {
        let executable = bin.join(name);
        fs::write(
            &executable,
            format!("#!/bin/sh\n[ \"$#\" = 1 ] && [ \"$1\" = {} ] || exit 1\nprintf '%s\\n' '{version}' 'ignored second line'\n", if name == "go" { "version" } else { "--version" }),
        )
        .unwrap();
        fs::set_permissions(executable, fs::Permissions::from_mode(0o700)).unwrap();
    }

    let runtimes = |configured: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_whychanged"))
            .args(["doctor", "--json"])
            .current_dir(&root)
            .env("WHICHANGED_KEY_BACKEND", "file")
            .env("WHICHANGED_DATA_DIR", &data)
            .env("WHICHANGED_RUNTIMES", configured)
            .env("PATH", &bin)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        report["relevant_runtimes"].as_object().unwrap().clone()
    };

    assert!(runtimes("").is_empty());
    let configured = runtimes("go,ruby,bundle,dotnet,php,composer");
    assert_eq!(configured.len(), tools.len());
    for (name, version) in tools {
        assert_eq!(configured[name]["version"], version);
        assert_eq!(
            configured[name]["executable"],
            bin.join(name).to_str().unwrap()
        );
    }

    for marker in ["go.mod", "Gemfile", "global.json", "composer.json"] {
        fs::write(root.join(marker), "").unwrap();
    }
    assert_eq!(runtimes(""), configured);

    fs::remove_file(bin.join("bundle")).unwrap();
    fs::write(bin.join("composer"), "#!/bin/sh\nexit 1\n").unwrap();
    let available = runtimes("");
    assert_eq!(available.len(), 4);
    for name in ["go", "ruby", "dotnet", "php"] {
        assert_eq!(available[name], configured[name]);
    }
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

#[cfg(unix)]
#[test]
fn non_executable_child_returns_126_while_missing_child_returns_127() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    fs::create_dir_all(&root).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());

    let non_executable = root.join("non-executable-child");
    fs::write(&non_executable, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&non_executable, fs::Permissions::from_mode(0o644)).unwrap();
    let denied = invoke(
        &data,
        &root,
        &["run", "--", non_executable.to_str().unwrap()],
    );
    assert_eq!(denied.status.code(), Some(126));

    let missing = invoke(
        &data,
        &root,
        &["run", "--", "whychanged-missing-child-for-exit-status-test"],
    );
    assert_eq!(missing.status.code(), Some(127));

    let timeline = invoke(&data, &root, &["timeline", "--json"]);
    let value: serde_json::Value = serde_json::from_slice(&timeline.stdout).unwrap();
    assert_eq!(value[0]["execution"]["execution"]["exit_code"], 127);
    assert_eq!(value[1]["execution"]["execution"]["exit_code"], 126);
}

#[test]
fn timeline_filters_retained_history_before_limiting_results() {
    use whychanged::{
        project,
        snapshot::SnapshotState,
        storage::{NewExecution, Storage},
    };

    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let data = temp.path().join("data");
    fs::create_dir_all(&root).unwrap();
    let project = project::initialize(&root).unwrap();
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("fingerprint.key"), [42; 32]).unwrap();
    let mut storage = Storage::open(&data).unwrap();
    let before = SnapshotState {
        os: "test".into(),
        architecture: "test".into(),
        project_root: "project".into(),
        working_directory: "project".into(),
        runtimes: Default::default(),
        runtime_diagnostics: Default::default(),
        environment: Default::default(),
        path: None,
        files: Default::default(),
        git: None,
    };
    let mut after = before.clone();
    after
        .files
        .insert("Cargo.lock".into(), "fingerprint".into());
    let mut save = |key, label, state, exit_code, started_at| {
        storage
            .save_execution(
                &project,
                NewExecution {
                    command_key: key,
                    command_label: label,
                    cwd_key: "cwd",
                    state,
                    duration_ms: 1,
                    exit_code,
                    started_at,
                },
            )
            .unwrap();
    };
    let start = 3_981_312_000; // 2096-02-29 (keeps fixture within retention) 00:00 UTC
    save("identity", "cargo", &before, Some(0), start - 1);
    save("identity", "cargo", &after, None, start + 86_399);
    save("identity", "cargo", &after, Some(1), start + 86_400);
    for _ in 0..101 {
        save("other", "other", &before, Some(0), start + 86_400);
    }

    let filters = [
        "timeline",
        "--command",
        "CARGO",
        "--result",
        "failure",
        "--since",
        "2096-02-29",
        "--until",
        "2096-02-29",
        "--changed",
        "--limit",
        "1",
    ];
    let text = invoke(&data, &root, &filters);
    assert!(text.status.success());
    let stdout = String::from_utf8(text.stdout).unwrap();
    assert!(stdout.contains("Filters:"));
    assert!(stdout.contains("1 environment change"));

    let mut json_args = filters.to_vec();
    json_args.push("--json");
    let json = invoke(&data, &root, &json_args);
    assert!(json.status.success());
    let report: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(report["filters"]["command"], "CARGO");
    assert_eq!(report["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        report["items"][0]["execution"]["execution"]["started_at"],
        start + 86_399
    );

    let success = invoke(
        &data,
        &root,
        &[
            "timeline",
            "--command",
            "identity",
            "--result",
            "success",
            "--json",
        ],
    );
    let report: serde_json::Value = serde_json::from_slice(&success.stdout).unwrap();
    assert_eq!(report["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        report["items"][0]["execution"]["execution"]["started_at"],
        start - 1
    );

    let invalid = invoke(&data, &root, &["timeline", "--since", "2023-02-29"]);
    assert!(!invalid.status.success());
}

#[test]
fn shell_check_explains_rejections_without_recording_input() {
    let project = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let root = project.path();
    let data = data.path();
    assert!(invoke(data, root, &["init"]).status.success());

    let check = |args: &[&str], input| invoke_input(data, root, args, input);
    for (args, input, reason) in [
        (
            &["shell", "check"][..],
            &b"cargo test"[..],
            "automatic tracking disabled",
        ),
        (
            &["shell", "check"][..],
            &b"private-command private-argument"[..],
            "outside the tracking allowlist",
        ),
        (
            &["shell", "check"][..],
            &b"cargo test | private-command"[..],
            "unsupported shell syntax",
        ),
        (
            &["shell", "check", "--fish"][..],
            &b"cargo test $private-argument"[..],
            "literal simple command",
        ),
    ] {
        let result = check(args, input);
        assert!(!result.status.success());
        let error = String::from_utf8(result.stderr).unwrap();
        assert!(error.contains(reason), "{error}");
        assert!(!error.contains("private-"));
    }

    assert!(invoke(data, root, &["enable"]).status.success());
    let unused_data = data.join("unused");
    let result = invoke_input(
        &unused_data,
        root,
        &["shell", "check", "--fish"],
        b"cargo test private-argument",
    );
    assert!(result.status.success());
    assert!(
        !String::from_utf8(result.stdout)
            .unwrap()
            .contains("private-")
    );
    assert!(!unused_data.exists());
}

#[test]
fn project_tracking_commands_are_visible_and_apply_after_shell_validation() {
    let project = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let root = project.path();
    let nested = root.join("nested");
    fs::create_dir(&nested).unwrap();
    assert!(invoke(data.path(), root, &["init"]).status.success());
    assert!(invoke(data.path(), root, &["enable"]).status.success());
    let config = root.join(".whychanged/commands");
    fs::write(&config, "# project tools\nproject-build\nproject-build\n").unwrap();

    let status = invoke(data.path(), &nested, &["status", "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(
        report["tracking_commands"],
        serde_json::json!(["project-build"])
    );

    for args in [&["shell", "check"][..], &["shell", "check", "--fish"][..]] {
        let check = |input: &[u8]| invoke_input(data.path(), &nested, args, input);
        assert!(check(b"./bin/project-build test").status.success());
        assert!(!check(b"cargo test").status.success());
        assert!(!check(b"project-build | cat").status.success());
        assert!(!check(b"ENV=foo project-build").status.success());
    }

    let check = |input: &[u8]| invoke_input(data.path(), &nested, &["shell", "check"], input);
    fs::write(&config, "").unwrap();
    assert!(!check(b"project-build").status.success());
    assert!(!check(b"cargo test").status.success());
    fs::write(&config, "cargo test\n").unwrap();
    assert!(!check(b"cargo test").status.success());
    assert!(invoke(data.path(), root, &["disable"]).status.success());
    assert!(!invoke(data.path(), root, &["enable"]).status.success());
    let output = invoke(data.path(), &nested, &["status", "--json"]);
    assert!(output.status.success());
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["automatic_tracking"], false);
    assert!(report["tracking_commands"].is_null());
    assert!(
        report["tracking_commands_error"]
            .as_str()
            .unwrap()
            .contains(".whychanged/commands")
    );
    fs::remove_file(config).unwrap();
    assert!(invoke(data.path(), root, &["enable"]).status.success());
    assert!(check(b"cargo test").status.success());
}

#[test]
fn path_shadowing_reports_same_version_winners_and_reorder() {
    let scratch = tempfile::tempdir().unwrap();
    let project = scratch.path().join("project");
    let first = scratch.path().join("first");
    let second = scratch.path().join("second");
    for directory in [&project, &first, &second] {
        fs::create_dir(directory).unwrap();
    }

    #[cfg(unix)]
    let (shell, shell_args, executable) = {
        use std::os::unix::fs::PermissionsExt;

        fs::write(
            first.join("node"),
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo v20.0.0; exit 0; fi\ncase \"$0\" in */first/node) exit 0 ;; *) exit 1 ;; esac\n",
        )
        .unwrap();
        fs::set_permissions(first.join("node"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::copy(first.join("node"), second.join("node")).unwrap();
        (
            std::path::PathBuf::from("/bin/sh"),
            ["-c", "test -z \"$WC_TEST_FORCE_FAILURE\" && node"],
            "node",
        )
    };

    #[cfg(windows)]
    let (shell, shell_args, executable) = {
        // Use a native PE executable with an uppercase name and .COM suffix.
        // The .EXE decoy tests PATHEXT priority within each directory.
        let source = scratch.path().join("node.rs");
        fs::write(
            &source,
            r#"fn main() {
                if std::env::args().nth(1).as_deref() == Some("--version") {
                    println!("v20.0.0");
                    return;
                }
                let exe = std::env::current_exe().unwrap();
                if exe.parent().unwrap().file_name().unwrap() != "first" {
                    std::process::exit(1);
                }
            }"#,
        )
        .unwrap();
        let built = scratch.path().join("node.exe");
        let output = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .arg(source)
            .arg("-o")
            .arg(&built)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        for directory in [&first, &second] {
            fs::copy(&built, directory.join("NODE.COM")).unwrap();
            fs::copy(env!("CARGO_BIN_EXE_whychanged"), directory.join("NODE.EXE")).unwrap();
        }
        (
            std::path::PathBuf::from(std::env::var_os("COMSPEC").unwrap()),
            [
                "/D",
                "/C",
                "if defined WC_TEST_FORCE_FAILURE (exit /b 1) else (node)",
            ],
            "node.COM",
        )
    };

    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_whychanged"));
        command
            .current_dir(&project)
            .env("WHICHANGED_DATA_DIR", scratch.path().join("data"))
            .env("WHICHANGED_KEY_BACKEND", "file")
            .env("WHICHANGED_RUNTIMES", "node")
            .env("PATHEXT", ".COM;.EXE")
            .env_remove("WC_TEST_FORCE_FAILURE");
        command
    };
    let init = command().arg("init").output().unwrap();
    assert!(init.status.success(), "{init:?}");
    let record = |directories, force_failure| {
        let mut run = command();
        run.env("PATH", std::env::join_paths(directories).unwrap())
            .args(["run", "--"])
            .arg(&shell)
            .args(shell_args);
        if force_failure {
            run.env("WC_TEST_FORCE_FAILURE", "1");
        }
        run.output().unwrap()
    };
    let baseline = record([&first, &second], false);
    assert!(baseline.status.success(), "{baseline:?}");
    let json = |args: &[&str]| -> serde_json::Value {
        let output = command().args(args).arg("--json").output().unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    };

    let unchanged = record([&first, &second], true);
    assert_eq!(unchanged.status.code(), Some(1), "{unchanged:?}");
    assert_eq!(json(&["diff"])["changes"], serde_json::json!([]));
    let quiet = command().arg("diff").output().unwrap();
    assert!(
        String::from_utf8(quiet.stdout)
            .unwrap()
            .contains("No recorded changes")
    );

    let swapped = record([&second, &first], false);
    assert_eq!(swapped.status.code(), Some(1), "{swapped:?}");
    let report = json(&["diff"]);
    assert_eq!(json(&["compare", "1", "3"])["changes"], report["changes"]);
    let changes = report["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 2, "{report}");
    let runtime = &changes[0];
    assert_eq!(runtime["category"], "runtime");
    assert_eq!(runtime["item"], "node (executable location changed)");
    assert_eq!(runtime["before"], "v20.0.0");
    assert_eq!(runtime["after"], "v20.0.0");
    let path = &changes[1];
    assert_eq!(path["item"], "PATH");
    let details = &path["details"];
    assert_eq!(details["added"], serde_json::json!([]));
    assert_eq!(details["removed"], serde_json::json!([]));
    assert_eq!(details["reordered"].as_array().unwrap().len(), 2);

    let diff = command().arg("diff").output().unwrap();
    assert!(diff.status.success(), "{diff:?}");
    let text = String::from_utf8(diff.stdout).unwrap();
    for (side, directory, run_id) in [("before", &first, "1"), ("after", &second, "3")] {
        let winner = directory.join(executable);
        let entry = directory.to_str().unwrap();
        assert_eq!(runtime["details"][side]["path"], winner.to_str().unwrap());
        assert_eq!(runtime["details"][side]["path_entry"]["directory"], entry);
        assert_eq!(runtime["details"][side]["path_entry"]["position"], 1);
        assert!(
            text.contains(&format!("{} via PATH #1 {entry}", winner.display())),
            "{text}"
        );

        let show = json(&["show", run_id]);
        let recorded = &show["snapshot"]["state"]["runtimes"]["node"];
        assert_eq!(recorded["executable"], winner.to_str().unwrap());
        assert_eq!(recorded["path_entry"]["position"], 1);
    }
    assert!(text.contains(&format!("Reordered #2 -> #1 {}", second.display())));
    assert!(text.contains(&format!("Reordered #1 -> #2 {}", first.display())));
    assert_eq!(
        details["reordered"][0]["entry"]["directory"],
        second.to_str().unwrap()
    );
    assert_eq!(details["reordered"][0]["entry"]["position"], 1);
    assert_eq!(details["reordered"][0]["previous_position"], 2);
    assert_eq!(
        details["reordered"][1]["entry"]["directory"],
        first.to_str().unwrap()
    );
    assert_eq!(details["reordered"][1]["entry"]["position"], 2);
    assert_eq!(details["reordered"][1]["previous_position"], 1);
}

#[cfg(unix)]
#[test]
fn path_details_escape_controls_and_mark_incomplete_coverage() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

    let scratch = tempfile::tempdir().unwrap();
    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_whychanged"));
        command
            .current_dir(scratch.path())
            .env("WHICHANGED_DATA_DIR", scratch.path().join("data"))
            .env("WHICHANGED_KEY_BACKEND", "file");
        command
    };
    assert!(command().arg("init").output().unwrap().status.success());

    let odd = Path::new(OsStr::from_bytes(b"/path\x1b[31m\n\xff"));
    let long = format!("/{}", "x".repeat(300));
    let run = |path, fail| {
        let mut cmd = command();
        cmd.env("PATH", path)
            .args(["run", "--", "/bin/sh", "-c", "test -z \"$WC_TEST_FAIL\""])
            .env_remove("WC_TEST_FAIL");
        if fail {
            cmd.env("WC_TEST_FAIL", "1");
        }
        cmd.output().unwrap()
    };
    let before = std::env::join_paths([Path::new("/stable"), odd, odd]).unwrap();
    let after = std::env::join_paths([odd, Path::new("/stable"), Path::new(&long)]).unwrap();
    assert!(run(before, false).status.success());
    assert_eq!(run(after, true).status.code(), Some(1));
    let diff_json = || {
        let output = command().args(["diff", "--json"]).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let diff = diff_json();
    let details = &diff["changes"][0]["details"];
    assert_eq!(details["before_coverage"], "complete");
    assert_eq!(details["removed"][0]["position"], 3);
    assert_eq!(
        details["removed"][0]["directory"],
        "/path\\u{001B}[31m\\u{000A}�"
    );
    assert_eq!(details["removed"][0]["lossy"], true);
    assert_eq!(details["added"][0]["position"], 3);
    assert_eq!(details["added"][0]["truncated"], true);
    assert_eq!(details["reordered"].as_array().unwrap().len(), 2);
    let text = command().arg("diff").output().unwrap();
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.contains("Removed #3 /path\\u{001B}[31m\\u{000A}� [non-Unicode]"));
    assert!(!text.contains('\x1b'));

    let oversized = std::env::join_paths(std::iter::repeat_n("/stable", 33)).unwrap();
    assert_eq!(run(oversized, true).status.code(), Some(1));
    let diff = diff_json();
    assert_eq!(diff["changes"][0]["details"]["after_coverage"], "truncated");
    assert_eq!(
        diff["changes"][0]["details"]["removed"],
        serde_json::json!([])
    );
    let text = command().arg("diff").output().unwrap();
    assert!(
        String::from_utf8(text.stdout)
            .unwrap()
            .contains("PATH coverage is incomplete")
    );
}

#[cfg(all(unix, debug_assertions, feature = "test-key-store"))]
#[test]
fn enabled_fish_hook_preserves_tty_and_status_without_prompting_for_the_key() {
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, Instant};

    if Command::new("fish").arg("--version").output().is_err() {
        return;
    }
    for backend in ["interaction", "timeout"] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let data = temp.path().join("data");
        let bin = temp.path().join("bin");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&bin).unwrap();
        assert!(invoke(&data, &root, &["init"]).status.success());
        assert!(invoke(&data, &root, &["enable"]).status.success());
        fs::write(data.join("fingerprint.key"), [42; 32]).unwrap();
        let fixture = bin.join("cargo");
        let executed = temp.path().join("executed");
        fs::write(
            &fixture,
            format!(
                "#!/bin/sh\ntest -t 0 && printf child-ran > {}\nprintf 'child-ran\\n'\nexit 9\n",
                sh_quote(&executed.display().to_string())
            ),
        )
        .unwrap();
        fs::set_permissions(&fixture, fs::Permissions::from_mode(0o700)).unwrap();
        let seed = invoke(&data, &root, &["run", "--", fixture.to_str().unwrap()]);
        assert_eq!(seed.status.code(), Some(9));
        assert!(!executed.exists(), "the seed has no TTY");
        let baseline = invoke(&data, &root, &["timeline", "--json"]).stdout;
        let binary = env!("CARGO_BIN_EXE_whychanged");
        let migrated = Command::new(binary)
            .arg("migrate-key")
            .current_dir(&root)
            .env("WHICHANGED_DATA_DIR", &data)
            .env("WHICHANGED_KEY_BACKEND", "file")
            .env("WHICHANGED_TEST_KEY_STORE", "ready")
            .output()
            .unwrap();
        assert!(migrated.status.success(), "{migrated:?}");

        let system_path = std::env::var_os("PATH").unwrap_or_default();
        let path = std::env::join_paths(
            [
                bin,
                std::path::Path::new(binary).parent().unwrap().to_path_buf(),
            ]
            .into_iter()
            .chain(std::env::split_paths(&system_path)),
        )
        .unwrap();
        let commands = format!(
            "{} shell init fish | source\nset -gx WHICHANGED_TEST_KEY_STORE {backend}\ncargo test\nexit $status\n",
            shell_quote(binary),
        );
        let started = Instant::now();
        let (status, terminal) = interactive_fish(&data, &root, &path, &commands);
        let terminal = String::from_utf8_lossy(&terminal);
        assert!(started.elapsed() < Duration::from_secs(5), "{terminal}");
        assert_eq!(status.code(), Some(9), "{terminal}");
        assert_eq!(fs::read(&executed).unwrap(), b"child-ran");
        assert!(
            terminal.contains("child-ran") && terminal.contains("capture not recorded"),
            "{terminal}"
        );
        assert_eq!(
            invoke(&data, &root, &["timeline", "--json"]).stdout,
            baseline
        );
        assert!(!data.join("fingerprint.key").exists());
    }
}

#[cfg(unix)]
#[test]
fn annotations_can_be_managed_on_runs_from_schema_version_three() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let other = temp.path().join("other");
    let data = temp.path().join("data");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&other).unwrap();

    let run = |directory: &std::path::Path, args: &[&str]| {
        let result = invoke(&data, directory, args);
        assert!(
            result.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap()
    };
    run(&root, &["init"]);
    run(&other, &["init"]);
    run(&root, &["run", "--", "sh", "-c", "exit 0"]);
    let db = rusqlite::Connection::open(data.join("whychanged.sqlite3")).unwrap();
    let id: i64 = db
        .query_row("SELECT id FROM executions", [], |row| row.get(0))
        .unwrap();
    db.execute_batch(
        "DROP INDEX executions_shell_pending;
         ALTER TABLE executions DROP COLUMN shell_pending_id;
         ALTER TABLE executions DROP COLUMN annotation;
         INSERT INTO retention_cleanup (id, completed_at, age, project_limit, total_limit)
         VALUES (1, 123, 1, 0, 0);
         PRAGMA user_version=3;",
    )
    .unwrap();
    drop(db);

    let id = id.to_string();
    let show_json = || {
        serde_json::from_str::<serde_json::Value>(&run(&root, &["show", &id, "--json"])).unwrap()
    };
    let retention = || -> serde_json::Value {
        serde_json::from_str(&run(&root, &["retention", "--json"])).unwrap()
    };
    let cleanup = retention()["last_cleanup"].clone();
    assert!(cleanup.is_object());

    let original = show_json();
    assert!(original.get("annotation").is_none());
    let db = rusqlite::Connection::open(data.join("whychanged.sqlite3")).unwrap();
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, whychanged::storage::SCHEMA_VERSION);
    assert_eq!(retention()["last_cleanup"], cleanup);

    run(&root, &["annotate", &id, "Upgraded SQLite"]);
    assert!(run(&root, &["timeline"]).contains("Annotation: Upgraded SQLite"));
    assert!(run(&root, &["show", &id]).contains("Annotation: Upgraded SQLite"));
    let timeline: serde_json::Value =
        serde_json::from_str(&run(&root, &["timeline", "--json"])).unwrap();
    assert_eq!(timeline[0]["execution"]["annotation"], "Upgraded SQLite");

    let rejected = invoke(&data, &other, &["annotate", &id, "--remove"]);
    assert_eq!(rejected.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("retained history"));
    assert_eq!(show_json()["annotation"], "Upgraded SQLite");

    run(&root, &["annotate", &id, "Pinned SQLite\nfor testing"]);
    assert_eq!(
        show_json()["annotation"],
        r"Pinned SQLite\u{000A}for testing"
    );
    let rejected = invoke(&data, &root, &["annotate", &id, "  "]);
    assert_eq!(rejected.status.code(), Some(2));
    assert_eq!(
        show_json()["annotation"],
        r"Pinned SQLite\u{000A}for testing"
    );

    run(&root, &["annotate", &id, "--remove"]);
    assert_eq!(show_json(), original);
    assert!(!run(&root, &["timeline"]).contains("Annotation:"));
}

#[cfg(unix)]
#[test]
fn empty_path_entry_identifies_the_working_directory_in_compare() {
    use std::os::unix::fs::PermissionsExt;

    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().canonicalize().unwrap();
    let data = root.join("data");
    let first = root.join("first");
    let second = root.join("second");
    assert!(invoke(&data, &root, &["init"]).status.success());
    for directory in [&first, &second] {
        fs::create_dir(directory).unwrap();
        let node = directory.join("node");
        fs::write(&node, "#!/bin/sh\nprintf 'v20.0.0\\n'\n").unwrap();
        fs::set_permissions(&node, fs::Permissions::from_mode(0o755)).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_whychanged"))
            .current_dir(directory)
            .env("WHICHANGED_DATA_DIR", &data)
            .env("WHICHANGED_KEY_BACKEND", "file")
            .env("WHICHANGED_RUNTIMES", "node")
            .env("PATH", ":/bin")
            .args(["run", "--", "/bin/sh", "-c", "exit 0"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    let compare = invoke(&data, &root, &["compare", "1", "2", "--json"]);
    assert!(compare.status.success(), "{compare:?}");
    let report: serde_json::Value = serde_json::from_slice(&compare.stdout).unwrap();
    let changes = report["changes"].as_array().unwrap();
    assert_eq!(changes.len(), 1, "{report}");
    assert_eq!(changes[0]["item"], "node (executable location changed)");
    for (side, directory) in [("before", first), ("after", second)] {
        let winner = &changes[0]["details"][side];
        assert_eq!(winner["path"], directory.join("node").to_str().unwrap());
        assert_eq!(winner["path_entry"]["directory"], ".");
        assert_eq!(winner["path_entry"]["position"], 1);
    }
    let text = invoke(&data, &root, &["compare", "1", "2"]);
    assert!(String::from_utf8_lossy(&text.stdout).contains("via PATH #1 ."));
}

#[test]
fn forget_scopes_history_and_rolls_back_on_failure() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let nested = root.join("nested");
    let other = temp.path().join("other");
    let data = temp.path().join("data");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir(&other).unwrap();
    for dir in [&root, &other] {
        assert!(invoke(&data, dir, &["init"]).status.success());
    }
    assert!(invoke(&data, &root, &["enable"]).status.success());
    let marker = root.join(".whychanged");
    fs::write(marker.join("keep"), "user data").unwrap();
    for name in [
        "tui-preferences.json",
        "update-settings.json",
        "fingerprint.key",
    ] {
        fs::write(data.join(name), "preserve").unwrap();
    }
    let db = rusqlite::Connection::open(data.join("whychanged.sqlite3")).unwrap();
    let id = |dir: &std::path::Path| whychanged::project::discover(dir).unwrap().id;
    let selected = id(&root);
    let unrelated = id(&other);
    db.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    for (snapshot, owner) in [
        (1, &selected),
        (2, &selected),
        (3, &unrelated),
        (4, &unrelated),
    ] {
        db.execute(
            "INSERT INTO snapshots VALUES (?1, ?2, ?3, '{}', 0)",
            rusqlite::params![snapshot, owner, snapshot.to_string()],
        )
        .unwrap();
    }
    for (snapshot, owner) in [
        (1, &selected),
        (2, &selected),
        (2, &unrelated),
        (4, &selected),
    ] {
        db.execute("INSERT INTO executions (project_id,snapshot_id,command_key,command_label,cwd_key,started_at,duration_ms,exit_code) VALUES (?1,?2,'k','label','cwd',0,0,0)",
            rusqlite::params![owner,snapshot]).unwrap();
    }
    let count = |table: &str| {
        db.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap()
    };
    let wrong = temp.path().join("unrelated");
    fs::create_dir(&wrong).unwrap();
    assert!(invoke(&data, &wrong, &["forget", "--yes"]).status.success());
    assert_eq!(count("projects"), 2);
    assert!(marker.join("project").exists());
    let refusal = invoke_input(&data, &nested, &["forget"], b"forget\n");
    assert_eq!(refusal.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&refusal.stderr).contains("--yes"));
    assert_eq!(count("executions"), 4);
    assert!(marker.join("automatic").exists());
    fs::create_dir(marker.join("commands")).unwrap();
    assert_eq!(
        invoke(&data, &root, &["forget", "--yes"]).status.code(),
        Some(2)
    );
    assert_eq!(count("executions"), 4);
    assert!(marker.join("project").exists());
    fs::remove_dir(marker.join("commands")).unwrap();
    db.execute_batch("CREATE TRIGGER blocked BEFORE DELETE ON projects BEGIN SELECT RAISE(ABORT, 'injected failure'); END;").unwrap();
    assert_eq!(
        invoke(&data, &root, &["forget", "--yes"]).status.code(),
        Some(2)
    );
    assert_eq!(count("executions"), 4);
    assert_eq!(count("snapshots"), 4);
    assert!(marker.join("automatic").exists());
    db.execute_batch("DROP TRIGGER blocked;").unwrap();

    // Fail after local files have been removed but before committing SQLite.
    fs::write(data.join("pending"), "unsafe").unwrap();
    let partial = invoke(&data, &root, &["forget", "--yes"]);
    assert_eq!(partial.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&partial.stderr).contains("may have removed"));
    assert_eq!(count("executions"), 4);
    assert!(!marker.join("project").exists());
    fs::remove_file(data.join("pending")).unwrap();

    let forgotten = invoke(&data, &root, &["forget", "--yes"]);
    assert!(forgotten.status.success(), "{forgotten:?}");
    assert_eq!(count("projects"), 1);
    assert_eq!(count("executions"), 1);
    assert_eq!(count("snapshots"), 2);
    assert_eq!(
        db.query_row("SELECT project_id FROM snapshots WHERE id=2", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        unrelated
    );
    assert_eq!(
        db.query_row("PRAGMA integrity_check", [], |row| row.get::<_, String>(0))
            .unwrap(),
        "ok"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
            row.get::<_, i64>(0)
        })
        .unwrap(),
        0
    );
    assert_eq!(fs::read(marker.join("keep")).unwrap(), b"user data");
    assert!(other.join(".whychanged/project").exists());
    for name in [
        "tui-preferences.json",
        "update-settings.json",
        "fingerprint.key",
    ] {
        assert_eq!(fs::read(data.join(name)).unwrap(), b"preserve");
    }
}

#[cfg(unix)]
#[test]
fn forget_never_follows_project_configuration_symlinks() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let outside = temp.path().join("outside");
    let data = temp.path().join("data");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    fs::write(outside.join("project"), "outside").unwrap();
    let marker = root.join(".whychanged");
    fs::rename(&marker, root.join("saved")).unwrap();
    symlink(&outside, &marker).unwrap();
    assert_eq!(
        invoke(&data, &root, &["forget", "--yes"]).status.code(),
        Some(2)
    );
    assert!(marker.is_symlink());
    fs::remove_file(&marker).unwrap();
    fs::rename(root.join("saved"), &marker).unwrap();
    symlink(outside.join("project"), marker.join("automatic")).unwrap();
    assert_eq!(
        invoke(&data, &root, &["forget", "--yes"]).status.code(),
        Some(2)
    );
    assert!(marker.join("project").exists());
    assert!(marker.join("automatic").is_symlink());
    assert_eq!(fs::read(outside.join("project")).unwrap(), b"outside");
}

#[cfg(unix)]
#[test]
fn forget_confirmation_shows_root_and_cancellation_preserves_setup_and_history() {
    use std::{fs::File, os::fd::FromRawFd};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let nested = root.join("nested");
    let data = temp.path().join("data");
    fs::create_dir_all(&nested).unwrap();
    assert!(invoke(&data, &root, &["init"]).status.success());
    let db = rusqlite::Connection::open(data.join("whychanged.sqlite3")).unwrap();
    for (answer, expected) in [(b"no\n".as_slice(), 1), (b"forget\n".as_slice(), 0)] {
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
        let mut master = unsafe { File::from_raw_fd(master) };
        let slave = unsafe { File::from_raw_fd(slave) };
        // Keep stderr attached to a terminal independently of captured stdout.
        let child = Command::new(env!("CARGO_BIN_EXE_whychanged"))
            .arg("forget")
            .current_dir(&nested)
            .env("WHICHANGED_DATA_DIR", &data)
            .stdin(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave))
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        use std::io::Read;
        let mut transcript = Vec::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !transcript.ends_with(b"Type `forget` to confirm: ") {
            assert!(std::time::Instant::now() < deadline);
            use std::os::fd::AsRawFd;
            let mut fd = libc::pollfd {
                fd: master.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            assert_eq!(unsafe { libc::poll(&mut fd, 1, 1000) }, 1);
            let mut buffer = [0; 512];
            let count = master.read(&mut buffer).unwrap();
            assert_ne!(count, 0);
            transcript.extend_from_slice(&buffer[..count]);
        }
        master.write_all(answer).unwrap();
        let result = child.wait_with_output().unwrap();
        assert_eq!(result.status.code(), Some(expected));
        let prompt = String::from_utf8_lossy(&transcript);
        assert!(
            prompt.contains(&root.canonicalize().unwrap().display().to_string()),
            "{prompt}"
        );
        assert!(prompt.contains("permanently removed"), "{prompt}");
        assert_eq!(root.join(".whychanged/project").exists(), expected != 0);
        assert_eq!(
            db.query_row("SELECT count(*) FROM projects", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            i64::from(expected != 0)
        );
    }
}

#[cfg(unix)]
#[test]
fn forget_discards_only_selected_pending_shell_captures() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    let other = temp.path().join("other");
    let data = temp.path().join("data");
    let begin = |dir: &std::path::Path| {
        fs::create_dir(dir).unwrap();
        for command in ["init", "enable"] {
            assert!(invoke(&data, dir, &[command]).status.success());
        }
        let output = invoke_input(&data, dir, &["shell", "begin"], b"cargo test");
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let selected = begin(&root);
    let unrelated = begin(&other);
    assert!(invoke(&data, &root, &["forget", "--yes"]).status.success());
    assert!(!data.join("pending").join(&selected).exists());
    assert!(data.join("pending").join(&unrelated).exists());
    assert!(
        !invoke_input(&data, &root, &["shell", "begin"], b"cargo test")
            .status
            .success()
    );
    assert!(
        !invoke(&data, &root, &["shell", "finish", &selected, "0"])
            .status
            .success()
    );
    assert!(
        invoke(&data, &other, &["shell", "finish", &unrelated, "0"])
            .status
            .success()
    );
}

#[test]
fn repeated_unattended_forget_never_targets_a_parent_project() {
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().join("parent");
    let child = parent.join("child");
    let data = temp.path().join("data");
    fs::create_dir_all(&child).unwrap();
    for root in [&child, &parent] {
        assert!(invoke(&data, root, &["init"]).status.success());
    }
    for _ in 0..2 {
        assert!(invoke(&data, &child, &["forget", "--yes"]).status.success());
        assert!(parent.join(".whychanged/project").is_file());
        assert!(!child.join(".whychanged/project").exists());
    }
    let db = rusqlite::Connection::open(data.join("whychanged.sqlite3")).unwrap();
    assert_eq!(
        db.query_row("SELECT project_id FROM projects", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        whychanged::project::discover(&parent).unwrap().id
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn cleanup_traverses_search_only_ancestors() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let ancestor = temp.path().join("search-only");
    let root = ancestor.join("project");
    let data = ancestor.join("data");
    fs::create_dir_all(&root).unwrap();
    let ok = |args: &[&str]| {
        let output = invoke(&data, &root, args);
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    ok(&["init"]);
    fs::set_permissions(&ancestor, fs::Permissions::from_mode(0o100)).unwrap();
    let result = std::panic::catch_unwind(|| {
        ok(&["deinit"]);
        ok(&["init"]);
        ok(&["forget", "--yes"]);
    });
    fs::set_permissions(&ancestor, fs::Permissions::from_mode(0o700)).unwrap();
    result.unwrap();
    assert!(!root.join(".whychanged/project").exists());
}
