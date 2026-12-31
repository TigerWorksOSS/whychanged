#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/whychanged-cargo-lifecycle.XXXXXX")
trap 'rm -rf "$tmp"' EXIT

candidate=$(python3 - "$repo_root/Cargo.toml" <<'PY'
import pathlib, re, sys
match = re.search(r'(?ms)^\[package\]\s.*?^version = "([^"]+)"', pathlib.Path(sys.argv[1]).read_text())
if not match: raise SystemExit("Could not read candidate package version")
print(match.group(1))
PY
)
previous=$(python3 - "$candidate" <<'PY'
import json, re, sys, urllib.request

def key(value):
    match = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)", value)
    return tuple(map(int, match.groups())) if match else None

candidate = key(sys.argv[1])
if candidate is None:
    raise SystemExit(f"Unsupported candidate version: {sys.argv[1]}")
request = urllib.request.Request(
    "https://crates.io/api/v1/crates/whychanged",
    headers={"User-Agent": "WhyChanged-Cargo-lifecycle-test/1.0"},
)
with urllib.request.urlopen(request, timeout=20) as response:
    versions = json.load(response)["versions"]
older = [key(item["num"]) for item in versions if not item["yanked"] and key(item["num"]) and key(item["num"]) < candidate]
if not older:
    raise SystemExit(f"No older published WhyChanged version exists before {sys.argv[1]}")
print(".".join(map(str, max(older))))
PY
)

export CARGO_HOME="$tmp/cargo-home"
export CARGO_TARGET_DIR="$tmp/target"
export CARGO_INCREMENTAL=0

fresh_root="$tmp/fresh-install"
cargo install --locked --root "$fresh_root" --path "$repo_root"
fresh_bin="$fresh_root/bin/whychanged"
test "$("$fresh_bin" --version)" = "whychanged $candidate"
"$fresh_bin" --help >/dev/null
echo "Fresh candidate install verified: whychanged $candidate"

upgrade_root="$tmp/upgrade-install"
cargo install --locked --root "$upgrade_root" --version "$previous" whychanged
upgrade_bin="$upgrade_root/bin/whychanged"
test "$("$upgrade_bin" --version)" = "whychanged $previous"

data="$tmp/user-data"
project="$tmp/project"
mkdir -p "$data" "$project"
export WHICHANGED_DATA_DIR="$data"
export WHICHANGED_KEY_BACKEND=file
printf '{"language":"th","theme":"nord","beta_accepted":true}\n' > "$data/tui-preferences.json"
(
  cd "$project"
  "$upgrade_bin" init
  "$upgrade_bin" run -- sh -c 'printf cargo-upgrade-fixture'
  "$upgrade_bin" update disable
  "$upgrade_bin" timeline --json > "$tmp/timeline-before.json"
)
python3 - "$tmp/timeline-before.json" <<'PY'
import json, sys
rows = json.load(open(sys.argv[1]))
assert rows and any(row["execution"]["snapshot"]["state"] is not None for row in rows), "history or snapshot fixture missing"
PY

cargo install --locked --root "$upgrade_root" --path "$repo_root" --force
test "$("$upgrade_bin" --version)" = "whychanged $candidate"
"$upgrade_bin" --help >/dev/null
test "$("$upgrade_bin" update status)" = "Automatic update checks are disabled."
test "$(cat "$data/tui-preferences.json")" = '{"language":"th","theme":"nord","beta_accepted":true}'
(
  cd "$project"
  "$upgrade_bin" timeline --json > "$tmp/timeline-after.json"
)
python3 - "$tmp/timeline-before.json" "$tmp/timeline-after.json" <<'PY'
import json, sys
before, after = (json.load(open(path)) for path in sys.argv[1:])
assert len(before) == len(after), "execution history changed during Cargo upgrade"
for old_row, new_row in zip(before, after):
    old_record = old_row["execution"]["execution"]
    new_record = new_row["execution"]["execution"]
    assert all(new_record.get(key) == value for key, value in old_record.items()), "an existing execution field changed during Cargo upgrade"
    assert old_row["execution"]["snapshot"]["state"] == new_row["execution"]["snapshot"]["state"], "snapshot changed during Cargo upgrade"
PY
echo "Cargo upgrade verified: $previous -> $candidate; history, snapshots, language, theme, and update preference preserved"
