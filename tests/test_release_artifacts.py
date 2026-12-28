#!/usr/bin/env python3
"""Regression tests for release archive layout and checksum validation."""

from __future__ import annotations

import hashlib
import io
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import unittest
import zipfile
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
VERIFIER = ROOT / "scripts" / "verify_release_artifacts.py"
MSI_PAYLOAD_VERIFIER = ROOT / "scripts" / "verify_msi_payload.py"
ARCHIVES = (
    "whychanged-aarch64-apple-darwin.tar.gz",
    "whychanged-x86_64-apple-darwin.tar.gz",
    "whychanged-x86_64-unknown-linux-gnu.tar.gz",
    "whychanged-aarch64-unknown-linux-gnu.tar.gz",
    "whychanged-x86_64-pc-windows-msvc.zip",
)
with (ROOT / "Cargo.toml").open("rb") as manifest_file:
    VERSION = tomllib.load(manifest_file)["package"]["version"]
MSI_ARCHIVES = (
    f"whychanged-v{VERSION}-windows-x86_64.msi",
    f"whychanged-v{VERSION}-windows-aarch64.msi",
)


def write_tar(path: Path, wrap_in_directory: bool = False) -> None:
    with tarfile.open(path, "w:gz") as archive:
        files = (("whychanged", b"binary"), ("README.md", b"readme"), ("LICENSE", b"license"))
        for name, contents in files:
            member_name = f"wrapped/{name}" if wrap_in_directory else name
            info = tarfile.TarInfo(member_name)
            info.size = len(contents)
            info.mode = 0o755 if name == "whychanged" else 0o644
            archive.addfile(info, io.BytesIO(contents))


def write_zip(path: Path, executable: bytes = b"binary") -> None:
    with zipfile.ZipFile(path, "w") as archive:
        archive.writestr("whychanged.exe", executable)
        archive.writestr("README.md", b"readme")
        archive.writestr("LICENSE", b"license")


def write_checksum(directory: Path, name: str) -> None:
    digest = hashlib.sha256((directory / name).read_bytes()).hexdigest()
    line_ending = "" if name.endswith(".zip") else "\n"
    (directory / f"{name}.sha256").write_text(
        f"{digest}  {name}{line_ending}", encoding="utf-8"
    )


class ReleaseArtifactVerificationTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.directory = Path(self.temp.name)
        for name in ARCHIVES[:-1]:
            write_tar(self.directory / name)
            write_checksum(self.directory, name)
        write_zip(self.directory / ARCHIVES[-1])
        write_checksum(self.directory, ARCHIVES[-1])
        for name in MSI_ARCHIVES:
            (self.directory / name).write_bytes(b"synthetic MSI fixture")
            write_checksum(self.directory, name)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def run_verifier(self, *arguments: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, str(VERIFIER), str(self.directory), *arguments],
            check=False,
            capture_output=True,
            text=True,
        )

    def test_accepts_five_correct_archives_and_checksums(self) -> None:
        result = self.run_verifier()
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_accepts_historical_release_without_msi_assets(self) -> None:
        for name in MSI_ARCHIVES:
            (self.directory / name).unlink()
            (self.directory / f"{name}.sha256").unlink()

        with tempfile.TemporaryDirectory() as metadata_directory:
            metadata = Path(metadata_directory)
            manifest = metadata / "tag-Cargo.toml"
            manifest.write_text('[package]\nversion = "0.1.1"\n', encoding="utf-8")
            architecture_manifest = metadata / "tag-architectures.json"
            architecture_manifest.write_text("{}\n", encoding="utf-8")

            result = self.run_verifier(
                "--manifest",
                str(manifest),
                "--architecture-manifest",
                str(architecture_manifest),
            )

        self.assertEqual(result.returncode, 0, result.stderr)

    def test_rejects_an_incomplete_release_asset_set(self) -> None:
        (self.directory / MSI_ARCHIVES[-1]).unlink()

        result = self.run_verifier()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("unexpected release artifact set", result.stderr)

    def test_rejects_extra_artifacts_without_printing_their_names(self) -> None:
        name = "fixture-sensitive-filename.txt"
        (self.directory / name).touch()
        result = self.run_verifier()
        self.assertEqual(result.returncode, 1)
        self.assertIn("unexpected file count=1", result.stderr)
        self.assertNotIn(name, result.stderr)

    def test_rejects_wrapped_unix_archive_even_with_matching_checksum(self) -> None:
        name = ARCHIVES[0]
        write_tar(self.directory / name, wrap_in_directory=True)
        write_checksum(self.directory, name)

        result = self.run_verifier()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("root-level files", result.stderr)

    def test_rejects_archive_modified_after_checksum_generation(self) -> None:
        with (self.directory / ARCHIVES[0]).open("ab") as archive:
            archive.write(b"tampered")

        result = self.run_verifier()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("checksum mismatch", result.stderr)

    def test_rejects_msi_modified_after_checksum_generation(self) -> None:
        with (self.directory / MSI_ARCHIVES[0]).open("ab") as package:
            package.write(b"tampered")
        result = self.run_verifier()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("checksum mismatch", result.stderr)

    def test_rejects_private_paths_without_printing_them(self) -> None:
        name = ARCHIVES[-1]
        private_path = b"C:\\" + b"Users\\fixture-account\\Documents"
        write_zip(self.directory / name, private_path)
        write_checksum(self.directory, name)
        result = self.run_verifier()
        self.assertEqual(result.returncode, 1)
        self.assertIn("private home path", result.stderr)
        self.assertNotIn("fixture-account", result.stderr)

    def test_rejects_private_paths_inside_an_msi(self) -> None:
        name = MSI_ARCHIVES[0]
        private_path = b"C:\\" + b"Users\\fixture-account\\Documents"
        (self.directory / name).write_bytes(b"synthetic MSI fixture " + private_path)
        write_checksum(self.directory, name)

        result = self.run_verifier()
        self.assertEqual(result.returncode, 1)
        self.assertIn("private home path", result.stderr)
        self.assertNotIn("fixture-account", result.stderr)

    def test_extracted_msi_payload_checker_rejects_private_paths(self) -> None:
        payload = self.directory / "whychanged.exe"
        payload.write_bytes(b"fixture C:\\" + b"Users\\fixture-account\\AppData")
        result = subprocess.run(
            [sys.executable, str(MSI_PAYLOAD_VERIFIER), str(payload)],
            check=False,
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("privacy check failed", result.stderr)
        self.assertNotIn("fixture-account", result.stderr)

    def test_extracted_msi_payload_checker_rejects_utf16_private_paths(self) -> None:
        for encoding in ("utf-16-le", "utf-16-be"):
            for prefix in (b"", b"x"):
                with self.subTest(encoding=encoding, prefix=prefix):
                    payload = self.directory / "whychanged.exe"
                    private_path = (
                        "fixture C:" + "\\" + "Users" + "\\" + "fixture-account" + "\\" + "AppData"
                    )
                    payload.write_bytes(prefix + private_path.encode(encoding))
                    result = subprocess.run(
                        [sys.executable, str(MSI_PAYLOAD_VERIFIER), str(payload)],
                        check=False,
                        capture_output=True,
                        text=True,
                    )
                    self.assertEqual(result.returncode, 1)
                    self.assertIn("privacy check failed", result.stderr)
                    self.assertNotIn("fixture-account", result.stderr)

    def test_extracted_msi_payload_checker_allows_runner_paths(self) -> None:
        payload = self.directory / "whychanged.exe"
        payload.write_bytes(b"fixture C:\\" + b"Users\\runneradmin\\source\\whychanged")
        result = subprocess.run(
            [sys.executable, str(MSI_PAYLOAD_VERIFIER), str(payload)],
            check=False,
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_extracted_msi_payload_checker_allows_utf16_runner_paths(self) -> None:
        for encoding in ("utf-16-le", "utf-16-be"):
            for prefix in (b"", b"x"):
                with self.subTest(encoding=encoding, prefix=prefix):
                    payload = self.directory / "whychanged.exe"
                    runner_path = (
                        "fixture C:" + "\\" + "Users" + "\\" + "runneradmin" + "\\" + "source" + "\\" + "whychanged"
                    )
                    payload.write_bytes(prefix + runner_path.encode(encoding))
                    result = subprocess.run(
                        [sys.executable, str(MSI_PAYLOAD_VERIFIER), str(payload)],
                        check=False,
                        capture_output=True,
                        text=True,
                    )
                    self.assertEqual(result.returncode, 0, result.stderr)


if __name__ == "__main__":
    unittest.main()
