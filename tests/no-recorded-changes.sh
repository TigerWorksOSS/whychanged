#!/bin/sh
set -eu

wc_bin="${1:?Pass the absolute path to a built whychanged binary}"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export WHICHANGED_KEY_BACKEND=file
export WHICHANGED_DATA_DIR="$scratch/data"
unset WHICHANGED_RUNTIMES
export LANG=C
mkdir "$scratch/project"
cd "$scratch/project"
"$wc_bin" init >/dev/null

export WC_FIXTURE_STATE="$scratch/external-state"
probe="$scratch/probe"
cat >"$probe" <<'PROBE'
#!/bin/sh
test ! -e "$WC_FIXTURE_STATE"
PROBE
chmod +x "$probe"

fail_probe() {
    status=0
    "$wc_bin" run -- "$probe" >"$scratch/failure" 2>"$scratch/stderr" || status=$?
    test "$status" -eq 1
}

message='No recorded changes were found between these runs. Untracked inputs or external factors may still have changed.'
"$wc_bin" run -- "$probe" >/dev/null
touch "$WC_FIXTURE_STATE"
fail_probe
"$wc_bin" diff >"$scratch/diff"
"$wc_bin" diff --json >"$scratch/diff.json"
grep -Fx "$message" "$scratch/failure"
grep -Fx "$message" "$scratch/diff"

set -- $(python3 - "$scratch/diff.json" <<'PYTHON'
import json
import sys

with open(sys.argv[1]) as report_file:
    report = json.load(report_file)
assert report["comparison"] == {
    "outcome": "no_recorded_changes",
    "input_coverage": "recorded_inputs_only",
}
assert report["changes"] == []
print(report["baseline"]["execution"]["id"], report["latest"]["execution"]["id"])
PYTHON
)
test "$#" -eq 2
"$wc_bin" compare "$1" "$2" >"$scratch/compare"
grep -Fx "$message" "$scratch/compare"
"$wc_bin" compare "$1" "$2" --json >"$scratch/compare.json"
python3 - "$scratch" <<'PYTHON'
import json
import sys
from pathlib import Path

scratch = Path(sys.argv[1])
diff = json.loads((scratch / "diff.json").read_text())
compare = json.loads((scratch / "compare.json").read_text())
assert compare["comparison"] == diff["comparison"]
assert compare["changes"] == diff["changes"]
assert compare["before"] == diff["baseline"]
assert compare["after"] == diff["latest"]
PYTHON

export LANG=POSIX
fail_probe
"$wc_bin" diff >"$scratch/changed"
"$wc_bin" diff --json >"$scratch/changed.json"
grep -F 'LANG' "$scratch/failure" "$scratch/changed"
if grep -Fq "$message" "$scratch/failure" "$scratch/changed"; then exit 1; fi

export WHICHANGED_DATA_DIR="$scratch/fresh-data"
fail_probe
"$wc_bin" diff >"$scratch/missing"
"$wc_bin" diff --json >"$scratch/missing.json"
grep -F 'no successful baseline' "$scratch/stderr"
grep -F 'No successful baseline' "$scratch/missing"
if grep -Fq "$message" "$scratch/failure" "$scratch/missing"; then exit 1; fi

python3 - "$scratch" <<'PYTHON'
import json
import sys
from pathlib import Path

scratch = Path(sys.argv[1])
changed = json.loads((scratch / "changed.json").read_text())
assert changed["comparison"]["outcome"] == "recorded_changes"
assert [(change["category"], change["item"]) for change in changed["changes"]] == [
    ("environment", "LANG"),
]
missing = json.loads((scratch / "missing.json").read_text())
assert missing["comparison"] is None
assert missing["baseline"] is None
assert missing["latest"] is not None
assert missing["changes"] == []
PYTHON
