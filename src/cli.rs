use std::{ffi::OsString, path::PathBuf};

use clap::{Args, Parser, Subcommand, ValueEnum};
use serde::Serialize;

use crate::{
    Result,
    comparison::{self, Change},
    diagnostics, execution, platform, privacy, project, snapshot,
    storage::{self, Storage, StoredExecution},
    style::{self, ERROR, INFO, SUCCESS, WARNING},
};

#[derive(Debug, Parser)]
#[command(
    name = "whychanged",
    version,
    styles = style::HELP,
    about = "It worked yesterday. What changed?",
    after_help = "Examples:\n  whychanged init\n  whychanged run -- cargo test\n  whychanged run -- npm run build\n  whychanged diff --json"
)]
pub struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Browse local history and manage tracked projects interactively.
    Tui,
    /// Initialize project tracking.
    Init,
    /// Remove local project setup while preserving stored history.
    Deinit,
    /// Remove this project's local setup and recorded history.
    Forget {
        /// Confirm removal of the current directory as the project root.
        #[arg(long)]
        yes: bool,
    },
    Enable,
    Disable,
    /// Manage automatic update checks (enabled by default).
    Update {
        #[command(subcommand)]
        command: crate::update::Action,
    },
    Shell {
        #[command(subcommand)]
        command: ShellCommands,
    },
    /// Run and record a command without capturing its output.
    Run {
        #[arg(trailing_var_arg = true, required = true)]
        command: Vec<OsString>,
    },
    /// Move an existing private file key to the operating-system credential store.
    MigrateKey,
    /// Write a private copy of the installed key before downgrading to an older release.
    RestoreFileKey,
    /// Show tracking and the latest execution status.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Compare the latest failed execution to a successful baseline.
    Diff {
        /// ID of an earlier successful run of the same command in this directory.
        #[arg(long, value_name = "ID", value_parser = clap::value_parser!(i64).range(1..))]
        baseline: Option<i64>,
        #[arg(long)]
        json: bool,
    },
    /// Compare two retained runs from any projects in the local history.
    Compare {
        /// Run ID from timeline to use as the starting point.
        #[arg(value_parser = clap::value_parser!(i64).range(1..))]
        before_id: i64,
        /// Run ID from timeline to compare against the starting point.
        #[arg(value_parser = clap::value_parser!(i64).range(1..))]
        after_id: i64,
        #[arg(long)]
        json: bool,
    },
    /// Show recent tracked executions for this project.
    Timeline {
        #[arg(long)]
        json: bool,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[command(flatten)]
        filters: TimelineFilters,
    },
    /// Show the recorded environment snapshot for a run ID from timeline.
    Show {
        run_id: i64,
        #[arg(long)]
        json: bool,
    },
    /// Add, replace, or remove a local note on a retained run.
    Annotate {
        #[arg(value_parser = clap::value_parser!(i64).range(1..))]
        run_id: i64,
        /// Note text. Quote it if it contains spaces.
        #[arg(required_unless_present = "remove")]
        note: Option<String>,
        /// Remove the note from this run.
        #[arg(long, conflicts_with = "note")]
        remove: bool,
    },
    /// Preview which stored executions are eligible for retention cleanup.
    Retention {
        #[arg(long)]
        json: bool,
    },
    /// Check installation, storage, project initialization, and relevant runtimes.
    Doctor {
        #[arg(long)]
        json: bool,
        #[arg(long, hide = true)]
        shell_hooks: Option<ShellHooks>,
    },
}

#[derive(Clone, Copy, Debug, Serialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
enum ShellHooks {
    Unknown,
    Inactive,
    Zsh,
    Fish,
}

#[derive(Debug, Subcommand)]
enum ShellCommands {
    /// Generate setup code for Zsh or Fish.
    Init { shell: String },
    /// Check a command line from stdin without running or recording it.
    Check {
        /// Apply Fish command syntax rules.
        #[arg(long)]
        fish: bool,
    },
    #[command(hide = true)]
    Begin {
        #[arg(long)]
        hook: bool,
        #[arg(long)]
        fish: bool,
    },
    #[command(hide = true)]
    Finish {
        #[arg(long)]
        hook: bool,
        id: String,
        exit: i32,
    },
}

#[derive(Serialize)]
struct StatusReport {
    project_id: String,
    project_root: String,
    current_directory: String,
    latest: Option<StoredExecution>,
    successful_baseline_available: bool,
    automatic_tracking: bool,
    tracking_commands: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tracking_commands_error: Option<String>,
}

