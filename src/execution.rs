use std::{ffi::OsString, process::Command, time::Instant};

use crate::{
    comparison, diagnostics, privacy, project, snapshot,
    storage::{ExecutionRecord, NewExecution, Storage},
};

pub fn run_tracked(argv: Vec<OsString>) -> i32 {
    if argv.is_empty() {
        eprintln!("whychanged: expected a command after `--`");
        return 2;
    }

    let executable = &argv[0];
    let command_label = std::path::Path::new(executable)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("command")
        .to_owned();
    let mut context = match project::discover(&std::env::current_dir().unwrap_or_default()) {
        Ok(project) => match Storage::open_default() {
            Ok(storage) => {
                let command_key = privacy::command_fingerprint(&storage.key, &argv);
                let cwd_key = privacy::cwd_fingerprint(&storage.key, &project.relative_cwd);
                let state = snapshot::capture(&project, &storage.key);
                Some((storage, project, command_key, cwd_key, state))
            }
            Err(error) => {
                eprintln!(
                    "whychanged: could not open local history; running command without history: {error}"
                );
                None
            }
        },
        Err(error) => {
            eprintln!("whychanged: {error}; running command without history");
            None
        }
    };

    let started_at = snapshot::now_epoch_seconds();
    let started = Instant::now();
    let status = Command::new(executable).args(&argv[1..]).status();
    let duration_ms = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
    let exit_code = match status {
        Ok(status) => status.code().or_else(|| {
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt;
                status.signal().map(|signal| 128 + signal)
            }
            #[cfg(not(unix))]
            {
                None
            }
        }),
        Err(error) => {
            eprintln!("whychanged: could not start {command_label}: {error}");
            Some(127)
        }
    };
    let exit_code = exit_code.unwrap_or(1);

    if let Some((mut storage, project, command_key, cwd_key, state)) = context.take() {
        match storage.save_execution(
            &project,
            NewExecution {
                command_key: &command_key,
                command_label: &command_label,
                cwd_key: &cwd_key,
                state: &state,
                duration_ms,
                exit_code: Some(exit_code),
                started_at,
            },
        ) {
            Ok(id) if exit_code != 0 => {
                let failed = ExecutionRecord {
                    id,
                    snapshot_id: 0,
                    command_key,
                    command_label,
                    cwd_key,
                    started_at,
                    duration_ms,
                    exit_code: Some(exit_code),
                };
                match storage.baseline_for(&failed, &project.id) {
                    Ok(Some(baseline)) => {
                        println!("\nWhyChanged\n");
                        println!("Command: {}", failed.command_label);
                        println!(
                            "Last successful run: {} ({})",
                            diagnostics::format_time(baseline.execution.started_at),
                            diagnostics::format_age(
                                baseline.execution.started_at,
                                snapshot::now_epoch_seconds()
                            ),
                        );
                        println!("Latest run: failed (exit {exit_code})\n");
                        diagnostics::print_changes(&comparison::compare(
                            &baseline.snapshot.state,
                            &state,
                        ));
                    }
                    Ok(None) => {
                        eprintln!(
                            "whychanged: this command has no successful baseline in this project directory"
                        );
                    }
                    Err(error) => eprintln!(
                        "whychanged: command ran, but its baseline could not be read: {error}"
                    ),
                }
            }
            Ok(_) => {}
            Err(error) => {
                eprintln!("whychanged: command ran, but its result could not be stored: {error}")
            }
        }
    }
    exit_code
}
