## Summary

<!-- What problem does this change solve? -->

## Testing

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --locked --all-targets -- -D warnings`
- [ ] `cargo test --locked --features test-key-store`
- [ ] `python3 tests/test_release_artifacts.py` and `python3 tests/test_release_workflow.py` (for code changes)
- Additional evidence or reason checks were not run:

## Compatibility and documentation

- [ ] User-visible behavior and compatibility impact are described, including
      platforms or shells affected
- [ ] Documentation is updated, or no documentation change is needed

## Privacy and security

- [ ] No secrets, private data, or machine-specific configuration added
- [ ] Fixtures and examples use synthetic data. Any new or changed media was
      reviewed at full size, including window chrome and animation frames,
      and checked for embedded metadata.
- [ ] Security and privacy implications considered (describe below)
- [ ] No new network access, data collection, or permissions without documenting the impact

<!-- Note relevant considerations or write “None”. -->

## Review notes

- [ ] Related issue is linked, if applicable
- [ ] Change is focused and ready for review
