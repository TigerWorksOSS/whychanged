#!/usr/bin/env python3
"""Check extracted MSI files for private home paths without exposing paths."""

from __future__ import annotations

import sys
from pathlib import Path

from check_privacy import has_private_home_path


def verify(paths: list[Path]) -> None:
    if not paths:
        raise ValueError("no MSI payload files were supplied")
    for path in paths:
        if not path.is_file() or path.is_symlink():
            raise ValueError("MSI payload contains an unreadable file")
        if has_private_home_path(path.read_bytes(), allow_runner=True):
            raise ValueError("MSI payload contains a private home path")


def main() -> int:
    try:
        verify([Path(value) for value in sys.argv[1:]])
    except (OSError, ValueError):
        print("MSI payload privacy check failed.", file=sys.stderr)
        return 1
    print(f"MSI payload privacy check passed for {len(sys.argv) - 1} files.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
