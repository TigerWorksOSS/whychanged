# Release operations

This playbook covers stable releases from the WhyChanged source repository and
the follow-up work in the Homebrew, Scoop, and website repositories. Check the
workflow run and each distribution before announcing availability.

## People and approvals

- Release tags must be pushed by an authorized maintainer with repository
  write access. The release workflow does not check a separate maintainer
  list; use the repository's current access settings and `.github/CODEOWNERS`
  to identify maintainers and code owners.
- The `crates-io` GitHub Environment gates OIDC publication. Check its current
  required reviewers in repository settings. A reviewer other than the
  workflow initiator must approve because self-review is disabled.
- Homebrew formula changes and Scoop manifest changes go through their own PRs
  and review/checks in those repositories. Do not treat a source release as
  approval to merge a packaging PR.
- Main has no branch protection reported by GitHub's branch-protection API at
  the time this guide was checked. Follow the repository's current PR and
  review settings; CODEOWNERS alone does not enforce review.

## Prepare and publish a stable release

1. **Prepare the version in a PR.** Update `Cargo.toml` and `Cargo.lock` to the
   intended `MAJOR.MINOR.PATCH` version, review release notes, and merge the
   preparation PR to `main`. Do not tag a commit that is not on `main`.
2. **Check the release gates.** The tag workflow validates the exact `vX.Y.Z`
   tag against `Cargo.toml`, including Windows Installer's three-field version
   limits, then runs formatting, Clippy, tests on Linux, macOS, and Windows,
   and a locked crates.io package dry-run. It builds five supported platform
   archives and x64 plus ARM64 MSI packages. MSI jobs run silent lifecycle tests
   on native Windows x64 and ARM64 runners before publication. WiX 6.0.2 is
   built from the pinned upstream source commit under its Microsoft Reciprocal
   License. Its published agreement explicitly allows self-compiled binaries
   without the agreement; the workflow does not install WiX's binary release
   or accept an EULA. The upstream security support window ends 2027-02-05.
   Archive contents
   and every SHA-256 file are checked before creating a GitHub Release. The
   archive check scans member data and archive metadata for private home paths.
   Inspect every job and review artifact names, archive contents, MSI metadata,
   and embedded metadata before publishing. Use CI-built packages and synthetic
   examples.
3. **Create and push the stable tag** from the merged commit:

   ```sh
   git fetch origin main
   git tag vX.Y.Z origin/main
   git push origin vX.Y.Z
   ```

   The tag starts `.github/workflows/release.yml`. Existing tags/releases are
   not version-update mechanisms; never move a published tag to replace a
   release.
4. **Check GitHub Release assets.** Confirm the release is published and has
   all five archives and both MSI packages, each with an adjacent `.sha256`
   file. GitHub generates release notes. These checksums are not signed
   attestations.
5. **Approve crates.io publication.** After the GitHub Release succeeds, the
   `publish-crate` job waits at the `crates-io` environment. A different
   authorized environment reviewer approves it. The job checks that the
   version is absent, exchanges GitHub OIDC identity through
   `rust-lang/crates-io-auth-action`, then runs `cargo publish --locked`.
   Confirm the job and the exact version on crates.io. The workflow is
   implemented, but no successful production OIDC publish run has yet been
   verified: v0.2.0 predates this workflow change.

## Distributions and site

- **Homebrew:** In `TigerWorksOSS/homebrew-tap`, update
  `Formula/whychanged.rb` to the tag version and release asset URLs/checksums.
  Open a formula PR. From the tap checkout, run
  `brew audit --strict --online ./Formula/whychanged.rb`,
  `brew install --build-bottle ./Formula/whychanged.rb`, and
  `brew test whychanged` where macOS and Linux hosts are available. Merge only
  after review and checks. The formula update is a manual, reviewed step.
- **Scoop:** `TigerWorksOSS/scoop-bucket` checks the latest stable release
  daily at 06:23 UTC and can be run manually. It verifies the Windows ZIP
  checksum and executable architecture, then opens a manifest PR when newer.
  The MSI is the recommended Windows install for ordinary users; the ZIP stays
  available for portable installs and Scoop.
  Approve automation PR workflows if GitHub asks, inspect the manifest and
  checks, then obtain a separate review before merge. GitHub Actions must be
  allowed to create and approve PRs at both organization and repository level.
