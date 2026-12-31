use std::collections::BTreeMap;

use crate::{
    comparison::{Change, ChangeDetails, ComparisonOutcome, Executable, PathCoverage},
    snapshot::{self, PathEntry},
    storage::StoredExecution,
    style::{self, ERROR, INFO, SUCCESS, WARNING},
};

pub fn color_enabled() -> bool {
    style::stdout_enabled()
}

fn heading(text: &str) -> impl std::fmt::Display + '_ {
    style::stdout(text, INFO.bold())
}

pub fn format_time(epoch_seconds: i64) -> String {
    let days = epoch_seconds.div_euclid(86_400);
    let seconds = epoch_seconds.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

pub fn format_age(epoch_seconds: i64, now: i64) -> String {
    let age = now.saturating_sub(epoch_seconds).max(0);
    match age {
        0..=59 => format!("{age}s ago"),
        60..=3_599 => format!("{}m ago", age / 60),
        3_600..=86_399 => format!("{}h ago", age / 3_600),
        _ => format!("{}d ago", age / 86_400),
    }
}

pub fn print_changes(changes: &[Change]) {
    print_comparison_changes(changes);
    if !changes.is_empty() {
        println!(
            "{}",
            style::stdout("These changes may be relevant to the failure.", WARNING)
        );
    }
}

pub(crate) fn print_comparison_changes(changes: &[Change]) {
    if let ComparisonOutcome::NoRecordedChanges = ComparisonOutcome::from_changes(changes) {
        println!(
            "No recorded changes were found between these runs. Untracked inputs or external factors may still have changed."
        );
        return;
    }
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for change in changes {
        let label = match change.category.as_str() {
            "runtime" => "Runtime",
            "dependency/configuration" => "Project files",
            "git" => "Git state",
            "environment" => "Environment",
            "platform" => "Platform",
            category => category,
        };
        groups.entry(label).or_default().push(change);
    }

    println!("{}", heading("Detected changes"));
    for (label, group) in groups {
        println!("\n{}", heading(&sanitize_text(label)));
        for change in group {
            let before_after = match (&change.before, &change.after) {
                (Some(before), Some(after)) if change.category == "runtime" => {
                    if before == after {
                        shorten(before, 28)
                    } else {
                        format!("{} -> {}", shorten(before, 28), shorten(after, 28))
                    }
                }
                (Some(_), None) => "removed".to_owned(),
                (None, Some(_)) => "added".to_owned(),
                (Some(before), Some(after)) if change.category == "git" => {
                    format!("{before} -> {after}")
                }
                (Some(_), Some(after)) => after.clone(),
                (None, None) => "changed".to_owned(),
            };
            println!(
                "  {:<24} {}",
                shorten(&change.item, 64),
                shorten(&before_after, 52)
            );
            if let Some(details) = &change.details {
                print_change_details(details);
            }
        }
    }
    println!(
        "\n{} change{} detected.",
        changes.len(),
        if changes.len() == 1 { "" } else { "s" }
    );
}

fn print_change_details(details: &ChangeDetails) {
    match details {
        ChangeDetails::RuntimeResolution { before, after } => {
            for (label, executable) in [
                ("Previous executable", before),
                ("Current executable", after),
            ] {
                if let Some(executable) = executable {
                    println!("    {label}: {}", format_executable(executable));
                }
            }
        }
        ChangeDetails::Path {
            before_coverage,
            after_coverage,
            added,
            removed,
            reordered,
        } => {
            for (label, coverage) in [("Previous", before_coverage), ("Current", after_coverage)] {
                match coverage {
                    PathCoverage::Truncated => {
                        println!("    {label} PATH coverage is incomplete (entry limit reached).")
                    }
                    PathCoverage::Unavailable => println!(
                        "    {label} PATH coverage is unavailable (entries were not recorded)."
                    ),
                    PathCoverage::Complete => {}
                }
            }
            for entry in removed {
                println!(
                    "    Removed #{} {}",
                    entry.position,
                    format_path_entry(entry)
                );
            }
            for entry in added {
                println!("    Added #{} {}", entry.position, format_path_entry(entry));
            }
            for moved in reordered {
                println!(
                    "    Reordered #{} -> #{} {}",
                    moved.previous_position,
                    moved.entry.position,
                    format_path_entry(&moved.entry)
                );
            }
        }
    }
}

fn format_path_entry(entry: &PathEntry) -> String {
    let directory = if entry.directory.is_empty() {
        "(empty entry, current directory)".to_owned()
    } else {
        sanitize_text(&entry.directory)
    };
    let lossy = if entry.lossy { " [non-Unicode]" } else { "" };
    format!("{directory}{lossy}")
}

pub fn format_executable(executable: &Executable) -> String {
    let path = sanitize_text(&executable.path);
    match &executable.path_entry {
        Some(entry) => format!(
            "{path} via PATH #{} {}",
            entry.position,
            format_path_entry(entry)
        ),
        None => format!("{path}, resolving PATH entry unavailable"),
    }
}

pub fn shorten(value: &str, max_chars: usize) -> String {
    let safe = sanitize_text(value);
    let mut chars = safe.chars();
    let prefix = chars.by_ref().take(max_chars).collect::<String>();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

pub fn sanitize_text(value: &str) -> String {
    use std::fmt::Write;

    if value.bytes().all(|byte| (0x20..0x7f).contains(&byte)) {
        return value.to_owned();
    }
    let mut safe = String::with_capacity(value.len());
    for character in value.chars() {
        if character.is_control() {
            let _ = write!(&mut safe, "\\u{{{:04X}}}", character as u32);
        } else {
            safe.push(character);
        }
    }
    safe
}

pub fn print_execution(execution: &StoredExecution) {
    let result = if execution.execution.succeeded() {
        style::stdout("succeeded", SUCCESS)
    } else {
        style::stdout("failed", ERROR)
    };
    println!(
        "#{}  {} ({})  {}  {}  {} ms  exit {}",
        execution.execution.id,
        format_time(execution.execution.started_at),
        format_age(
            execution.execution.started_at,
            snapshot::now_epoch_seconds()
        ),
        shorten(&execution.execution.command_label, 32),
        result,
        execution.execution.duration_ms,
        execution
            .execution
            .exit_code
            .map_or_else(|| "signal".into(), |code| code.to_string()),
    );
    if let Some(annotation) = &execution.annotation {
        println!("  Annotation: {}", sanitize_text(annotation));
    }
}

pub fn print_snapshot(snapshot: &crate::storage::StoredSnapshot) {
    let state = &snapshot.state;
    println!(
        "Snapshot {} captured {}",
        snapshot.id,
        format_time(snapshot.captured_at)
    );
    println!(
        "Platform: {} ({})",
        sanitize_text(&state.os),
        sanitize_text(&state.architecture)
    );
    print_snapshot_context(state);
    if let Some(git) = &state.git {
        println!(
            "Git: {} working tree",
            if git.clean { "clean" } else { "dirty" }
        );
        println!(
            "  Branch: {}",
            sanitize_text(git.branch.as_deref().unwrap_or("unavailable"))
        );
        println!(
            "  Commit: {}",
            sanitize_text(git.commit.as_deref().unwrap_or("unavailable"))
        );
        print_git_coverage_warning(git.working_tree_content_complete == Some(false));
    } else {
        println!("Git: no recorded state");
    }
    if !state.runtimes.is_empty() {
        println!("{}", heading("Runtimes"));
        for (name, runtime) in &state.runtimes {
            println!(
                "  {}: {} ({})",
                sanitize_text(name),
                sanitize_text(&runtime.version),
                format_executable(&Executable::from(runtime))
            );
        }
    }
    if let Some(path) = &state.path {
        if !path.entries.is_empty() {
            println!("{}", heading("PATH entries"));
            for entry in &path.entries {
                println!("  #{} {}", entry.position, format_path_entry(entry));
            }
        }
        if path.truncated {
            println!(
                "{}",
                style::stdout(
                    "PATH coverage is incomplete (entry limit reached).",
                    WARNING
                )
            );
        }
    } else {
        println!("PATH entries were not recorded.");
    }
    print_runtime_diagnostics(&state.runtime_diagnostics);
    for (heading, fingerprints) in [
        ("Environment fingerprints", &state.environment),
        ("Project file fingerprints", &state.files),
    ] {
        if !fingerprints.is_empty() {
            println!("{}", style::stdout(heading, INFO));
            for (name, fingerprint) in fingerprints {
                println!("  {}: {}", sanitize_text(name), sanitize_text(fingerprint));
            }
        }
    }
}

pub(crate) fn print_snapshot_context(state: &snapshot::SnapshotState) {
    println!("Project root: {}", sanitize_text(&state.project_root));
    println!(
        "Working directory: {}",
        sanitize_text(&state.working_directory)
    );
}

pub fn print_runtime_diagnostics(
    probes: &BTreeMap<snapshot::DiagnosticProbe, snapshot::DiagnosticResult>,
) {
    use snapshot::DiagnosticResult;

    if probes.is_empty() {
        return;
    }
    println!("{}", heading("Runtime diagnostics:"));
    for (probe, result) in probes {
        print!("  {}: ", probe.name());
        match result {
            DiagnosticResult::Unavailable => println!("unavailable"),
            DiagnosticResult::Incomplete => println!("incomplete"),
            DiagnosticResult::Version { version } => println!("{}", sanitize_text(version)),
            DiagnosticResult::Modules { php, zend } => {
                println!();
                for (label, modules) in [("PHP", php), ("Zend", zend)] {
                    print!("    {label}:");
                    if modules.is_empty() {
                        print!(" none");
                    }
                    for module in modules {
                        print!(" {}", sanitize_text(module));
                    }
                    println!();
                }
            }
            DiagnosticResult::Ini {
                loaded,
                scan_directory,
                scanned_files,
            } => {
                let yes_no = |flag| if flag { "yes" } else { "no" };
                println!(
                    "configuration loaded: {}, scan directory configured: {}, additional files parsed: {scanned_files}",
                    yes_no(*loaded),
                    yes_no(*scan_directory),
                );
            }
        }
    }
}

pub fn print_environment_format_warning(formats_differ: bool) {
    if formats_differ {
        println!(
            "{}",
            style::stdout(
                "Environment value comparison skipped for variables with different fingerprint formats.",
                WARNING
            )
        );
    }
}

pub fn print_git_coverage_warning(incomplete: bool) {
    if incomplete {
        println!(
            "{}",
            style::stdout(
                "Git working-tree content coverage is incomplete for at least one run.",
                WARNING
            )
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_unix_epoch_and_relative_age() {
        assert_eq!(format_time(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(format_time(1_735_689_600), "2025-01-01 00:00:00 UTC");
        assert_eq!(format_age(100, 160), "1m ago");
    }

    #[test]
    fn terminal_text_escapes_control_characters_before_shortening() {
        assert_eq!(
            sanitize_text("name\u{1b}[31m\u{85}"),
            "name\\u{001B}[31m\\u{0085}"
        );
        assert_eq!(shorten("first\nsecond", 32), "first\\u{000A}second");
    }
}
