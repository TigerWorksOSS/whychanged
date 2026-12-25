#!/usr/bin/env python3
"""Require a GitHub release to be published, stable, and for the expected tag."""

from __future__ import annotations

import json
import sys
from pathlib import Path


def require_public_stable_release(tag: str, release: object) -> None:
    if not isinstance(release, dict):
        raise ValueError("GitHub release response must be a JSON object")
    if release.get("tagName") != tag:
        raise ValueError(f"GitHub release tag does not match {tag}")
    if release.get("isDraft") is not False:
        raise ValueError(f"GitHub release {tag} is still a draft")
    if release.get("isPrerelease") is not False:
        raise ValueError(f"GitHub release {tag} is marked as a prerelease")


def main() -> int:
    if len(sys.argv) != 3:
        print("usage: verify_release_state.py TAG RELEASE_JSON", file=sys.stderr)
        return 2
    tag, path = sys.argv[1:]
    try:
        release = json.loads(Path(path).read_text(encoding="utf-8"))
        require_public_stable_release(tag, release)
    except (OSError, ValueError) as error:
        print(f"release state verification failed: {error}", file=sys.stderr)
        return 1
    print(f"Verified GitHub release {tag} is published and stable.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
