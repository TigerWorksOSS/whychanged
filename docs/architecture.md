# Architecture

## Execution and snapshot lifecycle

`run` resolves the project and current working-directory context, opens the per-user SQLite store, captures a snapshot, and then starts the requested executable directly with its argument vector. Standard input/output/error are inherited. On Unix, WhyChanged forwards `SIGINT` and `SIGTERM` to the direct child and records its resulting status. Tracking setup and storage errors are fail-open: the command still runs, and a warning explains that history was not recorded.

The snapshot is intentionally shallow and bounded. It records platform identifiers, the project root and relative working directory, project-relevant runtime versions and executable paths, a bounded ordered list of PATH entries, keyed fingerprints of allowlisted environment variables, keyed fingerprints of selected root files, and Git commit/branch/clean state when Git configuration has no clean, smudge, or process filter commands. Git status can execute configured filters, so WhyChanged checks Git config names first and omits Git state if any such command is configured. It ignores dirty submodule contents so status does not recurse into another repository. Runtime probe output is drained concurrently, retained up to 4 MiB per stream, and collected under a 1.2-second deadline per probe. Probes run in groups of at most four; Git status collection runs alongside them. A descendant that inherits a probe pipe can outlive the direct probe process. Manifest, lockfile, and tool-version markers select relevant runtimes. Git metadata selects the Git probe. The `WHICHANGED_RUNTIMES` setting adds probes explicitly.

## Update checks

The explicit wrapper and interactive shell completion hooks consult a per-user
cache once the tracked command has finished. The automatic path uses a
non-blocking file lock and reserves a short lease before starting a detached
worker. The worker verifies the lease and current setting under the same lock
before making a bounded HTTPS request. The foreground uses cached metadata and
records a notification marker before writing a notice to stderr. No worker
inherits the shell's terminal streams. Update settings, release metadata, and
notification markers live under `updates/` beside the history database.

## Runtime probes

WhyChanged selects these probes when it can fingerprint any of the listed
project-root files.

| Ecosystem | Project markers | Executables |
| --- | --- | --- |
| Ruby | `Gemfile`, `Gemfile.lock`, `.ruby-version` | `ruby`, `bundle` (Bundler) |
| .NET | `global.json`, `Directory.Build.props`, `Directory.Build.targets` | `dotnet` (SDK version) |
| PHP | `composer.json`, `composer.lock`, `.php-version` | `php`, `composer` |

Use `WHICHANGED_RUNTIMES` to opt into individual executables on projects
without these markers. For example, set `WHICHANGED_RUNTIMES=dotnet` for a
repository with only a solution file or nested project files. Each selected
executable is resolved on `PATH` and invoked with `--version`. A successful
probe records the executable path and the first line of version output.
Missing executables, failed commands, empty version lines, and timeouts are
silently omitted. See the detected versions with `whychanged doctor`.

### Project-specific PHP diagnostics

Create `.whychanged/runtime-probes.json` under the initialized project root
(or the Git checkout root) to enable optional diagnostics:

```json
{
  "probes": ["php-version", "php-modules", "php-ini"]
}
```

| Probe | PHP argument | Fields retained |
| --- | --- | --- |
| `php-version` | `--version` | The PHP version token |
| `php-modules` | `-m` | Sorted PHP and Zend module names |
| `php-ini` | `--ini` | Whether a configuration file was loaded, whether a scan directory is configured, and the number of additional INI files parsed |

Use any subset of these names. The file must be regular JSON no larger than
4 KiB. Duplicate probe names are deduplicated. Unknown fields or probe names
invalidate the configuration. Symlinks, oversized files, and malformed
configuration are ignored. The probes use fixed arguments and resolve PHP
on `PATH`. On Windows these modes accept a native `php.exe` and skip batch
launchers. Marker-based versions and `WHICHANGED_RUNTIMES` continue to work
independently.

See current results with `whychanged doctor` and recorded results with
`whychanged show <run-id>`. Both support `--json`, where the optional
`runtime_diagnostics` object is keyed by probe name. Each result has a
`status` of `version`, `modules`, or `ini` when it contains the fields above.
`unavailable` means PHP was not found for the probe. `incomplete` means PHP
could not be run successfully, exceeded the time or output limit, or returned
output outside the supported format. PHP lookup checks a 1.2-second budget
between filesystem checks. Execution has a separate 1.2-second deadline per
mode and a 4 MiB cap per output stream. The optional modes run concurrently
with one another and with the existing snapshot probes.

