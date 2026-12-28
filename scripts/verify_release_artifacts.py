#!/usr/bin/env python3
"""Validate the exact archives and SHA-256 manifests produced for a release."""

from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
import tarfile
import tomllib
import zipfile
from pathlib import Path

from check_privacy import has_private_home_path


ARCHIVES = (
    "whychanged-aarch64-apple-darwin.tar.gz",
    "whychanged-x86_64-apple-darwin.tar.gz",
    "whychanged-x86_64-unknown-linux-gnu.tar.gz",
    "whychanged-aarch64-unknown-linux-gnu.tar.gz",
    "whychanged-x86_64-pc-windows-msvc.zip",
)
ROOT = Path(__file__).resolve().parents[1]
CHECKSUM_LINE = re.compile(r"([0-9a-f]{64})  ([^\r\n]+)\r?\n?\Z")


def release_version(manifest_path: Path = ROOT / "Cargo.toml") -> str:
    with manifest_path.open("rb") as manifest_file:
        manifest = tomllib.load(manifest_file)
    return manifest["package"]["version"]


def package_names(
    manifest_path: Path = ROOT / "Cargo.toml",
    architecture_manifest_path: Path = ROOT / "installer/architectures.json",
) -> tuple[str, ...]:
    version = release_version(manifest_path)
    architecture_manifest = json.loads(architecture_manifest_path.read_text(encoding="utf-8"))
    msi_architectures = tuple(record["artifactArch"] for record in architecture_manifest.values())
    msi_packages = tuple(
        f"whychanged-v{version}-windows-{architecture}.msi"
        for architecture in msi_architectures
    )
    return (*ARCHIVES, *msi_packages)


def fail(message: str) -> None:
    raise ValueError(message)


def verify_member_privacy(path: Path, data: bytes) -> None:
    if has_private_home_path(data, allow_runner=True):
        fail(f"{path.name}: package contains a private home path")


def verify_archive(path: Path) -> None:
    executable = "whychanged.exe" if path.suffix == ".zip" else "whychanged"
    expected = {"README.md", "LICENSE", executable}

    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as archive:
            members = archive.infolist()
            names = [member.filename for member in members]
            if set(names) != expected or len(names) != len(expected):
                fail(f"{path.name}: expected root-level files {sorted(expected)}")
            if any(member.is_dir() for member in members):
                fail(f"{path.name}: unexpected directory entry")
            verify_member_privacy(path, archive.comment)
            for member in members:
                verify_member_privacy(path, member.comment + member.extra)
                verify_member_privacy(path, archive.read(member))
        return

    with tarfile.open(path, "r:gz") as archive:
        members = archive.getmembers()
        names = [member.name for member in members]
        if set(names) != expected or len(names) != len(expected):
            fail(f"{path.name}: expected root-level files {sorted(expected)}")
        if any(not member.isfile() for member in members):
            fail(f"{path.name}: archive entries must be regular files")
        binary = next(member for member in members if member.name == executable)
        if binary.mode & 0o111 == 0:
            fail(f"{path.name}: {executable} is not marked executable")
        for member in members:
            if member.uname not in {"", "root", "runner"} or member.gname not in {
                "", "root", "runner", "admin", "staff", "wheel", "docker"
            }:
                fail(f"{path.name}: archive contains unexpected owner metadata")
            for value in member.pax_headers.values():
                verify_member_privacy(path, value.encode())
            contents = archive.extractfile(member)
            if contents is None:
                fail(f"{path.name}: could not read archive member")
            with contents:
                verify_member_privacy(path, contents.read())


def verify(
    directory: Path,
    manifest_path: Path = ROOT / "Cargo.toml",
    architecture_manifest_path: Path = ROOT / "installer/architectures.json",
) -> None:
    if not directory.is_dir():
        fail("artifact directory does not exist")

    packages = package_names(manifest_path, architecture_manifest_path)
    expected_files = {name for package in packages for name in (package, f"{package}.sha256")}
    actual_files = {entry.name for entry in directory.iterdir()}
    if actual_files != expected_files:
        fail(
            "unexpected release artifact set: "
            f"missing={sorted(expected_files - actual_files)}, "
            f"unexpected file count={len(actual_files - expected_files)}"
        )
    if any(
        not (directory / name).is_file() or (directory / name).is_symlink()
        for name in expected_files
    ):
        fail("release artifacts and checksums must be regular files")

    for package_name in packages:
        package_path = directory / package_name
        checksum_path = directory / f"{package_name}.sha256"
        match = CHECKSUM_LINE.fullmatch(checksum_path.read_text(encoding="utf-8"))
        if match is None or match.group(2) != package_name:
            fail(f"{checksum_path.name}: malformed checksum line or archive filename")

        package_data = package_path.read_bytes()
        digest = hashlib.sha256(package_data).hexdigest()
        if match.group(1) != digest:
            fail(f"{package_name}: SHA-256 checksum mismatch")
        if package_path.suffix.lower() == ".msi":
            verify_member_privacy(package_path, package_data)
        else:
            verify_archive(package_path)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", nargs="?", type=Path, default=Path("dist"))
    parser.add_argument("--manifest", type=Path, default=ROOT / "Cargo.toml")
    parser.add_argument(
        "--architecture-manifest",
        type=Path,
        default=ROOT / "installer/architectures.json",
    )
    args = parser.parse_args()
    try:
        verify(args.directory, args.manifest, args.architecture_manifest)
    except (OSError, UnicodeError, tarfile.TarError, zipfile.BadZipFile) as error:
        print(f"release artifact verification could not complete ({type(error).__name__})", file=sys.stderr)
        return 1
    except ValueError as error:
        print(f"release artifact verification failed: {error}", file=sys.stderr)
        return 1
    print("Verified release artifacts and their SHA-256 checksums.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
