# Changelog

## 0.1.1 — Unreleased

- Protect fingerprint keys with the operating system credential store and preserve existing fingerprints during migration. Skip captures when key access fails while keeping retained history readable.
- Fix working-tree fingerprints so repeated edits to already-dirty files are detected, and include untracked file contents in snapshots.
- Keep tracked file fingerprints when untracked-file enumeration is incomplete, and avoid Git FSMonitor affecting the bounded probe.
- Improve Zsh tracking for path-qualified commands and repeated spaces; expand cross-platform and shell integration coverage.
- Preserve compatibility with snapshots created by v0.1.0.

Contributors: TakkyTiggerTTT, TiggerTakkyTTT.

## 0.1.0

- Add opt-in per-project Zsh automatic command tracking and shell status integration.
- Add opt-in per-project Fish automatic command tracking with native preexec/postexec events, conservative syntax filtering, and private pending execution records.

- Initial local-first CLI for explicit command tracking.
- Added project-aware environment snapshots, local SQLite history, historical comparison, and privacy-preserving fingerprints.
- Added diagnostic commands, JSON output, tests, and GitHub Actions validation.
- Hardened project marker handling, diagnostic control-character output, interrupted command recording, probe output bounds, and global snapshot retention.