The parser uses stdout and accepts LF and CRLF line endings. It retains
only the listed fields. PHP warnings, INI paths and contents, and raw output
are omitted. Optional probes cannot change the tracked command's exit
status. Historical snapshots with no diagnostic entries still load.

## Project and command identity

The nearest ancestor containing a regular `.git` file or directory is the Git project root; `.git` symlinks are ignored. A worktree's canonical checkout path gives it its own project identity, including linked Git worktrees. In a non-Git folder, `init` creates `.whychanged/project` without following marker-directory or marker-file symlinks; nested directories find the nearest valid marker. `deinit` removes only recognized regular files in `.whychanged`, leaves unknown files and symlinks untouched, and does not modify the global history database. Git projects remain discoverable through `.git`; non-Git projects can reuse their deterministic project ID and history after a later `init`. Project IDs are deterministic hashes of canonical root paths, while command and working-directory identities are keyed fingerprints.

Explicit wrapper command identity hashes the argv bytes with an installation-local key. Automatic shell command identity hashes the accepted command-line bytes. Only the executable basename is shown and stored. Arguments are not stored. The working directory is represented by a keyed fingerprint of its path relative to the project root, so a successful run in a sibling directory cannot become the baseline for a failure.

## Storage schema

The database has a monotonically versioned schema using SQLite `PRAGMA user_version`.

- `projects` stores a project ID, its local root path, and first registration time.
- `snapshots` stores deduplicated JSON snapshot metadata and a keyed content fingerprint.
- `executions` stores project/snapshot references, keyed command and directory identities, a safe command label, timing, and exit status.
- `retention_cleanup` stores the timestamp and execution counts by reason for the latest cleanup that removed executions.

Indexes support latest project runs and same-command/same-directory baseline lookup. Each execution write and its retention pruning are transactional. SQLite has a busy timeout and WAL mode. Old executions are pruned by age and count, and all snapshots with no remaining execution are deleted, including after global pruning across projects. Defaults are 365 days, 1,000 executions per project, and 50,000 total executions, configurable with `WHICHANGED_RETENTION_DAYS`, `WHICHANGED_MAX_EXECUTIONS`, and `WHICHANGED_MAX_TOTAL_EXECUTIONS`. Empty project rows are capped at 10,000.

## Comparison engine

On a failed run, the baseline is the newest earlier successful execution with the same project, keyed command identity, and keyed working-directory identity. Comparisons report runtime version/path changes, selected file changes, allowlisted environment additions/removals/fingerprint changes, Git commit and branch changes, and working-tree changes. Secret-bearing fingerprint values and file contents are not printed. PATH comparisons match duplicate occurrences in order using entry fingerprints from native path bytes. The existing runtime lookup records the winning entry as it finds the executable. Windows lookup uses native filesystem case handling and PATHEXT order. Older snapshots and truncated entry lists retain the PATH fingerprint comparison and report unavailable or incomplete coverage for ordered differences. Changes are correlations and never claimed to be causes.

## Privacy model

The key-store module resolves the installation's credential before collecting a snapshot. The default adapters use macOS Keychain, Windows Credential Manager, or Linux Secret Service. Existing installations and explicitly selected private-file installations can use a local file. Native access is bounded and non-interactive. A capture without a usable key skips the execution write, so an unavailable store cannot turn a missing capture into apparent environment removals. `recording-status.json` stores only whether the latest `run` was recorded and, on key failure, a normalized reason such as `keystore-denied`; it contains no command or environment data. Reading retained runs by ID or project does not require key access. See [security and privacy](../SECURITY.md) for migration and downgrade details. File contents, selected environment values other than bounded PATH metadata, and working-tree status output are read in process memory and not persisted. Raw command args are passed directly to the child and represented in history only by a keyed identity. WhyChanged has no snapshot transmission code. JSON output follows the same storage model and includes metadata needed for diagnostics, so it should be handled like local development metadata.

Default and project-configured environment inputs use HMAC-SHA-256 with the existing local fingerprint key. Version 1 authenticates the ASCII bytes `WhyChanged/environment/v1` followed by a zero byte, the canonical name's byte length as an unsigned 64-bit big-endian integer, the name's UTF-8 bytes, the value's byte length in the same format, and the value's `OsStr::as_encoded_bytes()` bytes. This preserves non-UTF-8 values without lossy conversion. Names are ASCII-uppercased on Windows and retain their case elsewhere. The snapshot map uses the canonical name as its key and stores `hmac-sha256-v1:` followed by the lowercase hex digest as its value.

