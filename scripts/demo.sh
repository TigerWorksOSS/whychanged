#!/bin/sh
# Run with an installed whychanged binary from any directory.
set -eu

demo=$(mktemp -d "${TMPDIR:-/tmp}/whychanged-demo.XXXXXX")
trap 'rm -rf "$demo"' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
export WHICHANGED_DATA_DIR="$demo/data"
export WHICHANGED_KEY_BACKEND=file
mkdir "$demo/project"
cd "$demo/project"

# The program initializes the actual temporary project. Show a stable path
# in the transcript so recordings stay independent of the capture machine.
initialized=$(whychanged init)
printf '%s\n' "$initialized" | awk -v project="$(pwd -P)" '
    {
        start = index($0, project)
        if (start) $0 = substr($0, 1, start - 1) "./demo-project" substr($0, start + length(project))
        print
    }
'
printf '22\n' > .node-version
printf '\n$ whychanged run -- sh -c "grep -qx 22 .node-version && echo check-passed"\n'
whychanged run -- sh -c 'grep -qx 22 .node-version && echo check-passed'
printf '%s\n' "$ printf '24\\n' > .node-version"
printf '24\n' > .node-version
printf '\n$ whychanged run -- sh -c "grep -qx 22 .node-version && echo check-passed"\n'
if whychanged run -- sh -c 'grep -qx 22 .node-version && echo check-passed'; then
  echo 'Expected the tracked command to fail.' >&2
  exit 1
else
  status=$?
  [ "$status" -eq 1 ] || exit "$status"
fi
printf '\n$ whychanged diff\n'
whychanged diff
