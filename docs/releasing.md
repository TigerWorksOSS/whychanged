# Releasing

Push a `vMAJOR.MINOR.PATCH` tag to run `.github/workflows/release.yml`. Each
supported target builds with Rust 1.85.0 and `Cargo.lock`, then publishes a
platform archive and adjacent SHA-256 file on a GitHub Release. The publish job
creates the release only after all five builds succeed. Re-running a tag that
already has a release will fail rather than overwrite release assets.

Supported artifacts:

| Platform | Archive |
| --- | --- |
| macOS ARM64 | `whychanged-aarch64-apple-darwin.tar.gz` |
| macOS x86_64 | `whychanged-x86_64-apple-darwin.tar.gz` |
| Linux x86_64 (glibc) | `whychanged-x86_64-unknown-linux-gnu.tar.gz` |
| Linux ARM64 (glibc) | `whychanged-aarch64-unknown-linux-gnu.tar.gz` |
| Windows x86_64 (MSVC) | `whychanged-x86_64-pc-windows-msvc.zip` |

For a Homebrew release, update `packaging/homebrew/whychanged.rb` in
`TigerWorksOSS/homebrew-tap`: set `version` to the tag without `v` and replace
each platform's checksum placeholder with the first field from the matching
release `.sha256` asset. Keep the archive name and URL aligned with the
release. Run `brew audit --strict --online ./Formula/whychanged.rb` and
`brew install --build-bottle ./Formula/whychanged.rb` plus `brew test
whychanged` on available macOS and Linux hosts before publishing the tap
change. The source repository intentionally does not publish to or require a
tap token; release assets are public and Homebrew formula updates are reviewed
as ordinary tap changes.

## Security and operations

The workflow only runs for version-shaped tags, uses a read-only token for
build jobs, grants `contents: write` only to the final release job, and uses
the built-in `GITHUB_TOKEN`. It has no third-party release service or stored
secrets. Actions are pinned to full commit SHAs. Release builds are not part
of pull request or routine CI runs. Archives contain the executable, README,
and license only; checksums are published beside them.

All five builds run concurrently. A release consumes approximately 2.5–5
GitHub-hosted runner hours depending on cache state and platform build times
(five jobs with a 30-minute timeout, plus a short publish job). This estimate
is operational planning, not a measured bill. Standard GitHub-hosted runner
usage and public repository allowances apply; no paid service is introduced.

Linux artifacts use the runner's glibc baseline and are not musl/static
builds. Windows behavior, including `.cmd`/`.bat` child invocation, remains
subject to the project's cross-platform verification; the binary distribution
does not claim those semantics are fully validated. macOS x86_64 depends on
GitHub continuing to provide the `macos-15-intel` runner label.
