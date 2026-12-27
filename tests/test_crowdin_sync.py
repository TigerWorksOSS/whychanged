"""Exercise publication with a local SHA-256 Git remote and a fake GitHub API."""
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BRANCH = "refs/heads/crowdin/tui-translations"
MAIN = "refs/heads/main"


class CrowdinSyncTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.remote = self.root / "origin.git"
        self.work = self.root / "work"
        self.api = self.root / "pulls.json"
        self.api.write_text("[]")
        self.git("init", "--bare", "--object-format=sha256", str(self.remote), cwd=self.root)
        self.git("init", "--object-format=sha256", "--initial-branch=main", str(self.work), cwd=self.root)
        self.git("config", "user.name", "Fixture Maintainer")
        self.git("config", "user.email", "maintainer@example.test")
        (self.work / "scripts").mkdir()
        for script in ("check-locales.py", "sync-crowdin.py"):
            shutil.copy(ROOT / "scripts" / script, self.work / "scripts")
        self.reviewed = self.work / "locales" / "reviewed"
        self.reviewed.mkdir(parents=True)
        (self.reviewed / ".gitkeep").touch()
        (self.reviewed.parent / "en.json").write_text('{"example":"Hello {name}","other":"Hello"}')
        (self.reviewed.parent / "languages.json").write_text('{"en":{"name":"English"}}')
        self.git("add", ".")
        self.git("commit", "-m", "Initial catalog")
        self.git("remote", "add", "origin", str(self.remote))
        self.git("push", "origin", "main")
        self.tools = self.root / "bin"
        self.tools.mkdir()
        gh = self.tools / "gh"
        gh.write_text("""#!/usr/bin/env python3
import json, os, subprocess, sys
from pathlib import Path

db = Path(os.environ["FIXTURE_PULLS"])
pulls = json.loads(db.read_text())
endpoint = sys.argv[2]
args = dict(value.split("=", 1) for flag, value in zip(sys.argv, sys.argv[1:]) if flag == "-f")
method = sys.argv[sys.argv.index("--method") + 1] if "--method" in sys.argv else "GET"
repo = os.environ["GITHUB_REPOSITORY"]
branch = "crowdin/tui-translations"
if endpoint.startswith(f"repos/{repo}/issues/"):
    number = int(endpoint.split("/")[-2])
    pr = next(pr for pr in pulls if pr["number"] == number)
    result = pr.get("events", [])
elif method == "GET":
    assert endpoint == f"repos/{repo}/pulls"
    assert args["head"] == f"Fixture:{branch}"
    result = [pr for pr in pulls if pr["state"] == args["state"]]
    if args["state"] == "open":
        for pr in result:
            pr["head"]["sha"] = subprocess.check_output(
                ["git", "ls-remote", "origin", f"refs/heads/{branch}"], text=True
            ).split()[0]
elif method == "POST":
    assert args["head"] == branch and args["base"] == "main"
    assert not any(pr["state"] == "open" for pr in pulls)
    sha = subprocess.check_output(["git", "ls-remote", "origin", f"refs/heads/{branch}"], text=True).split()[0]
    result = {
        "number": len(pulls) + 1,
        "state": "open",
        "user": {"login": "fixture-crowdin[bot]"},
        "head": {"sha": sha, "repo": {"full_name": repo}},
        "base": {"ref": "main"},
        "merged_at": None,
        "html_url": "https://example.test/pull",
    }
    pulls.append(result)
    db.write_text(json.dumps(pulls))
else:
    assert method == "PATCH" and args["state"] in {"open", "closed"}
    result = next(pr for pr in pulls if str(pr["number"]) == endpoint.rsplit("/", 1)[1])
    result["state"] = args["state"]
    if args["state"] == "closed":
        result["closed_at"] = "2026-01-01T00:00:00Z"
        result.setdefault("events", []).append(
            {"event": "closed", "actor": {"login": "fixture-crowdin[bot]"}}
        )
    db.write_text(json.dumps(pulls))
print(json.dumps([result] if "--slurp" in sys.argv else result))
""", encoding="utf-8")
        gh.chmod(0o755)

    def git(self, *args, cwd=None):
        return subprocess.check_output(
            ["git", *args], cwd=cwd or self.work, text=True, stderr=subprocess.PIPE
        ).strip()

    def ref(self, name):
        return self.git("ls-remote", "origin", name).split("\t")[0]

    def catalog(self, locale, text):
        (self.reviewed / f"{locale}.json").write_text(
            json.dumps({"example": text}, ensure_ascii=False), encoding="utf-8"
        )

    def sync(self, *, success=True):
        base = self.git("rev-parse", "HEAD")
        result = subprocess.run(
            [sys.executable, "scripts/sync-crowdin.py"], cwd=self.work, text=True,
            capture_output=True, env={
                **os.environ,
                "PATH": f"{self.tools}{os.pathsep}{os.environ['PATH']}",
                "CROWDIN_APP_SLUG": "fixture-crowdin",
                "GITHUB_REPOSITORY": "Fixture/whychanged",
                "FIXTURE_PULLS": str(self.api),
            },
        )
        self.assertEqual(result.returncode == 0, success, result.stdout + result.stderr)
        self.git("reset", "--mixed", base)
        return result.stdout + result.stderr

    def merge_translation_pr(self, *, squash=True, catalog_edit=None):
        sha = self.ref(BRANCH)
        self.git("fetch", "origin", sha)
        self.git("reset", "--hard", MAIN)
        self.git("clean", "-fd", "--", "locales/reviewed")
        if squash:
            self.git("merge", "--squash", sha)
            self.git("commit", "-m", "Maintainer squash merge")
        else:
            self.git("merge", "--no-ff", "--no-commit", sha)
            if catalog_edit:
                self.catalog("ja", catalog_edit)
                self.git("add", "locales/reviewed/ja.json")
            self.git("commit", "-m", "Maintainer merge")
        self.git("push", "origin", "main")
        pulls = json.loads(self.api.read_text())
        pulls[-1]["state"] = "closed"
        pulls[-1]["closed_at"] = "2026-01-01T00:00:00Z"
        pulls[-1]["merged_at"] = pulls[-1]["closed_at"]
        pulls[-1]["merge_commit_sha"] = self.ref(MAIN)
        pulls[-1]["head"]["sha"] = sha
        self.git("push", "origin", f"{sha}:refs/pull/{pulls[-1]['number']}/head")
        self.api.write_text(json.dumps(pulls))

    def test_empty_and_single_language(self):
        self.sync()
        self.assertFalse(self.ref(BRANCH))
        self.assertEqual(json.loads(self.api.read_text()), [])
        self.catalog("th", "สวัสดี {name}")
        self.sync()
        head = self.ref(BRANCH)
        self.assertEqual(self.git("diff", "--name-only", MAIN, head), "locales/reviewed/th.json")
        self.assertEqual(self.git("show", "-s", "--format=%an <%ae>", head),
                         self.git("show", "-s", "--format=%(trailers:key=Signed-off-by,valueonly)", head))
        self.reviewed.joinpath("th.json").write_text('{\n    "example": "สวัสดี {name}"\n}\n')
        self.sync()
        self.assertEqual(self.ref(BRANCH), head)
        self.assertEqual(len(json.loads(self.api.read_text())), 1)

    def test_consolidates_updates_and_syncs_after_merge(self):
        self.catalog("th", "สวัสดี {name}")
        self.catalog("ja", "こんにちは {name}")
        self.sync()
        initial = self.ref(BRANCH)
        self.assertEqual(set(self.git("diff", "--name-only", MAIN, initial).splitlines()),
                         {"locales/reviewed/th.json", "locales/reviewed/ja.json"})
        (self.work / "notes").write_text("Independent maintainer work")
        self.git("add", "notes")
        self.git("commit", "-m", "Other maintainer work")
        self.git("push", "origin", "main")
        self.sync()
        self.assertEqual(self.ref(BRANCH), initial)
        self.catalog("de", "Hallo {name}")
        self.sync()
        updated = self.ref(BRANCH)
        self.assertNotEqual(updated, initial)
        self.assertEqual(self.git("rev-parse", f"{updated}^"), self.ref(MAIN))
        self.assertEqual(self.git("show", f"{updated}:notes"), "Independent maintainer work")
        self.assertEqual(len(json.loads(self.api.read_text())), 1)
        self.merge_translation_pr()
        self.sync()
        self.assertEqual(self.ref(BRANCH), updated)
        self.assertEqual(len(json.loads(self.api.read_text())), 1)
        self.catalog("de", "Guten Tag {name}")
        self.sync()
        self.assertEqual([p["state"] for p in json.loads(self.api.read_text())], ["closed", "open"])
        self.assertEqual(self.git("diff", "--name-only", MAIN, self.ref(BRANCH)), "locales/reviewed/de.json")

    def test_preserves_catalog_edits_after_normal_merge(self):
        self.catalog("ja", "Approved {name}")
        self.sync()
        head = self.ref(BRANCH)
        self.merge_translation_pr(squash=False)
        self.catalog("ja", "Maintainer edit {name}")
        self.git("add", "locales/reviewed/ja.json")
        self.git("commit", "-m", "Edit reviewed catalog after merge")
        self.git("push", "origin", "main")
        self.reviewed.joinpath("ja.json").write_text(
            '{"example":"Approved {name}","other":"New approved key"}'
        )
        self.assertIn("conflicts with changes to reviewed catalogs", self.sync(success=False))
        self.assertEqual(self.ref(BRANCH), head)
        self.assertEqual([p["state"] for p in json.loads(self.api.read_text())], ["closed"])
        self.reviewed.joinpath("ja.json").write_text(
            '{"example":"Maintainer edit {name}","other":"New approved key"}'
        )
        self.sync()
        self.assertEqual([p["state"] for p in json.loads(self.api.read_text())], ["closed", "open"])

    def test_preserves_merge_time_catalog_edit_after_branch_deletion(self):
        self.catalog("ja", "Approved {name}")
        self.sync()
        self.merge_translation_pr(squash=False, catalog_edit="Maintainer edit {name}")
        self.git("push", "origin", "--delete", BRANCH)
        self.catalog("ja", "New approved text {name}")
        self.assertIn("conflicts with changes to reviewed catalogs", self.sync(success=False))
        self.assertFalse(self.ref(BRANCH))

    def test_preserves_catalog_edits_after_direct_integration(self):
        self.catalog("ja", "Approved {name}")
        self.sync()
        head = self.ref(BRANCH)
        self.merge_translation_pr(squash=False, catalog_edit="Maintainer edit {name}")
        self.api.write_text("[]")
        self.catalog("ja", "New approved text {name}")
        self.assertIn("conflicts with changes to reviewed catalogs", self.sync(success=False))
        self.assertEqual(self.ref(BRANCH), head)

    def test_revoked_pending_export_closes_and_can_reopen_pr(self):
        self.catalog("ja", "こんにちは {name}")
        self.sync()
        head = self.ref(BRANCH)
        (self.reviewed / "ja.json").unlink()
        self.sync()
        self.assertEqual(self.ref(BRANCH), head)
        self.assertEqual(json.loads(self.api.read_text())[0]["state"], "closed")
        self.catalog("ja", "こんにちは {name}")
        self.sync()
        self.assertEqual(self.ref(BRANCH), head)
        self.assertEqual([p["state"] for p in json.loads(self.api.read_text())], ["open"])

    def test_preserves_maintainer_pr_closure_on_repeated_export(self):
        self.catalog("ja", "こんにちは {name}")
        self.sync()
        head = self.ref(BRANCH)
        pulls = json.loads(self.api.read_text())
        pulls[0].update(state="closed", closed_at="2026-01-01T00:00:00Z", events=[
            {"event": "closed", "actor": {"login": "fixture-maintainer"}}
        ])
        self.api.write_text(json.dumps(pulls))
        self.sync()
        self.assertEqual(self.ref(BRANCH), head)
        self.assertEqual([p["state"] for p in json.loads(self.api.read_text())], ["closed"])

    def test_reuses_snapshot_after_pr_creation_failed(self):
        self.catalog("ja", "こんにちは {name}")
        self.sync()
        head = self.ref(BRANCH)
        self.api.write_text("[]")
        self.sync()
        self.assertEqual(self.ref(BRANCH), head)
        self.assertEqual(len(json.loads(self.api.read_text())), 1)

    def test_invalid_catalogs_never_publish(self):
        for invalid in ("Missing placeholder", "Bidi \u202e{name}"):
            with self.subTest(invalid=invalid):
                self.catalog("th", invalid)
                self.sync(success=False)
                self.assertFalse(self.ref(BRANCH))
                self.assertEqual(json.loads(self.api.read_text()), [])

    def test_preserves_human_commit_on_translation_branch(self):
        self.catalog("th", "สวัสดี {name}")
        self.sync()
        self.git("reset", "--hard", self.ref(BRANCH))
        (self.work / "notes").write_text("Unrelated branch work")
        self.git("add", "notes")
        self.git("commit", "-m", "Maintainer branch commit")
        self.git("push", "origin", f"HEAD:{BRANCH}")
        maintainer = self.ref(BRANCH)
        self.git("reset", "--hard", self.ref(MAIN))
        (self.reviewed / "th.json").unlink(missing_ok=True)
        self.assertIn("work outside the Crowdin snapshot", self.sync(success=False))
        self.assertEqual(json.loads(self.api.read_text())[0]["state"], "open")
        self.catalog("th", "สวัสดีอีกครั้ง {name}")
        self.assertIn("work outside the Crowdin snapshot", self.sync(success=False))
        self.assertEqual(self.ref(BRANCH), maintainer)

    def test_preserves_conflicting_catalog_change_on_main(self):
        self.catalog("th", "สวัสดี {name}")
        self.sync()
        head = self.ref(BRANCH)
        self.catalog("th", "Maintainer edit {name}")
        self.git("add", "locales/reviewed/th.json")
        self.git("commit", "-m", "Maintainer catalog edit")
        self.git("push", "origin", "main")
        self.catalog("th", "New approved text {name}")
        self.assertIn("conflicts with changes to reviewed catalogs", self.sync(success=False))
        self.assertEqual(self.ref(BRANCH), head)
        self.api.write_text("[]")
        self.assertIn("conflicts with changes to reviewed catalogs", self.sync(success=False))
        self.assertEqual(self.ref(BRANCH), head)
        self.assertEqual(json.loads(self.api.read_text()), [])

    def test_stale_main_fails_before_publication(self):
        checked_out = self.ref(MAIN)
        self.git("commit", "--allow-empty", "-m", "Concurrent main change")
        self.git("push", "origin", "main")
        self.git("reset", "--hard", checked_out)
        self.catalog("th", "สวัสดี {name}")
        self.assertIn("main advanced during export", self.sync(success=False))
        self.assertFalse(self.ref(BRANCH))

    def test_lease_rejects_concurrent_branch_update(self):
        self.catalog("ja", "こんにちは {name}")
        self.sync()
        before = self.ref(BRANCH)
        competitor = self.git("commit-tree", "-p", before,
                              self.git("rev-parse", f"{before}^{{tree}}"), "-m", "Concurrent update")
        self.git("push", "origin", f"{competitor}:refs/heads/fixture-competitor")
        # Advance the remote after the preflight, immediately before the real Git push.
        git_path = shutil.which("git")
        wrapper = self.tools / "git"
        wrapper.write_text(
            f'#!/bin/sh\nif [ "$1" = push ]; then\n'
            f'  "{git_path}" --git-dir="{self.remote}" update-ref "{BRANCH}" "{competitor}" "{before}" || exit\n'
            f'fi\nexec "{git_path}" "$@"\n'
        )
        wrapper.chmod(0o755)
        self.catalog("de", "Hallo {name}")
        self.assertIn("stale info", self.sync(success=False))
        self.assertEqual(self.ref(BRANCH), competitor)
        self.assertEqual(len(json.loads(self.api.read_text())), 1)


if __name__ == "__main__":
    unittest.main()
