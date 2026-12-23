# WhyChanged

**It worked yesterday. What changed?**

WhyChanged is a local-first Rust CLI that records a small environment snapshot around commands you choose to track. When a tracked command fails, it compares that snapshot with the latest successful run of the same command in the same project and working directory.

## How it works

```sh
whychanged init
whychanged run -- cargo test
whychanged run -- cargo test
whychanged diff
```

When the latest tracked run fails and a baseline exists, the terminal report looks like this (versions and detected changes depend on your machine):

```text
WhyChanged

Command: cargo
Last successful run: 2026-12-20 10:00:00 UTC (2h ago)
Latest run: failed (exit 101)

Detected changes

Environment
  PATH                     fingerprint changed

Project files
  Cargo.lock               changed

Runtime
  rustc                    1.91.0 -> 1.92.0

3 changes detected.
These changes may be relevant to the failure.
```

Use `whychanged timeline` to find a run ID, then pass it to `whychanged diff --baseline <ID>`.
The selected run must still be retained and must have succeeded before the failure for the same
command in the same project and working directory. Omit `--baseline` to use the most recent
matching success.

WhyChanged passes the executable and argument vector to Rust's process API with inherited terminal streams; it does not construct a shell command string. Rust may route Windows `.cmd` and `.bat` files through `cmd.exe`, which has different argument parsing and has not been verified by WhyChanged. The CLI does not capture output or run in the background. A failed tracked command keeps its original exit status and may be followed by a deterministic comparison of relevant environment metadata. On Unix, WhyChanged forwards `SIGINT` and `SIGTERM` it receives to the direct child and records the child's resulting status.

## Implemented

- `init`, `run`, `status`, `diff`, `timeline`, `show`, and `doctor` commands, with JSON for diagnostic commands.
- Automatic Zsh and Fish integrations via `whychanged shell init <shell>`, with per-project opt-in through `whychanged enable` and removal through `whychanged disable`.
- Git roots and worktrees are identified by their canonical checkout path. Non-Git folders use a small `.whychanged/project` marker; nested directories resolve to that marker.
- Local SQLite history in the operating system's application data directory, with a schema version, indexes, snapshot deduplication, and configurable retention.
- Project-aware probes for Rust/Cargo, Node.js and package managers, Python, Go, Java, and Git. Each runtime probe has a 1.2-second deadline and retains at most 4 MiB from each output stream. A tool's descendants are not reliably terminated when the direct probe times out.
- Git working-tree status is omitted when Git configuration defines clean, smudge, or process filters, because Git status can execute those commands.
- Git working-tree snapshots ignore dirty submodule contents to avoid recursively entering other repositories.
- Keyed fingerprints for a fixed set of environment variables, selected project files, command identity, working-directory identity, and Git working-tree details.
- Targeted root-level file checks for common manifests, lockfiles, and tool-version files. File contents and raw environment values are not stored.
- Fail-open command execution: if tracking is unavailable, WhyChanged reports the issue and still launches the requested command.

### Inspect a recorded run

Run `whychanged timeline` to find a run ID, then use `whychanged show <RUN_ID>`
to inspect its recorded environment. Use `whychanged show <RUN_ID> --json` for
the full stored execution and snapshot. Run IDs are looked up within the current
project's retained history.

### Automatic shell tracking

WhyChanged supports automatic integration in interactive Zsh and Fish shells. Initialize the shell in the current session or add the matching line to your own shell configuration. WhyChanged never edits shell configuration files.

For Zsh:

```zsh
eval "$(whychanged shell init zsh)"
```

For Fish:

```fish
whychanged shell init fish | source
```

In each project, run `whychanged init` and then `whychanged enable`. Normal allowlisted development commands (Cargo, npm, pnpm, yarn, Git, Python, Go, and common build tools) are tracked. `whychanged status` and `whychanged doctor` report the project setting. Run `whychanged disable` to turn it off.

To override the default list, create `.whychanged/commands` in the project root with one executable basename per line, such as `cargo` or `project-build`. Blank lines and lines starting with `#` are ignored. An empty file makes every command ineligible for automatic tracking. Remove the file to restore the defaults. See the effective list in `whychanged status` or the `tracking_commands` field in `whychanged status --json`. Start a fresh shell to pick up the updated hooks after upgrading.

Run `whychanged-doctor` in the interactive Zsh or Fish session where you sourced the integration to report the current hook setup alongside project tracking. The standalone `whychanged doctor` reports the hook state as unknown because it cannot inspect its parent shell. Both support `--json`.

To diagnose a skipped command, run `printf %s 'cargo test' | whychanged shell check` for Zsh, or add `--fish` for Fish. The check explains unsupported syntax, commands outside the allowlist, and disabled project tracking. It does not execute or record the supplied text. Use a sanitized example so sensitive arguments stay out of your shell history. The check covers syntax and the project setting. Shell-specific conditions such as aliases and functions can still cause the hook to skip a command.

Zsh uses `preexec` and `precmd` through `add-zsh-hook`; Fish uses its native `fish_preexec` and `fish_postexec` events. Both add separate handlers and leave existing handlers installed. Automatic tracking is limited to simple command lines whose leading executable is on the allowlist; pipelines, compound commands, and multiline input are skipped. Fish also rejects shell expansion syntax and skips commands shadowed by a Fish function. Explicit wrapper support is described below.

