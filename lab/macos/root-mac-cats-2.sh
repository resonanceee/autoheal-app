#!/bin/bash
# Root check of the macOS browser site-permission fix (run once, by the user, from the repo root after `cargo build
# --features autoheal/lab`):   sudo bash lab/macos/root-mac-cats-2.sh
# The engine fix as root on the lab Vivaldi profile (made by lab.sh, owned by the user like a real profile), then
# `autoheal rollback`. The Preferences file must keep its owner, group and mode through both (checked, FAIL otherwise).
# Everything goes through lab/macos/lab.sh (LAB_LOCK, snapshot, restore); its own AUTOHEAL_DATA (never chowned:
# the root engine refuses a data folder another user owns). Results in $OUT.
set -u
[ "$(id -u)" = 0 ] || { echo "run with sudo"; exit 1; }
cd "$(dirname "$0")/../.."
export AH_OWNER=mac-cats-2 LC_ALL=C
U=${SUDO_USER:?run with sudo from your account}
OUT=/Users/$U/.cache/autoheal-lab/mac-cats-2/root-results-2.txt
export AUTOHEAL_DATA=/Users/$U/.cache/autoheal-lab/mac-cats-2/rootdata
AH=./target/debug/autoheal
J() { python3 -c "import json,sys; r=json.load(sys.stdin); print(r.get('status'), r.get('root_cause'), '|', r.get('summary') or r.get('error')); [print('  action', a['fix'], a['status'], a['summary']) for a in r.get('actions', [])]"; }
{
  echo "== $(date -u +%FT%TZ) fix + rollback of site_camera_blocked as root"
  bash lab/macos/lab.sh status
  bash lab/macos/lab.sh snapshot camera || exit 1
  bash lab/macos/lab.sh inject site_camera_blocked || exit 1
  P="/Users/$U/Library/Application Support/Vivaldi/Default/Preferences"
  WANT=$(stat -f '%Su:%Sg %Lp' "$P"); echo "before: $WANT"
  R=$($AH fix --category camera --local --json 2>/dev/null)
  echo "$R" | J
  GOT=$(stat -f '%Su:%Sg %Lp' "$P"); echo "after fix: $GOT"; [ "$GOT" = "$WANT" ] && echo "owner+mode kept: PASS" || echo "owner+mode changed: FAIL"
  grep -q '"setting":2' "$P" && echo "block still there: FAIL" || echo "block removed: PASS"
  RUN=$(echo "$R" | python3 -c "import json,sys; print(json.load(sys.stdin).get('run_id', ''))")
  $AH rollback "$RUN" --local --json 2>/dev/null | J
  GOT=$(stat -f '%Su:%Sg %Lp' "$P"); echo "after rollback: $GOT"; [ "$GOT" = "$WANT" ] && echo "owner+mode kept: PASS" || echo "owner+mode changed: FAIL"
  grep -q '"setting":2' "$P" && echo "block back: PASS" || echo "block not back: FAIL"
  bash lab/macos/lab.sh restore camera
  bash lab/macos/lab.sh status
} 2>&1 | tee "$OUT"
chown "$U" "$OUT"
