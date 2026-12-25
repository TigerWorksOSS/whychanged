#!/bin/sh
# Capture the verified demo in a PTY, then render its real output with typing animation.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/whychanged-recording.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
export PATH="$root/target/release:$PATH"
script -q "$tmp/session.txt" "$root/scripts/demo.sh"
swift "$root/scripts/render_terminal_demo.swift" "$tmp/session.txt" "$root/assets/terminal-demo.gif"