#[derive(Serialize)]
struct DiffReport {
    comparison: Option<comparison::ComparisonSummary>,
    latest: Option<StoredExecution>,
    baseline: Option<StoredExecution>,
    changes: Vec<Change>,
    git_content_coverage_incomplete: bool,
    environment_fingerprint_formats_differ: bool,
}

#[derive(Debug, Default, PartialEq, Args, Serialize)]
struct TimelineFilters {
    /// Search the stored command identity or display label (ASCII case-insensitive).
    #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
    command: Option<String>,
    /// Filter by execution result.
    #[arg(long, value_enum)]
    result: Option<TimelineResult>,
    /// Include executions on or after this UTC date (YYYY-MM-DD).
    #[arg(long)]
    since: Option<String>,
    /// Include executions on or before this UTC date (YYYY-MM-DD).
    #[arg(long)]
    until: Option<String>,
    /// Include only executions with detected changes from a successful baseline.
    #[arg(long)]
    changed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, ValueEnum, Serialize)]
#[serde(rename_all = "lowercase")]
enum TimelineResult {
    Success,
    Failure,
}

#[derive(Serialize)]
struct TimelineItem {
    execution: StoredExecution,
    changes_from_successful_baseline: Vec<Change>,
    git_content_coverage_incomplete: bool,
    environment_fingerprint_formats_differ: bool,
}

#[derive(Serialize)]
struct DoctorReport {
    storage: String,
    storage_directory: PathBuf,
    fingerprint_key: String,
    project_initialized: bool,
    project_root: Option<String>,
    automatic_tracking: bool,
    shell_hooks: ShellHooks,
    relevant_runtimes: std::collections::BTreeMap<String, snapshot::Runtime>,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    runtime_diagnostics:
        std::collections::BTreeMap<snapshot::DiagnosticProbe, snapshot::DiagnosticResult>,
}

impl Cli {
    fn json_output(&self) -> bool {
        matches!(
            self.command,
            Commands::Status { json: true }
                | Commands::Diff { json: true, .. }
                | Commands::Compare { json: true, .. }
                | Commands::Timeline { json: true, .. }
                | Commands::Show { json: true, .. }
                | Commands::Retention { json: true }
                | Commands::Doctor { json: true, .. }
        )
    }
}

pub fn dispatch(cli: Cli) -> Result<i32> {
    match cli.command {
        Commands::Tui => crate::tui::run(),
        Commands::Init => init(),
        Commands::Deinit => deinit(),
        Commands::Forget { yes } => forget(yes),
        Commands::Update { command } => crate::update::dispatch(command),
        Commands::Enable => automatic(true),
        Commands::Disable => automatic(false),
        Commands::Shell {
            command: ShellCommands::Init { shell },
        } => {
            match shell.as_str() {
                "zsh" => print!("{ZSH_INIT}"),
                "fish" => print!("{FISH_INIT}"),
                _ => {
                    return Err(crate::WhyChangedError::Message(
                        "supported shells are zsh and fish".into(),
                    ));
                }
            }
            Ok(0)
        }
        Commands::Shell {
            command: ShellCommands::Begin { fish, hook },
        } => {
            let result = if fish {
                crate::shell::begin_fish()
            } else {
                crate::shell::begin()
            };
            match result {
                Ok(id) => println!("{id}"),
                Err(error) => handle_shell_capture_error(error, hook)?,
            }
            Ok(0)
        }
        Commands::Shell {
            command: ShellCommands::Finish { id, exit, hook },
        } => {
            if let Err(error) = crate::shell::finish(&id, exit) {
                handle_shell_capture_error(error, hook)?;
            }
            if hook {
                crate::update::automatic();
            }
            Ok(0)
        }
        Commands::Shell {
            command: ShellCommands::Check { fish },
        } => {
            crate::shell::check(fish)?;
            println!(
                "{}",
                style::stdout(
                    "Command syntax and project settings allow automatic tracking.",
                    SUCCESS
                )
            );
            Ok(0)
        }
        Commands::Run { command } => {
            let code = execution::run_tracked(command);
            crate::update::automatic();
            Ok(code)
        }
        Commands::MigrateKey => {
            crate::key_store::migrate(&platform::data_dir()?)?;
            println!(
                "{}",
                style::stdout(
                    "The fingerprint key is stored in the operating-system credential store.",
                    SUCCESS
                )
            );
            Ok(0)
        }
        Commands::RestoreFileKey => {
            crate::key_store::restore_file(&platform::data_dir()?)?;
            println!(
                "{}",
                style::stdout(
                    "A private file copy of the fingerprint key is ready for downgrade.",
                    SUCCESS
                )
            );
            Ok(0)
        }
        Commands::Status { json } => status(json),
        Commands::Diff { json, baseline } => diff(json, baseline),
        Commands::Compare {
            before_id,
            after_id,
            json,
        } => compare_runs(before_id, after_id, json),
        Commands::Timeline {
            json,
            limit,
            filters,
        } => timeline(json, limit.clamp(1, 100), filters),
        Commands::Show { run_id, json } => show(run_id, json),
        Commands::Annotate { run_id, note, .. } => annotate(run_id, note.as_deref()),
        Commands::Retention { json } => retention(json),
        Commands::Doctor { json, shell_hooks } => {
            doctor(json, shell_hooks.unwrap_or(ShellHooks::Unknown))
        }
    }
}

