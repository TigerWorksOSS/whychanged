#!/usr/bin/env python3
"""Publish a validated Crowdin export as one pull request for all locales."""
import json
import os
import re
import subprocess
import sys
from pathlib import Path

BASE = "refs/heads/main"
BRANCH = "crowdin/tui-translations"
HEAD = f"refs/heads/{BRANCH}"
REVIEWED = "locales/reviewed"
CATALOG = re.compile(rf"{REVIEWED}/[a-z]{{2,3}}(?:-[a-zA-Z0-9]{{2,8}})*\.json")
TITLE = "Update Crowdin-approved TUI translations"
BOT_NAME = "github-actions[bot]"
BOT_EMAIL = "41898282+github-actions[bot]@users.noreply.github.com"
BOT_IDENTITY = f"{BOT_NAME} <{BOT_EMAIL}>"


def git(*args):
    return subprocess.check_output(["git", *args], text=True).rstrip("\n")


def remote_refs():
    refs = {}
    for line in git("ls-remote", "--refs", "origin", BASE, HEAD).splitlines():
        sha, ref = line.split()
        refs[ref] = sha
    return refs.get(BASE), refs.get(HEAD)


def github(endpoint, *args):
    repo = os.environ["GITHUB_REPOSITORY"]
    return json.loads(subprocess.check_output(["gh", "api", f"repos/{repo}/{endpoint}", *args]))


def branch_prs(state):
    owner = os.environ["GITHUB_REPOSITORY"].split("/", 1)[0]
    pages = github("pulls", "--paginate", "--slurp", "--method", "GET",
                   "-f", f"state={state}", "-f", f"head={owner}:{BRANCH}")
    return [pr for page in pages for pr in page]


def app_login():
    return f"{os.environ['CROWDIN_APP_SLUG']}[bot]"


def matches_snapshot(pr, head):
    repo = pr["head"]["repo"] or {}
    return (
        pr["user"]["login"] == app_login()
        and pr["base"]["ref"] == "main"
        and repo.get("full_name", "").lower() == os.environ["GITHUB_REPOSITORY"].lower()
        and pr["head"]["sha"] == head
    )


def open_pr(expected_head):
    pulls = branch_prs("open")
    if not pulls:
        return None
    if len(pulls) != 1:
        raise ValueError("Multiple open PRs use the translation branch")
    pr = pulls[0]
    if not matches_snapshot(pr, expected_head):
        raise ValueError("The open PR no longer matches the Crowdin branch and App")
    return pr["number"]


def closed_pr(head):
    return max(
        (pr for pr in branch_prs("closed") if matches_snapshot(pr, head)),
        key=lambda pr: pr["closed_at"], default=None,
    )


def last_merged_pr(base):
    return next((
        pr for pr in sorted(branch_prs("closed"), key=lambda pr: pr["merged_at"] or "", reverse=True)
        if pr["merged_at"]
        and matches_snapshot(pr, pr["head"]["sha"])
        and is_ancestor(pr["merge_commit_sha"], base)
    ), None)


def closed_by_app(number):
    pages = github(f"issues/{number}/events", "--paginate", "--slurp")
    last_close = next(
        (event for page in reversed(pages) for event in reversed(page) if event["event"] == "closed"),
        None,
    )
    return last_close and (last_close["actor"] or {}).get("login") == app_login()


def is_ancestor(commit, tip):
    return subprocess.run(
        ["git", "merge-base", "--is-ancestor", commit, tip], check=False
    ).returncode == 0


def automation_parent(head, base):
    if is_ancestor(head, base):
        return None
    parents = git("show", "-s", "--format=%P", head).split()
    identity = git("show", "-s", "--format=%an <%ae>%n%s%n%(trailers:key=Signed-off-by,valueonly)", head)
    if len(parents) != 1 or identity != f"{BOT_IDENTITY}\n{TITLE}\n{BOT_IDENTITY}":
        raise ValueError("The translation branch contains work outside the Crowdin snapshot")
    parent = parents[0]
    changed = git("diff", "--name-only", "-z", parent, head).split("\0")
    if (
        not all(CATALOG.fullmatch(path) for path in changed if path)
        or not is_ancestor(parent, base)
    ):
        raise ValueError("The translation branch cannot be safely refreshed")
    return parent


def catalogs(ref=None):
    if ref is None:
        return {path.as_posix(): json.loads(path.read_text(encoding="utf-8"))
                for path in Path(REVIEWED).glob("*.json")}
    paths = git("ls-tree", "-r", "--name-only", "-z", ref, "--", REVIEWED).split("\0")
    return {path: json.loads(git("show", f"{ref}:{path}"))
            for path in paths if CATALOG.fullmatch(path)}


