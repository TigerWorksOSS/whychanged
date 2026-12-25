# Contributing

Thanks for helping improve WhyChanged. Please keep changes focused, local-first, deterministic, and compatible with the privacy requirements in [SECURITY.md](SECURITY.md).

## Development setup

- Install Rust 1.85 or newer with `rustfmt` and `clippy` components.
- Install Git and a C compiler supported by `rusqlite`'s bundled SQLite build.
- Clone the repository, then create a focused branch from `main` (for example,
  `feat/short-description` or `fix/short-description`).
- No database service or network access is needed by the test suite. Zsh and
  Fish are needed for shell integration tests; routine Linux CI installs them
  when absent.

## Validation

Run the routine CI commands before submitting changes:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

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

1. Open or locate an issue for substantial work, then branch from current
   `main` using `feat/…`, `fix/…`, or `chore/…`.
2. Explain the user-facing problem and intended behavior; make a focused change
   and add regression coverage for the behavior changed.
3. Run formatting, Clippy, and tests, including shell integration checks when
   relevant. Record commands and results.
4. Review the full diff for privacy, platform behavior, and failure paths.
5. Open a pull request against `main` with a summary, testing evidence, and
   privacy/security considerations. Respond to review feedback and keep commits
   focused.

### Claiming an issue

The repository’s designated approver can comment `/approve` on an open issue
to add the `approved` label. The bot deletes the command comment once the
label is in place. If anyone else uses the command, the bot replies that
they lack permission and deletes their command comment.

Comment `/claim` on its own on an open, unassigned issue with the `approved`
label to assign it to yourself. The bot replies when it assigns you. Comment `/unclaim` to remove
your assignment. You can have up to three open issues assigned to you without a
linked open pull request. An issue stops counting toward the limit when
you link an open pull request to it, close the issue, or unassign yourself.
Use GitHub's Development section to link the pull request or add a closing
keyword such as `Fixes #123` in the pull request description.

Link an open pull request within five days of claiming the issue. The bot
checks hourly and releases expired claims that have no linked open pull
request at the time of the check.

## Privacy and security

Never commit secrets, personal data, raw shell history, command output, local
databases, private workflow files, or machine-specific configuration. Sanitize
diagnostics and paths before sharing them. Follow [SECURITY.md](SECURITY.md) to
report vulnerabilities privately.

## Commits and sign-off

Follow the existing repository history's commit message and sign-off
conventions. Do not add a sign-off unless the repository or a maintainer
requires it for the contribution.

## Bugs and feature ideas

Use the GitHub bug report or feature request form. Include a minimal
reproduction and sanitized diagnostics for bugs; describe the problem and
desired behavior for proposals.
