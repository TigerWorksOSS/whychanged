#!/usr/bin/env python3
"""Validate flat TUI catalogs and report their bundled key coverage."""
import json
import re
import sys
import unicodedata
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1] / "locales"
PLACEHOLDER = re.compile(r"\{([a-z][a-z0-9_]*)\}")
LOCALE = re.compile(r"[a-z]{2,3}(?:-[a-zA-Z0-9]{2,8})*")
KEY = re.compile(r"[a-z][a-z0-9_]*")
PROTECTED = {
    "baseline_missing": ("b",),
    "column_started": ("UTC",),
    "coverage_incomplete": ("Git",),
    "foot_compact": ("↑↓", "Enter", "/", "?", "q"),
    "foot_compare": ("↑↓", "Esc", "?"),
    "foot_help": ("↑↓", "Esc", "q"),
    "foot_language": ("↑↓", "Enter", "Esc"),
    "foot_projects": ("↑↓", "Enter", "Esc"),
    "foot_search": ("Enter", "Esc"),
    "foot_snapshot": ("↑↓", "c", "Esc"),
    "foot_wide": ("↑↓", "Enter", "/", "f", "b", "c", "?", "q"),
    "help_find": ("#ID",),
    "history_unavailable": ("r",),
    "language_hint": ("L",),
    "modules": ("PHP", "Zend"),
    "no_color": ("NO_COLOR",),
    "no_matches": ("Esc",),
    "pin_same": ("b",),
    "read_error": ("r",),
    "resize": ("36", "10", "q"),
    "run_missing": ("r",),
    "terminal_required": ("whychanged timeline --json",),
    "track_first": ("CLI", "r"),
}


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate key {key!r}")
        result[key] = value
    return result


def read_object(path):
    try:
        data = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique_object)
    except (OSError, ValueError) as error:
        raise ValueError(f"{path.relative_to(ROOT)}: {error}") from error
    if not isinstance(data, dict):
        raise ValueError(f"{path.relative_to(ROOT)}: expected a JSON object")
    return data


# Unicode Bidi_Control from PropList.txt. Other Cf characters include joiners.
BIDI_CONTROL = re.compile(r"[\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069]")


def validate_display_text(label, value):
    if any(unicodedata.category(char) == "Cc" for char in value):
        raise ValueError(f"{label}: terminal control character")
    match = BIDI_CONTROL.search(value)
    if match:
        raise ValueError(f"{label}: bidi control U+{ord(match.group()):04X}")


def has_token(value, token):
    return re.search(rf"(?<![a-zA-Z]){re.escape(token)}(?![a-zA-Z])", value)


def validate(path, source=None):
    data = read_object(path)
    for key, value in data.items():
        label = f"{path.relative_to(ROOT)}:{key}"
        if not KEY.fullmatch(key) or (source is not None and key not in source):
            raise ValueError(f"{label}: unknown or invalid key")
        if not isinstance(value, str) or not value.strip():
            raise ValueError(f"{label}: use a nonempty string or omit the key")
        validate_display_text(label, value)
        if any(char in PLACEHOLDER.sub("", value) for char in "{}"):
            raise ValueError(f"{label}: malformed placeholder")
        if source is not None and Counter(PLACEHOLDER.findall(value)) != Counter(
            PLACEHOLDER.findall(source[key])
        ):
            raise ValueError(f"{label}: placeholders differ from English")
        for token in PROTECTED.get(key, ()):
            if not has_token(value, token):
                raise ValueError(f"{label}: missing protected token {token!r}")
    return data


def main():
    source = validate(ROOT / "en.json")
    registry = read_object(ROOT / "languages.json")
    if not source or "en" not in registry:
        raise ValueError("missing canonical English catalog or registry entry")
    for code, metadata in registry.items():
        if (
            not LOCALE.fullmatch(code)
            or not isinstance(metadata, dict)
            or not isinstance(metadata.get("name"), str)
            or not metadata["name"].strip()
            or metadata.get("direction", "ltr") not in {"ltr", "rtl"}
        ):
            raise ValueError(f"languages.json:{code}: invalid locale metadata")
        validate_display_text(f"languages.json:{code}:name", metadata["name"])
    reviewed = {
        path.stem: validate(path, source)
        for path in (ROOT / "reviewed").glob("*.json")
    }
    codes = registry.keys() | reviewed.keys()
    if len({code.lower() for code in codes}) != len(codes):
        raise ValueError("locale identifiers differ only in case")
    for code in codes:
        if not LOCALE.fullmatch(code):
            raise ValueError(f"invalid locale identifier {code!r}")
    if "en" in reviewed:
        raise ValueError("English must only come from locales/en.json")

    total = len(source)
    print(f"en: {total}/{total} (100.0%) canonical English")
    for code in sorted(codes - {"en"}):
        bundled = len(reviewed.get(code, {}))
        print(f"{code}: {bundled}/{total} ({bundled / total:.1%}) bundled approved keys")



if __name__ == "__main__":
    try:
        main()
    except ValueError as error:
        sys.exit(str(error))
