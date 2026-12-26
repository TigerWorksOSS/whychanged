#![cfg(all(debug_assertions, feature = "test-key-store"))]

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

use rusqlite::{Connection, params};
use serde_json::Value;

const TRACKED: &str = "WC_TRACKED_CANARY_7314";
const EXCLUDED: &str = "WC_EXCLUDED_CANARY_7314";
const CONFIGURED: &str = "WC_CONFIGURED_CANARY_7314";
const CANARIES: &[&str] = &[TRACKED, EXCLUDED, CONFIGURED];

fn has_canary(bytes: &[u8]) -> bool {
    CANARIES.iter().any(|canary| {
        let utf16: Vec<u8> = canary.encode_utf16().flat_map(u16::to_le_bytes).collect();
        [canary.as_bytes(), utf16.as_slice()]
            .into_iter()
            .any(|needle| bytes.windows(needle.len()).any(|window| window == needle))
    })
}

fn scan_file(path: &Path) {
    let bytes = fs::read(path).unwrap();
    assert!(
        !has_canary(&bytes),
        "raw environment value in {}",
        path.display()
    );
}

fn scan_tree(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            scan_tree(&entry.path());
        } else {
            scan_file(&entry.path());
        }
    }
}

struct Case {
    _temp: tempfile::TempDir,
    artifacts: PathBuf,
    project: PathBuf,
    data: PathBuf,
    logs: PathBuf,
    tmp: PathBuf,
}

impl Case {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let artifacts = temp.path().join("artifacts");
        let case = Self {
            project: artifacts.join("project"),
            data: artifacts.join("data"),
            logs: artifacts.join("logs"),
            tmp: artifacts.join("tmp"),
            artifacts,
            _temp: temp,
        };
        for dir in [&case.project, &case.data, &case.logs, &case.tmp] {
            fs::create_dir_all(dir).unwrap();
        }
        let control = case._temp.path().join("scanner-positive-control");
        fs::write(&control, CANARIES.join("\n")).unwrap();
        let bytes = fs::read(control).unwrap();
        assert!(has_canary(&bytes));
        for canary in CANARIES {
            assert!(has_canary(canary.as_bytes()));
        }
        #[cfg(windows)]
        fs::write(
            case.project.join("tracked.cmd"),
            "@echo off\r\necho child-ran\r\nexit /b 9\r\n",
        )
        .unwrap();
        case
    }

    fn cli(&self, backend: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_whychanged"));
        command
            .current_dir(&self.project)
            .env("WHICHANGED_DATA_DIR", &self.data)
            .env_remove("WHICHANGED_KEY_BACKEND")
            .env_remove("WHICHANGED_TEST_SAVE_FAILURE")
            .env("WHICHANGED_TEST_KEY_STORE", backend)
            .env("LANG", TRACKED)
            .env("BUILD_TOKEN", EXCLUDED)
            .env("BUILD_PROFILE", CONFIGURED)
            .env("TMPDIR", &self.tmp)
            .env("TMP", &self.tmp)
            .env("TEMP", &self.tmp)
            .env("SQLITE_TMPDIR", &self.tmp);
        command
    }

    fn record(&self, name: &str, backend: &str, args: &[&str]) -> Output {
        self.record_with_save_failure(name, backend, args, false)
    }

    fn record_with_save_failure(
        &self,
        name: &str,
        backend: &str,
        args: &[&str],
        fail_save: bool,
    ) -> Output {
        let stdout_path = self.logs.join(format!("{name}.out"));
        let stderr_path = self.logs.join(format!("{name}.err"));
        let mut command = self.cli(backend);
        if fail_save {
            command.env("WHICHANGED_TEST_SAVE_FAILURE", "1");
        }
        let mut child = command
            .args(args)
            .stdin(Stdio::null())
            .stdout(fs::File::create(&stdout_path).unwrap())
            .stderr(fs::File::create(&stderr_path).unwrap())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            // Sample application temp storage while capture is in progress.
            scan_tree(&self.tmp);
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("fixture did not exit within five seconds");
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        Output {
            status,
            stdout: fs::read(stdout_path).unwrap(),
            stderr: fs::read(stderr_path).unwrap(),
        }
    }

    fn db(&self) -> Connection {
        Connection::open_with_flags(
            self.data.canonicalize().unwrap().join("whychanged.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .unwrap()
    }

    fn scan(&self) {
        scan_tree(&self.artifacts);
    }

    fn run(&self, name: &str, backend: &str) -> Output {
        #[cfg(unix)]
        let args = ["run", "--", "/bin/sh", "-c", "printf child-ran; exit 9"];
        #[cfg(windows)]
        let args = ["run", "--", ".\\tracked.cmd"];
        let output = self.record(name, backend, &args);
        assert_eq!(output.status.code(), Some(9), "{output:?}");
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "child-ran");
        output
    }

    fn seed(&self) -> Value {
        assert!(self.record("init", "ready", &["init"]).status.success());
        fs::write(
            self.project.join(".whychanged/snapshot.json"),
            r#"{"environment":["BUILD_PROFILE","BUILD_TOKEN"]}"#,
        )
        .unwrap();
        // This simulates a current-release installation with a preexisting key.
        fs::write(self.data.join("fingerprint.key"), [42; 32]).unwrap();
        assert_recorded(&self.run("legacy-run", "denied"));
        assert!(
            self.record("migrate", "ready", &["migrate-key"])
                .status
                .success()
        );
        assert!(!self.data.join("fingerprint.key").exists());
        self.timeline("seed-timeline").remove(0)
    }

    fn timeline(&self, name: &str) -> Vec<Value> {
        let output = self.record(name, "denied", &["timeline", "--json"]);
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

fn assert_recorded(output: &Output) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("has no successful baseline"), "{stderr}");
    assert!(!stderr.contains("capture not recorded"), "{stderr}");
}