pub fn run(cli: Cli) -> i32 {
    let json = cli.json_output();
    match dispatch(cli) {
        Ok(code) => code,
        Err(error) => {
            eprintln!(
                "{} {}",
                style::styled("whychanged:", ERROR, !json && style::stderr_enabled()),
                diagnostics::sanitize_text(&error.to_string())
            );
            2
        }
    }
}

fn handle_shell_capture_error(error: crate::WhyChangedError, hook: bool) -> Result<()> {
    if matches!(error, crate::WhyChangedError::Key(_)) {
        eprintln!(
            "{} capture not recorded: {error}",
            style::stderr("whychanged:", WARNING)
        );
    } else if !hook {
        return Err(error);
    }
    Ok(())
}

fn automatic(enabled: bool) -> Result<i32> {
    let p = current_project()?;
    if enabled {
        project::tracking_commands(&p.root)?;
    }
    project::set_automatic(&p.root, enabled)?;
    println!(
        "Automatic tracking {} for this project.",
        style::stdout(if enabled { "enabled" } else { "disabled" }, SUCCESS)
    );
    Ok(0)
}

const ZSH_INIT: &str = r#"if [[ -o interactive ]] && (( ! ${+functions[__whychanged_preexec]} )); then
  typeset -g __whychanged_pending=''
  function __whychanged_preexec {
    __whychanged_pending=''
    local cmd="$1" parsed="$1" command_wrapper=0
    while [[ "$parsed" == [[:space:]]* ]]; do parsed=${parsed#?}; done
    local word=${parsed%%[ $'\t\n']*}
    if [[ "$word" == command ]]; then
      command_wrapper=1
      local remainder=${parsed#command}
      while [[ "$remainder" == [[:space:]]* ]]; do
        remainder=${remainder#?}
      done
      word=$remainder
      word=${word%%[ $'\t\n']*}
    fi
    [[ "$parsed" == (whychanged|builtin\ whychanged|command\ whychanged)\ * ]] && return
    local unquoted=${(Q)word}
    local name=${unquoted:t}
    [[ "$word" == "$unquoted" && "$unquoted" == "$name" && $command_wrapper == 0 ]] && (( ${+aliases[$unquoted]} || ${+functions[$unquoted]} )) && return
    local dir=$PWD
    while [[ ! -f "$dir/.whychanged/automatic" && "$dir" != / ]]; do dir=${dir:h}; done
    [[ -f "$dir/.whychanged/automatic" ]] || return
    local token
    token=$(print -rn -- "$cmd" | command whychanged shell begin --hook) || return
    [[ -n "$token" ]] || return
    __whychanged_pending=$token
  }
  function __whychanged_precmd {
    local saved_status=$? token=$__whychanged_pending
    __whychanged_pending=''
    [[ -n "$token" ]] || return $saved_status
    command whychanged shell finish --hook "$token" "$saved_status"
    return $saved_status
  }
  autoload -Uz add-zsh-hook
  add-zsh-hook preexec __whychanged_preexec
  add-zsh-hook precmd __whychanged_precmd
fi
if [[ -o interactive ]]; then
  function whychanged-doctor {
    local hooks=inactive
    if (( ${+functions[__whychanged_preexec]} && ${+functions[__whychanged_precmd]} )) &&
        [[ -n "${preexec_functions[(r)__whychanged_preexec]}" &&
           -n "${precmd_functions[(r)__whychanged_precmd]}" ]]; then
      hooks=zsh
    fi
    command whychanged doctor "$@" --shell-hooks "$hooks"
  }
fi
"#;

const FISH_INIT: &str = r#"if status is-interactive; and not functions -q __whychanged_fish_preexec
  set -g __whychanged_fish_pending ''
  function __whychanged_fish_preexec --on-event fish_preexec
    set -g __whychanged_fish_pending ''
    set -l __whychanged_command "$argv[1]"
    set -l __whychanged_words (string match -r '^[[:space:]]*([^[:space:]]+)' -- "$__whychanged_command")
    test (count $__whychanged_words) -gt 1; or return 0
    set -l __whychanged_word "$__whychanged_words[2]"
    set -l __whychanged_name "$__whychanged_word"
    if string match -q '*/*' -- "$__whychanged_word"
      set __whychanged_name (path basename -- "$__whychanged_word")
    end
    if string match -rq '[^A-Za-z0-9_./:=+, \t-]' -- "$__whychanged_command"
      return 0
    end
    if functions -q "$__whychanged_name"
      return 0
    end
    set -l __whychanged_directory "$PWD"
    set -l __whychanged_enabled 0
    while true
      if test -f "$__whychanged_directory/.whychanged/automatic"
        set __whychanged_enabled 1
        break
      end
      set -l __whychanged_parent (path dirname -- "$__whychanged_directory")
      test "$__whychanged_parent" = "$__whychanged_directory"; and break
      set __whychanged_directory "$__whychanged_parent"
    end
    test $__whychanged_enabled -eq 1; or return 0
    set -l __whychanged_token (builtin printf '%s' "$__whychanged_command" | command whychanged shell begin --fish --hook)
    or return 0
    set -g __whychanged_fish_pending "$__whychanged_token[1]"
  end
  function __whychanged_fish_postexec --on-event fish_postexec
    set -l __whychanged_status $status
    set -l __whychanged_token $__whychanged_fish_pending
    set -g __whychanged_fish_pending ''
    test -n "$__whychanged_token"; or return $__whychanged_status
    command whychanged shell finish --hook "$__whychanged_token" "$__whychanged_status"
    return $__whychanged_status
  end
end
if status is-interactive
  function whychanged-doctor
    set -l hooks inactive
    if functions -q __whychanged_fish_preexec; and functions -q __whychanged_fish_postexec
      set hooks fish
    end
    command whychanged doctor $argv --shell-hooks $hooks
  end
end
"#;

fn init() -> Result<i32> {
    let cwd = std::env::current_dir()?;
    let project = project::initialize(&cwd)?;
    let storage = Storage::open_history_default()?;
    storage.register_project(&project)?;
    println!(
        "{} {} for {}",
        style::stdout("Initialized", SUCCESS),
        style::stdout("WhyChanged", INFO.bold()),
        diagnostics::shorten(&project.root.display().to_string(), 72)
    );
    println!(
        "Run commands with `{}`.",
        style::stdout("whychanged run -- <command> [args...]", INFO)
    );
    Ok(0)
}

fn deinit() -> Result<i32> {
    let cwd = std::env::current_dir()?;
    let Some(outcome) = project::deinitialize(&cwd)? else {
        println!(
            "{}",
            style::stdout("No local WhyChanged setup was found.", INFO)
        );
        return Ok(0);
    };
    let root = outcome.root;
    let marker_dir = root.join(".whychanged");
    if outcome.removed_files > 0 {
        println!(
            "{} WhyChanged project files for {}.",
            style::stdout("Removed", SUCCESS),
            diagnostics::shorten(&root.display().to_string(), 72)
        );
    } else {
        println!(
            "{}",
            style::stdout("No recognized WhyChanged project files were removed.", INFO)
        );
    }
    if project::has_git_metadata(&root) {
        println!(
            "Git still identifies this project; stored runs and their snapshots are preserved."
        );
    } else {
        println!(
            "This non-Git project is uninitialized; stored runs and their snapshots are preserved. Run `whychanged init` to reuse them."
        );
    }
    if std::fs::symlink_metadata(&marker_dir).is_ok_and(|metadata| metadata.file_type().is_dir()) {
        println!("Unrecognized files in .whychanged were left untouched.");
    }
    Ok(0)
}

fn forget(yes: bool) -> Result<i32> {
    use std::io::IsTerminal;
    let cwd = std::env::current_dir()?;
    let target = if yes {
        project::forget_exact_root(&cwd)?
    } else {
        project::forget_target(&cwd)?
    };
    let root = diagnostics::sanitize_text(&target.root.display().to_string());
    if !yes {
        if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
            return Err(crate::WhyChangedError::Message(format!(
                "refusing unattended deletion for {root}. Pass --yes explicitly"
            )));
        }
        eprintln!(
            "{} Recorded history will be permanently removed.",
            style::stderr("Forget project?", WARNING)
        );
        eprintln!("Project root: {root}");
        eprint!("Type `forget` to confirm: ");
        use std::io::{BufRead, Read, Write};
        std::io::stderr().flush()?;
        let mut answer = String::new();
        std::io::stdin().lock().take(32).read_line(&mut answer)?;
        if !matches!(answer.as_str(), "forget\n" | "forget\r\n") {
            println!("Cancelled. No changes made.");
            return Ok(1);
        }
    }
    let mut storage = Storage::open_history_default()?;
    storage.forget_project(&target)?;
    println!("{} {root}", style::stdout("Forgot", SUCCESS));
    println!("Logical deletion does not guarantee secure physical erasure from storage media.");
    Ok(0)
}

fn current_project() -> Result<project::Project> {
    project::discover(&std::env::current_dir()?)
}

fn status(json: bool) -> Result<i32> {
    let project = current_project()?;
    let storage = Storage::open_default()?;
    let cwd_key = privacy::cwd_fingerprint(storage.key(), &project.relative_cwd);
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
    let (tracking_commands, tracking_commands_error) =
        match project::tracking_commands(&project.root) {
            Ok(commands) => (Some(commands), None),
            Err(error) => (None, Some(error.to_string())),
        };
    let report = StatusReport {
        project_id: project.id,
        project_root: project.root.to_string_lossy().into_owned(),
        current_directory: project.relative_cwd.to_string_lossy().into_owned(),
        latest,
        successful_baseline_available: baseline,
        automatic_tracking: project::automatic_enabled(&project.root),
        tracking_commands,
        tracking_commands_error,
    };
    if json {
        print_json(&report)?;
    } else {
        println!("{}", style::stdout("WhyChanged status", INFO.bold()));
        println!(
            "Project: {}",
            diagnostics::shorten(&report.project_root, 72)
        );
        println!("Tracking: {}", style::stdout("enabled", SUCCESS));
        println!(
            "Automatic shell tracking: {}",
            if report.automatic_tracking {
                "enabled"
            } else {
                "disabled"
            }
        );
        match report.tracking_commands.as_deref() {
            Some([]) => println!("Automatic tracking commands: none"),
            Some(commands) => println!("Automatic tracking commands: {}", commands.join(", ")),
            None => {
                if let Some(error) = &report.tracking_commands_error {
                    println!(
                        "Automatic tracking commands: {}",
                        style::stdout(error, WARNING)
                    );
                }
            }
        }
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

fn diff(json: bool, baseline_id: Option<i64>) -> Result<i32> {
    let project = current_project()?;
    let storage = Storage::open_default()?;
    let cwd_key = privacy::cwd_fingerprint(storage.key(), &project.relative_cwd);
    let latest = storage.latest(&project.id, Some(&cwd_key))?;
    let baseline = match (&latest, baseline_id) {
        (Some(latest), None) if !latest.execution.succeeded() => {
            storage.baseline_for(&latest.execution, &project.id)?
        }
        (Some(latest), Some(id)) if !latest.execution.succeeded() => {
            Some(storage.find_baseline(&latest.execution, &project.id, Some(id))?.ok_or_else(
                || crate::WhyChangedError::Message(format!(
                    "Baseline run #{id} is unavailable. Use 'whychanged timeline' to find a retained successful run before the failure for the same command in this working directory."
                ))
            )?)
        }
        (_, Some(_)) => return Err(crate::WhyChangedError::Message(
            "No latest failed execution in this working directory to compare with the selected baseline.".into()
        )),
        _ => None,
    };
    let changes = match (&latest, &baseline) {
        (Some(latest), Some(baseline)) => {
            comparison::compare(&baseline.snapshot.state, &latest.snapshot.state)
        }
        _ => Vec::new(),
    };
    let states = baseline
        .as_ref()
        .zip(latest.as_ref())
        .map(|(baseline, latest)| (&baseline.snapshot.state, &latest.snapshot.state));
    let report = DiffReport {
        comparison: states.map(|_| comparison::ComparisonSummary::from_changes(&changes)),
        git_content_coverage_incomplete: states.is_some_and(|(before, after)| {
            comparison::git_content_coverage_incomplete(before, after)
        }),
        environment_fingerprint_formats_differ: states.is_some_and(|(before, after)| {
            comparison::environment_fingerprint_formats_differ(before, after)
        }),
        latest,
        baseline,
        changes,
    };
    if json {
        print_json(&report)?;
    } else {
        println!("{}", style::stdout("WhyChanged", INFO.bold()));
        match (&report.latest, &report.baseline) {
            (None, _) => println!("No tracked executions in this working directory."),
            (Some(latest), None) if latest.execution.succeeded() => {
                println!(
                    "{}: {}",
                    style::stdout("Latest command succeeded", SUCCESS),
                    diagnostics::shorten(&latest.execution.command_label, 32)
                );
                println!(
                    "Run a tracked command that fails to compare it with a successful baseline."
                );
            }
            (Some(latest), None) => {
                println!(
                    "{}: {}",
                    style::stdout("Latest command failed", ERROR),
                    diagnostics::shorten(&latest.execution.command_label, 32)
                );
                println!(
                    "{}",
                    style::stdout(
                        "No successful baseline exists for this command in this working directory.",
                        WARNING
                    )
                );
            }
            (Some(latest), Some(baseline)) => {
                println!(
                    "Command: {}",
                    diagnostics::shorten(&latest.execution.command_label, 32)
                );
                let label = match baseline_id {
                    Some(id) => format!("Selected successful run #{id}"),
                    None => format!("Last successful run #{}", baseline.execution.id),
                };
                println!(
                    "{label}: {} ({})",
                    diagnostics::format_time(baseline.execution.started_at),
                    diagnostics::format_age(
                        baseline.execution.started_at,
                        snapshot::now_epoch_seconds()
                    )
                );
                println!(
                    "Latest run: {} (exit {}) [run #{}]\n",
                    style::stdout("failed", ERROR),
                    latest.execution.exit_code.unwrap_or(1),
                    latest.execution.id,
                );
                diagnostics::print_changes(&report.changes);
                diagnostics::print_environment_format_warning(
                    report.environment_fingerprint_formats_differ,
                );
                diagnostics::print_git_coverage_warning(report.git_content_coverage_incomplete);
            }
        }
    }
    Ok(0)
}

fn compare_runs(before_id: i64, after_id: i64, json: bool) -> Result<i32> {
    #[derive(Serialize)]
    struct CompareReport<'a> {
        comparison: comparison::ComparisonSummary,
        before: &'a StoredExecution,
        after: &'a StoredExecution,
        changes: Vec<Change>,
        git_content_coverage_incomplete: bool,
        environment_fingerprint_formats_differ: bool,
    }

    let storage = Storage::open_history_default()?;
    let runs = storage.executions_for_comparison(before_id, after_id)?;
    let find_run = |id, side| {
        runs.iter()
            .find(|run| run.execution.id == id)
            .ok_or_else(|| {
                crate::WhyChangedError::Message(format!(
                    "{side} run #{id} is unavailable in the local history. Use 'whychanged timeline' in its project or worktree to find a retained run."
                ))
            })
    };
    let before = find_run(before_id, "Before")?;
    let after = find_run(after_id, "After")?;
    let before_state = &before.snapshot.state;
    let after_state = &after.snapshot.state;
    let changes = comparison::compare(before_state, after_state);
    let report =
        CompareReport {
            comparison: comparison::ComparisonSummary::from_changes(&changes),
            before,
            after,
            changes,
            environment_fingerprint_formats_differ:
                comparison::environment_fingerprint_formats_differ(before_state, after_state),
            git_content_coverage_incomplete: comparison::git_content_coverage_incomplete(
                before_state,
                after_state,
            ),
        };
    if json {
        print_json(&report)?;
    } else {
        for (label, run) in [("Before", before), ("After", after)] {
            println!("{}", style::stdout(label, INFO.bold()));
            diagnostics::print_execution(run);
            diagnostics::print_snapshot_context(&run.snapshot.state);
            println!();
        }
        diagnostics::print_comparison_changes(&report.changes);
        diagnostics::print_environment_format_warning(
            report.environment_fingerprint_formats_differ,
        );
        diagnostics::print_git_coverage_warning(report.git_content_coverage_incomplete);
    }
    Ok(0)
}

fn timeline(json: bool, limit: usize, filters: TimelineFilters) -> Result<i32> {
    let project = current_project()?;
    let storage = Storage::open_history_default()?;
    let active = filters != TimelineFilters::default();
    let since = filters
        .since
        .as_deref()
        .map(|date| storage.timeline_date(date))
        .transpose()?;
    let until = filters
        .until
        .as_deref()
        .map(|date| storage.timeline_date(date))
        .transpose()?;
    if matches!((since, until), (Some(since), Some(until)) if since > until) {
        return Err(crate::WhyChangedError::Message(
            "--since must be on or before --until".into(),
        ));
    }
    let command = filters.command.as_deref().map(str::to_ascii_lowercase);
    let mut items = Vec::with_capacity(limit);
    storage.visit_timeline(&project.id, (!active).then_some(limit), |execution| {
        let record = &execution.execution;
        if since.is_some_and(|start| record.started_at < start)
            || until.is_some_and(|end| record.started_at >= end + 86_400)
            || filters
                .result
                .is_some_and(|result| record.succeeded() != (result == TimelineResult::Success))
            || command.as_ref().is_some_and(|query| {
                !record.command_key.to_ascii_lowercase().contains(query)
                    && !record.command_label.to_ascii_lowercase().contains(query)
            })
        {
            return Ok(true);
        }
        let baseline = if execution.execution.succeeded() {
            None
        } else {
            storage.baseline_for(&execution.execution, &project.id)?
        };
        let (
            changes_from_successful_baseline,
            git_content_coverage_incomplete,
            environment_fingerprint_formats_differ,
        ) = baseline
            .map(|baseline| {
                let before = &baseline.snapshot.state;
                let after = &execution.snapshot.state;
                (
                    comparison::compare(before, after),
                    comparison::git_content_coverage_incomplete(before, after),
                    comparison::environment_fingerprint_formats_differ(before, after),
                )
            })
            .unwrap_or_default();
        if filters.changed && changes_from_successful_baseline.is_empty() {
            return Ok(true);
        }
        items.push(TimelineItem {
            execution,
            changes_from_successful_baseline,
            git_content_coverage_incomplete,
            environment_fingerprint_formats_differ,
        });
        Ok(items.len() < limit)
    })?;
    if json && active {
        #[derive(Serialize)]
        struct FilteredTimeline {
            filters: TimelineFilters,
            items: Vec<TimelineItem>,
        }
        print_json(&FilteredTimeline { filters, items })?;
        return Ok(0);
    }
    if json {
        print_json(&items)?;
        return Ok(0);
    }
    if active {
        println!("Filters: {}", serde_json::to_string(&filters)?);
    }
    if active && items.is_empty() {
        println!("No tracked executions match the filters.");
    } else if items.is_empty() {
        println!("No tracked executions yet.");
    } else {
        println!("{}", style::stdout("WhyChanged timeline", INFO.bold()));
        for item in items {
            diagnostics::print_execution(&item.execution);
            diagnostics::print_environment_format_warning(
                item.environment_fingerprint_formats_differ,
            );
            diagnostics::print_git_coverage_warning(item.git_content_coverage_incomplete);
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

fn show(run_id: i64, json: bool) -> Result<i32> {
    let project = current_project()?;
    let storage = Storage::open_history_default()?;
    let run = storage
        .execution_by_id(&project.id, run_id)?
        .ok_or_else(|| missing_run(run_id))?;
    if json {
        print_json(&run)?;
    } else {
        diagnostics::print_execution(&run);
        diagnostics::print_snapshot(&run.snapshot);
    }
    Ok(0)
}

fn annotate(run_id: i64, note: Option<&str>) -> Result<i32> {
    let note = note.map(str::trim);
    if note == Some("") {
        return Err(crate::WhyChangedError::Message(
            "Annotation text must not be empty. Use --remove to clear it.".into(),
        ));
    }
    let project = current_project()?;
    let storage = Storage::open_history_default()?;
    if !storage.set_annotation(&project.id, run_id, note)? {
        return Err(missing_run(run_id));
    }
    if note.is_some() {
        println!(
            "{}",
            style::stdout(format_args!("Saved annotation for run #{run_id}."), SUCCESS)
        );
    } else {
        println!(
            "{}",
            style::stdout(
                format_args!("Removed annotation from run #{run_id}."),
                SUCCESS
            )
        );
    }
    Ok(0)
}

fn retention(json: bool) -> Result<i32> {
    let project = current_project().ok();
    let report = storage::retention_preview(
        &platform::data_dir()?,
        project.as_ref().map(|project| project.id.as_str()),
    )?;
    if json {
        print_json(&report)?;
    } else {
        println!(
            "{}: {} days",
            style::stdout("Retention age limit", INFO),
            report.limits.retention_days
        );
        println!(
            "Per-project execution limit: {}",
            report.limits.max_executions
        );
        println!(
            "Total execution limit: {}",
            report.limits.max_total_executions
        );
        println!("Eligible executions: {}", report.eligible_total);
        println!("  Age limit: {}", report.eligible.age);
        if report.project_scope_available {
            println!("  Current project limit: {}", report.eligible.project_limit);
        } else {
            println!("  Current project limit: unavailable outside a tracked project");
        }
        println!("  Total limit: {}", report.eligible.total_limit);
        if let Some(last_cleanup) = report.last_cleanup {
            println!(
                "Last recorded cleanup: removed {} executions at Unix timestamp {}",
                last_cleanup.removed.total(),
                last_cleanup.completed_at,
            );
        } else {
            println!("Cleanup history: unavailable");
        }
    }
    Ok(0)
}

fn missing_run(run_id: i64) -> crate::WhyChangedError {
    crate::WhyChangedError::Message(format!(
        "Run {run_id} was not found in this project's retained history. See `whychanged timeline`."
    ))
}

fn doctor(json: bool, shell_hooks: ShellHooks) -> Result<i32> {
    let data_dir = platform::data_dir()?;
    let project = current_project().ok();
    let result = Storage::open_history_default();
    let key = crate::key_store::load(&data_dir);
    let mut runtimes = std::collections::BTreeMap::new();
    let mut runtime_diagnostics = std::collections::BTreeMap::new();
    if let Ok(storage) = &result {
        storage.check()?;
    }
    if let (Ok(key), Some(project)) = (&key, &project) {
        let state = snapshot::capture(project, key);
        runtimes = state.runtimes;
        runtime_diagnostics = state.runtime_diagnostics;
    }
    let key_available = key.is_ok();
    let report = DoctorReport {
        storage: if result.is_ok() {
            "available"
        } else {
            "unavailable"
        }
        .into(),
        storage_directory: data_dir,
        fingerprint_key: match key {
            Ok(_) => "available".into(),
            Err(error) => error.to_string(),
        },
        project_initialized: project.is_some(),
        project_root: project
            .as_ref()
            .map(|project| project.root.to_string_lossy().into_owned()),
        automatic_tracking: project
            .as_ref()
            .is_some_and(|p| project::automatic_enabled(&p.root)),
        shell_hooks,
        relevant_runtimes: runtimes,
        runtime_diagnostics,
    };
    if json {
        print_json(&report)?;
    } else {
        println!("{}", style::stdout("WhyChanged doctor", INFO.bold()));
        println!(
            "Storage: {}",
            style::stdout(
                &report.storage,
                if result.is_ok() { SUCCESS } else { ERROR }
            )
        );
        println!(
            "Fingerprint key: {}",
            style::stdout(
                &report.fingerprint_key,
                if key_available { SUCCESS } else { WARNING }
            )
        );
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
        println!(
            "Automatic shell tracking: {}",
            if report.automatic_tracking {
                "enabled"
            } else {
                "disabled"
            }
        );
        println!(
            "Shell hooks: {}",
            match report.shell_hooks {
                ShellHooks::Unknown => "unknown (run whychanged-doctor in the initialized shell)",
                ShellHooks::Inactive =>
                    "inactive (source whychanged shell init again in a new shell)",
                ShellHooks::Zsh => "active (Zsh)",
                ShellHooks::Fish => "active (Fish)",
            }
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
                    diagnostics::format_executable(&comparison::Executable::from(&runtime))
                );
            }
        }
        diagnostics::print_runtime_diagnostics(&report.runtime_diagnostics);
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
    let args: Vec<_> = std::env::args_os().collect();
    Cli::try_parse_from(&args).unwrap_or_else(|error| {
        use std::io::{self, Write};

        let (mut stream, enabled): (Box<dyn Write>, _) = if error.use_stderr() {
            (Box::new(io::stderr().lock()), style::stderr_enabled())
        } else {
            (Box::new(io::stdout().lock()), style::stdout_enabled())
        };
        let message = error.render();
        // Parsing can fail before a JSON command is constructed. Only inspect
        // the options of report commands, and stop at the option delimiter.
        let json_requested = matches!(
            args.get(1).and_then(|arg| arg.to_str()),
            Some("status" | "diff" | "compare" | "timeline" | "show" | "retention" | "doctor")
        ) && args
            .iter()
            .skip(2)
            .take_while(|arg| *arg != "--")
            .any(|arg| arg == "--json");
        if enabled && !json_requested {
            let _ = write!(stream, "{}", message.ansi());
        } else {
            let _ = write!(stream, "{message}");
        }
        std::process::exit(error.exit_code());
    })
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
