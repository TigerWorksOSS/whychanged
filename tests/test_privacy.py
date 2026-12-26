#!/usr/bin/env python3
"""Regression tests for the repository privacy check."""

import sys
import subprocess
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from check_privacy import has_private_home_path, metadata_findings


class PrivacyTests(unittest.TestCase):
    def test_machine_paths_and_synthetic_paths(self):
        self.assertTrue(has_private_home_path(b"/Users/" + b"fixture-account/project"))
        self.assertTrue(has_private_home_path(b"/var/" + b"folders/aa/synthetic-identifier/T"))
        self.assertFalse(has_private_home_path(b"/home/demo/project"))
        self.assertFalse(has_private_home_path(b"C:\\" + b"Users\\runneradmin\\work", allow_runner=True))

    def test_ci_output_omits_filenames_and_file_contents(self):
        with tempfile.TemporaryDirectory() as directory:
            subprocess.run(["git", "init", "-q", directory], check=True)
            name = "fixture-sensitive-filename.txt"
            (Path(directory) / name).write_bytes(b"/Users/" + b"fixture-account/project")
            subprocess.run(["git", "add", name], cwd=directory, check=True)
            checker = Path(__file__).resolve().parents[1] / "scripts" / "check_privacy.py"
            result = subprocess.run(
                [sys.executable, str(checker), "--redact-paths"],
                cwd=directory,
                capture_output=True,
                text=True,
            )
            self.assertEqual(result.returncode, 1)
            self.assertIn("found 1 issue", result.stdout)
            self.assertNotIn(name, result.stdout + result.stderr)
            self.assertNotIn("fixture-account", result.stdout + result.stderr)

    def test_svg_brand_title_is_allowed_but_embedded_metadata_is_flagged(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "asset.svg"
            header = '<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20">'
            path.write_text(header + "<title>Example project</title></svg>")
            self.assertEqual(metadata_findings([path]), [])
            path.write_text(header + "<metadata>fixture-value</metadata></svg>")
            findings = metadata_findings([path])
            self.assertTrue(findings)
            self.assertNotIn("fixture-value", "\n".join(findings))


if __name__ == "__main__":
    unittest.main()
