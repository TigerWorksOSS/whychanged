# Repository protection monitor

The monitor runs daily at 03:37 UTC and can also be dispatched from the Actions tab on the default branch. It reports findings seen on two distinct scan dates in [tracking issue #85](https://github.com/TigerWorksOSS/whychanged/issues/85). Its only write operation is updating that issue.

## Activation

1. Create a fine-grained personal access token with **TigerWorksOSS** as the resource owner and **All repositories** as the repository scope. Grant **Administration: Read-only**. GitHub adds **Metadata: Read-only** automatically. Select an expiration and rotate the credential before then.
2. Store the token as the `PROTECTION_AUDIT_TOKEN` Actions secret in WhyChanged. Approve the token through the organization if GitHub requires approval.
3. After merging, dispatch **Repository protection compliance** on the default branch and confirm the run updates issue #85. Confirm that the token can see all organization repositories, including any future private repositories. Keep GitHub's workflow token scoped to repository checkout and updating the issue.
4. Configure `Homebrew validation` as a required status from GitHub Actions only after the Homebrew workflow is merged and that status has been verified. Until then the monitor can report its absence.

The issue body contains the scan state. Keep its HTML comment intact. Newly discovered repositories are checked on the first scan and establish a default-branch baseline. For an intentional branch rename, review the new branch's protection before updating that baseline. Review applicable CI for new repositories before making a check mandatory.

GitHub may omit ruleset bypass actors for read-only credentials. The monitor compares these rulesets with revisions previously verified by an owner. When a revision changes or a ruleset is added, inspect the bypass list and update the verified revision only after approving it. The monitor directly checks classic pull-request bypass allowances and allowlist entries.

GitHub Free supports rulesets for public repositories. Monitor findings on future private repositories may require a change in repository policy or visibility approved by an owner. The public tracking issue withholds non-public repository names and configuration details. Use an owner account to investigate those findings privately.
