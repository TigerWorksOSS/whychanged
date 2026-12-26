#!/bin/sh
# Capture the verified demo in a PTY, then render its real output with typing animation.
set -eu
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/whychanged-recording.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
binary=$(command -v "$root/target/release/whychanged" || command -v whychanged)
binary=$(CDPATH= cd -- "$(dirname -- "$binary")" && pwd)/$(basename -- "$binary")
mkdir "$tmp/bin" "$tmp/home"
ln -s "$binary" "$tmp/bin/whychanged"
env -i PATH="$tmp/bin:/usr/bin:/bin" HOME="$tmp/home" USER=demo LOGNAME=demo \
    LANG=C TZ=UTC NO_COLOR=1 script -q "$tmp/session.txt" "$root/scripts/demo.sh"
swift "$root/scripts/render_terminal_demo.swift" "$tmp/session.txt" \
    "$root/assets/terminal-demo.gif" "$root/assets/terminal-demo-preview.png"