fn inspect_rows(conn: &Connection, expected: usize) {
    // SQL json_array() serializes all persisted fields, including metadata and the snapshot payload.
    for (sql, count) in [
        (
            "SELECT json_array(project_id, root_path, created_at) FROM projects",
            1,
        ),
        (
            "SELECT json_array(id, project_id, content_fingerprint, payload, captured_at) FROM snapshots",
            1,
        ),
        (
            "SELECT json_array(id, project_id, snapshot_id, command_key, command_label, cwd_key, started_at, duration_ms, exit_code) FROM executions",
            expected,
        ),
    ] {
        let mut query = conn.prepare(sql).unwrap();
        let rows: Vec<String> = query
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(rows.len(), count);
        for row in rows {
            assert!(!has_canary(row.as_bytes()));
        }
    }
}

#[test]
fn migrated_native_key_preserves_fingerprints_and_live_wal_is_private() {
    let case = Case::new();
    let seed = case.seed();
    let reader = case.db();
    reader.execute_batch("BEGIN").unwrap();
    inspect_rows(&reader, 1);
    assert_recorded(&case.run("native-run", "ready"));
    let wal = case.data.join("whychanged.sqlite3-wal");
    assert!(fs::metadata(&wal).unwrap().len() > 32);
    scan_file(&wal);
    case.scan();
    let timeline = case.timeline("native-timeline");
    assert_eq!(timeline.len(), 2);
    let original = &seed["execution"];
    let latest = &timeline[0]["execution"];
    assert_eq!(
        latest["execution"]["command_key"],
        original["execution"]["command_key"]
    );
    assert_eq!(
        latest["execution"]["cwd_key"],
        original["execution"]["cwd_key"]
    );
    let environment = &latest["snapshot"]["state"]["environment"];
    assert_eq!(environment, &original["snapshot"]["state"]["environment"]);
    assert!(
        environment["LANG"]
            .as_str()
            .is_some_and(|value| value.len() >= 64)
    );
    assert!(environment.get("BUILD_TOKEN").is_none());
    assert!(
        environment["BUILD_PROFILE"]
            .as_str()
            .is_some_and(|value| value.len() >= 64)
    );
    let before = original["execution"]["id"].to_string();
    let after = latest["execution"]["id"].to_string();
    let compared = case.record(
        "compare-with-locked-store",
        "interaction",
        &["compare", &before, &after, "--json"],
    );
    assert!(compared.status.success(), "{compared:?}");
    let comparison: Value = serde_json::from_slice(&compared.stdout).unwrap();
    assert_eq!(comparison["changes"], serde_json::json!([]));
    inspect_rows(&case.db(), 2);
    drop(reader);
    case.scan();
}

