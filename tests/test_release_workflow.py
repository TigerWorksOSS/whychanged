#!/usr/bin/env python3
"""Regression tests for tag validation and release publication gates."""

from __future__ import annotations

import json
import os
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "release.yml"
VALIDATOR = ROOT / "scripts" / "validate_release_tag.py"
RELEASE_STATE_VALIDATOR = ROOT / "scripts" / "verify_release_state.py"
CHECKOUT_SHA = "3d3c42e5aac5ba805825da76410c181273ba90b1"


class ReleaseTagValidationTests(unittest.TestCase):
    def validate(self, tag: str, version: str) -> subprocess.CompletedProcess[str]:
        with tempfile.TemporaryDirectory() as directory:
            manifest = Path(directory) / "Cargo.toml"
            manifest.write_text(
                f'[package]\nname = "whychanged"\nversion = "{version}"\n',
                encoding="utf-8",
            )
            return subprocess.run(
                [sys.executable, str(VALIDATOR), tag, "--manifest", str(manifest)],
                check=False,
                capture_output=True,
                text=True,
            )

    def test_matching_tag_and_package_version_pass(self) -> None:
        result = self.validate("v0.1.0", "0.1.0")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_mismatched_tag_and_package_version_fail(self) -> None:
        result = self.validate("v0.2.0", "0.1.0")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("does not match Cargo.toml", result.stderr)

    def test_msi_version_range_is_accepted_at_its_boundaries(self) -> None:
        result = self.validate("v255.255.65535", "255.255.65535")
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_versions_outside_the_msi_range_are_rejected(self) -> None:
        for version in ("256.0.0", "0.256.0", "0.0.65536"):
            with self.subTest(version=version):
                result = self.validate(f"v{version}", version)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("cannot be represented as an MSI ProductVersion", result.stderr)


class ReleaseWorkflowGateTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.workflow = WORKFLOW.read_text(encoding="utf-8")
        cls.validate_job = cls.workflow.split("  validate-tag:\n", 1)[1].split(
            "\n  build:\n", 1
        )[0]
        cls.publish_job = cls.workflow.split("  publish:\n", 1)[1]
        verify_step = cls.publish_job.split(
            "- name: Verify release artifacts and SHA-256 checksums\n", 1
        )[1]
        verify_step = verify_step.split(
            "\n      - name: Create release and upload assets\n", 1
        )[0]
        cls.verify_script = textwrap.dedent(verify_step.split("run: |\n", 1)[1])

    def run_verify_step(
        self, verifier_contents: str | None
    ) -> tuple[subprocess.CompletedProcess[str], str]:
        with tempfile.TemporaryDirectory() as directory:
            workspace = Path(directory)
            output = workspace / "github-output"
            output.touch()
            if verifier_contents is not None:
                scripts = workspace / "scripts"
                scripts.mkdir()
                (scripts / "verify_release_artifacts.py").write_text(
                    verifier_contents, encoding="utf-8"
                )
            result = subprocess.run(
                ["bash", "-e", "-o", "pipefail", "-c", self.verify_script],
                cwd=workspace,
                env={**os.environ, "GITHUB_OUTPUT": str(output)},
                check=False,
                capture_output=True,
                text=True,
            )
            return result, output.read_text(encoding="utf-8")

    def test_tag_job_checks_out_the_tag_before_reading_cargo_toml(self) -> None:
        checkout = self.validate_job.index(f"actions/checkout@{CHECKOUT_SHA}")
        validation = self.validate_job.index("scripts/validate_release_tag.py")
        tag_checkout = self.validate_job.split(
            "\n      - name: Validate release tag and package version\n", 1
        )[0]
        self.assertLess(checkout, validation)
        self.assertIn("ref: ${{ github.ref }}", self.validate_job)
        self.assertIn("fetch-depth: 0", tag_checkout)
        self.assertIn("persist-credentials: false", self.validate_job)

    def test_existing_release_is_checked_and_remote_assets_are_reverified(self) -> None:
        state_check = self.publish_job.index("scripts/verify_release_state.py")
        download = self.publish_job.index('gh release download "$TAG" --dir')
        remote_verify = self.publish_job.index(
            'python3 scripts/verify_release_artifacts.py "$release_assets"'
        )
        crate_publish = self.publish_job.index("\n  publish-crate:")
        self.assertIn("tagName,isDraft,isPrerelease", self.publish_job)
        self.assertLess(state_check, download)
        self.assertLess(download, remote_verify)
        self.assertLess(remote_verify, crate_publish)

    def test_publish_checks_out_source_and_fails_if_verifier_is_missing(self) -> None:
        checkout = self.publish_job.index(f"actions/checkout@{CHECKOUT_SHA}")
        missing_script_check = self.publish_job.index("test -f scripts/verify_release_artifacts.py")
        verifier = self.publish_job.index("python3 scripts/verify_release_artifacts.py dist")
        self.assertLess(checkout, missing_script_check)
        self.assertLess(missing_script_check, verifier)
        self.assertIn("persist-credentials: false", self.publish_job)

    def test_publish_downloads_release_groups_without_the_wix_toolchain(self) -> None:
        self.assertIn("pattern: 'whychanged-*-apple-darwin'", self.publish_job)
        self.assertIn("pattern: 'whychanged-*-unknown-linux-gnu'", self.publish_job)
        self.assertIn("name: whychanged-x86_64-pc-windows-msvc", self.publish_job)
        self.assertIn("pattern: 'whychanged-windows-*-msi'", self.publish_job)
        self.assertNotIn("whychanged-source-built-wix-6.0.2", self.publish_job)

    def test_missing_verifier_script_fails_before_verification_output(self) -> None:
        result, output = self.run_verify_step(None)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(output, "")

    def test_release_creation_requires_successful_verification(self) -> None:
        verifier = self.publish_job.index("python3 scripts/verify_release_artifacts.py dist")
        verified_output = self.publish_job.index('echo "verified=true" >> "$GITHUB_OUTPUT"')
        release_step = self.publish_job.index("gh release create")
        self.assertLess(verifier, verified_output)
        self.assertLess(verified_output, release_step)
        self.assertIn("if: success() && steps.verify.outputs.verified == 'true'", self.publish_job)

    def test_write_permission_is_limited_to_publish_job(self) -> None:
        build_job = self.workflow.split("  build:\n", 1)[1].split("\n  publish:\n", 1)[0]
        self.assertIn("permissions:\n  contents: read", self.workflow)
        self.assertNotIn("contents: write", build_job)
        self.assertIn("permissions:\n      contents: write", self.publish_job)

    def test_release_publication_waits_for_both_msi_architectures_and_lifecycle_tests(self) -> None:
        self.assertIn("needs: [build, msi, test, package]", self.workflow)
        msi_job = self.workflow.split("  msi:\n", 1)[1].split("\n  publish:\n", 1)[0]
        self.assertIn("architecture: x64", msi_job)
        self.assertIn("architecture: arm64", msi_job)
        self.assertIn("artifact_architecture: x86_64", msi_job)
        self.assertIn("artifact_architecture: aarch64", msi_job)
        self.assertIn("windows-11-arm", msi_job)
        self.assertIn("tests/windows/test_msi_lifecycle.ps1", msi_job)
        self.assertIn("scripts/verify_msi.ps1", msi_job)
        self.assertIn("msi_marker_selects_the_matching_official_installer_download", msi_job)
        self.assertIn("update_preferences_persist_without_project_or_network", msi_job)
        self.assertIn("same-version-test", msi_job)
        self.assertIn("SameVersionMsi", msi_job)
        self.assertIn("actions/upload-artifact@", msi_job)

    def test_msi_workflow_builds_the_pinned_wix_source_without_accepting_its_binary_eula(self) -> None:
        msi_job = self.workflow.split("  msi:\n", 1)[1].split("\n  publish:\n", 1)[0]
        toolchain_job = self.workflow.split("  wix-toolchain:\n", 1)[1].split("\n  msi:\n", 1)[0]
        setup_script = (ROOT / "scripts" / "setup_wix.ps1").read_text(encoding="utf-8")
        source_pin = json.loads((ROOT / "installer" / "wix-source.json").read_text(encoding="utf-8"))

        self.assertIn("needs: [validate-tag, build, wix-toolchain]", self.workflow)
        self.assertIn("runs-on: windows-2022", toolchain_job)
        self.assertIn("scripts/setup_wix.ps1", toolchain_job)
        self.assertIn("source-built-wix-6.0.2", toolchain_job)
        self.assertEqual(source_pin["version"], "6.0.2")
        self.assertEqual(source_pin["tag"], "v6.0.2")
        self.assertEqual(source_pin["license"], "Microsoft Reciprocal License (MS-RL)")
        self.assertEqual(source_pin["buildSdk"], "9.0.317")
        self.assertEqual(source_pin["sourceLinkVersion"], "10.0.111")
        self.assertEqual(source_pin["nugetClientVersion"], "6.12.5")
        self.assertEqual(source_pin["runtimeSdk"], "6.0.428")
        self.assertIn(
            "actions/setup-dotnet@0f4a354dd5547a28c70b7853dbd95d5b67886e73",
            toolchain_job,
        )
        self.assertIn("dotnet-version: |\n            6.0.428\n            9.0.317", toolchain_job)
        self.assertRegex(source_pin["commit"], r"^[0-9a-f]{40}$")
        self.assertIn("installer/wix-source.json", setup_script)
        self.assertIn("$pin.commit", setup_script)
        self.assertIn("global.json.pp", setup_script)
        self.assertIn("Directory.Packages.props.pp", setup_script)
        self.assertIn("$pin.sourceLinkVersion", setup_script)
        self.assertIn("$pin.nugetClientVersion", setup_script)
        self.assertIn("$pin.buildSdk", setup_script)
        self.assertIn("git -C $source restore --worktree -- $patchTargets", setup_script)
        self.assertIn("$env:CheckEolTargetFramework = 'false'", setup_script)
        self.assertNotIn("DOTNET_MSBUILD_SDK_RESOLVER", setup_script)
        self.assertIn("devbuild.cmd", setup_script)
        self.assertIn("& $buildCommand release", setup_script)
        self.assertNotIn("-acceptEula", setup_script)
        self.assertNotIn("dotnet tool install", setup_script)
        self.assertIn("source-built-wix-6.0.2", msi_job)
        self.assertIn("dotnet-version: 6.0.428", msi_job)
        self.assertIn("dotnet_architecture: arm64", msi_job)
        self.assertIn("scripts/build_msi.ps1", msi_job)

    def test_msi_package_uses_wix_6_feature_and_install_location_syntax(self) -> None:
        package = (ROOT / "installer" / "Package.wxs").read_text(encoding="utf-8")

        self.assertIn('AllowAbsent="no" ConfigurableDirectory="APPLICATIONFOLDER"', package)
        self.assertNotIn(' Absent="', package)
        self.assertIn(
            '<SetProperty Id="ARPINSTALLLOCATION" Value="[APPLICATIONFOLDER]" After="CostFinalize" />',
            package,
        )
        self.assertIn(
            '<CustomAction Id="FailUpgradeForLifecycleTest" Error="Controlled lifecycle test failure after removing the previous product." />',
            package,
        )
        self.assertIn(
            '<Custom Action="FailUpgradeForLifecycleTest" After="RemoveExistingProducts" Condition="WIX_UPGRADE_DETECTED" />',
            package,
        )

    def test_verification_failure_does_not_mark_release_as_verified(self) -> None:
        result, output = self.run_verify_step("raise SystemExit(1)\n")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(output, "")

    def test_release_test_job_installs_rustfmt_and_clippy_components(self) -> None:
        test_job = self.workflow.split("  test:\n", 1)[1].split("\n  package:\n", 1)[0]
        self.assertIn(
            "rustup toolchain install 1.89.0 --profile minimal --component rustfmt --component clippy",
            test_job,
        )
        python_test_step = test_job.split(
            "- name: Run release artifact and workflow tests\n", 1
        )[1].split("\n      - ", 1)[0]
        self.assertIn("if: runner.os == 'Linux'", python_test_step)
        self.assertIn(
            "run: python3 tests/test_release_artifacts.py && python3 tests/test_release_workflow.py",
            python_test_step,
        )

    def test_publish_crate_sends_user_agent_and_supports_safe_retry(self) -> None:
        publish_crate_job = self.workflow.split("  publish-crate:\n", 1)[1]
        self.assertIn("needs.publish.result == 'success'", publish_crate_job)
        self.assertIn("github.event_name == 'workflow_dispatch' && github.ref == 'refs/heads/main'", publish_crate_job)
        self.assertIn("environment:\n      name: crates-io", publish_crate_job)
        self.assertIn("rust-lang/crates-io-auth-action@", publish_crate_job)
        self.assertIn("--user-agent ", publish_crate_job)
        self.assertIn("unexpected crates.io HTTP status", publish_crate_job)
        self.assertIn("group: release-${{ github.event_name == 'workflow_dispatch' && format('refs/tags/{0}', inputs.tag) || github.ref }}", self.workflow)
        verify_retry_step = publish_crate_job.split(
            "- name: Verify existing GitHub release before retry\n", 1
        )[1].split("\n      - ", 1)[0]
        self.assertIn("if: github.event_name == 'workflow_dispatch'", verify_retry_step)
        self.assertIn('git show "$commit:Cargo.toml" > "$tag_manifest"', verify_retry_step)
        self.assertIn('git show "$commit:installer/architectures.json" > "$tag_architecture_manifest"', verify_retry_step)
        self.assertIn("printf '{}\\n' > \"$tag_architecture_manifest\"", verify_retry_step)
        self.assertIn('python3 scripts/validate_release_tag.py "$TAG" --manifest "$tag_manifest"', verify_retry_step)
        self.assertIn('python3 scripts/verify_release_state.py "$TAG"', verify_retry_step)
        self.assertIn('git merge-base --is-ancestor "$commit" origin/main', verify_retry_step)
        self.assertIn("ref: ${{ github.event_name == 'workflow_dispatch' && 'refs/heads/main' || github.ref }}", publish_crate_job)
        self.assertIn('ref: ${{ steps.verify_retry.outputs.commit }}', publish_crate_job)
        self.assertIn('run: test "$(git rev-parse HEAD)" = "$VERIFIED_COMMIT"', publish_crate_job)
        self.assertIn('gh release download "$TAG" --dir "$release_assets"', verify_retry_step)
        self.assertIn('python3 scripts/verify_release_artifacts.py "$release_assets" \\\n            --manifest "$tag_manifest" \\\n            --architecture-manifest "$tag_architecture_manifest"', verify_retry_step)


