use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::{
    Result, WhyChangedError, key_store, platform, privacy,
    project::Project,
    snapshot::{SnapshotState, now_epoch_seconds},
};

pub const SCHEMA_VERSION: i64 = 6;

#[derive(Serialize)]
pub(crate) struct RetentionLimits {
    pub max_executions: i64,
    pub max_total_executions: i64,
    pub retention_days: i64,
}

impl RetentionLimits {
    fn configured() -> Self {
        fn positive_env(name: &str, default: i64) -> i64 {
            std::env::var(name)
                .ok()
                .and_then(|value| value.parse::<i64>().ok())
                .filter(|value| *value > 0)
                .unwrap_or(default)
        }

        Self {
            max_executions: positive_env("WHICHANGED_MAX_EXECUTIONS", 1000),
            max_total_executions: positive_env("WHICHANGED_MAX_TOTAL_EXECUTIONS", 50_000),
            retention_days: positive_env("WHICHANGED_RETENTION_DAYS", 365),
        }
    }

    fn cutoff(&self, now: i64) -> i64 {
        now.saturating_sub(self.retention_days.saturating_mul(86_400))
    }
}

#[derive(Default, Serialize)]
pub(crate) struct RetentionCounts {
    pub age: i64,
    pub project_limit: i64,
    pub total_limit: i64,
}

impl RetentionCounts {
    pub fn total(&self) -> i64 {
        self.age + self.project_limit + self.total_limit
    }
}

#[derive(Serialize)]
pub(crate) struct CleanupReport {
    pub completed_at: i64,
    pub removed: RetentionCounts,
}

#[derive(Serialize)]
pub(crate) struct RetentionPreview {
    pub limits: RetentionLimits,
    pub project_scope_available: bool,
    pub eligible: RetentionCounts,
    pub eligible_total: i64,
    pub last_cleanup: Option<CleanupReport>,
}

