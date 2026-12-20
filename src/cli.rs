use std::{ffi::OsString, path::PathBuf};

use clap::{Parser, Subcommand};
use serde::Serialize;

use crate::{
    Result,
    comparison::{self, Change},
    diagnostics, execution, platform, privacy, project, snapshot,
    storage::{Storage, StoredExecution},
};

#[derive(Debug, Parser)]
#[command(
    name = "whychanged",
    version,
    about = "It worked yesterday. What changed?",
    after_help = "Examples:\n  whychanged init\n  whychanged run -- cargo test\n  whychanged run -- npm run build\n  whychanged diff --json"
)]
pub struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Initialize project tracking.
    Init,
    /// Run and record a command without capturing its output.
    Run {
        #[arg(trailing_var_arg = true, required = true)]
        command: Vec<OsString>,
    },
    /// Show tracking and the latest execution status.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Compare the latest failed execution to its most recent successful baseline.
    Diff {
        #[arg(long)]
        json: bool,
    },
    /// Show recent tracked executions for this project.
    Timeline {
        #[arg(long)]
        json: bool,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Check installation, storage, project initialization, and relevant runtimes.
    Doctor {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Serialize)]
struct StatusReport {
    project_id: String,
    project_root: String,
    current_directory: String,
    latest: Option<StoredExecution>,
    successful_baseline_available: bool,
}

#[derive(Serialize)]
struct DiffReport {
    latest: Option<StoredExecution>,
    baseline: Option<StoredExecution>,
    changes: Vec<Change>,
}

#[derive(Serialize)]
struct TimelineItem {
    execution: StoredExecution,
    changes_from_successful_baseline: Vec<Change>,
}

#[derive(Serialize)]
struct DoctorReport {
    storage: String,
    storage_directory: PathBuf,
    project_initialized: bool,
    project_root: Option<String>,
    relevant_runtimes: std::collections::BTreeMap<String, snapshot::Runtime>,
}

pub fn dispatch(cli: Cli) -> Result<i32> {
    match cli.command {
        Commands::Init => init(),
        Commands::Run { command } => Ok(execution::run_tracked(command)),
        Commands::Status { json } => status(json),
        Commands::Diff { json } => diff(json),
        Commands::Timeline { json, limit } => timeline(json, limit.clamp(1, 100)),
        Commands::Doctor { json } => doctor(json),
    }
}

fn init() -> Result<i32> {
    let cwd = std::env::current_dir()?;
    let project = project::initialize(&cwd)?;
    let storage = Storage::open_default()?;
    storage.register_project(&project)?;
    println!(
        "Initialized WhyChanged for {}",
        diagnostics::shorten(&project.root.display().to_string(), 72)
    );
    println!("Run commands with `whychanged run -- <command> [args...]`.");
    Ok(0)
}

fn current_project() -> Result<project::Project> {
    project::discover(&std::env::current_dir()?)
}

fn status(json: bool) -> Result<i32> {
    let project = current_project()?;
    let storage = Storage::open_default()?;
    let cwd_key = privacy::cwd_fingerprint(&storage.key, &project.relative_cwd);
    let latest = storage.latest(&project.id, Some(&cwd_key))?;
    let baseline = if let Some(latest) = &latest {
        if latest.execution.succeeded() {
            true
        } else {
            storage
                .baseline_for(&latest.execution, &project.id)?
                .is_some()
        }
    } else {
        false
    };
    let report = StatusReport {
        project_id: project.id,
        project_root: project.root.to_string_lossy().into_owned(),
        current_directory: project.relative_cwd.to_string_lossy().into_owned(),
        latest,
        successful_baseline_available: baseline,
    };
    if json {
        print_json(&report)?;
    } else {
        println!("WhyChanged status");
        println!(
            "Project: {}",
            diagnostics::shorten(&report.project_root, 72)
        );
        println!("Tracking: enabled");
        if let Some(latest) = &report.latest {
            println!(
                "Latest: {} ({}) — {} (exit {})",
                diagnostics::format_time(latest.execution.started_at),
                diagnostics::format_age(latest.execution.started_at, snapshot::now_epoch_seconds()),
                diagnostics::shorten(&latest.execution.command_label, 32),
                latest
                    .execution
                    .exit_code
                    .map_or_else(|| "signal".into(), |code| code.to_string())
            );
            println!(
                "Baseline: {}",
                if report.successful_baseline_available {
                    "available"
                } else {
                    "not available for latest command"
                }
            );
        } else {
            println!("Latest: no tracked executions yet");
        }
    }
    Ok(0)
}

