# Contributing

Thanks for helping improve WhyChanged. Please keep changes focused, local-first, deterministic, and compatible with the privacy requirements in [SECURITY.md](SECURITY.md).

## Translate the beta TUI

Join [WhyChanged on Crowdin](https://crowdin.com/project/whychanged) to propose
translations. Follow the [localization guide](docs/localization.md) for
placeholders and review. The hourly sync proposes approved changes through a PR.

## Development setup

Install Rust 1.89 or newer with the `rustfmt` and `clippy` components, Git, and
a C compiler supported by `rusqlite`'s bundled SQLite build. On Linux, install
Zsh and Fish to run the shell integration tests locally; routine Linux CI
installs them when absent. Tests use temporary directories and need no database
service or internet access. Some update tests bind TCP sockets on `127.0.0.1`,
so local loopback socket access must be available.

```sh
git clone https://github.com/TigerWorksOSS/whychanged.git
cd whychanged
cargo build --locked
```

If you do not have write access, fork the repository on GitHub and clone your
fork. Create a focused branch from the latest `main` (for example,
`feat/short-description` or `fix/short-description`).

## Validation

Run the routine CI commands before submitting changes:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

CI also runs the release-artifact checks for code changes:

```sh
cargo test --locked --features test-key-store -- --test-threads=1
python3 tests/test_release_artifacts.py
python3 tests/test_release_workflow.py
```

The serial feature-enabled command matches the cross-platform and release CI
jobs; the main CI job runs the same tests without `--test-threads=1`. The
release-artifact checks require Python 3.11 or newer and `bash`. If a command
cannot run on your platform, say which command you skipped and why in the PR.

Use `cargo test <filter>` while iterating. Tests must use temporary directories and must not modify shell configuration, user databases, or the developer environment.

Shell integration changes should be tested with a real supported shell when
available. Keep tests isolated: use temporary home/project directories, do not
edit a user's shell startup files, and do not rely on the caller's history or
environment. State which shell and version were tested in the pull request.

## Conventions

- Keep command execution argv-based; do not reconstruct shell commands.
- Keep collection and comparison logic independent from terminal output.
- Bound filesystem reads and external probes.
- Never store raw environment values or command arguments.
- Add focused regression tests for security, failure-path, and comparison behavior.
- Document actual platform and performance results; do not estimate them as measurements.

## Contribution workflow

1. Search open issues first. For substantial or behavior-changing work, open or
   locate an issue to discuss the approach. Small fixes and documentation
   corrections can go straight to a pull request. Branch from current `main`
   using `feat/…`, `fix/…`, or `chore/…`.
2. Explain the user-facing problem and intended behavior; make a focused change
   and add regression coverage for the behavior changed.
3. Run formatting, Clippy, and tests, including shell integration checks when
   relevant. Record commands and results.
4. Review the full diff for privacy, platform behavior, and failure paths.
5. Open a pull request against `main` with a summary, testing evidence,
   compatibility impact, and privacy/security considerations. Note related
   issues and documentation changes. Respond to review feedback and keep
   commits focused.

### Claiming an issue

The repository’s designated approver can comment `/approve` on an open issue
to add the `approved` label and set its native GitHub issue status to `Todo`.
The bot deletes the command comment once approval succeeds. If anyone else
uses the command, the bot replies that they lack permission and deletes their
command comment.

Comment `/claim` on its own on an open, unassigned issue with the `approved`
label to assign it to yourself and set its native status to `In progress`.
Comment `/unclaim` to remove your assignment and return its status to `Todo`.
Commands preserve an issue that has already advanced to `In review` or a later
status. GitHub sets `In review` when a linked pull request is ready for review
and `Done` when an issue is closed as completed. See GitHub's documentation on
[native issue statuses](https://docs.github.com/en/issues/tracking-your-work-with-issues/learning-about-issues/about-issue-statuses).

You can have up to three open issues assigned to you without a linked open
pull request. An issue stops counting toward the limit when
you link an open pull request to it, close the issue, or unassign yourself.
Use GitHub's Development section to link the pull request or add a closing
keyword such as `Fixes #123` in the pull request description.

Link an open pull request within five days of claiming the issue. The bot
checks hourly and releases expired claims that have no linked open pull
request at the time of the check, returning their status to `Todo`.

## Privacy and security

Never commit secrets, personal data, raw shell history, command output, local
databases, private workflow files, or machine-specific configuration. Sanitize
diagnostics and paths before sharing them. Follow [SECURITY.md](SECURITY.md) to
report vulnerabilities privately.

Use synthetic fixtures, history, commands, and output. Capture screenshots
and recordings from an isolated temporary profile and a synthetic project.
Use a generic account name such as `demo`, a generic hostname, and
`example.com` addresses. Use project-relative paths or supported home-directory
notation in examples. Keep real databases and fingerprint keys out of fixtures.

Capture just the terminal content. Review the final exported image at full size
and review every distinct scene or frame in recordings. Check the title bar,
prompt, tabs, background, backgrounds behind transparent areas, and any
displayed commands or environment data. Strip screenshot EXIF, XMP, and comments
before committing; for example, export a fresh PNG with metadata disabled.
Run `python3 scripts/check_privacy.py` with ExifTool installed. The check
inspects metadata and tracked paths. The visual review is a separate step.

## Commits and sign-off

The repository does not currently require Developer Certificate of Origin
(DCO) sign-off, and its recent commits do not use `Signed-off-by` trailers. Do
not add a sign-off unless a maintainer announces a policy change or requests it
for your contribution. If sign-off is later required, use
`git commit -s` to add the trailer with your real name and email; it certifies
that you have the right to submit the work under the project license.

## Bugs and feature ideas

Use the GitHub bug report or feature request form for actionable reports and proposals.
Include the smallest steps or example that reproduces a bug, along with expected
and actual behavior. Share only sanitized diagnostics; remove secrets, personal
data, and sensitive paths. Use GitHub Discussions for usage questions and
general feedback.
