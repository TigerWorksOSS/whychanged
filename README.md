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

Environment changes
  rustc                    1.91.0 -> 1.92.0
  Cargo.lock               changed
  PATH                     fingerprint changed

3 changes detected.
These changes may be relevant to the failure.
```

WhyChanged passes the executable and argument vector to Rust's process API with inherited terminal streams; it does not construct a shell command string. Rust may route Windows `.cmd` and `.bat` files through `cmd.exe`, which has different argument parsing and has not been verified by WhyChanged. The CLI does not capture output, install hooks, or run in the background. A failed tracked command keeps its original exit status and may be followed by a deterministic comparison of relevant environment metadata. On Unix, WhyChanged forwards `SIGINT` and `SIGTERM` it receives to the direct child and records the child's resulting status.

## Implemented

- `init`, `run`, `status`, `diff`, `timeline`, and `doctor` commands, with JSON for diagnostic commands.
- Zsh integration via `whychanged shell init zsh`, with per-project opt-in through `whychanged enable` and removal through `whychanged disable`.

### Automatic Zsh tracking

After installing the CLI, add this line to an interactive Zsh session or your own Zsh configuration file (WhyChanged never edits shell configuration):

```zsh
eval "$(whychanged shell init zsh)"
```

In each project, run `whychanged init` and then `whychanged enable`. Normal allowlisted development commands (Cargo, npm, pnpm, yarn, Git, Python, Go, and common build tools) are tracked. `whychanged status` and `whychanged doctor` report the project setting. Run `whychanged disable` to turn it off.

Hooks use Zsh `preexec` and `precmd` via `add-zsh-hook` and preserve registered hooks. Command text goes to a helper through stdin and is immediately reduced to a keyed fingerprint; it is never stored. The helper stores a private pre-execution snapshot under local WhyChanged data and finalizes it with the original shell status. No output or shell history is collected.

Tracking recognizes only simple one-line commands whose first word is allowlisted. Aliases, leading assignments, functions, pipelines, compound commands, and multiline commands are skipped. Explicit `whychanged run` is excluded from automatic tracking. Failures in hook helpers do not alter command status or output. Incomplete records left by a killed shell remain private and are ignored; remove stale files from WhyChanged's local `pending` data directory if needed.
- Git roots and worktrees are identified by their canonical checkout path. Non-Git folders use a small `.whychanged/project` marker; nested directories resolve to that marker.
- Local SQLite history in the operating system's application data directory, with a schema version, indexes, snapshot deduplication, and configurable retention.
- Project-aware probes for Rust/Cargo, Node.js and package managers, Python, Go, Java, and Git. Each runtime probe has a 1.2-second deadline and retains at most 4 MiB from each output stream. A tool's descendants are not reliably terminated when the direct probe times out.
- Git working-tree status is omitted when Git configuration defines clean, smudge, or process filters, because Git status can execute those commands.
- Git working-tree snapshots ignore dirty submodule contents to avoid recursively entering other repositories.
- Keyed fingerprints for a fixed set of environment variables, selected project files, command identity, working-directory identity, and Git working-tree details.
- Targeted root-level file checks for common manifests, lockfiles, and tool-version files. File contents and raw environment values are not stored.
- Fail-open command execution: if tracking is unavailable, WhyChanged reports the issue and still launches the requested command.

This is an early MVP. Automatic shell integration, deep workspace discovery, shell-specific command identity, and historical comparison beyond the retained window are not implemented.

## Privacy

WhyChanged does not use accounts, telemetry, network services, API keys, or AI, and has no code that transmits snapshots. It stores runtime version strings and executable paths, project paths, Git commit and branch names, command executable basenames, timestamps, exit codes, keyed fingerprints, and selected snapshot metadata. Command arguments are represented by a keyed identity and are not persisted. Standard output and standard error are inherited and are not captured. Runtime probes execute local tools from `PATH`; a malicious or unusual tool can perform its own actions, as described in [SECURITY.md](SECURITY.md).

The default selected environment names are limited to development settings such as `PATH`, locale variables, virtual-environment selectors, and runtime homes. Names containing common secret markers are excluded. Raw selected values are not persisted. A local random key is stored with user-only permissions on Unix beside the database. This protects fingerprints from someone who obtains only a database copy; someone who can read both local files can test guesses against the fingerprints. Automated name filtering cannot identify every secret, and paths, branch names, runtime output, and other metadata can still be sensitive on a shared account. See [SECURITY.md](SECURITY.md) for details.

## Storage and configuration

The application data location follows platform conventions. For development or isolated runs, `WHICHANGED_DATA_DIR` overrides it. Retention defaults to 1,000 executions per project, 50,000 executions across all projects, and 365 days. `WHICHANGED_MAX_EXECUTIONS`, `WHICHANGED_MAX_TOTAL_EXECUTIONS`, and `WHICHANGED_RETENTION_DAYS` can change those limits.

`WHICHANGED_RUNTIMES` can request additional probes using a comma-separated list of supported executable names. Probe output and process startup add some overhead; unrelated runtimes are not probed unless requested.

## Platform status

The implementation targets Rust 1.85 or newer and uses the local macOS Apple Silicon toolchain during development. Linux CI is configured. Windows and other macOS runner results have not yet been verified. In particular, Windows `.cmd` and `.bat` argument behavior needs cross-platform verification. Platform behavior should be considered experimental until the manual cross-platform workflow has completed successfully.

## Installation

No package is published yet. Build from this repository:

```sh
cargo build --locked --release
./target/release/whychanged --help
```

No Homebrew installation is available in this phase.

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