def approved(catalogs_by_path):
    # An empty catalog and an absent catalog both fall back to English.
    return {path: messages for path, messages in catalogs_by_path.items() if messages}


def preserve_main_edits(parent, main, export):
    for path in parent.keys() | main.keys():
        before = parent.get(path, {})
        current = main.get(path, {})
        proposed = export.get(path, {})
        for key in before.keys() | current.keys():
            if current.get(key) != before.get(key) and proposed.get(key) != current.get(key):
                raise ValueError("The export conflicts with changes to reviewed catalogs on main")


def require_refs(base, head):
    if remote_refs() != (base, head):
        raise ValueError("main or the translation branch advanced. The next run will use the new refs")


def main():
    subprocess.run([sys.executable, "scripts/check-locales.py"], check=True)
    base = git("rev-parse", "HEAD")
    remote_base, previous = remote_refs()
    if base != remote_base:
        raise ValueError("main advanced during export. The next run will use the new source")

    existing = open_pr(previous)
    export = catalogs()
    baseline = catalogs(base)
    has_changes = approved(export) != approved(baseline)
    parent = None
    if previous and (existing or has_changes):
        git("fetch", "--no-tags", "origin", previous)
        parent = automation_parent(previous, base)

    if not has_changes:
        if existing:
            # Keep the ref intact. A concurrent maintainer edit must never be deleted.
            require_refs(base, previous)
            github(f"pulls/{existing}", "--method", "PATCH", "-f", "state=closed")
        print("No approved translation changes relative to main.")
        return

    reuse_snapshot = False
    if previous:
        closed = None if existing else closed_pr(previous)
        # Compare with the submitted snapshot so merge-time edits are protected too.
        merge = closed["merge_commit_sha"] if closed and closed["merged_at"] else None
        integrated = not parent or (merge and is_ancestor(merge, base))
        preserve_main_edits(catalogs(previous if integrated else parent), baseline, export)
        if approved(export) == approved(catalogs(previous)):
            if existing:
                print("The open translation PR already has this approved export.")
                return
            if closed:
                number = closed["number"]
                if not closed["merged_at"] and closed_by_app(number):
                    require_refs(base, previous)
                    if not open_pr(previous):
                        github(f"pulls/{number}", "--method", "PATCH", "-f", "state=open")
                        print(f"Reopened translation PR #{number} after its approved export returned.")
                else:
                    print("A closed translation PR already had this approved export.")
                return
            reuse_snapshot = parent is not None
    else:
        merged = last_merged_pr(base)
        if merged:
            git("fetch", "--no-tags", "origin", f"refs/pull/{merged['number']}/head")
            snapshot = git("rev-parse", "FETCH_HEAD")
            if snapshot != merged["head"]["sha"]:
                raise ValueError("The merged translation PR snapshot changed")
            preserve_main_edits(catalogs(snapshot), baseline, export)
    if not reuse_snapshot:
        publish_snapshot(base, previous, baseline, export)
        previous = git("rev-parse", "HEAD")

    if not existing:
        require_refs(base, previous)
        if not open_pr(previous):
            pr = github(
                "pulls", "--method", "POST", "-f", f"head={BRANCH}", "-f", "base=main",
                "-f", f"title={TITLE}",
                "-f", "body=Automated export of approved translations from Crowdin. "
                      "Missing messages use the canonical English catalog.",
            )
            print(pr["html_url"])


def publish_snapshot(base, previous, baseline, export):
    git("add", "-A", "--", f":(glob){REVIEWED}/*.json")
    # Reuse the bytes from main for equal JSON objects, including formatting-only differences.
    for path in git("diff", "--cached", "--name-only", "-z").split("\0"):
        if path and baseline.get(path, {}) == export.get(path, {}):
            git("restore", "--source=HEAD", "--staged", "--worktree", "--", path)
    git("-c", f"user.name={BOT_NAME}", "-c", f"user.email={BOT_EMAIL}",
        "commit", "--signoff", "-m", TITLE)
    require_refs(base, previous)
    # An explicit lease covers both competing updates and concurrent branch creation.
    git("push", f"--force-with-lease={HEAD}:{previous or ''}", "origin", f"HEAD:{HEAD}")


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        sys.exit(f"Synchronization command failed (exit {error.returncode}).")
    except ValueError as error:
        sys.exit(str(error))
