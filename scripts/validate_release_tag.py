#!/usr/bin/env python3
"""Require a release tag to match the package version in Cargo.toml."""

from __future__ import annotations

import argparse
import re
import sys
import tomllib
from pathlib import Path


TAG_PATTERN = re.compile(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")


def validate_release_tag(tag: str, manifest_path: Path) -> str:
    if TAG_PATTERN.fullmatch(tag) is None:
        raise ValueError("expected a vMAJOR.MINOR.PATCH release tag without leading zeroes")

    with manifest_path.open("rb") as manifest_file:
        manifest = tomllib.load(manifest_file)
    package = manifest.get("package")
    version = package.get("version") if isinstance(package, dict) else None
    if not isinstance(version, str):
        raise ValueError(f"{manifest_path} does not define a package version")

    tag_version = tag[1:]
    if tag_version != version:
        raise ValueError(f"tag version {tag_version} does not match Cargo.toml version {version}")
    major, minor, patch = (int(part) for part in tag_version.split("."))
    if major > 255 or minor > 255 or patch > 65535:
        raise ValueError(
            "version cannot be represented as an MSI ProductVersion; "
            "MSI requires major and minor <= 255 and patch <= 65535"
        )
    return version


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    parser.add_argument("--manifest", type=Path, default=Path("Cargo.toml"))
    args = parser.parse_args()

    try:
        version = validate_release_tag(args.tag, args.manifest)
    except (OSError, tomllib.TOMLDecodeError, ValueError) as error:
        print(f"release tag validation failed: {error}", file=sys.stderr)
        return 1
    print(f"Validated release tag {args.tag} against package version {version}.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
