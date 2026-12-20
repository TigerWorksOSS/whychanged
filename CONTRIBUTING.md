# Contributing

Thanks for helping improve WhyChanged. Please keep changes focused, local-first, deterministic, and compatible with the privacy requirements in [SECURITY.md](SECURITY.md).

## Development setup

- Install Rust 1.85 or newer with `rustfmt` and `clippy` components.
- Clone the repository and work on a branch.
- No database service, network access, or system package is needed for tests.

## Validation

Run the routine CI commands before submitting changes:

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Use `cargo test <filter>` while iterating. Tests must use temporary directories and must not modify shell configuration, user databases, or the developer environment.

## Conventions

- Keep command execution argv-based; do not reconstruct shell commands.
- Keep collection and comparison logic independent from terminal output.
- Bound filesystem reads and external probes.
- Never store raw environment values or command arguments.
- Add focused regression tests for security, failure-path, and comparison behavior.
- Document actual platform and performance results; do not estimate them as measurements.

## Contribution workflow

1. Explain the user-facing problem and intended behavior.
2. Make the smallest complete change and add regression coverage.
3. Run formatting, Clippy, and the test suite.
4. Review the full diff for privacy, platform behavior, and failure paths.
5. Submit a pull request with test results and known limitations.
