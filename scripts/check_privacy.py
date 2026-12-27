#!/usr/bin/env python3
"""Check tracked content for private home paths and identifying media metadata."""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import xml.etree.ElementTree as ET
from pathlib import Path


HOME_PATH = re.compile(
    rb"(?<!\w)(?:/(?:Users|home)/|[A-Z]:[\\/]+Users[\\/]+)"
    rb"([\w.@%+-]+(?:[ ][\w.@%+-]+)*)(?=[\\/{}\s\"'<>`\x00]|$)",
    re.IGNORECASE,
)
MACHINE_PATH = re.compile(rb"/(?:private/)?var/folders/[\w-]+/|/Volumes/[\w.-]+/")
EXAMPLE_ACCOUNTS = {b"demo", b"example", b"test-user", b"username"}
MEDIA_EXTENSIONS = {
    ".avif", ".bmp", ".gif", ".heic", ".icns", ".ico", ".jpeg", ".jpg",
    ".m4v", ".mkv", ".mov", ".mp4", ".pdf", ".png", ".svg", ".tif",
    ".tiff", ".webm", ".webp",
}
PRIVATE_METADATA = (
    "artist", "author", "comment", "creator", "device", "directory",
    "filepath", "gps", "hostname", "location", "make", "model", "owner",
    "serialnumber", "username",
)


def has_private_home_path(data: bytes, *, allow_runner: bool = False) -> bool:
    accounts = EXAMPLE_ACCOUNTS
    if allow_runner:
        accounts = accounts | {b"runner", b"runneradmin"}
    variants = [data]
    for encoding in ("utf-16-le", "utf-16-be"):
        variants.extend(
            data[offset:].decode(encoding, errors="ignore").encode("utf-8")
            for offset in (0, 1)
        )
    return any(
        MACHINE_PATH.search(content)
        or any(match[1].lower() not in accounts for match in HOME_PATH.finditer(content))
        for content in variants
    )


def metadata_findings(paths: list[Path]) -> list[str]:
    if not paths:
        return []
    result = subprocess.run(
        ["exiftool", "-j", "-G1", "-a", "-s", "-ee", *(str(path.resolve()) for path in paths)],
        capture_output=True,
        check=False,
    )
    records = json.loads(result.stdout)
    if result.returncode or len(records) != len(paths):
        raise ValueError("ExifTool could not inspect all tracked media")
    findings = []
    for path, record in zip(paths, records):
        for field in record:
            group, _, tag = field.partition(":")
            if group in {"ExifTool", "System", "File", "Composite", "ICC-header", "ICC_Profile"}:
                continue
            if group == "ExifIFD" and tag in {"ExifImageWidth", "ExifImageHeight"}:
                continue
            if group.startswith(("XMP", "IPTC", "EXIF", "Exif", "IFD")) or any(
                marker in tag.lower() for marker in PRIVATE_METADATA
            ):
                findings.append(f"{path}: metadata requires removal")
                break
        if path.suffix.lower() == ".svg":
            root = ET.parse(path).getroot()
            if any(
                element.tag.rsplit("}", 1)[-1] == "metadata"
                or any(value.lstrip().lower().startswith("data:") for value in element.attrib.values())
                for element in root.iter()
            ):
                findings.append(f"{path}: SVG metadata or embedded data")
    return findings


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--redact-paths", action="store_true")
    args = parser.parse_args()
    try:
        root = subprocess.check_output(["git", "rev-parse", "--show-toplevel"], text=True).strip()
        paths = subprocess.check_output(["git", "-C", root, "ls-files", "-z"]).split(b"\0")
        findings = []
        assets = []
        for entry in filter(None, paths):
            relative = Path(entry.decode("utf-8"))
            path = Path(root) / relative
            if path.is_symlink():
                data = str(path.readlink()).encode("utf-8")
            else:
                data = path.read_bytes()
                if path.suffix.lower() in MEDIA_EXTENSIONS:
                    assets.append(path)
            if has_private_home_path(data):
                findings.append(f"{relative}: private home path")
            if relative.suffix == ".pyc" or "__pycache__" in relative.parts:
                findings.append(f"{relative}: generated Python bytecode")
        findings.extend(
            finding.removeprefix(root + "/") for finding in metadata_findings(assets)
        )
    except (OSError, ValueError, subprocess.CalledProcessError, ET.ParseError) as error:
        print(f"Privacy checks could not complete ({type(error).__name__}).")
        return 1
    if findings and args.redact_paths:
        print(f"Privacy checks found {len(findings)} issue(s). Run the checker locally for locations.")
    else:
        for finding in findings:
            print(finding)
    if not findings:
        print(f"Privacy checks passed for {len(paths) - 1} tracked paths and {len(assets)} media assets.")
    return int(bool(findings))


if __name__ == "__main__":
    raise SystemExit(main())