class ReleaseStateValidationTests(unittest.TestCase):
    def validate(self, tag: str, release: dict[str, object]) -> subprocess.CompletedProcess[str]:
        with tempfile.TemporaryDirectory() as directory:
            release_json = Path(directory) / "release.json"
            release_json.write_text(json.dumps(release), encoding="utf-8")
            return subprocess.run(
                [sys.executable, str(RELEASE_STATE_VALIDATOR), tag, str(release_json)],
                check=False,
                capture_output=True,
                text=True,
            )

    def test_published_stable_release_for_expected_tag_passes(self) -> None:
        result = self.validate(
            "v0.3.0",
            {"tagName": "v0.3.0", "isDraft": False, "isPrerelease": False},
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_draft_release_is_rejected(self) -> None:
        result = self.validate(
            "v0.3.0",
            {"tagName": "v0.3.0", "isDraft": True, "isPrerelease": False},
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("still a draft", result.stderr)

    def test_prerelease_is_rejected(self) -> None:
        result = self.validate(
            "v0.3.0",
            {"tagName": "v0.3.0", "isDraft": False, "isPrerelease": True},
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("marked as a prerelease", result.stderr)

    def test_different_release_tag_is_rejected(self) -> None:
        result = self.validate(
            "v0.3.0",
            {"tagName": "v0.2.0", "isDraft": False, "isPrerelease": False},
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("tag does not match", result.stderr)


if __name__ == "__main__":
    unittest.main()
