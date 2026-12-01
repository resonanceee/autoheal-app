#!/bin/bash
# macOS lab loop. Per fault: snapshot -> inject -> engine diagnose + quick check -> engine fix (a confirm_* question
# answered yes in a second run) -> check -> rollback of the fix's journal -> check -> restore (+ diff) .
# The engine's fix needs root, so the user runs it once:   sudo bash lab/macos/root-batch.sh [fault...]
# Without root it does the diagnose half only. One JSON line per fault in
# ~/Library/Application Support/autoheal-lab/results/<root|user>-<UTC time>.jsonl; a summary on stdout.
# The engine's data (journal, reports) goes to the lab dir (AUTOHEAL_DATA), never /Library.
set -u
export LC_ALL=C PATH=/usr/bin:/bin:/usr/sbin:/sbin
D=$(cd "$(dirname "$0")" && pwd)
LAB="$D/lab.sh"
AH=${AH:-$D/../../target/debug/autoheal}
export AH_OWNER=${AH_OWNER:-mac-lab}
# print_job_stuck last: its inject waits ~10.5 minutes for the job to age.
FAULTS=${*:-speaker_muted speaker_volume_zero mic_muted mic_volume_zero cpu_hog memory_hog disk_full low_power_mode printer_paused printer_rejecting print_job_stuck}
# clean_temp_files deletes every cache/temp file older than a week (the user's real ones too): diagnose only here.
NO_FIX=" disk_full "
[ -x "$AH" ] || { echo "no engine at $AH: cargo build -p autoheal --features autoheal/lab" >&2; exit 1; }
ROOT=false; [ "$(id -u)" = 0 ] && ROOT=true
# On battery this Mac's own Low Power Mode (battery only) is on, and every slow fix run would act on it.
pmset -g ps | head -1 | grep -q "'AC Power'" || { echo "plug the charger in first" >&2; exit 1; }
# clear_stuck_jobs cancels every stuck document, on every printer: only run when the user has none queued.
[ -z "$(lpstat -o 2>/dev/null)" ] || { echo "documents are waiting in a print queue: print or cancel them first" >&2; exit 1; }
LAB_DIR=$(bash "$LAB" status | jq -r .lab_dir)
DATA="$LAB_DIR/engine-data"; $ROOT || DATA="$LAB_DIR/engine-data-user"
OUT="$LAB_DIR/results/$($ROOT && echo root || echo user)-$(date -u +%Y%m%dT%H%M%SZ).jsonl"
mkdir -p "$DATA" "${OUT%/*}"
# The engine refuses a data folder root doesn't own; older lab.sh copies chown the whole lab dir to the user.
$ROOT && chown -R root:wheel "$DATA"

ms() { perl -MTime::HiRes=time -e 'printf "%d\n", time*1000'; }
# The engine with the lab knobs the inject left in state/engine.env.
engine() { env $(cat "$LAB_DIR/state/engine.env" 2>/dev/null) AUTOHEAL_DATA="$DATA" "$AH" "$@" 2>/dev/null; }
summary() { jq -c '{status, root_cause, actions: [.actions[]? | "\(.fix):\(.status)"], needs_user: .needs_user.kind, error}' 2>/dev/null <<<"$1" || echo null; }
json_or_null() { jq -e . >/dev/null 2>&1 <<<"$1" && echo "$1" || echo null; }

wait_lock() {
  local i; for i in $(seq 180); do [ -z "$(bash "$LAB" status | jq -r .fault)" ] && return 0; sleep 10; done; return 1
}

run_fault() {
  local f=$1 c inj diag dms q qms fix fix2="" fms after="" rb="" rbc="" rest
  c=$(bash "$LAB" list | jq -r --arg f "$f" '.[] | select(.fault == $f) | .category')
  [ -n "$c" ] || { jq -cn --arg f "$f" '{fault:$f, error:"unknown fault"}'; return; }
  wait_lock || { jq -cn --arg f "$f" '{fault:$f, error:"LAB_LOCK held for 30 minutes"}'; return; }
  bash "$LAB" snapshot "$c" >/dev/null || { jq -cn --arg f "$f" '{fault:$f, error:"snapshot failed"}'; return; }
  inj=$(bash "$LAB" inject "$f")
  if ! jq -e .injected <<<"$inj" >/dev/null 2>&1; then
    jq -cn --arg f "$f" --arg c "$c" --argjson i "$(json_or_null "$inj")" '{fault:$f, category:$c, injected:false, inject:$i}'; return
  fi
  local t=$(ms); diag=$(engine diagnose --category "$c" --local --json); dms=$(( $(ms) - t ))
  t=$(ms); q=$(engine quick-check --category "$c"); qms=$(( $(ms) - t ))
  if $ROOT && [[ $NO_FIX != *" $f "* ]]; then
    t=$(ms); fix=$(engine fix --category "$c" --local --json)
    local kind; kind=$(jq -r '.needs_user.kind // ""' <<<"$fix" 2>/dev/null)
    [[ $kind == confirm_* ]] && fix2=$(engine fix --category "$c" --local --json --answer "$kind=yes")
    fms=$(( $(ms) - t ))
    after=$(bash "$LAB" check "$c")
    # Both runs' journals, newest first (the asking run may have changed something too).
    local id r; for r in "$fix2" "$fix"; do
      id=$(jq -r '.run_id // ""' <<<"$r" 2>/dev/null)
      [ -n "$id" ] && rb="$rb$(engine rollback "$id" --local --json | jq -c '.status // .' 2>/dev/null) "
    done
    [ -n "$rb" ] && rbc=$(bash "$LAB" check "$c")
  fi
  rest=$(bash "$LAB" restore "$c")
  jq -cn --arg f "$f" --arg c "$c" --argjson inj "$inj" --argjson d "$(summary "$diag")" --argjson dms "$dms" \
    --argjson q "$(json_or_null "$q")" --argjson qms "$qms" \
    --argjson fx "$( [ -n "${fix:-}" ] && summary "$fix" || echo null)" --argjson fx2 "$( [ -n "$fix2" ] && summary "$fix2" || echo null)" \
    --argjson fms "${fms:-null}" --argjson after "$(json_or_null "$after")" --arg rb "$rb" \
    --argjson rbc "$(json_or_null "$rbc")" --argjson rest "$rest" \
    '{fault:$f, category:$c, broken:$inj.broken, diagnose:$d, diagnose_ms:$dms, quick:$q, quick_ms:$qms,
      fix:$fx, fix_answered:$fx2, fix_ms:$fms, healthy_after_fix:(if $after == null then null else $after.healthy end), rollback:$rb,
      broken_after_rollback:(if $rbc == null then null else ($rbc.healthy | not) end),
      restored:$rest.restored, diff:$rest.diff, inject_check:$inj.check, after_fix_check:$after}'
}

for f in $FAULTS; do run_fault "$f" | tee -a "$OUT" | jq -c '{fault, broken, diag: .diagnose.root_cause, fix: .fix.status, fix2: .fix_answered.status, healthy_after_fix, rollback, broken_after_rollback, restored, error, injected}'; done
$ROOT && chown -R "${SUDO_USER:-$(stat -f%Su /dev/console)}" "$OUT" "$LAB_DIR/results"
echo "results: $OUT"
bash "$LAB" status