Existing snapshots retain their unprefixed, value-only keyed BLAKE3 fingerprints. Comparisons still detect additions and removals by name. For a name present on both sides, comparisons check the digests only when their formats match. When a value comparison is skipped, text output reports the format mismatch and compare, diff, and timeline JSON expose `environment_fingerprint_formats_differ`. No database migration or historical rehash is needed.

The fingerprint format identifies a digest that was recorded. Key-access failures require a separate capture outcome so that missing evidence cannot appear as variable removals. Key storage and unavailable-key handling are tracked in [issue #54](https://github.com/TigerWorksOSS/whychanged/issues/54).

## Platform boundary and performance

Application data paths and Unix file permissions live in `platform`. Runtime discovery uses `PATH` and direct process invocation rather than building a shell command string. On Windows, Rust may route `.cmd` and `.bat` files through `cmd.exe`; argument parsing for those launchers is platform-specific and remains unverified. Git root discovery uses `.git` metadata, including worktree `.git` files. Git status disables fsmonitor and optional index writes. Snapshot file checks inspect built-in files and explicit project-configured paths, with reads capped at 4 MiB. Probe time is bounded; child command execution is never wrapped in that probe timeout.

The local measurement example records startup, collection, comparison, SQLite work, tracked-command overhead, and executable size. Current measurements and their conditions are in [performance.md](performance.md). They are local observations and do not establish cross-platform or CI performance.

## Zsh integration

`preexec` sends command text to the CLI over stdin. The CLI checks a conservative command allowlist, fingerprints the text using the installation key, captures the existing environment snapshot, and writes a random-ID pending record with private permissions. `precmd` submits that ID and Zsh's original `$?`; the CLI verifies that the same key is available and finalizes the record through `Storage::save_execution`. Each shell keeps its own pending ID, so concurrent sessions do not share mutable shell state. Raw command text is not written to disk or put in process arguments/environment. Interrupted shells may leave an unfinalized private record; it is not treated as an execution.

Zsh command identity is the accepted textual command line, not argv. The helper rejects pipelines, compound syntax, and multiline input.

## Fish integration

`fish_preexec` provides the full interactive command line as its first event argument. The Fish handler sends that text to `shell begin --fish` over stdin. The Fish-specific validator accepts only literal simple command lines with a leading allowlisted executable; it rejects control characters, shell operators, quoting, escapes, variables, command substitutions, and glob syntax. The hook also skips a command name shadowed by a Fish function. Unsupported command lines therefore cannot create a baseline under the identity of a supported simple command.

Fish keeps the returned random pending ID in a global variable scoped to that Fish process. `fish_postexec` receives the command line and starts with the command's original `$status`; the handler saves it before invoking WhyChanged and returns it afterward. Existing event handlers remain registered, repeated sourcing does not register duplicate handlers, and separate shells do not share pending IDs. If Fish is interrupted while a tracked command is still running, its resulting status (including the usual interrupt status) is finalized by the postexec handler. A shell killed before finalization leaves only a private pending record, which is discarded after seven days on a later eligible begin.

## Explicit wrapper

`whychanged run -- <command> [args...]` is independent of automatic shell integration. It passes argv directly to the child and uses the same snapshot, pending execution, and storage/finalization model. Automatic integration is currently supported in Zsh and Fish.

## Forgetting a project

Project removal uses the same allowlist as `deinit`. `forget` acquires a SQLite
writer transaction, removes the selected project's runs, and removes snapshots
that no remaining run references. Shared snapshots keep their IDs and payloads.
It removes local setup and matching pending shell captures before committing.
Statement failures before local cleanup leave files alone. A filesystem error
rolls back SQLite changes, while removed files stay removed. If commit fails,
retry from the same confirmed root.

The database keeps a generation counter indexed by deterministic project ID,
without the root path or history. Explicit runs and shell captures read the
generation before capture and verify it inside the write transaction. Shell
captures also require the automatic tracking flag at publication and save.
The CLI messages are English. The TUI's localized Projects screen calls the
shared project and storage operations for tracking changes, deinit, and forget.
Destructive actions display a canonical root and require typing an action word
before the shared cleanup runs.