- **Website release sync:** `TigerWorksOSS/whychanged-website` fetches stable
  GitHub Releases for its changelog and retains historical fallback data. Its
  `sync-releases` workflow is manual (`workflow_dispatch`) on `main`; it tests
  filtering and refreshes the production release cache. Run it after release
  publication, then check `/changelog` and the homepage's latest-release link.
  It is not automatically triggered by the source release workflow.
- **IndexNow:** A website `main` push triggers the website's IndexNow workflow.
  It waits for Vercel success, checks the live site/key file, and submits
  changed homepage, docs, or changelog URLs with retry handling. If a website
  content change is needed for the release, merge it and inspect that workflow
  run. A GitHub Release alone does not trigger IndexNow.
- **Distribution health:** The daily distribution health monitor is
  integrated, but its scheduled production run has not yet been verified.
  It compares the latest stable GitHub Release with crates.io, Homebrew,
  Scoop, and the website. It downloads all five release archives and checks
  their published SHA-256 files and downstream package hashes. Mismatches
  during the first 72 hours appear in the Actions summary while package
  updates land. Persistent mismatches create or update a tracking issue; a
  complete consistent check closes it. API or network failures leave tracking
  issues unchanged. Until the scheduled production run is verified, check
  release assets and each distribution directly. The workflow can also run
  manually from **Actions → Distribution health → Run workflow**.

## Failures and closeout

- If a job fails transiently, inspect the logs and rerun that job. If a release
  check fails because of the tagged source, prepare and merge a source fix,
  increase the version, then start a new release from a new tag pointing to the
  fixed commit. Do not reuse or move the previous tag, or publish around a
  failed gate.
- If GitHub Release creation failed before a release exists, inspect the run
  and rerun it after resolving the cause. If a release already exists, a rerun
  checks the release tag, downloads the build assets, and validates their
  contents and checksums. It does not upload missing assets; an authorized
  maintainer must inspect and repair the release assets manually.
- If crates.io publication fails before the version exists, inspect approval,
  OIDC identity configuration, and job logs, then rerun the gated job. If the
  version already exists, the workflow deliberately refuses a duplicate;
  verify that crate instead of trying to overwrite it. Never fix a published
  version by reusing its version number.
- If a Homebrew or Scoop update fails, keep the package PR open, correct its
  URL/hash/manifest or test issue, rerun checks, and merge after review. For a
  failed website sync or IndexNow run, inspect the relevant workflow and
  manually dispatch the sync or IndexNow workflow on website `main` as
  appropriate.
- After all channels are checked, post a concise community announcement with
  version, highlights, install/update links, and known limits in the project's
  normal community channel. Send the COO a release summary with workflow
  outcome, distribution status, incidents or delays, and follow-up owners.
  These announcements and COO reporting are human tasks; no release notifier
  or COO report automation is implemented here.

## Closeout checklist

| Owner | Checklist |
| --- | --- |
| **Owner** | Approve/merge version preparation; ensure the release tag points to merged `main`; approve packaging PRs as appropriate; review the closeout and any recovery. |
| **Maintainer** | Run release gates and push the tag; inspect GitHub assets; request independent crates.io environment approval; prepare Homebrew PR; review/merge Scoop PR; run website sync and verify site/IndexNow status. |
| **COO** | Review the release summary, distribution availability, incidents, and follow-up ownership; coordinate community announcement if assigned. |
| **Automated workflows** | Validate tag/version and main ancestry; test/package/build; verify checksums and create GitHub Release; request environment approval then OIDC-publish crate; daily/manual Scoop update PR; manual website release-cache refresh; IndexNow after eligible website `main` changes. |

**Implementation boundary:** source release, crates.io OIDC, Scoop updater,
website sync, IndexNow, and distribution health workflows exist. Production
OIDC publication and the scheduled distribution health run remain unverified.
Homebrew, community announcements, and COO reporting require human action.
