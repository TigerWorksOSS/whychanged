from __future__ import annotations

import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "claim.yml"


class IssueCommandWorkflowTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.workflow = WORKFLOW.read_text(encoding="utf-8")
        cls.script = cls.workflow.split("          script: |\n", 1)[1]

    def test_workflow_only_runs_commands_for_open_issue_comments(self) -> None:
        self.assertIn("!github.event.issue.pull_request", self.workflow)
        self.assertIn("github.event.issue.state == 'open'", self.workflow)
        self.assertIn("if (issue.pull_request) return;", self.script)
        self.assertIn("if (current.state !== 'open') return;", self.script)
        self.assertIn("latest.state !== 'open' || latest.pull_request", self.script)

    def test_native_status_updates_use_the_issue_rest_parameter_and_verify_the_response(self) -> None:
        self.assertIn("github.rest.issues.update({ ...target, status: desired })", self.script)
        self.assertIn("issueStatusName(updated)", self.script)
        self.assertIn("verified.state !== 'open' || verifiedStatus !== desired", self.script)

    def test_repeated_status_updates_are_idempotent(self) -> None:
        helper = self.script.split("const setIssueStatus = async", 1)[1].split(
            "const { data: current }", 1
        )[0]
        self.assertLess(helper.index("currentStatus === desired"), helper.index("issues.update"))
        self.assertIn("already: true", helper)

    def test_status_changes_preserve_in_review_and_later_statuses(self) -> None:
        self.assertIn("new Set([null, 'Draft', 'Backlog', 'Todo'])", self.script)
        self.assertIn("new Set([...todoStatuses, 'In progress'])", self.script)
        self.assertIn("if (!allowedFrom.has(currentStatus))", self.script)
        self.assertIn("return issue.status?.name ?? null;", self.script)

    def test_approval_updates_status_after_the_approved_label_is_added(self) -> None:
        block = self.script.split("if (command === '/approve') {", 1)[1].split(
            "if (isAssigned) {", 1
        )[0]
        self.assertLess(block.index("issues.addLabels"), block.index("setIssueStatus("))
        self.assertIn("latest.labels.some((label) => label.name.toLowerCase() === approvalLabel)", block)
        self.assertIn("await deleteCommand();", block)
        self.assertLess(block.index("login.toLowerCase() !== approver"), block.index("setIssueStatus("))

    def test_unclaim_updates_status_after_unassignment(self) -> None:
        block = self.script.split("if (command === '/unclaim') {", 1)[1].split(
            "const approvalLabel = 'approved';", 1
        )[0]
        self.assertLess(block.index("await release(target, login)"), block.index("setIssueStatus("))
        self.assertIn("!latest.assignees.some((user) => user.login === login)", block)
        self.assertIn("but the issue status could not be set to `Todo`", block)
        self.assertIn("throw error;", block)

    def test_claim_updates_status_after_assignment_is_confirmed(self) -> None:
        block = self.script.split(
            "const { data: assigned } = await github.rest.issues.addAssignees", 1
        )[1]
        self.assertLess(block.index("assigned.assignees.some"), block.index("setIssueStatus("))
        self.assertIn("target, 'In progress', inProgressStatuses", block)

    def test_claim_conflict_and_limit_checks_remain_before_assignment(self) -> None:
        block = self.script.split("if (isAssigned) {", 1)[1].split(
            "const { data: assigned } = await github.rest.issues.addAssignees", 1
        )[0]
        self.assertLess(block.index("if (current.assignees.length)"), block.index("const limit = 3"))
        self.assertLess(block.index("const limit = 3"), block.index("github.graphql"))

    def test_workflow_uses_only_the_existing_token_permissions(self) -> None:
        self.assertIn("permissions:\n  issues: write\n  pull-requests: read", self.workflow)
        self.assertIn("github-token: ${{ secrets.GITHUB_TOKEN }}", self.workflow)
        self.assertEqual(self.workflow.count("secrets."), 1)

    def test_expired_claims_reset_status_and_continue_after_status_failures(self) -> None:
        block = self.script.split("if (context.eventName === 'schedule') {", 1)[1].split(
            "const { comment, issue }", 1
        )[0]
        self.assertIn("await release(target, login);", block)
        self.assertIn("target, 'Todo', inProgressStatuses", block)
        self.assertIn("statusFailures.push(error);", block)
        self.assertIn("if (statusFailures.length) throw statusFailures[0];", block)

    def test_status_write_checks_for_close_events_during_the_update(self) -> None:
        self.assertIn("const closedEventsBefore = await recentClosedEventIds(target);", self.script)
        self.assertIn("const closedEventsAfter = await recentClosedEventIds(target);", self.script)
        self.assertIn("if (closedDuringUpdate)", self.script)


if __name__ == "__main__":
    unittest.main()
