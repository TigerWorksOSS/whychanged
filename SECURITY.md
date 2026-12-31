# Security and privacy

## Reporting a vulnerability

Use [GitHub's private advisory form](https://github.com/TigerWorksOSS/whychanged/security/advisories/new) to report a vulnerability. If the form is unavailable, contact a repository administrator privately through GitHub. Avoid posting exploitable details in a public issue before maintainers have had a chance to respond. Include affected versions, impact, and reproduction details where safe.

## Supported versions

No supported-version schedule is published. Security fixes and affected versions will be documented in the changelog as releases are prepared.

## Update checks

Automatic update checks are enabled by default. To prevent all automatic update
requests, run `whychanged update disable` in your user profile. The explicit
`whychanged update check` command still works after opting out.

WhyChanged makes a direct, certificate-verified HTTPS request to the official
TigerWorksOSS/whychanged latest-release API. It sends a fixed application user
agent and accepts only a stable version from release metadata. GitHub receives
ordinary network metadata, including the requesting IP address. Update checks
send no tokens, telemetry, repository paths, command history, snapshots, or
machine identifiers. WhyChanged constructs the release URL itself and never
downloads or executes release assets.

## Local data

Automatic Zsh and Fish tracking are disabled by default and enabled per project. They fingerprint eligible command text in memory; they do not store command text, arguments, output, or shell history. Fish accepts only literal simple command lines and rejects shell expansions and compound syntax before recording. Command text is sent to the helper through stdin, not in process arguments or environment variables, and is not evaluated by WhyChanged. Pending snapshot records are stored in the private local data directory with unique random identifiers and restrictive file permissions. A process killed before the post-execution hook can leave an incomplete record, which is not added to execution history.

`whychanged run -- <command> [args...]` is an explicit wrapper available from any shell. It passes argv directly to the child and stores command identity as a keyed fingerprint. This wrapper is separate from automatic Zsh and Fish integration.

WhyChanged keeps history in the operating system's application data directory. On Unix it sets the final data directory to mode `0700` and the SQLite database to `0600`. The private directory also protects SQLite journals and pending shell snapshots. SQLite temporary tables and indexes use memory. Windows relies on the application data directory's access control.

Stored data includes project root paths, project-relative working directories, operating system and architecture, detected runtime version text, executable paths, and bounded ordered PATH entries with resolving entry positions, Git commit and branch names, whether the worktree is clean, command executable basenames, timestamps, durations, exit codes, and keyed fingerprints. Full command arguments, command output, environment values other than bounded PATH metadata, and configuration contents are not persisted. The fingerprint key is created from the operating system secure random source.

Environment tracking uses a built-in allowlist and optional project-configured names. WhyChanged filters names with common markers such as `SECRET`, `TOKEN`, `PASSWORD`, and `API_KEY`. This is not perfect secret detection because a secret can be placed in an innocuously named variable or appear in runtime output. Snapshots store selected names and keyed fingerprints of their values. Fingerprints show whether a selected value changed, and the key reduces disclosure from a database-only copy.

Configuration fingerprints are keyed. Snapshot file inputs come from a built-in root-level allowlist and optional explicit project-relative paths in `.whychanged/snapshot.json`. The input list is bounded and must be a regular file. Symlinks and files larger than 4 MiB are skipped. Selected file paths are stored alongside their fingerprints. Project marker files and `.git` discovery do not follow symlinks. No recursive repository scan is performed. Git working-tree details are fingerprinted without persisting status output or filenames when no Git filters are configured; dirty submodule contents are ignored. If Git config contains a clean, smudge, or process filter command, Git state collection is skipped because `git status` can execute those commands. Probe output is drained concurrently and capped at 4 MiB per stream; each probe has a 1.2-second deadline. A descendant process can outlive its direct probe process if it inherits an output pipe, and WhyChanged cannot reliably terminate that descendant on every platform.

## Fingerprint key storage

WhyChanged uses the OS's secure random source to generate a 32-byte key. New histories use the current user's default Keychain on macOS, a local-machine generic credential in Windows Credential Manager, or the default collection of an already running freedesktop Secret Service on a local Unix D-Bus socket on Linux. Linux uses Secret Service's plain session transport on that socket and relies on the provider for at-rest protection.

Existing `fingerprint.key` histories continue to use the original file until you migrate them. On a system or CI runner without a usable credential store, set `WHICHANGED_KEY_BACKEND=file` before the first capture in a private data directory. On platforms with no native adapter, WhyChanged defaults to the private file. The file is created with mode `0600` on Unix. On Windows, use a directory with a user-private inherited ACL, such as the default application data directory under a private profile. A file-backed key stays beside its database and has the protection of its filesystem permissions and any disk or volume encryption. Keep that directory out of shared workspaces, caches, and published CI artifacts.

Explicit runs and automatic hooks use the same non-interactive key access, even with a TTY. WhyChanged gives key access 900 ms and does not open authentication prompts. For a locked store, denied or cancelled access, or a timeout, WhyChanged reports the capture as **not recorded** and preserves the child command's output and exit status. It does not switch a native history to a file or create a replacement credential. Use `whychanged doctor` to check access. `whychanged timeline`, `whychanged show`, and `whychanged compare` can still read retained records while the store is unavailable. Commands such as `status` and `diff` need the key to match the current directory to a stored fingerprint.

### Migration, downgrade, and rotation

Run `whychanged migrate-key` with the native store available to move an existing file key. The command copies the same 32 bytes into the store, reads them back, commits a local backend marker atomically, and then removes the file. Before the marker commits, WhyChanged still uses the original file and a retry reuses a matching credential. After the marker commits, WhyChanged uses the verified credential, even when the file is still present. Re-run the migration to finish cleanup after an interruption. SQLite rows and their fingerprints need no rewrite. Avoid using older binaries against the same history during migration.

Before downgrading to a version that predates native storage, run `whychanged restore-file-key` while its credential is accessible. This writes a private copy of the same key for the old version. New versions continue to use the native credential. Run `whychanged migrate-key` again when the file copy is no longer needed. Keychain backup and restore procedures depend on the platform. Back up any retained key material as a secret.

WhyChanged does not rotate a key within a retained history. To start a new history with a new key, choose a new private `WHICHANGED_DATA_DIR`. Keep the old database and its matching key if you need that history. Deleting an installed credential leaves its history readable and prevents new captures until the original credential is restored. To remove a history entirely, remove its data directory and the corresponding native credential through the OS if one exists. Remove the `.whychanged` marker in non-Git projects if you also want to remove the project setup.

## Threat model and limitations

The beta TUI reads local history without probing runtimes or checking for
updates. It stores beta acceptance and language preferences locally. SQLite
can create WAL sidecars. Treat the database, sidecars and screen recordings
as sensitive, even when environment values are hidden.

WhyChanged protects against accidental local disclosure through its own stored values. OS-backed protection helps when an attacker obtains a copy of the history directory without access to the credential store. A process running as the same user can still ask WhyChanged to fingerprint inputs and, subject to OS controls, can request the credential. Administrators, malware, crash dumps, backups, or filesystem snapshots may expose either the data or the key. Unlinking a migrated file does not erase older copies. Project paths, branch names, runtime versions, executable paths, timing, and command basenames can still be sensitive. Runtime probes use fixed arguments, bounded output, and a collection deadline. Optional PHP diagnostics accept only supported probe names and retain a version token, module names, or a summary of INI loading. A malicious executable already selected in `PATH` can still execute arbitrary code as the user, including network access. On Windows, Rust may route `.cmd` and `.bat` executables through `cmd.exe`; their argument parsing has platform-specific behavior and has not yet been verified by WhyChanged. WhyChanged itself does not transmit collected snapshots. Terminal and JSON diagnostics visibly escape control characters, but that is not secret detection. WhyChanged does not claim causal proof: reported differences are candidates that may be relevant to a failure.
