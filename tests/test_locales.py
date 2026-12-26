"""Exercise the same locale validation entry point used before translation PRs."""
import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

CHECKER = Path(__file__).resolve().parents[1] / "scripts" / "check-locales.py"
BIDI_CONTROLS = (
    0x061C, 0x200E, 0x200F, 0x202A, 0x202B, 0x202C,
    0x202D, 0x202E, 0x2066, 0x2067, 0x2068, 0x2069,
)


class LocaleValidation(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.script = root / "scripts" / CHECKER.name
        self.script.parent.mkdir()
        shutil.copyfile(CHECKER, self.script)
        self.locales = root / "locales"
        (self.locales / "reviewed").mkdir(parents=True)
        self.source = {"before": "Before #{id} {command}", "language_hint": "L language"}

    def check(self, translation, name="فارسی", error=None):
        files = {
            "en.json": self.source,
            "reviewed/fa.json": translation,
            "languages.json": {"en": {"name": "English"}, "fa": {"name": name}},
        }
        for path, data in files.items():
            (self.locales / path).write_text(json.dumps(data), encoding="utf-8")
        result = subprocess.run(
            [sys.executable, str(self.script)], capture_output=True, text=True, check=False
        )
        if error is None:
            self.assertEqual(result.returncode, 0, result.stderr)
        else:
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(error, result.stderr)

    def test_bidi_controls(self):
        for point in BIDI_CONTROLS:
            char = chr(point)
            error = f"bidi control U+{point:04X}"
            with self.subTest(point=point, field="translation"):
                self.check({"before": "قبل " + char + "{command} #{id}"}, error=error)
            with self.subTest(point=point, field="name"):
                self.check({}, name="فار" + char + "سی", error=error)

    def test_english_source(self):
        self.source["before"] += "\u202e"
        self.check({}, error="en.json:before: bidi control U+202E")

    def test_terminal_controls(self):
        for char in ("\x1b", "\x9b"):
            with self.subTest(char=char):
                self.check({"language_hint": "L " + char}, error="terminal control")
                self.check({}, name="test" + char, error="terminal control")

    def test_multilingual_text_joiners_and_reordered_placeholders(self):
        text = "العربية می\u200cروم ภาษาไทย 中文 日本語 한국어 👩\u200d💻"
        self.check({"before": "{command} " + text + " #{id}"}, name=text)

    def test_translation_contract(self):
        cases = [
            ({"before": "{id}"}, "placeholders differ"),
            ({"before": "{id} {command} {id}"}, "placeholders differ"),
            ({"before": "{id} {command"}, "malformed placeholder"),
            ({"unknown": "test"}, "unknown or invalid key"),
            ({"language_hint": "زبان"}, "missing protected token"),
            ({"before": ""}, "nonempty string"),
        ]
        for translation, error in cases:
            with self.subTest(translation=translation):
                self.check(translation, error=error)


if __name__ == "__main__":
    unittest.main()
