import datetime as dt
import os
import unittest
from unittest.mock import patch

from scripts import distribution_health
from scripts.distribution_health import has_mismatch, issue_action, summary, validate_release_artifacts


class DistributionHealthTests(unittest.TestCase):
    def test_missing_release_archive_is_a_mismatch(self):
        self.assertTrue(has_mismatch([], ["missing release artifact"]))

    def test_consistent_channels_are_not_a_mismatch(self):
        self.assertFalse(has_mismatch([
            ("crates.io", "version and SHA-256 match"),
            ("Homebrew", "version, URLs, and SHA-256 values match"),
            ("Scoop", "version, URL, and SHA-256 match"),
            ("Website", "homepage and latest stable release endpoint are available"),
        ], []))

    def test_hash_failure_is_a_mismatch(self):
        self.assertTrue(has_mismatch([("crates.io", "published crate SHA-256 does not match download")], []))

    def test_mismatch_inside_grace_keeps_existing_issue_open(self):
        self.assertEqual(issue_action(mismatch=True, persistent=False), "keep")

    def test_consistency_closes_tracking_issue(self):
        self.assertEqual(issue_action(mismatch=False, persistent=False), "close")

    def test_persistent_mismatch_opens_or_updates_tracking_issue(self):
        self.assertEqual(issue_action(mismatch=True, persistent=True), "open")

    def test_missing_release_asset_urls_are_reported_without_network(self):
        errors, hashes = validate_release_artifacts("0.2.0", {})
        self.assertEqual(len(errors), 5)
        self.assertTrue(all("missing or unexpected" in error for error in errors))
        self.assertEqual(hashes, {})

    def test_summary_shows_grace_period(self):
        report = summary("0.2.0", dt.datetime(2026, 12, 25, tzinfo=dt.timezone.utc),
                         [("Scoop", "version 0.1.0; expected 0.2.0")], [], [], True)
        self.assertIn("⏳", report)
        self.assertIn("72-hour grace period", report)

    @patch.object(distribution_health, "request")
    @patch.object(distribution_health, "json_get")
    def test_reconcile_issue_treats_null_issue_body_as_empty(self, json_get, request):
        json_get.return_value = [{
            "number": 1,
            "title": distribution_health.ISSUE_TITLE,
            "body": None,
        }]

        distribution_health.reconcile_issue("fake-token", False, False, "report")

        request.assert_not_called()

    @patch.object(distribution_health, "reconcile_issue")
    @patch.object(distribution_health, "has_mismatch", return_value=False)
    @patch.object(distribution_health, "channel_checks", return_value=[])
    @patch.object(distribution_health, "validate_release_artifacts", return_value=([], {}))
    @patch.object(distribution_health, "release_reference")
    def test_main_succeeds_without_github_step_summary(
        self, release_reference, validate_artifacts, channel_checks, has_mismatch, reconcile_issue
    ):
        release_reference.return_value = (
            "0.2.0", dt.datetime.now(dt.timezone.utc), {}
        )
        with patch.dict(os.environ, {"GITHUB_TOKEN": "fake-token"}, clear=True):
            self.assertEqual(distribution_health.main(), 0)

        reconcile_issue.assert_called_once()


if __name__ == "__main__":
    unittest.main()
