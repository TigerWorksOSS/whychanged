#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};
use whychanged::{comparison, platform, snapshot::SnapshotState, storage::SCHEMA_VERSION};

type Reply = Result<Value, String>;

fn read(path: &Path, project: Option<i64>, run: Option<i64>, before: Option<i64>) -> Reply {
    let location = path.to_string_lossy();
    if matches!(path.try_exists(), Ok(false)) {
        return Ok(json!({"location":location,"projects":[],"runs":[],"missing":true}));
    }
    // macOS commonly aliases /var and /tmp. Resolve only the directory.
    let resolved = path
        .parent()
        .and_then(|p| p.canonicalize().ok())
        .and_then(|p| path.file_name().map(|name| p.join(name)))
        .ok_or("Cannot resolve the history directory.")?;
    let db = Connection::open_with_flags(
        resolved,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| "Cannot open local history. Check file permissions.")?;
    let unavailable = "History is busy or unreadable. Try refreshing.";
    db.busy_timeout(Duration::from_millis(750))
        .map_err(|_| unavailable)?;
    db.execute_batch(
        "PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY; BEGIN",
    )
    .map_err(|_| unavailable)?;
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|_| unavailable)?;
    if version != SCHEMA_VERSION {
        return Err(format!(
            "History schema {version} is unsupported. Expected {SCHEMA_VERSION}. Check your CLI version."
        ));
    }
    if let Some(id) = run {
        let snapshot = |id| -> Result<SnapshotState, String> {
            let payload: String = db
                .query_row(
                    "SELECT s.payload FROM snapshots s
                 JOIN executions e ON s.id=e.snapshot_id AND e.project_id=s.project_id
                 JOIN projects p ON p.project_id=e.project_id
                 WHERE e.id=?1 AND p.rowid=?2 AND length(cast(s.payload as blob))<=16777216",
                    (id, project),
                    |r| r.get(0),
                )
                .map_err(|_| "Snapshot unavailable or too large. Refresh history.")?;
            serde_json::from_str(&payload).map_err(|_| "Cannot decode the stored snapshot.".into())
        };
        let after = snapshot(id)?;
        let mut result = json!({"after":summary(&after)});
        if let Some(b) = before {
            let old = snapshot(b)?;
            let mut changes = comparison::compare(&old, &after);
            // Exclude PATH directories and executable paths from change details.
            for c in &mut changes {
                c.details = None;
            }
            result["before"] = summary(&old);
            result["changes"] = json!(changes);
            result["partial"] = json!(
                comparison::git_content_coverage_incomplete(&old, &after)
                    || comparison::environment_fingerprint_formats_differ(&old, &after)
            );
        }
        return Ok(result);
    }
    let mut stmt = db
        .prepare(
            "SELECT p.rowid, p.root_path, count(e.id) FROM projects p
         LEFT JOIN executions e ON p.project_id=e.project_id
         GROUP BY p.rowid ORDER BY max(e.id) DESC,p.root_path",
        )
        .map_err(|_| unavailable)?;
    let projects = stmt
        .query_map([], |r| {
            Ok(json!({
                "id":r.get::<_,i64>(0)?,
                "path":r.get::<_,String>(1)?,
                "count":r.get::<_,i64>(2)?
            }))
        })
        .and_then(|rows| rows.collect::<Result<Vec<_>, _>>())
        .map_err(|_| unavailable)?;
    let selected = project
        .filter(|id| projects.iter().any(|p| p["id"] == *id))
        .or_else(|| projects.first()?.get("id")?.as_i64());
    let mut stmt = db
        .prepare(
            "SELECT e.id,e.command_label,e.started_at,e.duration_ms,e.exit_code,
            (SELECT b.id FROM executions b WHERE b.project_id=e.project_id
             AND b.command_key=e.command_key AND b.cwd_key=e.cwd_key
             AND b.exit_code=0 AND b.id<e.id ORDER BY b.id DESC LIMIT 1)
         FROM executions e JOIN projects p ON p.project_id=e.project_id
         WHERE p.rowid=?1 ORDER BY e.id DESC LIMIT 10000",
        )
        .map_err(|_| unavailable)?;
    let runs = stmt
        .query_map([selected], |r| {
            Ok(json!({
                "id":r.get::<_,i64>(0)?,
                "label":r.get::<_,String>(1)?,
                "time":r.get::<_,i64>(2)?,
                "duration":r.get::<_,i64>(3)?,
                "exit":r.get::<_,Option<i32>>(4)?,
                "baseline":r.get::<_,Option<i64>>(5)?
            }))
        })
        .and_then(|rows| rows.collect::<Result<Vec<_>, _>>())
        .map_err(|_| unavailable)?;
    Ok(
        json!({"location":location,"projects":projects,"selected":selected,"runs":runs,"schema":version}),
    )
}

fn summary(s: &SnapshotState) -> Value {
    let runtimes = s
        .runtimes
        .iter()
        .map(|(k, v)| (k, v.version.chars().take(256).collect::<String>()))
        .collect::<std::collections::BTreeMap<_, _>>();
    json!({
        "platform":format!("{} · {}",s.os,s.architecture),
        "directory":s.working_directory,
        "environment":s.environment.keys().collect::<Vec<_>>(),
        "files":s.files.keys().collect::<Vec<_>>(),
        "runtimes":runtimes,
        "diagnostics":s.runtime_diagnostics,
        "git":s.git.as_ref().map(|g|json!({
            "branch":g.branch,"commit":g.commit,"clean":g.clean
        }))
    })
}

#[tauri::command]
async fn history(project: Option<i64>, run: Option<i64>, before: Option<i64>) -> Reply {
    tauri::async_runtime::spawn_blocking(move || {
        let path = platform::data_dir()
            .map_err(|_| "Local data directory unavailable.")?
            .join("whychanged.sqlite3");
        read(&path, project, run, before)
    })
    .await
    .map_err(|_| "History reader interrupted.")?
}
fn main() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![history])
        .run(tauri::generate_context!())
        .expect("Unable to start WhyChanged");
}

#[cfg(test)]
mod tests;
