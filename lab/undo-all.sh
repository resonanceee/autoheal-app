#!/bin/bash
# Reverts every change logged in /var/lib/autoheal-lab/CHANGES.md, newest first. Safe to run twice.
# Log line format: "- <UTC time> | <who> | <what> | undo: <command>"; a trailing " | everything"
# marks base setup (sudoers, rustup, the lab dir itself) that is reverted only with --everything.
# Run as root: sudo bash /var/lib/autoheal-lab/undo-all.sh [--everything]
set -u
log=/var/lib/autoheal-lab/CHANGES.md
[ "$(id -u)" = 0 ] || { echo "run with sudo" >&2; exit 1; }
[ -f "$log" ] || { echo "nothing logged"; exit 0; }
all=0; [ "${1:-}" = --everything ] && all=1
# Read the whole log first: an --everything run deletes it.
mapfile -t lines < <(grep -E '^- .*\| undo: ' "$log" | tac)
for l in "${lines[@]}"; do
  cmd=${l#*| undo: }
  if [[ $cmd == *' | everything' ]]; then
    [ $all = 1 ] || { echo "kept (needs --everything): ${l%%| undo: *}"; continue; }
    cmd=${cmd% | everything}
  fi
  echo "undo: $cmd"
  bash -c "$cmd" || echo "  (exit $?, continuing)"
done