#[test]
fn failed_and_slow_key_access_leave_the_child_and_retained_history_intact() {
    for (backend, diagnostic) in [
        ("unavailable", "unavailable"),
        ("denied", "denied"),
        ("cancelled", "cancelled"),
        ("interaction", "requires interaction"),
        ("timeout", "timed out"),
    ] {
        let case = Case::new();
        let seed = case.seed();
        let marker = fs::read(case.data.join("fingerprint.native")).unwrap();
        let output = case.run("run-without-key", backend);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("capture not recorded") && stderr.contains(diagnostic),
            "{stderr}"
        );
        let status: Value =
            serde_json::from_slice(&fs::read(case.data.join("recording-status.json")).unwrap())
                .unwrap();
        assert_eq!(status["recorded"], false);
        let expected_reason = match backend {
            "denied" => "keystore-denied",
            "cancelled" => "keystore-cancelled",
            "timeout" => "keystore-timeout",
            _ => "keystore-unavailable",
        };
        assert_eq!(status["reason"], expected_reason);
        inspect_rows(&case.db(), 1);
        assert_eq!(case.timeline("after-failure"), [seed]);
        assert_eq!(
            fs::read(case.data.join("fingerprint.native")).unwrap(),
            marker
        );
        assert!(!case.data.join("fingerprint.key").exists());
        assert_recorded(&case.run("after-restore", "ready"));
        let restored_status: Value =
            serde_json::from_slice(&fs::read(case.data.join("recording-status.json")).unwrap())
                .unwrap();
        assert_eq!(restored_status, serde_json::json!({"recorded": true}));
        inspect_rows(&case.db(), 2);
        case.scan();
    }
}

#[test]
fn failed_save_clears_a_previously_successful_recording_status() {
    let case = Case::new();
    let seed = case.seed();
    let before: Value =
        serde_json::from_slice(&fs::read(case.data.join("recording-status.json")).unwrap())
            .unwrap();
    assert_eq!(before, serde_json::json!({"recorded": true}));

    #[cfg(unix)]
    let args = ["run", "--", "/bin/sh", "-c", "printf child-ran; exit 9"];
    #[cfg(windows)]
    let args = ["run", "--", ".\\tracked.cmd"];
    let output = case.record_with_save_failure("failed-save", "ready", &args, true);
    assert_eq!(output.status.code(), Some(9), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "child-ran");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("result could not be stored"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let after: Value =
        serde_json::from_slice(&fs::read(case.data.join("recording-status.json")).unwrap())
            .unwrap();
    assert_eq!(after, serde_json::json!({"recorded": false}));
    assert_eq!(case.timeline("after-save-failure"), [seed]);
    inspect_rows(&case.db(), 1);
    case.scan();
}

#[test]
fn privacy_scanner_detects_raw_canaries_in_sqlite_page_bytes() {
    let case = Case::new();
    let path = case.data.join("scanner-control.sqlite3");
    let conn = Connection::open(&path).unwrap();
    conn.execute("CREATE TABLE control(value TEXT)", [])
        .unwrap();
    conn.execute("INSERT INTO control(value) VALUES (?1)", [TRACKED])
        .unwrap();
    drop(conn);
    let bytes = fs::read(&path).unwrap();
    assert!(
        has_canary(&bytes),
        "scanner must catch a deliberate raw-value leak in SQLite page data"
    );
}

#[test]
fn live_rollback_journal_and_post_cleanup_artifacts_are_private() {
    let case = Case::new();
    case.seed();
    let mut conn = Connection::open(case.data.join("whychanged.sqlite3")).unwrap();
    let mode: String = conn
        .query_row("PRAGMA journal_mode=DELETE", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "delete");
    let tx = conn.transaction().unwrap();
    let payload: String = tx
        .query_row("SELECT payload FROM snapshots", [], |row| row.get(0))
        .unwrap();
    tx.execute(
        "UPDATE snapshots SET payload=?1",
        params![format!("{payload} ")],
    )
    .unwrap();
    // The rollback journal now contains the previous database page, while the transaction
    // holds the replacement row. Scan both before rollback can unlink the sidecar.
    let journal = case.data.join("whychanged.sqlite3-journal");
    assert!(fs::metadata(&journal).unwrap().len() > 512);
    scan_file(&journal);
    inspect_rows(&tx, 1);
    case.scan();
    tx.rollback().unwrap();
    drop(conn);
    assert!(!journal.exists());
    case.scan();
}

#[cfg(unix)]
#[test]
fn pending_capture_is_retryable_after_key_failure() {
    use std::io::Write;
    let case = Case::new();
    case.seed();
    assert!(case.record("enable", "ready", &["enable"]).status.success());
    let mut child = case
        .cli("ready")
        .args(["shell", "begin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"cargo test")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let token = String::from_utf8(output.stdout).unwrap();
    let pending = case.data.join("pending").join(token.trim());
    assert!(pending.is_file());
    scan_file(&pending);
    let finish = case.record(
        "finish-without-key",
        "denied",
        &["shell", "finish", "--hook", token.trim(), "9"],
    );
    assert!(String::from_utf8_lossy(&finish.stderr).contains("capture not recorded"));
    assert!(pending.is_file());

    let retry = case.record(
        "finish-after-key-restored",
        "ready",
        &["shell", "finish", "--hook", token.trim(), "9"],
    );
    assert!(retry.status.success(), "{retry:?}");
    assert!(!pending.exists());
    inspect_rows(&case.db(), 2);
    case.scan();
}