pub(crate) fn retention_preview(
    data_dir: &Path,
    project_id: Option<&str>,
) -> Result<RetentionPreview> {
    let limits = RetentionLimits::configured();
    let mut preview = RetentionPreview {
        limits,
        project_scope_available: project_id.is_some(),
        eligible: RetentionCounts::default(),
        eligible_total: 0,
        last_cleanup: None,
    };
    let db_path = data_dir.join("whychanged.sqlite3");
    match std::fs::symlink_metadata(&db_path) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => {
            return Err(WhyChangedError::Message(
                "WhyChanged database is not a regular file".into(),
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(preview),
        Err(error) => return Err(error.into()),
    }
    let mut conn = Connection::open_with_flags(
        data_dir.canonicalize()?.join("whychanged.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    conn.busy_timeout(Duration::from_secs(3))?;
    let tx = conn.transaction()?;
    let version = schema_version(&tx)?;
    if version == 0 {
        return Ok(preview);
    }
    let cutoff = preview.limits.cutoff(now_epoch_seconds());
    preview.eligible = count_eligible(&tx, project_id, &preview.limits, cutoff)?;
    preview.eligible_total = preview.eligible.total();
    if version >= 3 {
        preview.last_cleanup = tx
            .query_row(
                "SELECT completed_at, age, project_limit, total_limit FROM retention_cleanup WHERE id=1",
                [],
                |row| {
                    Ok(CleanupReport {
                        completed_at: row.get(0)?,
                        removed: RetentionCounts {
                            age: row.get(1)?,
                            project_limit: row.get(2)?,
                            total_limit: row.get(3)?,
                        },
                    })
                },
            )
            .optional()?;
    }
    Ok(preview)
}

fn count_eligible(
    conn: &Connection,
    project_id: Option<&str>,
    limits: &RetentionLimits,
    cutoff: i64,
) -> Result<RetentionCounts> {
    let (total, recent): (i64, i64) = conn.query_row(
        "SELECT count(*), count(CASE WHEN started_at>=?1 THEN 1 END) FROM executions",
        [cutoff],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    // Apply each count limit to the executions left by the preceding limit.
    let project_limit = if let Some(project_id) = project_id {
        let recent_project: i64 = conn.query_row(
            "SELECT count(*) FROM executions WHERE project_id=?1 AND started_at>=?2",
            params![project_id, cutoff],
            |row| row.get(0),
        )?;
        (recent_project - limits.max_executions).max(0)
    } else {
        0
    };
    Ok(RetentionCounts {
        age: total - recent,
        project_limit,
        total_limit: (recent - project_limit - limits.max_total_executions).max(0),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExecutionRecord {
    pub id: i64,
    pub snapshot_id: i64,
    pub command_key: String,
    pub command_label: String,
    pub cwd_key: String,
    pub started_at: i64,
    pub duration_ms: u64,
    pub exit_code: Option<i32>,
}

impl ExecutionRecord {
    pub fn succeeded(&self) -> bool {
        self.exit_code == Some(0)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredSnapshot {
    pub id: i64,
    pub captured_at: i64,
    pub state: SnapshotState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredExecution {
    pub execution: ExecutionRecord,
    pub snapshot: StoredSnapshot,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation: Option<String>,
}

pub struct NewExecution<'a> {
    pub command_key: &'a str,
    pub command_label: &'a str,
    pub cwd_key: &'a str,
    pub state: &'a SnapshotState,
    pub duration_ms: u64,
    pub exit_code: Option<i32>,
    pub started_at: i64,
}

pub struct Storage {
    conn: Connection,
    data_dir: PathBuf,
    key: Option<key_store::Key>,
    orphans_swept: bool,
}

/// Small list rows keep snapshot payloads and private keys out of the UI cache.
pub(crate) struct HistoryRow {
    pub id: i64,
    pub command: String,
    pub started: i64,
    pub duration: u64,
    pub exit: Option<i32>,
}

impl Storage {
    /// Unlike CLI capture, browsing must never initialize or migrate a history.
    pub(crate) fn browse(dir: &Path) -> Result<Option<Self>> {
        let name = "whychanged.sqlite3";
        match std::fs::symlink_metadata(dir.join(name)) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => {
                return Err(WhyChangedError::Message(
                    "WhyChanged database is not a regular file".into(),
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        }
        let conn = Connection::open_with_flags(
            dir.canonicalize()?.join(name),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        conn.busy_timeout(Duration::from_millis(600))?;
        conn.execute_batch(
            "PRAGMA query_only=ON; PRAGMA temp_store=MEMORY; PRAGMA trusted_schema=OFF;",
        )?;
        if schema_version(&conn)? != SCHEMA_VERSION {
            return Err(WhyChangedError::Message(
                "Older history schema. Use the CLI to upgrade it before browsing.".into(),
            ));
        }
        Ok(Some(Self {
            conn,
            data_dir: dir.to_owned(),
            key: None,
            orphans_swept: false,
        }))
    }

    pub(crate) fn history_projects(&self) -> Result<Vec<(String, String)>> {
        let mut query = self.conn.prepare(
            "SELECT project_id,root_path FROM projects p ORDER BY
             (SELECT max(id) FROM executions WHERE project_id=p.project_id) DESC,root_path",
        )?;
        let rows = query.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn history_rows(&self, project: &str) -> Result<Vec<HistoryRow>> {
        let mut query = self.conn.prepare(
            "SELECT id,command_label,started_at,duration_ms,exit_code
             FROM executions WHERE project_id=?1 ORDER BY id DESC LIMIT 10000",
        )?;
        let rows = query.query_map([project], |r| {
            Ok(HistoryRow {
                id: r.get(0)?,
                command: r.get(1)?,
                started: r.get(2)?,
                duration: decode_duration_ms(r, 3)?,
                exit: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn open_default() -> Result<Self> {
        Self::open(&platform::data_dir()?)
    }

    pub fn open(data_dir: &Path) -> Result<Self> {
        Self::open_with_key(data_dir, Some(key_store::load(data_dir)?))
    }

    pub(crate) fn open_history_default() -> Result<Self> {
        Self::open_history(&platform::data_dir()?)
    }

    pub(crate) fn open_history(data_dir: &Path) -> Result<Self> {
        Self::open_with_key(data_dir, None)
    }

    pub fn key(&self) -> &[u8; 32] {
        self.key
            .as_ref()
            .expect("storage was opened with a fingerprint key")
    }

    fn open_with_key(data_dir: &Path, key: Option<key_store::Key>) -> Result<Self> {
        platform::secure_dir(data_dir)?;
        let db_path = data_dir.canonicalize()?.join("whychanged.sqlite3");
        let mut database_options = std::fs::OpenOptions::new();
        database_options.read(true).write(true).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            database_options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        let database_file = database_options.open(&db_path)?;
        platform::secure_file(&db_path)?;
        drop(database_file);
        let conn = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        conn.busy_timeout(Duration::from_secs(3))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        configure_wal(&conn)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        migrate(&conn)?;
        Ok(Self {
            conn,
            data_dir: data_dir.to_path_buf(),
            key,
            orphans_swept: false,
        })
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn register_project(&self, project: &Project) -> Result<()> {
        self.conn.execute(
            "INSERT INTO projects(project_id, root_path, created_at) VALUES (?1, ?2, ?3) \
             ON CONFLICT(project_id) DO UPDATE SET root_path=excluded.root_path",
            params![
                project.id,
                project.root.to_string_lossy(),
                now_epoch_seconds()
            ],
        )?;
        self.conn.execute(
            "DELETE FROM projects WHERE NOT EXISTS \
             (SELECT 1 FROM executions WHERE executions.project_id=projects.project_id) \
             AND project_id NOT IN (SELECT project_id FROM projects ORDER BY created_at DESC LIMIT 10000)",
            [],
        )?;
        Ok(())
    }

    pub(crate) fn capture_generation(&self, project: &Project) -> Result<i64> {
        capture_generation(&self.conn, project)
    }

    /// Holds the writer lock through local cleanup, so a recorder either
    /// commits before deletion or sees the changed generation when it saves.
    pub(crate) fn forget_project(&mut self, project: &Project) -> Result<()> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let id = &project.id;
        tx.execute(
            "INSERT INTO forgotten_projects VALUES (?1, 1)
             ON CONFLICT(project_id) DO UPDATE SET generation=generation+1",
            [id],
        )?;
        tx.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS forget_snapshot_ids (id INTEGER PRIMARY KEY)",
        )?;
        tx.execute(
            "INSERT INTO forget_snapshot_ids SELECT DISTINCT snapshot_id FROM executions WHERE project_id=?1",
            [id],
        )?;
        tx.execute("DELETE FROM executions WHERE project_id=?1", [id])?;
        tx.execute(
            "DELETE FROM snapshots WHERE (project_id=?1 OR id IN (SELECT id FROM forget_snapshot_ids)) AND NOT EXISTS
             (SELECT 1 FROM executions WHERE executions.snapshot_id=snapshots.id)",
            [id],
        )?;
        // Older or imported data can reference a snapshot owned by another
        // project. Keep its ID and payload, moving ownership before CASCADE.
        tx.execute(
            "UPDATE snapshots SET project_id=(SELECT min(project_id) FROM executions
              WHERE snapshot_id=snapshots.id),
              content_fingerprint='shared:' || id
             WHERE project_id=?1",
            [id],
        )?;
        tx.execute("DELETE FROM projects WHERE project_id=?1", [id])?;
        tx.execute_batch("DROP TABLE forget_snapshot_ids")?;
        let cleanup = || {
            crate::project::remove_local_setup(&project.root)?;
            crate::shell::forget_pending(&self.data_dir, id)
        };
        cleanup().map_err(|error| {
            WhyChangedError::Message(format!(
                "local cleanup failed and may have removed some files. History deletion was not committed. Retry with forget --yes from the exact project root {:?}: {error}", project.root
            ))
        })?;
        tx.commit().map_err(|error| WhyChangedError::Message(format!(
            "local setup was removed but database commit failed. Check history and retry with forget --yes from the exact project root {:?}: {error}", project.root
        )))?;
        Ok(())
    }

    pub(crate) fn with_capture_generation<T>(
        &mut self,
        project: &Project,
        generation: i64,
        action: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        check_generation(&tx, project, generation, true)?;
        action()
    }

    pub(crate) fn save_captured_execution(
        &mut self,
        project: &Project,
        execution: NewExecution<'_>,
        pending: Option<&str>,
        generation: i64,
    ) -> Result<i64> {
        self.save_execution_with_shell_id(project, execution, pending, Some(generation))
    }

    pub fn save_execution(
        &mut self,
        project: &Project,
        execution: NewExecution<'_>,
    ) -> Result<i64> {
        self.save_execution_with_shell_id(project, execution, None, None)
    }

    pub fn shell_execution_exists(&self, pending_id: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM executions WHERE shell_pending_id=?1)",
            [pending_id],
            |row| row.get(0),
        )?)
    }

    pub fn save_shell_execution(
        &mut self,
        project: &Project,
        execution: NewExecution<'_>,
        pending_id: &str,
    ) -> Result<i64> {
        self.save_execution_with_shell_id(project, execution, Some(pending_id), None)
    }

    fn save_execution_with_shell_id(
        &mut self,
        project: &Project,
        execution: NewExecution<'_>,
        shell_pending_id: Option<&str>,
        generation: Option<i64>,
    ) -> Result<i64> {
        let key = self.key.as_ref().ok_or(WhyChangedError::Key(
            "history opened without a fingerprint key",
        ))?;
        let duration_ms = encode_duration_ms(execution.duration_ms)?;
        let payload = serde_json::to_string(execution.state)?;
        let snapshot_fingerprint = privacy::fingerprint(key, payload.as_bytes());
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(generation) = generation {
            check_generation(&tx, project, generation, shell_pending_id.is_some())?;
        }
        tx.execute(
            "INSERT INTO projects(project_id, root_path, created_at) VALUES (?1, ?2, ?3) \
             ON CONFLICT(project_id) DO UPDATE SET root_path=excluded.root_path",
            params![
                project.id,
                project.root.to_string_lossy(),
                now_epoch_seconds()
            ],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO snapshots(project_id, content_fingerprint, payload, captured_at) \
             VALUES (?1, ?2, ?3, ?4)",
            params![project.id, snapshot_fingerprint, payload, execution.started_at],
        )?;
        let snapshot_id: i64 = tx.query_row(
            "SELECT id FROM snapshots WHERE project_id=?1 AND content_fingerprint=?2",
            params![project.id, snapshot_fingerprint],
            |row| row.get(0),
        )?;
        let execution_id = if let Some(pending_id) = shell_pending_id {
            let inserted = tx.execute(
                "INSERT INTO executions(project_id, snapshot_id, command_key, command_label, cwd_key, \
                 started_at, duration_ms, exit_code, shell_pending_id) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
                 ON CONFLICT(shell_pending_id) WHERE shell_pending_id IS NOT NULL DO NOTHING",
                params![
                    project.id,
                    snapshot_id,
                    execution.command_key,
                    execution.command_label,
                    execution.cwd_key,
                    execution.started_at,
                    duration_ms,
                    execution.exit_code,
                    pending_id
                ],
            )?;
            if inserted == 0 {
                tx.execute(
                    "DELETE FROM snapshots WHERE id=?1 AND NOT EXISTS \
                     (SELECT 1 FROM executions WHERE executions.snapshot_id=?1)",
                    [snapshot_id],
                )?;
                tx.execute(
                    "DELETE FROM projects WHERE project_id=?1 AND NOT EXISTS \
                     (SELECT 1 FROM executions WHERE executions.project_id=?1)",
                    [&project.id],
                )?;
            }
            tx.query_row(
                "SELECT id FROM executions WHERE shell_pending_id=?1",
                [pending_id],
                |row| row.get(0),
            )?
        } else {
            tx.execute(
                "INSERT INTO executions(project_id, snapshot_id, command_key, command_label, cwd_key, \
                 started_at, duration_ms, exit_code) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    project.id,
                    snapshot_id,
                    execution.command_key,
                    execution.command_label,
                    execution.cwd_key,
                    execution.started_at,
                    duration_ms,
                    execution.exit_code
                ],
            )?;
            tx.last_insert_rowid()
        };
        prune(&tx, &project.id, !self.orphans_swept)?;
        tx.commit()?;
        self.orphans_swept = true;
        Ok(execution_id)
    }

    pub fn latest(
        &self,
        project_id: &str,
        cwd_key: Option<&str>,
    ) -> Result<Option<StoredExecution>> {
        let sql = if cwd_key.is_some() {
            "SELECT e.id,e.snapshot_id,e.command_key,e.command_label,e.cwd_key,e.started_at,e.duration_ms,e.exit_code, \
             s.captured_at,s.payload,e.annotation FROM executions e JOIN snapshots s ON s.id=e.snapshot_id \
             WHERE e.project_id=?1 AND e.cwd_key=?2 ORDER BY e.id DESC LIMIT 1"
        } else {
            "SELECT e.id,e.snapshot_id,e.command_key,e.command_label,e.cwd_key,e.started_at,e.duration_ms,e.exit_code, \
             s.captured_at,s.payload,e.annotation FROM executions e JOIN snapshots s ON s.id=e.snapshot_id \
             WHERE e.project_id=?1 ORDER BY e.id DESC LIMIT 1"
        };
        let row = if let Some(cwd) = cwd_key {
            self.conn
                .query_row(sql, params![project_id, cwd], decode_stored)
                .optional()?
        } else {
            self.conn
                .query_row(sql, params![project_id], decode_stored)
                .optional()?
        };
        Ok(row)
    }

    pub fn baseline_for(
        &self,
        failed: &ExecutionRecord,
        project_id: &str,
    ) -> Result<Option<StoredExecution>> {
        self.find_baseline(failed, project_id, None)
    }

    pub(crate) fn find_baseline(
        &self,
        failed: &ExecutionRecord,
        project_id: &str,
        baseline_id: Option<i64>,
    ) -> Result<Option<StoredExecution>> {
        let row = self.conn.query_row(
            "SELECT e.id,e.snapshot_id,e.command_key,e.command_label,e.cwd_key,e.started_at,e.duration_ms,e.exit_code, \
             s.captured_at,s.payload,e.annotation FROM executions e JOIN snapshots s ON s.id=e.snapshot_id \
             WHERE e.project_id=?1 AND e.command_key=?2 AND e.cwd_key=?3 AND e.exit_code=0 AND e.id<?4 \
             AND (?5 IS NULL OR e.id=?5) \
             ORDER BY e.id DESC LIMIT 1",
            params![project_id, failed.command_key, failed.cwd_key, failed.id, baseline_id],
            decode_stored,
        ).optional()?;
        Ok(row)
    }

    pub fn timeline(&self, project_id: &str, limit: usize) -> Result<Vec<StoredExecution>> {
        let mut executions = Vec::new();
        self.visit_timeline(project_id, Some(limit), |execution| {
            executions.push(execution);
            Ok(true)
        })?;
        Ok(executions)
    }

    pub(crate) fn visit_timeline(
        &self,
        project_id: &str,
        limit: Option<usize>,
        mut visit: impl FnMut(StoredExecution) -> Result<bool>,
    ) -> Result<()> {
        let mut statement = self.conn.prepare(
            "SELECT e.id,e.snapshot_id,e.command_key,e.command_label,e.cwd_key,e.started_at,e.duration_ms,e.exit_code, \
             s.captured_at,s.payload,e.annotation FROM executions e JOIN snapshots s ON s.id=e.snapshot_id \
             WHERE e.project_id=?1 ORDER BY e.id DESC LIMIT ?2",
        )?;
        let rows = statement.query_map(
            params![project_id, limit.map_or(-1, |limit| limit as i64)],
            decode_stored,
        )?;
        for row in rows {
            if !visit(row?)? {
                break;
            }
        }
        Ok(())
    }

    pub(crate) fn timeline_date(&self, date: &str) -> Result<i64> {
        let epoch = self.conn.query_row(
            "SELECT CASE WHEN length(?1) = 10 AND date(?1, '+0 days') = ?1 THEN unixepoch(?1) END",
            [date],
            |row| row.get::<_, Option<i64>>(0),
        )?;
        epoch.ok_or_else(|| {
            WhyChangedError::Message("expected a valid UTC date in YYYY-MM-DD format".into())
        })
    }

    pub fn execution_by_id(&self, project_id: &str, id: i64) -> Result<Option<StoredExecution>> {
        let row = self.conn.query_row(
            "SELECT e.id,e.snapshot_id,e.command_key,e.command_label,e.cwd_key,e.started_at,e.duration_ms,e.exit_code, \
             s.captured_at,s.payload,e.annotation FROM executions e JOIN snapshots s ON s.id=e.snapshot_id \
             WHERE e.project_id=?1 AND e.id=?2",
            params![project_id, id],
            decode_stored,
        ).optional()?;
        Ok(row)
    }

    pub(crate) fn set_annotation(
        &self,
        project_id: &str,
        id: i64,
        annotation: Option<&str>,
    ) -> Result<bool> {
        let updated = self.conn.execute(
            "UPDATE executions SET annotation=?3 WHERE project_id=?1 AND id=?2",
            params![project_id, id, annotation],
        )?;
        Ok(updated != 0)
    }

    pub(crate) fn executions_for_comparison(
        &self,
        before_id: i64,
        after_id: i64,
    ) -> Result<Vec<StoredExecution>> {
        let mut statement = self.conn.prepare(
            "SELECT e.id,e.snapshot_id,e.command_key,e.command_label,e.cwd_key,e.started_at,e.duration_ms,e.exit_code, \
             s.captured_at,s.payload,e.annotation FROM executions e JOIN snapshots s ON s.id=e.snapshot_id \
             WHERE e.id IN (?1, ?2)",
        )?;
        let rows = statement.query_map(params![before_id, after_id], decode_stored)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn check(&self) -> Result<()> {
        self.conn.query_row("SELECT 1", [], |_| Ok(()))?;
        let integrity: String = self
            .conn
            .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
        if integrity != "ok" {
            return Err(WhyChangedError::Message(
                "local database integrity check failed".into(),
            ));
        }
        let _: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;
        Ok(())
    }
}

fn configure_wal(conn: &Connection) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let mode: String = match conn.pragma_query_value(None, "journal_mode", |row| row.get(0)) {
            Ok(mode) => mode,
            Err(rusqlite::Error::SqliteFailure(error, _))
                if matches!(
                    error.code,
                    ErrorCode::DatabaseBusy
                        | ErrorCode::DatabaseLocked
                        | ErrorCode::FileLockingProtocolFailed
                ) && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(error) => return Err(error.into()),
        };
        if mode.eq_ignore_ascii_case("wal") {
            return Ok(());
        }
        match conn.pragma_update(None, "journal_mode", "WAL") {
            Ok(()) => return Ok(()),
            Err(rusqlite::Error::SqliteFailure(error, _))
                if matches!(
                    error.code,
                    ErrorCode::DatabaseBusy
                        | ErrorCode::DatabaseLocked
                        | ErrorCode::FileLockingProtocolFailed
                ) && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn decode_stored(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredExecution> {
    let execution = ExecutionRecord {
        id: row.get(0)?,
        snapshot_id: row.get(1)?,
        command_key: row.get(2)?,
        command_label: row.get(3)?,
        cwd_key: row.get(4)?,
        started_at: row.get(5)?,
        duration_ms: decode_duration_ms(row, 6)?,
        exit_code: row.get(7)?,
    };
    let captured_at: i64 = row.get(8)?;
    let payload: String = row.get(9)?;
    let state = serde_json::from_str(&payload).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(9, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(StoredExecution {
        snapshot: StoredSnapshot {
            id: execution.snapshot_id,
            captured_at,
            state,
        },
        execution,
        annotation: row.get(10)?,
    })
}

fn encode_duration_ms(duration_ms: u64) -> rusqlite::Result<i64> {
    i64::try_from(duration_ms)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(Box::new(error)))
}

fn decode_duration_ms(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<u64> {
    let duration_ms: i64 = row.get(column)?;
    u64::try_from(duration_ms).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Integer,
            Box::new(error),
        )
    })
}

fn capture_generation(conn: &Connection, project: &Project) -> Result<i64> {
    Ok(conn
        .query_row(
            "SELECT generation FROM forgotten_projects WHERE project_id=?1",
            [&project.id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_default())
}

fn check_generation(
    conn: &Connection,
    project: &Project,
    generation: i64,
    automatic: bool,
) -> Result<()> {
    if capture_generation(conn, project)? != generation
        || (automatic && !crate::project::automatic_enabled(&project.root))
    {
        return Err(WhyChangedError::Message(
            "recording invalidated by project cleanup or disabled tracking".into(),
        ));
    }
    Ok(())
}

fn schema_version(conn: &Connection) -> Result<i64> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > SCHEMA_VERSION {
        return Err(WhyChangedError::Message(format!(
            "database schema version {version} is newer than this WhyChanged build supports ({SCHEMA_VERSION})"
        )));
    }
    Ok(version)
}

fn migrate(conn: &Connection) -> Result<()> {
    let version = schema_version(conn)?;
    if version == SCHEMA_VERSION {
        return Ok(());
    }
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let version = schema_version(&tx)?;
    if version == 0 {
        tx.execute_batch(
            "CREATE TABLE projects (
                project_id TEXT PRIMARY KEY,
                root_path TEXT NOT NULL,
                created_at INTEGER NOT NULL
             );
             CREATE TABLE snapshots (
                id INTEGER PRIMARY KEY,
                project_id TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
                content_fingerprint TEXT NOT NULL,
                payload TEXT NOT NULL,
                captured_at INTEGER NOT NULL,
                UNIQUE(project_id, content_fingerprint)
             );
             CREATE TABLE executions (
                id INTEGER PRIMARY KEY,
                project_id TEXT NOT NULL REFERENCES projects(project_id) ON DELETE CASCADE,
                snapshot_id INTEGER NOT NULL REFERENCES snapshots(id) ON DELETE RESTRICT,
                command_key TEXT NOT NULL,
                command_label TEXT NOT NULL,
                cwd_key TEXT NOT NULL,
                started_at INTEGER NOT NULL,
                duration_ms INTEGER NOT NULL,
                exit_code INTEGER
             );
             CREATE INDEX executions_project_time ON executions(project_id, id DESC);
             CREATE INDEX executions_baseline ON executions(project_id, command_key, cwd_key, exit_code, id DESC);
             CREATE INDEX executions_snapshot ON executions(snapshot_id);
             CREATE INDEX snapshots_project ON snapshots(project_id);",
        )?;
    } else if version == 1 {
        tx.execute_batch("CREATE INDEX executions_snapshot ON executions(snapshot_id);")?;
    }
    if version < 3 {
        tx.execute_batch(
            "CREATE TABLE retention_cleanup (
                id INTEGER PRIMARY KEY CHECK (id=1),
                completed_at INTEGER NOT NULL,
                age INTEGER NOT NULL,
                project_limit INTEGER NOT NULL,
                total_limit INTEGER NOT NULL
             );
             PRAGMA user_version=3;",
        )?;
    }
    if version < 4 {
        tx.execute_batch(
            "ALTER TABLE executions ADD COLUMN annotation TEXT;
             PRAGMA user_version=4;",
        )?;
    }
    if version < 5 {
        tx.execute_batch(
            "ALTER TABLE executions ADD COLUMN shell_pending_id TEXT;
             CREATE UNIQUE INDEX executions_shell_pending ON executions(shell_pending_id) WHERE shell_pending_id IS NOT NULL;
             PRAGMA user_version=5;",
        )?;
    }
    if version < 6 {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS forgotten_projects (project_id TEXT PRIMARY KEY, generation INTEGER NOT NULL);
             PRAGMA user_version=6;"
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn prune(tx: &rusqlite::Transaction<'_>, project_id: &str, sweep_orphans: bool) -> Result<()> {
    let limits = RetentionLimits::configured();
    prune_with_limits_and_sweep(
        tx,
        project_id,
        limits.max_executions,
        limits.cutoff(now_epoch_seconds()),
        limits.max_total_executions,
        sweep_orphans,
    )
}

#[cfg(test)]
fn prune_with_limits(
    tx: &rusqlite::Transaction<'_>,
    project_id: &str,
    max_executions: i64,
    cutoff: i64,
    max_total_executions: i64,
) -> Result<()> {
    prune_with_limits_and_sweep(
        tx,
        project_id,
        max_executions,
        cutoff,
        max_total_executions,
        true,
    )
}

fn prune_with_limits_and_sweep(
    tx: &rusqlite::Transaction<'_>,
    project_id: &str,
    max_executions: i64,
    cutoff: i64,
    max_total_executions: i64,
    sweep_orphans: bool,
) -> Result<()> {
    let age = tx.execute(
        "DELETE FROM executions WHERE started_at<?1",
        params![cutoff],
    )?;
    let project_limit = tx.execute(
        "DELETE FROM executions WHERE project_id=?1 AND id NOT IN \
         (SELECT id FROM executions WHERE project_id=?1 ORDER BY id DESC LIMIT ?2)",
        params![project_id, max_executions],
    )?;
    let total_limit = tx.execute(
        "DELETE FROM executions WHERE id NOT IN \
         (SELECT id FROM executions ORDER BY id DESC LIMIT ?1)",
        params![max_total_executions],
    )?;
    let removed = age + project_limit + total_limit;
    if sweep_orphans || removed > 0 {
        tx.execute(
            "DELETE FROM snapshots WHERE NOT EXISTS \
             (SELECT 1 FROM executions WHERE executions.snapshot_id=snapshots.id)",
            [],
        )?;
        tx.execute(
            "DELETE FROM projects WHERE NOT EXISTS \
             (SELECT 1 FROM executions WHERE executions.project_id=projects.project_id)",
            [],
        )?;
    }
    if removed > 0 {
        tx.execute(
            "INSERT OR REPLACE INTO retention_cleanup (id, completed_at, age, project_limit, total_limit)
             VALUES (1, ?1, ?2, ?3, ?4)",
            params![
                now_epoch_seconds(),
                age as i64,
                project_limit as i64,
                total_limit as i64
            ],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {

    fn open_fixture(dir: &Path) -> Result<Storage> {
        Storage::open_with_key(dir, Some([42; 32]))
    }

    use super::*;

    fn duration_fixture() -> (tempfile::TempDir, Storage, Project, SnapshotState) {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::project::initialize(dir.path()).unwrap();
        let state = SnapshotState {
            os: "test".into(),
            architecture: "test".into(),
            project_root: project.root.display().to_string(),
            working_directory: String::new(),
            runtimes: Default::default(),
            runtime_diagnostics: Default::default(),
            environment: Default::default(),
            path: None,
            files: Default::default(),
            git: None,
        };
        let storage = open_fixture(dir.path()).unwrap();
        (dir, storage, project, state)
    }

    #[test]
    fn forget_rejects_in_flight_captures_on_other_connections() {
        let (dir, mut recorder, project, state) = duration_fixture();
        let generation = recorder.capture_generation(&project).unwrap();
        crate::project::set_automatic(&project.root, true).unwrap();
        let mut cleaner = open_fixture(dir.path()).unwrap();
        cleaner.forget_project(&project).unwrap();
        crate::project::initialize(&project.root).unwrap();
        crate::project::set_automatic(&project.root, true).unwrap();
        let execution = || NewExecution {
            command_key: "key",
            command_label: "label",
            cwd_key: "cwd",
            state: &state,
            duration_ms: 0,
            exit_code: Some(0),
            started_at: now_epoch_seconds(),
        };
        for pending in [None, Some("test-shell-capture")] {
            assert!(
                recorder
                    .save_captured_execution(&project, execution(), pending, generation)
                    .is_err()
            );
        }
        assert!(recorder.history_projects().unwrap().is_empty());
        assert!(
            recorder
                .with_capture_generation(&project, generation, || -> Result<()> {
                    panic!("stale capture published")
                })
                .is_err()
        );
        let fresh = recorder.capture_generation(&project).unwrap();
        recorder
            .save_captured_execution(&project, execution(), None, fresh)
            .unwrap();
        assert_eq!(recorder.history_projects().unwrap().len(), 1);
    }

    #[test]
    fn browsing_neither_creates_nor_migrates_history() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("whychanged.sqlite3");
        assert!(Storage::browse(dir.path()).unwrap().is_none());
        assert!(!path.exists());
        for version in [3, SCHEMA_VERSION + 1] {
            Connection::open(&path)
                .unwrap()
                .pragma_update(None, "user_version", version)
                .unwrap();
            let before = std::fs::read(&path).unwrap();
            assert!(Storage::browse(dir.path()).is_err());
            assert_eq!(std::fs::read(&path).unwrap(), before);
        }
    }

    #[test]
    fn browser_reads_cli_records_without_a_key_and_rejects_writes() {
        let (dir, mut writer, project, state) = duration_fixture();
        writer
            .save_execution(
                &project,
                NewExecution {
                    command_key: "key",
                    command_label: "cargo",
                    cwd_key: "cwd",
                    state: &state,
                    duration_ms: 42,
                    exit_code: Some(9),
                    started_at: now_epoch_seconds(),
                },
            )
            .unwrap();
        let reader = Storage::browse(dir.path()).unwrap().unwrap();
        assert!(reader.key.is_none());
        assert!(reader.conn.is_readonly(rusqlite::MAIN_DB).unwrap());
        let projects = reader.history_projects().unwrap();
        assert_eq!(projects[0].0, project.id);
        let rows = reader.history_rows(&project.id).unwrap();
        assert_eq!(rows[0].command, "cargo");
        assert_eq!(rows[0].exit, Some(9));
        assert!(
            reader
                .set_annotation(&project.id, rows[0].id, Some("forbidden"))
                .is_err()
        );
        assert!(
            writer
                .execution_by_id(&project.id, rows[0].id)
                .unwrap()
                .unwrap()
                .annotation
                .is_none()
        );
    }

    #[test]
    fn sqlite_temporary_tables_stay_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let storage = open_fixture(dir.path()).unwrap();
        storage.conn.execute_batch(
            "CREATE TEMP TABLE temp_fixture(value BLOB); INSERT INTO temp_fixture VALUES (zeroblob(2000000));",
        ).unwrap();
        let temp_file: String = storage
            .conn
            .query_row(
                "SELECT file FROM pragma_database_list WHERE name='temp'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let temp_store: i64 = storage
            .conn
            .pragma_query_value(None, "temp_store", |row| row.get(0))
            .unwrap();
        assert_eq!(temp_store, 2);
        assert!(temp_file.is_empty());
    }

    #[test]
    fn schema_is_versioned_and_round_trips_runs() {
        let dir = tempfile::tempdir().unwrap();
        let mut storage = open_fixture(dir.path()).unwrap();
        assert_eq!(
            storage
                .conn
                .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            SCHEMA_VERSION
        );
        let project = crate::project::initialize(dir.path()).unwrap();
        let state = SnapshotState {
            os: "test".into(),
            architecture: "test".into(),
            project_root: project.root.display().to_string(),
            working_directory: String::new(),
            runtimes: Default::default(),
            runtime_diagnostics: Default::default(),
            environment: Default::default(),
            path: None,
            files: Default::default(),
            git: None,
        };
        let now = now_epoch_seconds();
        let id = storage
            .save_execution(
                &project,
                NewExecution {
                    command_key: "cmd",
                    command_label: "cargo",
                    cwd_key: "cwd",
                    state: &state,
                    duration_ms: 2,
                    exit_code: Some(0),
                    started_at: now,
                },
            )
            .unwrap();
        let latest = storage.latest(&project.id, Some("cwd")).unwrap().unwrap();
        assert_eq!(latest.execution.id, id);
        assert_eq!(latest.snapshot.state, state);
        assert!(latest.execution.succeeded());

        drop(storage);
        let reopened = open_fixture(dir.path()).unwrap();
        let persisted = reopened.latest(&project.id, Some("cwd")).unwrap().unwrap();
        assert_eq!(persisted.execution.id, id);
        assert_eq!(persisted.snapshot.state, state);
        assert!(persisted.execution.succeeded());
    }

    #[test]
    fn duration_ms_round_trips_zero_normal_and_maximum_sqlite_integer_values() {
        let (_dir, mut storage, project, state) = duration_fixture();
        let now = now_epoch_seconds();

        for (index, duration_ms) in [0, 42, i64::MAX as u64].into_iter().enumerate() {
            storage
                .save_execution(
                    &project,
                    NewExecution {
                        command_key: &format!("duration-{index}"),
                        command_label: "cmd",
                        cwd_key: "cwd",
                        state: &state,
                        duration_ms,
                        exit_code: Some(0),
                        started_at: now + index as i64,
                    },
                )
                .unwrap();
        }

        let durations = storage
            .timeline(&project.id, 3)
            .unwrap()
            .into_iter()
            .map(|stored| stored.execution.duration_ms)
            .collect::<Vec<_>>();
        assert_eq!(durations, [i64::MAX as u64, 42, 0]);
    }

    #[test]
    fn duration_ms_overflow_is_rejected_before_writing() {
        let (_dir, mut storage, project, state) = duration_fixture();
        let error = storage
            .save_execution(
                &project,
                NewExecution {
                    command_key: "overflow",
                    command_label: "cmd",
                    cwd_key: "cwd",
                    state: &state,
                    duration_ms: u64::MAX,
                    exit_code: Some(0),
                    started_at: now_epoch_seconds(),
                },
            )
            .unwrap_err();

        assert!(matches!(
            error,
            WhyChangedError::Database(rusqlite::Error::ToSqlConversionFailure(_))
        ));
        assert_eq!(storage.timeline(&project.id, 1).unwrap().len(), 0);
        let project_count: i64 = storage
            .conn
            .query_row("SELECT COUNT(*) FROM projects", [], |row| row.get(0))
            .unwrap();
        assert_eq!(project_count, 0);
    }

    #[test]
    fn negative_database_duration_is_rejected_during_decode() {
        let (_dir, mut storage, project, state) = duration_fixture();
        let id = storage
            .save_execution(
                &project,
                NewExecution {
                    command_key: "negative",
                    command_label: "cmd",
                    cwd_key: "cwd",
                    state: &state,
                    duration_ms: 12,
                    exit_code: Some(0),
                    started_at: now_epoch_seconds(),
                },
            )
            .unwrap();
        storage
            .conn
            .execute(
                "UPDATE executions SET duration_ms=-1 WHERE id=?1",
                params![id],
            )
            .unwrap();

        let error = storage.latest(&project.id, Some("cwd")).unwrap_err();
        assert!(matches!(
            error,
            WhyChangedError::Database(rusqlite::Error::FromSqlConversionFailure(
                6,
                rusqlite::types::Type::Integer,
                _
            ))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn database_is_private_when_created() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        open_fixture(dir.path()).unwrap();
        assert_eq!(
            std::fs::metadata(dir.path().join("whychanged.sqlite3"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }

    #[test]
    fn identical_snapshots_are_deduplicated_and_failure_baseline_is_same_command_and_directory() {
        let dir = tempfile::tempdir().unwrap();
        let mut storage = open_fixture(dir.path()).unwrap();
        let project = crate::project::initialize(dir.path()).unwrap();
        let state = SnapshotState {
            os: "test".into(),
            architecture: "test".into(),
            project_root: project.root.display().to_string(),
            working_directory: String::new(),
            runtimes: Default::default(),
            runtime_diagnostics: Default::default(),
            environment: Default::default(),
            path: None,
            files: Default::default(),
            git: None,
        };
        let now = now_epoch_seconds();
        let first = storage
            .save_execution(
                &project,
                NewExecution {
                    command_key: "same",
                    command_label: "cargo",
                    cwd_key: "a",
                    state: &state,
                    duration_ms: 1,
                    exit_code: Some(0),
                    started_at: now,
                },
            )
            .unwrap();
        let latest_success_id = storage
            .save_execution(
                &project,
                NewExecution {
                    command_key: "same",
                    command_label: "cargo",
                    cwd_key: "a",
                    state: &state,
                    duration_ms: 1,
                    exit_code: Some(0),
                    started_at: now + 1,
                },
            )
            .unwrap();
        storage
            .save_execution(
                &project,
                NewExecution {
                    command_key: "other",
                    command_label: "npm",
                    cwd_key: "a",
                    state: &state,
                    duration_ms: 1,
                    exit_code: Some(0),
                    started_at: now + 2,
                },
            )
            .unwrap();
        let failed_id = storage
            .save_execution(
                &project,
                NewExecution {
                    command_key: "same",
                    command_label: "cargo",
                    cwd_key: "a",
                    state: &state,
                    duration_ms: 1,
                    exit_code: Some(1),
                    started_at: now + 3,
                },
            )
            .unwrap();
        storage
            .save_execution(
                &project,
                NewExecution {
                    command_key: "same",
                    command_label: "cargo",
                    cwd_key: "b",
                    state: &state,
                    duration_ms: 1,
                    exit_code: Some(0),
                    started_at: now + 4,
                },
            )
            .unwrap();
        assert_eq!(
            storage
                .conn
                .query_row("SELECT COUNT(*) FROM snapshots", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
        let failed = storage.latest(&project.id, Some("a")).unwrap().unwrap();
        assert_eq!(failed.execution.id, failed_id);
        let baseline = storage
            .baseline_for(&failed.execution, &project.id)
            .unwrap()
            .unwrap();
        assert_ne!(baseline.execution.id, first);
        assert_eq!(baseline.execution.id, latest_success_id);
    }

    #[test]
    fn rejects_newer_schema_versions() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join("whychanged.sqlite3")).unwrap();
        db.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        drop(db);
        let error = match open_fixture(dir.path()) {
            Ok(_) => panic!("newer schema should have been rejected"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("newer"));
    }

    #[test]
    fn schema_version_one_migrates_snapshot_reference_index() {
        let dir = tempfile::tempdir().unwrap();
        let db = Connection::open(dir.path().join("whychanged.sqlite3")).unwrap();
        db.execute_batch(
            "CREATE TABLE executions(snapshot_id INTEGER NOT NULL);
             PRAGMA user_version=1;",
        )
        .unwrap();
        drop(db);

        let storage = open_fixture(dir.path()).unwrap();
        assert_eq!(
            storage
                .conn
                .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
                .unwrap(),
            SCHEMA_VERSION
        );
        let has_index: bool = storage
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' \
                 AND name='executions_snapshot')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(has_index);
    }

    #[test]
    fn retention_prunes_old_executions_and_unreferenced_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let mut storage = open_fixture(dir.path()).unwrap();
        let project = crate::project::initialize(dir.path()).unwrap();
        let state = SnapshotState {
            os: "test".into(),
            architecture: "test".into(),
            project_root: project.root.display().to_string(),
            working_directory: String::new(),
            runtimes: Default::default(),
            runtime_diagnostics: Default::default(),
            environment: Default::default(),
            path: None,
            files: Default::default(),
            git: None,
        };
        let now = now_epoch_seconds();
        for index in 1..=3 {
            storage
                .save_execution(
                    &project,
                    NewExecution {
                        command_key: &format!("command-{index}"),
                        command_label: "cmd",
                        cwd_key: "cwd",
                        state: &state,
                        duration_ms: 1,
                        exit_code: Some(0),
                        started_at: now + index,
                    },
                )
                .unwrap();
        }
        let tx = storage.conn.transaction().unwrap();
        prune_with_limits(&tx, &project.id, 2, 0, 50_000).unwrap();
        tx.commit().unwrap();
        assert_eq!(
            storage
                .conn
                .query_row("SELECT COUNT(*) FROM executions", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            2
        );
        assert_eq!(
            storage
                .conn
                .query_row("SELECT COUNT(*) FROM snapshots", [], |row| row
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }

    #[test]
    fn total_retention_bound_covers_multiple_projects() {
        let dir = tempfile::tempdir().unwrap();
        let mut storage = open_fixture(dir.path()).unwrap();
        let first_root = dir.path().join("first");
        let second_root = dir.path().join("second");
        std::fs::create_dir_all(&first_root).unwrap();
        std::fs::create_dir_all(&second_root).unwrap();
        let first = crate::project::initialize(&first_root).unwrap();
        let second = crate::project::initialize(&second_root).unwrap();
        let state = |project: &Project| SnapshotState {
            os: "test".into(),
            architecture: "test".into(),
            project_root: project.root.display().to_string(),
            working_directory: String::new(),
            runtimes: Default::default(),
            runtime_diagnostics: Default::default(),
            environment: Default::default(),
            path: None,
            files: Default::default(),
            git: None,
        };
        let first_state = state(&first);
        let second_state = state(&second);
        let now = now_epoch_seconds();
        for (project, state, command, at) in [
            (&first, &first_state, "one", now),
            (&second, &second_state, "two", now + 1),
            (&first, &first_state, "three", now + 2),
        ] {
            storage
                .save_execution(
                    project,
                    NewExecution {
                        command_key: command,
                        command_label: "cmd",
                        cwd_key: "cwd",
                        state,
                        duration_ms: 1,
                        exit_code: Some(0),
                        started_at: at,
                    },
                )
                .unwrap();
        }
        let tx = storage.conn.transaction().unwrap();
        prune_with_limits(&tx, &first.id, 1000, 0, 2).unwrap();
        tx.commit().unwrap();
        let count: i64 = storage
            .conn
            .query_row("SELECT COUNT(*) FROM executions", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 2);
        assert_eq!(storage.timeline(&first.id, 10).unwrap().len(), 1);
        assert_eq!(storage.timeline(&second.id, 10).unwrap().len(), 1);
    }

    #[test]
    fn global_retention_removes_orphan_snapshots_from_other_active_projects() {
        let dir = tempfile::tempdir().unwrap();
        let mut storage = open_fixture(dir.path()).unwrap();
        let first_root = dir.path().join("first");
        let second_root = dir.path().join("second");
        std::fs::create_dir_all(&first_root).unwrap();
        std::fs::create_dir_all(&second_root).unwrap();
        let first = crate::project::initialize(&first_root).unwrap();
        let second = crate::project::initialize(&second_root).unwrap();
        let state = |project: &Project, version: &str| {
            let mut files = std::collections::BTreeMap::new();
            files.insert("fixture".into(), version.into());
            SnapshotState {
                os: "test".into(),
                architecture: "test".into(),
                project_root: project.root.display().to_string(),
                working_directory: String::new(),
                runtimes: Default::default(),
                runtime_diagnostics: Default::default(),
                environment: Default::default(),
                path: None,
                files,
                git: None,
            }
        };
        let old_other = state(&second, "old");
        let live_other = state(&second, "live");
        let current = state(&first, "current");
        let now = now_epoch_seconds();
        for (project, snapshot, command, at) in [
            (&second, &old_other, "other-old", now),
            (&second, &live_other, "other-live", now + 1),
            (&first, &current, "current", now + 2),
        ] {
            storage
                .save_execution(
                    project,
                    NewExecution {
                        command_key: command,
                        command_label: "cmd",
                        cwd_key: "cwd",
                        state: snapshot,
                        duration_ms: 1,
                        exit_code: Some(0),
                        started_at: at,
                    },
                )
                .unwrap();
        }

        let tx = storage.conn.transaction().unwrap();
        prune_with_limits(&tx, &first.id, 1000, 0, 2).unwrap();
        tx.commit().unwrap();

        let snapshot_count: i64 = storage
            .conn
            .query_row("SELECT COUNT(*) FROM snapshots", [], |row| row.get(0))
            .unwrap();
        assert_eq!(snapshot_count, 2);
        assert_eq!(storage.timeline(&second.id, 10).unwrap().len(), 1);
    }

    #[test]
    fn concurrent_connections_can_record_same_project() {
        let dir = tempfile::tempdir().unwrap();
        let project = crate::project::initialize(dir.path()).unwrap();
        let state = SnapshotState {
            os: "test".into(),
            architecture: "test".into(),
            project_root: project.root.display().to_string(),
            working_directory: String::new(),
            runtimes: Default::default(),
            runtime_diagnostics: Default::default(),
            environment: Default::default(),
            path: None,
            files: Default::default(),
            git: None,
        };
        let now = now_epoch_seconds();
        let handles = (0..6)
            .map(|index| {
                let dir = dir.path().to_path_buf();
                let project = project.clone();
                let state = state.clone();
                std::thread::spawn(move || {
                    let mut storage = open_fixture(&dir).unwrap();
                    storage
                        .save_execution(
                            &project,
                            NewExecution {
                                command_key: &format!("cmd-{index}"),
                                command_label: "cmd",
                                cwd_key: "cwd",
                                state: &state,
                                duration_ms: 1,
                                exit_code: Some(0),
                                started_at: now + index,
                            },
                        )
                        .unwrap()
                })
            })
            .collect::<Vec<_>>();
        for handle in handles {
            handle.join().unwrap();
        }
        let base = open_fixture(dir.path()).unwrap();
        assert_eq!(base.timeline(&project.id, 20).unwrap().len(), 6);
    }

    #[test]
    fn duplicate_shell_execution_does_not_leave_orphan_snapshot() {
        let (_dir, mut storage, project, mut state) = duration_fixture();
        let now = now_epoch_seconds();
        let first_id = storage
            .save_shell_execution(
                &project,
                NewExecution {
                    command_key: "cmd",
                    command_label: "cargo",
                    cwd_key: "cwd",
                    state: &state,
                    duration_ms: 1,
                    exit_code: Some(0),
                    started_at: now,
                },
                "pending-dup",
            )
            .unwrap();
        state.files.insert("Cargo.toml".into(), "changed".into());
        let duplicate_id = storage
            .save_shell_execution(
                &project,
                NewExecution {
                    command_key: "cmd",
                    command_label: "cargo",
                    cwd_key: "cwd",
                    state: &state,
                    duration_ms: 2,
                    exit_code: Some(0),
                    started_at: now + 1,
                },
                "pending-dup",
            )
            .unwrap();
        assert_eq!(duplicate_id, first_id);
        let snapshot_count: i64 = storage
            .conn
            .query_row("SELECT COUNT(*) FROM snapshots", [], |row| row.get(0))
            .unwrap();
        assert_eq!(snapshot_count, 1);
    }

    #[test]
    fn first_save_sweeps_preexisting_orphan_project_and_snapshot() {
        let (_dir, mut storage, project, state) = duration_fixture();
        let now = now_epoch_seconds();
        storage
            .conn
            .execute(
                "INSERT INTO projects(project_id, root_path, created_at) VALUES ('orphan-project', '/orphan', ?1)",
                params![now],
            )
            .unwrap();
        storage
            .conn
            .execute(
                "INSERT INTO snapshots(project_id, content_fingerprint, payload, captured_at) VALUES ('orphan-project', 'orphan-fp', '{}', ?1)",
                params![now],
            )
            .unwrap();

        storage
            .save_execution(
                &project,
                NewExecution {
                    command_key: "cmd",
                    command_label: "cargo",
                    cwd_key: "cwd",
                    state: &state,
                    duration_ms: 1,
                    exit_code: Some(0),
                    started_at: now,
                },
            )
            .unwrap();

        let projects = storage.history_projects().unwrap();
        assert_eq!(projects.len(), 1);
        assert_eq!(projects[0].0, project.id);
        let snapshot_count: i64 = storage
            .conn
            .query_row("SELECT COUNT(*) FROM snapshots", [], |row| row.get(0))
            .unwrap();
        assert_eq!(snapshot_count, 1);
    }
}
