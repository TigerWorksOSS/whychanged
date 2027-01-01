#!/usr/bin/env bash
set -euo pipefail
[[ $# == 2 ]] || { echo 'usage: test_macos_keychain_upgrade.sh old candidate' >&2; exit 2; }
old=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
candidate=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")
scratch=$(mktemp -d "${RUNNER_TEMP:-/tmp}/whychanged-upgrade.XXXXXX")
keychain="$scratch/upgrade.keychain-db"
password=$(openssl rand -hex 24)
default=$(security default-keychain -d user | tr -d '"')
list=$(security list-keychains -d user | sed 's/^[[:space:]]*//;s/"//g')
cleanup() {
  security default-keychain -d user -s "$default" >/dev/null 2>&1 || true
  local -a saved=(); while IFS= read -r item; do [[ -n "$item" ]] && saved+=("$item"); done <<< "$list"
  security list-keychains -d user -s "${saved[@]}" >/dev/null 2>&1 || true
  security delete-keychain "$keychain" >/dev/null 2>&1 || true
  rm -rf "$scratch"
}
trap cleanup EXIT
security create-keychain -p "$password" "$keychain" >/dev/null
security unlock-keychain -p "$password" "$keychain"
security default-keychain -d user -s "$keychain"
security list-keychains -d user -s "$keychain"
mkdir -m 700 "$scratch/project" "$scratch/data"
printf '{"name":"synthetic-upgrade-fixture"}\n' > "$scratch/project/package.json"
export WHICHANGED_DATA_DIR="$scratch/data"
cd "$scratch/project"
"$old" init
"$old" run -- /usr/bin/true
test -s "$scratch/data/fingerprint.native"
cp "$scratch/data/fingerprint.native" "$scratch/identity"
count() {
  python3 - "$scratch/data/whychanged.sqlite3" <<'PY'
import sqlite3,sys
c=sqlite3.connect('file:'+sys.argv[1]+'?mode=ro',uri=True)
print(c.execute('select count(*) from executions').fetchone()[0])
PY
}
before=$(count); test "$before" -ge 1
"$candidate" timeline --json > "$scratch/timeline"
python3 - "$scratch/timeline" <<'PY'
import json,sys
assert len(json.load(open(sys.argv[1],encoding='utf-8'))) >= 1
PY
cmp "$scratch/identity" "$scratch/data/fingerprint.native"
# Force a deterministic noninteractive failure without showing an authorization prompt.
security lock-keychain "$keychain"
start=$(python3 -c 'import time; print(time.monotonic_ns())')
set +e
"$candidate" run -- /bin/sh -c 'exit 23' >"$scratch/out" 2>"$scratch/err"
status=$?
set -e
elapsed=$((($(python3 -c 'import time; print(time.monotonic_ns())')-start)/1000000))
test "$status" -eq 23
test "$elapsed" -lt 5000
grep -Eiq 'Keychain access denied|Keychain is locked or requires interaction|credential access denied|requires interaction' "$scratch/err"
if grep -Eiq 'password|secret|[0-9a-f]{64}' "$scratch/err"; then
  echo 'diagnostic sanitization check failed' >&2
  exit 1
fi
cmp "$scratch/identity" "$scratch/data/fingerprint.native"
test "$(count)" -eq "$before"
echo "synthetic upgrade preserved identity/history; denial was bounded (${elapsed}ms) and child status was preserved"
