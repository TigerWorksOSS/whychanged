# Security and privacy

## Reporting a vulnerability

Use [GitHub's private advisory form](https://github.com/TigerWorksOSS/whychanged/security/advisories/new) to report a vulnerability. If the form is unavailable, contact a repository administrator privately through GitHub. Avoid posting exploitable details in a public issue before maintainers have had a chance to respond. Include affected versions, impact, and reproduction details where safe.

## Supported versions

No versioned release or support window exists yet. Security fixes will be documented in the changelog as releases are prepared.

## Local data

Automatic Zsh and Fish tracking are disabled by default and enabled per project. They fingerprint eligible command text in memory; they do not store command text, arguments, output, or shell history. Fish accepts only literal simple command lines and rejects shell expansions and compound syntax before recording. Command text is sent to the helper through stdin, not in process arguments or environment variables, and is not evaluated by WhyChanged. Pending snapshot records are stored in the private local data directory with unique random identifiers and restrictive file permissions. A process killed before the post-execution hook can leave an incomplete record, which is not added to execution history.

`whychanged run -- <command> [args...]` is an explicit wrapper available from any shell. It passes argv directly to the child and stores command identity as a keyed fingerprint. This wrapper is separate from automatic Zsh and Fish integration.

WhyChanged has no telemetry, accounts, cloud storage, or snapshot network client. It stores data in the operating system's application data directory, not in the project database. On Unix, the final data directory is set to mode `0700`, and the fingerprint key and database are set to `0600`; SQLite journal files are protected by the directory. Other platforms rely on their application-data directory permissions. The local fingerprint key is stored beside the database, so a same-user process or anyone who can read both files can test guesses against low-entropy fingerprinted values.

Stored data includes project root paths, project-relative working directories, operating system and architecture, detected runtime version text, executable paths, and bounded ordered PATH entries with resolving entry positions, Git commit and branch names, whether the worktree is clean, command executable basenames, timestamps, durations, exit codes, and keyed fingerprints. Full command arguments, command output, environment values other than bounded PATH metadata, and configuration contents are not persisted. The fingerprint key is created from the operating system secure random source.

Environment tracking uses a built-in allowlist and optional project-configured names. Names with common markers such as `SECRET`, `TOKEN`, `PASSWORD`, or `API_KEY` are filtered as an additional precaution. This is not perfect secret detection: a secret can be placed in an innocuously named variable or appear in runtime output. Snapshots store selected names and keyed fingerprints of their values. Fingerprints show whether a selected value changed; the key reduces disclosure from a database-only copy, but does not protect fingerprints if the key is also exposed. Losing the local key makes old fingerprints incomparable; remove the key only if resetting that history is intended.

Configuration fingerprints are keyed. Snapshot file inputs come from a built-in root-level allowlist and optional explicit project-relative paths in `.whychanged/snapshot.json`. The input list is bounded and must be a regular file. Symlinks and files larger than 4 MiB are skipped. Selected file paths are stored alongside their fingerprints. Project marker files and `.git` discovery do not follow symlinks. No recursive repository scan is performed. Git working-tree details are fingerprinted without persisting status output or filenames when no Git filters are configured; dirty submodule contents are ignored. If Git config contains a clean, smudge, or process filter command, Git state collection is skipped because `git status` can execute those commands. Probe output is drained concurrently and capped at 4 MiB per stream; each probe has a 1.2-second deadline. A descendant process can outlive its direct probe process if it inherits an output pipe, and WhyChanged cannot reliably terminate that descendant on every platform.

## Threat model and limitations

WhyChanged protects against accidental local disclosure through its own stored values. It does not protect data from malware, another process running as the same user, backups, filesystem snapshots, or an administrator. Project paths, branch names, runtime versions, executable paths, timing, and command basenames can still be sensitive. Runtime probes use fixed arguments, bounded output, and a collection deadline. Optional PHP diagnostics accept only supported probe names and retain a version token, module names, or a summary of INI loading. A malicious executable already selected in `PATH` can still execute arbitrary code as the user, including network access. On Windows, Rust may route `.cmd` and `.bat` executables through `cmd.exe`; their argument parsing has platform-specific behavior and has not yet been verified by WhyChanged. WhyChanged itself does not transmit collected snapshots. Terminal and JSON diagnostics visibly escape control characters, but that is not secret detection. WhyChanged does not claim causal proof: reported differences are candidates that may be relevant to a failure.

To reset all history, remove the WhyChanged application data directory and the `.whychanged` marker in non-Git projects. This also removes the local fingerprint key.
