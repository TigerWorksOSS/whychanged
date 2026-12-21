#!/usr/bin/env python3
"""Validate the exact archives and SHA-256 manifests produced for a release."""

from __future__ import annotations

import hashlib
import re
import sys
import tarfile
import zipfile
from pathlib import Path


ARCHIVES = (
    "whychanged-aarch64-apple-darwin.tar.gz",
    "whychanged-x86_64-apple-darwin.tar.gz",
    "whychanged-x86_64-unknown-linux-gnu.tar.gz",
    "whychanged-aarch64-unknown-linux-gnu.tar.gz",
    "whychanged-x86_64-pc-windows-msvc.zip",
)
CHECKSUM_LINE = re.compile(r"([0-9a-f]{64})  ([^\r\n]+)\r?\n?\Z")


def fail(message: str) -> None:
    raise ValueError(message)


def verify_archive(path: Path) -> None:
    executable = "whychanged.exe" if path.suffix == ".zip" else "whychanged"
    expected = {"README.md", "LICENSE", executable}

    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as archive:
            members = archive.infolist()
            names = [member.filename for member in members]
            if set(names) != expected or len(names) != len(expected):
                fail(f"{path.name}: expected root-level files {sorted(expected)}, got {names}")
            if any(member.is_dir() for member in members):
                fail(f"{path.name}: unexpected directory entry")
        return

    with tarfile.open(path, "r:gz") as archive:
        members = archive.getmembers()
        names = [member.name for member in members]
        if set(names) != expected or len(names) != len(expected):
            fail(f"{path.name}: expected root-level files {sorted(expected)}, got {names}")
        if any(not member.isfile() for member in members):
            fail(f"{path.name}: archive entries must be regular files")
        binary = next(member for member in members if member.name == executable)
        if binary.mode & 0o111 == 0:
            fail(f"{path.name}: {executable} is not marked executable")


def verify(directory: Path) -> None:
    if not directory.is_dir():
        fail(f"artifact directory does not exist: {directory}")

    expected_files = {name for archive in ARCHIVES for name in (archive, f"{archive}.sha256")}
    actual_files = {entry.name for entry in directory.iterdir()}
    if actual_files != expected_files:
        fail(
            "unexpected release artifact set: "
            f"missing={sorted(expected_files - actual_files)}, "
            f"extra={sorted(actual_files - expected_files)}"
        )
    if any(
        not (directory / name).is_file() or (directory / name).is_symlink()
        for name in expected_files
    ):
        fail("release artifacts and checksums must be regular files")

    for archive_name in ARCHIVES:
        archive_path = directory / archive_name
        checksum_path = directory / f"{archive_name}.sha256"
        match = CHECKSUM_LINE.fullmatch(checksum_path.read_text(encoding="utf-8"))
        if match is None or match.group(2) != archive_name:
            fail(f"{checksum_path.name}: malformed checksum line or archive filename")

        digest = hashlib.sha256(archive_path.read_bytes()).hexdigest()
        if match.group(1) != digest:
            fail(f"{archive_name}: SHA-256 checksum mismatch")
        verify_archive(archive_path)


def main() -> int:
    directory = Path(sys.argv[1]) if len(sys.argv) == 2 else Path("dist")
    try:
        verify(directory)
    except (OSError, ValueError, tarfile.TarError, zipfile.BadZipFile) as error:
        print(f"release artifact verification failed: {error}", file=sys.stderr)
        return 1
    print("Verified all five release archives and SHA-256 checksums.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
