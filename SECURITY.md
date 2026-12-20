# Security and privacy

## Reporting a vulnerability

If GitHub private vulnerability reporting is enabled for this repository, use [its private advisory form](https://github.com/TigerWorksOSS/whychanged/security/advisories/new). Avoid posting exploitable details in a public issue before maintainers have had a chance to respond.

## Supported versions

No versioned release or support window exists yet. Security fixes will be documented in the changelog as releases are prepared.

## Local data

WhyChanged is offline and has no telemetry, accounts, cloud storage, or mandatory integrations. It stores data in the operating system's application data directory, not in the project database. The database and fingerprint key are placed in a user-only directory, and the key/database files receive user-only permissions on Unix. SQLite journal files are protected by that directory.

Stored data includes project root paths, project-relative working directories, operating system and architecture, detected runtime version text and executable paths, Git commit and branch names, whether the worktree is clean, command executable basenames, timestamps, durations, exit codes, and keyed fingerprints. Full command arguments, command output, environment values, and configuration contents are not persisted. The fingerprint key is created from the operating system secure random source.

The tracked environment list is a fixed allowlist. Names with common markers such as `SECRET`, `TOKEN`, `PASSWORD`, or `API_KEY` are filtered as an additional precaution. This is not perfect secret detection: a secret can be placed in an innocuously named variable or appear in runtime output. Fingerprints can show that a selected value changed but do not reveal the value. Losing the local key makes old fingerprints incomparable; remove the key only if resetting that history is intended.

Configuration fingerprints are keyed and only files from a small root-level allowlist are read. Symlinks and files larger than 4 MiB are skipped. No recursive repository scan is performed. Git working-tree details are fingerprinted without persisting status output or filenames.

## Threat model and limitations

WhyChanged protects against accidental local disclosure through its own stored values. It does not protect data from malware, another process running as the same user, backups, filesystem snapshots, or an administrator. Project paths, branch names, runtime versions, executable paths, timing, and command basenames can still be sensitive. User-supplied runtime executables are invoked with a version flag and a bounded timeout; a malicious executable already selected in `PATH` can still execute arbitrary code as the user. WhyChanged does not claim causal proof: reported differences are candidates that may be relevant to a failure.

To reset all history, remove the WhyChanged application data directory and the `.whychanged` marker in non-Git projects. This also removes the local fingerprint key.
