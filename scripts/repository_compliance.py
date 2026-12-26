"""Read GitHub protection settings and render the compliance tracking issue."""

import json
import os
import re
from datetime import datetime, timezone
from hashlib import sha256
from urllib.error import HTTPError
from urllib.parse import quote
from urllib.request import Request, urlopen

ORG = "TigerWorksOSS"
ISSUE = f"repos/{ORG}/whychanged/issues/85"
OWNERS = {"takkytiggerttt", "tiggertakkyttt"}
ACTIONS = 15368
CHECKS = {
    "whychanged": {"Format, lint, and test": ACTIONS},
    "whychanged-website": {"Vercel": 8329},
    "scoop-bucket": {"Manifest schema": ACTIONS, "Windows x64": ACTIONS},
    "homebrew-tap": {"Homebrew validation": ACTIONS},
}
RULESET_REVISIONS = {
    30049670: "2026-12-26T10:25:18.083+07:00",
    30537310: "2026-12-26T10:24:07.227+07:00",
    30536823: "2026-12-26T10:24:09.913+07:00",
}


def get(path, *, authenticated=True, allow_missing=False, allow_denied=False):
    headers = {
        "Accept": "application/vnd.github+json",
        "X-GitHub-Api-Version": "2026-03-10",
    }
    if authenticated:
        headers["Authorization"] = f"Bearer {os.environ['PROTECTION_AUDIT_TOKEN']}"
    request = Request(f"https://api.github.com/{path}", headers=headers)
    try:
        with urlopen(request, timeout=30) as response:
            return json.load(response)
    except HTTPError as error:
        if allow_missing and error.code == 404:
            return {}
        if allow_denied and error.code == 403:
            message = error.read().lower()
            if b"resource not accessible by" in message:
                return {}
        # Avoid exposing repository names in public workflow logs.
        raise RuntimeError(f"GitHub audit request failed with HTTP {error.code}") from None


def inventory():
    page = 1
    while True:
        repositories = get(f"orgs/{ORG}/repos?type=all&per_page=100&page={page}")
        yield from repositories
        if len(repositories) < 100:
            break
        page += 1


def inspect(repo):
    branch = quote(repo["default_branch"], safe="")
    root = f"repos/{ORG}/{quote(repo['name'], safe='')}"
    public = repo["visibility"] == "public"
    if public:
        details = get(f"{root}/branches/{branch}", authenticated=False, allow_missing=True)
        if not details:
            return ["Default branch is missing or inaccessible."]
    classic = get(f"{root}/branches/{branch}/protection", allow_missing=True, allow_denied=True)
    rules = get(f"{root}/rules/branches/{branch}", authenticated=not public)
    by_type = {rule["type"] for rule in rules}
    reviews = classic.get("required_pull_request_reviews") or {}
    settings = classic.get("restrictions") or {}
    checks = {
        (check["context"], check.get("app_id"))
        for check in (classic.get("required_status_checks") or {}).get("checks", [])
    }
    checks.update(
        (check["context"], check.get("integration_id"))
        for rule in rules if rule["type"] == "required_status_checks"
        for check in rule["parameters"]["required_status_checks"]
    )
    expected = CHECKS.get(repo["name"], {})
    findings = []

    if not (details["protected"] if public else classic or rules):
        findings.append("Default branch is unprotected.")
    if "pull_request" not in by_type and not reviews.get("required_approving_review_count"):
        findings.append("Pull requests are not required.")
    if ({user["login"].lower() for user in settings.get("users", [])} != OWNERS
            or settings.get("teams") or settings.get("apps")):
        findings.append("The protected branch does not have the approved owner-only merge allowlist.")
    if not classic.get("enforce_admins", {}).get("enabled"):
        findings.append("Classic protection is missing, inaccessible, or not enforced for administrators.")
    if "non_fast_forward" not in by_type and classic.get("allow_force_pushes", {}).get("enabled") is not False:
        findings.append("Force pushes are not blocked.")
    if "deletion" not in by_type and classic.get("allow_deletions", {}).get("enabled") is not False:
        findings.append("Branch deletion is not blocked.")
    if any(reviews.get("bypass_pull_request_allowances", {}).get(kind) for kind in ("users", "teams", "apps")):
        findings.append("Classic protection grants a pull request bypass.")
    if not classic.get("required_conversation_resolution", {}).get("enabled"):
        findings.append("Classic protection does not require conversations to be resolved.")
    for context, app in expected.items():
        if (context, app) not in checks:
            findings.append(f"The required check `{context}` is missing or has an unexpected source.")
    if repo["name"] not in CHECKS and not checks:
        findings.append("No required checks found. Review whether this repository has applicable CI.")

    # A read-only credential might not receive bypass_actors. A changed revision
    # must then be reviewed by an owner before it is added to the verified baseline.
    for rule_id in sorted({rule["ruleset_id"] for rule in rules}):
        ruleset = get(f"{root}/rulesets/{rule_id}", authenticated=not public)
        if ruleset.get("bypass_actors"):
            findings.append(f"Default-branch ruleset {rule_id} grants a bypass.")
        elif "bypass_actors" not in ruleset:
            revision = RULESET_REVISIONS.get(rule_id)
            updated = datetime.fromisoformat(ruleset["updated_at"].replace("Z", "+00:00"))
            if not revision or datetime.fromisoformat(revision) != updated:
                findings.append(f"Default-branch ruleset {rule_id} needs an owner to verify its bypass permissions.")
    return findings


def digest(value):
    return sha256(str(value).encode()).hexdigest()


def render(repositories, old, today):
    branches = dict(old.get("branches", {}))
    current = {}
    for repo in repositories:
        if repo["archived"]:
            continue
        key = str(repo["id"])
        branch = repo["default_branch"]
        fingerprint = digest(branch)
        baseline = branches.setdefault(key, digest("main") if repo["name"] in CHECKS else fingerprint)
        findings = inspect(repo)
        if fingerprint != baseline:
            findings.append("The default branch differs from the recorded baseline.")
        public = repo["visibility"] == "public"
        label = f"**{repo['name']}**" if public else "**Non-public repository**"
        for finding in findings:
            # Keep names, branch names and ruleset IDs for non-public repos out of the issue.
            message = finding if public else "Protection finding. Inspect this repository privately."
            current[digest(f"{key}:{finding}")] = f"- {label} — {message}"

    previous = old.get("previous", []) if old.get("date") == today else old.get("current", [])
    persistent = sorted({current[key] for key in current.keys() & set(previous)})
    state = {"date": today, "branches": branches, "current": sorted(current), "previous": previous}
    lines = [
        "This issue tracks findings observed on two distinct daily scans.",
        "The monitor reads protection settings and updates this issue.",
        "",
        "### Persistent findings",
        "",
        *(persistent or ["None observed in the latest two scans."]),
        "",
        f"Latest scan (UTC): {today}. One-scan findings: {len(current.keys() - set(previous))}.",
        "",
        f"<!-- protection-monitor-state\n{json.dumps(state, separators=(',', ':'))}\n-->",
    ]
    return "\n".join(lines)


def main():
    issue = get(ISSUE, authenticated=False)
    marker = re.search(r"<!-- protection-monitor-state\n(.+)\n-->", issue["body"] or "")
    old = json.loads(marker[1]) if marker else {}
    repos = list(inventory())
    if not {repo["name"] for repo in repos if not repo["archived"]}.intersection(CHECKS):
        raise RuntimeError("The audit credential did not find any baseline repositories.")
    print(render(repos, old, datetime.now(timezone.utc).date().isoformat()))


if __name__ == "__main__":
    main()