fn diff(json: bool) -> Result<i32> {
    let project = current_project()?;
    let storage = Storage::open_default()?;
    let cwd_key = privacy::cwd_fingerprint(&storage.key, &project.relative_cwd);
    let latest = storage.latest(&project.id, Some(&cwd_key))?;
    let baseline = match &latest {
        Some(latest) if !latest.execution.succeeded() => {
            storage.baseline_for(&latest.execution, &project.id)?
        }
        _ => None,
    };
    let changes = match (&latest, &baseline) {
        (Some(latest), Some(baseline)) => {
            comparison::compare(&baseline.snapshot.state, &latest.snapshot.state)
        }
        _ => Vec::new(),
    };
    let report = DiffReport {
        latest,
        baseline,
        changes,
    };
    if json {
        print_json(&report)?;
    } else {
        println!("WhyChanged");
        match (&report.latest, &report.baseline) {
            (None, _) => println!("No tracked executions in this working directory."),
            (Some(latest), None) if latest.execution.succeeded() => {
                println!(
                    "Latest command succeeded: {}",
                    diagnostics::shorten(&latest.execution.command_label, 32)
                );
                println!(
                    "Run a tracked command that fails to compare it with a successful baseline."
                );
            }
            (Some(latest), None) => {
                println!(
                    "Latest command failed: {}",
                    diagnostics::shorten(&latest.execution.command_label, 32)
                );
                println!(
                    "No successful baseline exists for this command in this working directory."
                );
            }
            (Some(latest), Some(baseline)) => {
                println!(
                    "Command: {}",
                    diagnostics::shorten(&latest.execution.command_label, 32)
                );
                println!(
                    "Last successful run: {} ({})",
                    diagnostics::format_time(baseline.execution.started_at),
                    diagnostics::format_age(
                        baseline.execution.started_at,
                        snapshot::now_epoch_seconds()
                    )
                );
                println!(
                    "Latest run: failed (exit {})\n",
                    latest.execution.exit_code.unwrap_or(1)
                );
                diagnostics::print_changes(&report.changes);
            }
        }
    }
    Ok(0)
}

fn timeline(json: bool, limit: usize) -> Result<i32> {
    let project = current_project()?;
    let storage = Storage::open_default()?;
    let executions = storage.timeline(&project.id, limit)?;
    let mut items = Vec::with_capacity(executions.len());
    for execution in executions {
        let changes_from_successful_baseline = if execution.execution.succeeded() {
            Vec::new()
        } else {
            storage
                .baseline_for(&execution.execution, &project.id)?
                .map(|baseline| {
                    comparison::compare(&baseline.snapshot.state, &execution.snapshot.state)
                })
                .unwrap_or_default()
        };
        items.push(TimelineItem {
            execution,
            changes_from_successful_baseline,
        });
    }
    if json {
        print_json(&items)?;
    } else if items.is_empty() {
        println!("No tracked executions yet.");
    } else {
        println!("WhyChanged timeline");
        for item in items {
            diagnostics::print_execution(&item.execution);
            if !item.changes_from_successful_baseline.is_empty() {
                println!(
                    "  {} environment change{} from successful baseline",
                    item.changes_from_successful_baseline.len(),
                    if item.changes_from_successful_baseline.len() == 1 {
                        ""
                    } else {
                        "s"
                    }
                );
            }
        }
    }
    Ok(0)
}

fn doctor(json: bool) -> Result<i32> {
    let data_dir = platform::data_dir()?;
    let project = current_project().ok();
    let result = Storage::open(&data_dir);
    let mut runtimes = std::collections::BTreeMap::new();
    if let (Ok(storage), Some(project)) = (&result, &project) {
        storage.check()?;
        runtimes = snapshot::capture(project, &storage.key).runtimes;
    }
    let report = DoctorReport {
        storage: if result.is_ok() {
            "available"
        } else {
            "unavailable"
        }
        .into(),
        storage_directory: data_dir,
        project_initialized: project.is_some(),
        project_root: project.map(|project| project.root.to_string_lossy().into_owned()),
        relevant_runtimes: runtimes,
    };
    if json {
        print_json(&report)?;
    } else {
        println!("WhyChanged doctor");
        println!("Storage: {}", report.storage);
        println!(
            "Data directory: {}",
            diagnostics::shorten(&report.storage_directory.display().to_string(), 72)
        );
        println!(
            "Project: {}",
            diagnostics::shorten(
                report.project_root.as_deref().unwrap_or("not initialized"),
                72
            )
        );
        if report.relevant_runtimes.is_empty() {
            println!("Relevant runtimes: none detected");
        } else {
            println!("Relevant runtimes:");
            for (name, runtime) in report.relevant_runtimes {
                println!(
                    "  {}: {} ({})",
                    diagnostics::shorten(&name, 18),
                    diagnostics::shorten(&runtime.version, 40),
                    diagnostics::shorten(&runtime.executable, 60)
                );
            }
        }
    }
    Ok(if report.storage == "available" { 0 } else { 1 })
}

fn print_json(value: &impl Serialize) -> Result<()> {
    let mut json = serde_json::to_value(value)?;
    sanitize_json(&mut json);
    println!("{}", serde_json::to_string_pretty(&json)?);
    Ok(())
}

fn sanitize_json(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(text) => *text = diagnostics::sanitize_text(text),
        serde_json::Value::Array(items) => items.iter_mut().for_each(sanitize_json),
        serde_json::Value::Object(object) => {
            let entries = std::mem::take(object);
            for (key, mut item) in entries {
                sanitize_json(&mut item);
                object.insert(diagnostics::sanitize_text(&key), item);
            }
        }
        _ => {}
    }
}

pub fn parse() -> Cli {
    Cli::parse()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_metadata_replaces_terminal_control_characters() {
        let mut value = serde_json::json!({
            "project": "folder\u{1b}]0;spoofed title\u{7}",
            "nested": ["branch\u{009b}31m"],
            "bad\nkey": 1
        });
        sanitize_json(&mut value);
        let text = serde_json::to_string(&value).unwrap();
        assert!(!text.contains('\u{1b}'));
        assert!(!text.contains('\u{009b}'));
        assert!(text.contains("\\u{001B}"));
        assert!(text.contains("\\u{009B}"));
        let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(parsed.get("bad\\u{000A}key").is_some());
    }
}
