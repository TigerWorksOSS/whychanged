# Changelog

## 0.5.0

- Manage tracked projects in the TUI: toggle automatic tracking, deinitialize project setup while keeping history, or forget a project and remove its history. Destructive actions require typed confirmation.
- Add `whychanged deinit` and `whychanged forget` for project-scoped setup and history management, with safeguards for unexpected and unsafe paths.
- Apply consistent semantic colors to human-readable CLI output while keeping JSON and redirected output plain and honoring `NO_COLOR`.
- Refresh the reviewed TUI translations across all 14 supported catalog languages.

## 0.4.0

- Customize the TUI with light and dark themes, and adjust settings with a guided first launch. Preferences save safely while the app is running.
- Include all 14 reviewed language catalogs with complete coverage of the TUI.
- Improve Windows credential handling and update the bundled SQLite and TUI dependencies while retaining Rust 1.89 compatibility.

## 0.3.1

- Keep Windows Installer banner text clear so wizard headings and descriptions remain readable.
- Fix distribution health checks when GitHub issues have no body or the step summary path is unavailable.
- Make crates.io publication checks and verified retry runs more reliable.
- Update Rust and GitHub Actions dependencies.

## 0.3.0

- Run `whychanged tui` in an interactive terminal to browse local history. Confirm the beta notice on first launch. Switch projects, search runs, filter failures, explore durations and inspect snapshots and runtime diagnostics. Compare against a matching success or pin a baseline. Empty history now shows how to record a command and refresh.
- Press `l` to choose a language or follow the system locale. The TUI bundles English and 14 community translations. Crowdin synchronization checks hourly for approved updates. Missing messages fall back to English.
- Install on Windows x64 or ARM64 with the matching unsigned MSI. Choose a destination and optional PATH registration. Upgrades preserve user history and settings. Verify the adjacent SHA-256 checksum before installation.
- Improve Zsh handling of quoted executable paths, prevent duplicate shell records on retries, and return status 126 for permission-denied launches on Unix.
- Fix Go version detection, restore the signal mask for Git probes and handle an empty data directory override. Retry interrupted reads and clean up orphaned snapshots and projects on save.
- Improve sensitive environment name detection, sanitize repository media and check privacy in CI. Review paths, branch names and runtime details before sharing a terminal capture.
- Introduce the official WhyChanged logo, daily distribution checks and a gated crates.io Trusted Publishing workflow.

Thanks to TakkyTiggerTTT, TiggerTakkyTTT and the Crowdin translators and proofreaders.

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
