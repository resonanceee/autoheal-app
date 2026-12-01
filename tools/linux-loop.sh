#!/bin/bash
# Linux engine fault loop (runs on the lab box): per fault, wait for LAB_LOCK to clear -> lab inject ->
# sudo autoheal fix --json -> lab check -> lab restore. One JSON line per fault.
# Internet (default): lab.sh, `fix --category internet --iface <wifi>` (a wifi_password question is answered from
# the lab vault through stdin, never printed); eth_* faults (phase 2) use --iface eno1 and `lab.sh check eth`.
# Other categories (CAT=slow ...): lab/cat-linux.sh, `fix --category $CAT --local` (this build, not the installed
# service), a confirm_* question answered yes in a second run (fix2), `cat-linux.sh check <fault>`.
# Usage: [CAT=slow] tools/linux-loop.sh <fault>...   env: AH (engine binary), LAB (lab script), IFACE, OUT, ROLLBACK=1
set -u
CAT=${CAT:-internet}
AH=${AH:-$HOME/autoheal-dev/bin/autoheal}
IFACE=${IFACE:-wlP1p1s0}
OUT=${OUT:-$HOME/autoheal-dev/out}
LOCK=/var/lib/autoheal-lab/LAB_LOCK
if [ "$CAT" = internet ]; then
  LAB=${LAB:-/var/lib/autoheal-lab/lab.sh} local=()
else
  LAB=${LAB:-/var/lib/autoheal-lab/cat-linux.sh} local=(--local)
  # Lab builds only: cat-linux.sh's disk faults keep 10 GB free, so the engine's "nearly full" bar is raised to match
  # (for the disk faults only: the box's own free space may sit under that bar).
  disk_env=(env "AUTOHEAL_LAB_DISK_MIN_GB=$(sudo -n "$LAB" list | jq -r '.engine_env.AUTOHEAL_LAB_DISK_MIN_GB')")
fi

for f in "$@"; do
  o=$OUT/$f; mkdir -p "$o"
  rm -f "$o/fix2.json"
  for _ in $(seq 360); do [ -e $LOCK ] || break; sleep 10; done
  [ -e $LOCK ] && { jq -cn --arg f "$f" '{fault:$f, skipped:"LAB_LOCK held by someone else"}'; continue; }
  sudo -n "$LAB" inject "$f" > "$o/inject.json"
  if ! jq -e .injected "$o/inject.json" >/dev/null 2>&1; then
    jq -c --arg f "$f" '{fault:$f, inject_error:.error}' "$o/inject.json" 2>/dev/null || echo "{\"fault\":\"$f\",\"inject_error\":\"no output\"}"
    continue
  fi
  if [ "$CAT" = internet ]; then
    ifc=$IFACE ck=""; [[ $f == eth_* ]] && { ifc=eno1 ck=eth; }
    args=(fix --category internet --json --iface "$ifc")
  else
    ck=$f args=(fix --category "$CAT" --json --local)
  fi
  env=(); [[ $f == *_full ]] && env=("${disk_env[@]}")
  t=$(date +%s)
  sudo -n "${env[@]}" "$AH" "${args[@]}" > "$o/fix.json" 2> "$o/fix.err"
  secs=$(( $(date +%s) - t ))
  fix2='null'
  if jq -e '.needs_user.kind == "wifi_password"' "$o/fix.json" >/dev/null 2>&1; then
    ssid=$(jq -r .needs_user.ssid "$o/fix.json")
    # Only the snapshot network's own key, and only for that network. Straight from the vault into stdin.
    key_file=$(sudo -n sh -c 'grep -l -x "ssid=$1" /var/lib/autoheal-lab/vault/nm-connections/*' _ "$ssid" 2>/dev/null | head -1)
    if [ -n "$key_file" ]; then
      sudo -n sed -n 's/^psk=//p' "$key_file" | sudo -n "$AH" "${args[@]}" --answer wifi_password=- > "$o/fix2.json" 2> "$o/fix2.err"
    fi
  elif kind=$(jq -er '.needs_user.kind | select(startswith("confirm_"))' "$o/fix.json" 2>/dev/null); then
    sudo -n "${env[@]}" "$AH" "${args[@]}" --answer "$kind=yes" > "$o/fix2.json" 2> "$o/fix2.err"
  fi
  [ -f "$o/fix2.json" ] && fix2=$(jq -c '{status, root_cause, summary, actions:[.actions[]|"\(.fix):\(.status)"]}' "$o/fix2.json" 2>/dev/null || echo null)
  sudo -n "$LAB" check $ck > "$o/check.json"
  rb='null'
  # ROLLBACK=1: the journal undo must put the fault back (lab check broken again) before the lab restores.
  # The run that fixed it: the second one when a confirm_* question was answered.
  r=$o/fix.json; [ -f "$o/fix2.json" ] && r=$o/fix2.json
  # Any applied change counts (the run may still end with the user over a later cause, e.g. no mouse at all).
  if [ "${ROLLBACK:-}" = 1 ] && jq -e '[.actions[]? | select(.status == "applied")] | length > 0' "$r" >/dev/null 2>&1; then
    sudo -n "$AH" rollback "$(jq -r .run_id "$r")" --json "${local[@]}" > "$o/rollback.json" 2>&1; sleep 3
    rb=$(sudo -n "$LAB" check $ck | jq -c --slurpfile r "$o/rollback.json" '{status:$r[0].status, broken_again:(.healthy|not)}' 2>/dev/null || echo null)
  fi
  sudo -n "$LAB" restore > "$o/restore.json"
  for j in inject fix check restore; do jq -e . "$o/$j.json" >/dev/null 2>&1 || { mv "$o/$j.json" "$o/$j.raw"; echo '{}' > "$o/$j.json"; }; done
  jq -cn --arg f "$f" --argjson secs "$secs" --argjson fix2 "$fix2" --argjson rb "$rb" \
    --slurpfile inj "$o/inject.json" --slurpfile fix "$o/fix.json" --slurpfile chk "$o/check.json" --slurpfile rs "$o/restore.json" \
    '{fault:$f, broken_after_inject:$inj[0].broken,
      fix:($fix[0] // {} | {status, root_cause, summary, actions:[(.actions // [])[]|"\(.fix):\(.status)"], needs_user, secs:$secs}),
      fix2:$fix2, check_healthy:$chk[0].healthy, rollback:$rb, restored:$rs[0].restored, restore_actions:$rs[0].actions}'
done
