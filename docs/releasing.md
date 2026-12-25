# Releasing

Push a `vMAJOR.MINOR.PATCH` tag matching the package version to run
`.github/workflows/release.yml`. The workflow rejects tags with nonnumeric or
zero-padded version components and tags that differ from `Cargo.toml`. Each
supported target builds with Rust 1.85.0 and `Cargo.lock`, then publishes a
platform archive and adjacent SHA-256 file on a GitHub Release. Before
publishing, the workflow checks every checksum and confirms each archive has
the expected root-level executable, README, and license. The publish job
creates the release only after all five builds and artifact checks succeed.
Re-running a tag that already has a release will fail rather than overwrite
release assets.

Supported artifacts:

| Platform | Archive |
| --- | --- |
| macOS ARM64 | `whychanged-aarch64-apple-darwin.tar.gz` |
| macOS x86_64 | `whychanged-x86_64-apple-darwin.tar.gz` |
| Linux x86_64 (glibc 2.39+) | `whychanged-x86_64-unknown-linux-gnu.tar.gz` |
| Linux ARM64 (glibc 2.39+) | `whychanged-aarch64-unknown-linux-gnu.tar.gz` |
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

## Scoop distribution

The [official Scoop bucket](https://github.com/TigerWorksOSS/scoop-bucket)
packages the Windows x64 ZIP from published stable releases. Its updater verifies
the ZIP against the release SHA-256 and opens a manifest PR for review. See the
[installation instructions](../README.md#windows-x64-with-scoop) for installing,
upgrading, and uninstalling with Scoop.

## Security and operations

The `Distribution health` workflow in this repository checks the latest stable
GitHub Release against crates.io, the Homebrew tap, the Scoop bucket, and the
website once a day. It also downloads each release archive and compares its
SHA-256 with the published checksum and package manifests. A mismatch inside
the first 72 hours is reported in the Actions summary while downstream package
updates are given time to land. Persistent mismatches create or update one
tracking issue; a fully successful check closes that monitor-created issue.
Network or API failures are reported as an incomplete check and do not create
or close issues. The workflow can also be run with **Actions → Distribution
health → Run workflow**.

The workflow only runs for version-shaped tags, uses a read-only token for
build jobs, grants `contents: write` only to the final release job, and uses
the built-in `GITHUB_TOKEN`. It has no third-party release service or stored
secrets. Actions are pinned to full commit SHAs. Release builds are not part
of pull request or routine CI runs. All checkouts disable credential
persistence. Archives contain the executable, README, and license
only; checksums are published beside them and verified before publication.
The checksums are not signed release attestations; they detect asset
corruption and provide the static hashes Homebrew needs, but are distributed
with the same GitHub Release.

All five builds run concurrently with 30-minute timeouts. The tag validation
and publish jobs have 5- and 10-minute timeouts. These limits are not a
measured build-time or billing estimate; GitHub billing rates vary by runner
type. Standard GitHub-hosted runner usage and public repository allowances
apply; no paid service is introduced.

Linux artifacts use the runner's glibc baseline and are not musl/static
builds. Windows behavior, including `.cmd`/`.bat` child invocation, remains
subject to the project's cross-platform verification; the binary distribution
does not claim those semantics are fully validated. macOS x86_64 depends on
GitHub continuing to provide the `macos-15-intel` runner label.