The shell sends command text to a helper through stdin. The helper immediately reduces it to a keyed fingerprint and stores a private pre-execution snapshot under local WhyChanged data; the raw command text is not stored. The post-execution hook finalizes the snapshot with the original shell status. No command output or shell history is collected. Helper failures leave the command running with its normal output and exit status. An interrupted shell may leave a private pending record that is ignored and removed on a later eligible command after it becomes seven days old.

### Explicit command wrapper

`whychanged run -- <command> [args...]` is an explicit wrapper available from any shell. It can track commands and argument vectors that automatic shell integration skips. It passes arguments directly to the executable, does not capture output, and stores only keyed command identity plus snapshot metadata. This explicit wrapper is separate from automatic shell integration.

This is an early MVP. Deep workspace discovery and historical comparison beyond the retained window are not implemented.

## Privacy

WhyChanged does not use accounts, telemetry, network services, API keys, or AI, and has no code that transmits snapshots. It stores runtime version strings and executable paths, project paths, Git commit and branch names, command executable basenames, timestamps, exit codes, keyed fingerprints, and selected snapshot metadata. Command arguments are represented by a keyed identity and are not persisted. Standard output and standard error are inherited and are not captured. Runtime probes execute local tools from `PATH`; a malicious or unusual tool can perform its own actions, as described in [SECURITY.md](SECURITY.md).

The default selected environment names are limited to development settings such as `PATH`, locale variables, virtual-environment selectors, and runtime homes. Names containing common secret markers are excluded. Raw selected values are not persisted. A local random key is stored with user-only permissions on Unix beside the database. This protects fingerprints from someone who obtains only a database copy; someone who can read both local files can test guesses against the fingerprints. Automated name filtering cannot identify every secret, and paths, branch names, runtime output, and other metadata can still be sensitive on a shared account. See [SECURITY.md](SECURITY.md) for details.

## Storage and configuration

The application data location follows platform conventions. For development or isolated runs, `WHICHANGED_DATA_DIR` overrides it. Retention defaults to 1,000 executions per project, 50,000 executions across all projects, and 365 days. `WHICHANGED_MAX_EXECUTIONS`, `WHICHANGED_MAX_TOTAL_EXECUTIONS`, and `WHICHANGED_RETENTION_DAYS` can change those limits.

`WHICHANGED_RUNTIMES` can request additional probes using a comma-separated list of supported executable names. Probe output and process startup add some overhead; unrelated runtimes are not probed unless requested.

## Platform status

The implementation targets Rust 1.85 or newer and uses the local macOS Apple Silicon toolchain during development. Linux CI is configured. Windows and other macOS runner results have not yet been verified. In particular, Windows `.cmd` and `.bat` argument behavior needs cross-platform verification. Platform behavior should be considered experimental until the manual cross-platform workflow has completed successfully.

## Installation

### Homebrew (macOS and Linux)

The tap formula is being prepared with checksum placeholders. Homebrew
installation will be available after the first release publishes its archives
and the tap formula is updated with their real SHA-256 checksums. Install the
precompiled binary using its fully qualified tap name; this adds the tap and
trusts only the WhyChanged formula:

```sh
brew install TigerWorksOSS/tap/whychanged
```

To upgrade WhyChanged after a newer tap formula is published, run
`brew update && brew upgrade whychanged`. To remove the binary, run
`brew uninstall whychanged`. If you no longer use the tap, remove it with
`brew untap TigerWorksOSS/tap`.

Homebrew supports macOS Apple Silicon (`arm64`) and Intel (`x86_64`), plus
Linux ARM64 and x86_64 with glibc 2.39 or newer, matching the Ubuntu 24.04
release runners. Older glibc versions, Linux musl systems, and other CPU
architectures are not supported by the formula. Homebrew installs a precompiled
release archive and does not compile Rust on the user's machine.

To enable automatic shell tracking, initialize the current session or add the
relevant command to your own shell startup file:

```zsh
eval "$(whychanged shell init zsh)"
```

```fish
whychanged shell init fish | source
```

Then run `whychanged init` and `whychanged enable` in each project where
tracking is wanted. To remove integration from a project, run
`whychanged disable`; to remove the binary, run `brew uninstall whychanged`.
WhyChanged does not edit shell startup files.

### Build from source

Until a release is available, build from this repository:

```sh
cargo build --locked --release
./target/release/whychanged --help
```


## Filter execution history

```sh
whychanged timeline --command cargo --result failure --since 2026-12-01 --until 2026-12-23 --changed
```

Combine filters to search retained project history. `--command` matches a
substring of the stored command identity or display label, ignoring ASCII case.
`--result` accepts `success` or `failure`, which includes interrupted runs.
Dates are inclusive UTC calendar dates. `--changed` requires at least one
detected change from the run's successful baseline.

`--limit` caps matching entries (20 by default, up to 100). With filters,
`--json` returns an object with `filters` and `items`. Without filters,
`--json` returns the existing array of timeline entries.


## Exit codes

- Tracked commands return the child process exit code. If the child is terminated by a signal on Unix, WhyChanged returns `128 + signal`.
- `0` means a WhyChanged diagnostic command completed successfully.
- `1` is used by `doctor` when local storage is unavailable.
- `2` is used for CLI or setup errors.
- `127` is used when the requested child executable cannot be started.

`diff` reports missing baselines as useful output and exits successfully.

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md) for local setup and validation. The project is licensed under the [MIT License](LICENSE). Architectural decisions and the current storage model are described in [docs/architecture.md](docs/architecture.md).

Local performance measurements and the repeatable measurement command are in [docs/performance.md](docs/performance.md).
