#!/usr/bin/env python3
"""Check WhyChanged's public distribution channels and reconcile one tracking issue."""
from __future__ import annotations

import datetime as dt
import hashlib
import json
import os
import re
import sys
import urllib.error
import urllib.parse
import urllib.request

OWNER = "TigerWorksOSS"
REPO = "whychanged"
SITE = "https://whychanged.vercel.app"
ISSUE_TITLE = "Distribution health: published channels are inconsistent"
ISSUE_MARKER = "<!-- whychanged-distribution-health -->"
GRACE = dt.timedelta(hours=72)
USER_AGENT = "WhyChanged-distribution-health/1.0"


class CheckError(Exception):
    """A request or response failed, so no mismatch conclusion is safe."""


class MissingResource(Exception):
    """A requested public distribution resource returned 404."""


def request(url: str, token: str | None = None, method: str = "GET", body: dict | None = None):
    host = urllib.parse.urlsplit(url).hostname or ""
    headers = {"User-Agent": USER_AGENT, "Accept": "application/vnd.github+json" if host == "api.github.com" else "*/*"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
        headers["X-GitHub-Api-Version"] = "2022-11-28"
    data = None if body is None else json.dumps(body).encode()
    if data is not None:
        headers["Content-Type"] = "application/json"
    req = urllib.request.Request(url, data=data, headers=headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=25) as response:
            return response.read(), response.headers.get("Content-Type", "")
    except urllib.error.HTTPError as exc:
        if exc.code == 404:
            raise MissingResource(url) from exc
        raise CheckError(f"HTTP {exc.code} from {url}") from exc
    except (urllib.error.URLError, TimeoutError, OSError) as exc:
        raise CheckError(f"request failed for {url}: {exc}") from exc


def json_get(url: str, token: str | None = None):
    raw, _ = request(url, token)
    try:
        return json.loads(raw)
    except (json.JSONDecodeError, UnicodeDecodeError) as exc:
        raise CheckError(f"invalid JSON from {url}") from exc


def sha256_url(url: str) -> str:
    raw, _ = request(url)
    return hashlib.sha256(raw).hexdigest()


def checksum_file(url: str) -> str:
    raw, _ = request(url)
    match = re.search(rb"(?<![0-9a-fA-F])([0-9a-fA-F]{64})(?![0-9a-fA-F])", raw)
    if not match:
        raise CheckError(f"no SHA-256 found at {url}")
    return match.group(1).decode().lower()


def release_reference() -> tuple[str, dt.datetime, dict[str, str]]:
    release = json_get(f"https://api.github.com/repos/{OWNER}/{REPO}/releases/latest")
    tag = release.get("tag_name", "")
    version = tag.removeprefix("v")
    if not re.fullmatch(r"\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?", version):
        raise CheckError(f"latest stable release has an invalid tag: {tag!r}")
    if release.get("draft") or release.get("prerelease"):
        raise CheckError("GitHub latest release endpoint returned a draft or prerelease")
    try:
        published = dt.datetime.fromisoformat(release["published_at"].replace("Z", "+00:00"))
    except (KeyError, ValueError, TypeError) as exc:
        raise CheckError("latest release has no valid published_at") from exc
    assets = {a.get("name", ""): a.get("browser_download_url", "") for a in release.get("assets", [])}
    return version, published, assets


def validate_release_artifacts(version: str, assets: dict[str, str]) -> tuple[list[str], dict[str, str]]:
    errors = []
    verified_hashes = {}
    names = [
        "whychanged-aarch64-apple-darwin.tar.gz",
        "whychanged-x86_64-apple-darwin.tar.gz",
        "whychanged-aarch64-unknown-linux-gnu.tar.gz",
        "whychanged-x86_64-unknown-linux-gnu.tar.gz",
        "whychanged-x86_64-pc-windows-msvc.zip",
    ]
    for name in names:
        archive = assets.get(name)
        checksum = assets.get(name + ".sha256")
        expected = f"https://github.com/{OWNER}/{REPO}/releases/download/v{version}/{name}"
        if archive != expected:
            errors.append(f"missing or unexpected release asset URL: {name}")
            continue
        if checksum != expected + ".sha256":
            errors.append(f"missing or unexpected SHA-256 asset: {name}.sha256")
            continue
        try:
            published_hash = checksum_file(checksum)
            actual_hash = sha256_url(archive)
        except MissingResource:
            errors.append(f"broken release download or checksum link: {name}")
            continue
        if actual_hash != published_hash:
            errors.append(f"published SHA-256 does not match downloaded artifact: {name}")
        else:
            verified_hashes[name] = published_hash
    return errors, verified_hashes


def manifest_version(url: str, pattern: str, name: str) -> tuple[str, str]:
    raw, _ = request(url)
    text = raw.decode("utf-8")
    match = re.search(pattern, text, re.MULTILINE)
    if not match:
        raise CheckError(f"could not read {name} version from {url}")
    return match.group(1), text


def channel_checks(version: str, release_assets: dict[str, str], verified_hashes: dict[str, str]) -> list[tuple[str, str]]:
    results: list[tuple[str, str]] = []
    try:
        crate = json_get("https://crates.io/api/v1/crates/whychanged")
        crate_version = crate.get("crate", {}).get("newest_version")
        if not crate_version:
            raise CheckError("crates.io response omitted newest_version")
        if crate_version != version:
            results.append(("crates.io", f"version {crate_version}; expected {version}"))
        else:
            crate_info = json_get(f"https://crates.io/api/v1/crates/whychanged/{version}").get("version", {})
            published_hash = crate_info.get("checksum")
            if not re.fullmatch(r"[0-9a-f]{64}", str(published_hash or "")):
                raise CheckError("crates.io response omitted a valid published checksum")
            try:
                actual_hash = sha256_url(f"https://crates.io/api/v1/crates/whychanged/{version}/download")
            except MissingResource:
                results.append(("crates.io", "published crate download returned 404"))
                actual_hash = None
            if actual_hash is not None:
                results.append(("crates.io", "version and SHA-256 match" if actual_hash == published_hash else "published crate SHA-256 does not match download"))
    except MissingResource:
        results.append(("crates.io", "package metadata returned 404"))

    try:
        brew_version, brew = manifest_version(
            f"https://raw.githubusercontent.com/{OWNER}/homebrew-tap/main/Formula/whychanged.rb",
            r"releases/download/v([0-9]+\.[0-9]+\.[0-9]+)", "Homebrew")
    except MissingResource:
        brew_version, brew = "missing", ""
    brew_errors = []
    if brew_version != version:
        brew_errors.append("formula missing" if brew_version == "missing" else f"version {brew_version}; expected {version}")
    for name in ("whychanged-aarch64-apple-darwin.tar.gz", "whychanged-x86_64-apple-darwin.tar.gz",
                 "whychanged-aarch64-unknown-linux-gnu.tar.gz", "whychanged-x86_64-unknown-linux-gnu.tar.gz"):
        url = release_assets.get(name)
        hash_match = re.search(r'url "([^"]*' + re.escape(name) + r')"\s*\n\s*sha256 "([0-9a-f]{64})"', brew)
        if not url or not hash_match:
            brew_errors.append(f"missing URL or SHA-256 for {name}")
            continue
        if hash_match.group(1) != url:
            brew_errors.append(f"unexpected package URL for {name}")
            continue
        if verified_hashes.get(name) != hash_match.group(2):
            brew_errors.append(f"published SHA-256 does not match {name}")
    results.append(("Homebrew", "; ".join(brew_errors) if brew_errors else "version, URLs, and SHA-256 values match"))

    try:
        scoop = json_get(f"https://api.github.com/repos/{OWNER}/scoop-bucket/contents/bucket/whychanged.json")
    except MissingResource:
        results.append(("Scoop", "manifest returned 404"))
        scoop = None
    if scoop is not None:
        try:
            scoop_data = json.loads(__import__("base64").b64decode(scoop["content"]).decode())
        except (KeyError, ValueError, UnicodeDecodeError, json.JSONDecodeError) as exc:
            raise CheckError("could not parse Scoop manifest") from exc
        scoop_errors = []
        if scoop_data.get("version") != version:
            scoop_errors.append(f"version {scoop_data.get('version')}; expected {version}")
        try:
            scoop_arch = scoop_data["architecture"]["64bit"]
            scoop_url = scoop_arch["url"]
            scoop_hash = scoop_arch["hash"].lower()
        except (KeyError, AttributeError) as exc:
            raise CheckError("Scoop manifest omitted its 64-bit URL or hash") from exc
        expected_zip = release_assets.get("whychanged-x86_64-pc-windows-msvc.zip")
        if scoop_url != expected_zip:
            scoop_errors.append("Scoop URL does not match the current Windows release artifact")
        elif verified_hashes.get("whychanged-x86_64-pc-windows-msvc.zip") != scoop_hash:
            scoop_errors.append("Scoop SHA-256 does not match its downloaded artifact")
        results.append(("Scoop", "; ".join(scoop_errors) if scoop_errors else "version, URL, and SHA-256 match"))

    try:
        site_home, _ = request(SITE)
        if not site_home:
            raise CheckError("website returned an empty homepage")
    except MissingResource:
        results.append(("Website", "homepage returned 404"))
        return results
    try:
        site_data = json_get(f"{SITE}/api/releases")
    except MissingResource:
        results.append(("Website", "latest release endpoint returned 404"))
        return results
    releases = site_data.get("releases")
    if not isinstance(releases, list) or not releases:
        raise CheckError("website release endpoint returned no release data")
    site_tag = releases[0].get("tag")
    site_url = releases[0].get("url")
    if site_tag != f"v{version}" or site_url != f"https://github.com/{OWNER}/{REPO}/releases/tag/v{version}":
        results.append(("Website", f"latest release is {site_tag or 'missing'}; expected v{version}"))
    else:
        results.append(("Website", "homepage and latest stable release endpoint are available"))
    return results


def has_mismatch(results: list[tuple[str, str]], artifact_errors: list[str]) -> bool:
    return bool(artifact_errors or any(
        not (("match" in message or "available" in message) and "does not match" not in message)
        for _, message in results
    ))


def summary(reference: str, published: dt.datetime, results: list[tuple[str, str]], artifact_errors: list[str], errors: list[str], grace: bool) -> str:
    lines = ["## WhyChanged distribution health", "", f"Reference: **v{reference}** (published {published.isoformat()})", "", "| Channel | Result |", "| --- | --- |"]
    for name, message in results:
        good = ("match" in message or "available" in message) and "does not match" not in message
        state = "✅" if good else ("⏳" if grace else "❌")
        lines.append(f"| {name} | {state} {message} |")
    if artifact_errors:
        lines.extend(["", "### GitHub release artifacts"])
        lines.extend(f"- ❌ {e}" for e in artifact_errors)
    if errors:
        lines.extend(["", "### Monitor errors", "Some checks could not be completed; no mismatch issue was created or resolved."])
        lines.extend(f"- {e}" for e in errors)
    elif grace and (artifact_errors or any("expected" in m or "does not match" in m or "missing" in m for _, m in results)):
        lines.extend(["", "Downstream updates are within the 72-hour grace period."])
    return "\n".join(lines) + "\n"


def issue_action(mismatch: bool, persistent: bool) -> str:
    if not mismatch:
        return "close"
    if persistent:
        return "open"
    return "keep"


def reconcile_issue(token: str, mismatch: bool, persistent: bool, body: str):
    api = "https://api.github.com/repos/TigerWorksOSS/whychanged/issues"
    issues = json_get(api + "?state=open&per_page=100", token)
    if not isinstance(issues, list):
        raise CheckError("GitHub issue search returned an unexpected response")
    tracked = [
        x for x in issues
        if x.get("title") == ISSUE_TITLE
        and ISSUE_MARKER in (x.get("body") or "")
        and "pull_request" not in x
    ]
    action = issue_action(mismatch, persistent)
    if action == "open" and not tracked:
        request(api, token, "POST", {"title": ISSUE_TITLE, "body": ISSUE_MARKER + "\n\n" + body})
    elif action == "open" and tracked:
        request(api + f"/{tracked[0]['number']}", token, "PATCH", {"body": ISSUE_MARKER + "\n\n" + body})
    elif action == "close":
        for issue in tracked:
            request(api + f"/{issue['number']}", token, "PATCH", {"state": "closed", "state_reason": "completed"})


def main() -> int:
    token = os.environ.get("GITHUB_TOKEN", "")
    if not token:
        print("GITHUB_TOKEN is required for issue reconciliation", file=sys.stderr)
        return 2
    try:
        version, published, assets = release_reference()
        artifact_errors, verified_hashes = validate_release_artifacts(version, assets)
        results = channel_checks(version, assets, verified_hashes)
        mismatch = has_mismatch(results, artifact_errors)
        grace = dt.datetime.now(dt.timezone.utc) - published < GRACE
        persistent = mismatch and not grace
        report = summary(version, published, results, artifact_errors, [], grace)
        reconcile_issue(token, mismatch, persistent, report)
        print(report)
        summary_path = os.environ.get("GITHUB_STEP_SUMMARY")
        if summary_path:
            with open(summary_path, "a", encoding="utf-8") as f:
                f.write(report)
        return 1 if persistent else 0
    except (CheckError, MissingResource) as exc:
        report = "## WhyChanged distribution health\n\n⚠️ Monitor could not safely complete all checks. No issue was created or resolved.\n\n" + str(exc) + "\n"
        print(report, file=sys.stderr)
        summary_path = os.environ.get("GITHUB_STEP_SUMMARY")
        if summary_path:
            with open(summary_path, "a", encoding="utf-8") as f:
                f.write(report)
        return 2


if __name__ == "__main__":
    sys.exit(main())
