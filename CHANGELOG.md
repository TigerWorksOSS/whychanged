# Changelog

## 0.2.0

- Add annotations to recorded runs, choose comparison baselines, group results by category, and compare retained runs across projects and worktrees. Clarify when snapshots contain no recorded changes.
- Add project-configured snapshot inputs, configurable automatic tracking and diagnostics, additional runtime and package manager probes, and retention cleanup previews.
- Add Windows package distribution through WinGet.
- Protect fingerprint keys with operating system credential storage, preserve fingerprints during migration, and keep retained history readable when key access fails. Bind environment fingerprints to canonical variable names.
- Explain ordered PATH changes and runtime resolution, and notify users when stable WhyChanged updates are available.
- Improve Zsh command detection for leading whitespace and quoted executable paths.

## 0.1.1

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
