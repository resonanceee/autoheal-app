#!/bin/bash
# Autoheal macOS fault lab. Runs on the user's own daily Mac: no network change ever, every fault restored and
# diffed against a snapshot. Faults live in lab/macos/cat-<category>.sh, sourced here. JSON on stdout.
# Usage: lab.sh snapshot [<category>] | inject <fault> | restore [<category>] | check [<category>] | status | list | undo-all
#
# Category file contract (cat-<category>.sh sources catlib.sh, then defines functions only; the LAB test in
# crates/core/src/macos/categories.rs enforces the shape):
#   faults_<category>() {  one `printf 'fault_id\tdescription\n'` line per fault, in the order of the inject_ functions
#   inject_<fault>() {     makes the fault, saving what its restore needs under $LAB_STATE/; non-zero exit = not
#                          injected (lab.sh then runs the category's restores); errors on stderr
#   restore_<fault>() {    puts back what inject_<fault> saved, whatever the engine did meanwhile; idempotent: a no-op
#                          without its state file; prints one line per action taken
#   check_<category>() {   prints ONE JSON object {"healthy": true|false, ...details}; read-only
#   snapshot_<category>    optional: the category's restorable state as stable text (no timings or load figures);
#                          `snapshot` saves it, `restore` diffs against it
#   "# needs-root" on the line directly above "inject_<fault>()": lab.sh refuses that inject unless run as root
#   log_change "<what>" "<undo command>"  for changes besides the fault state (e.g. a lab printer queue); `undo-all`
#                          replays every undo command, newest first, so they must be idempotent too
#   helpers: catlib.sh (as_user, save_once/saved/has_saved/forget, user_default/restore_default), out (jq -cn),
#   $LAB_USER $LAB_UID $LAB_HOME $LAB_DIR $LAB_STATE $LAB_BIN (compiled helpers)
# Lab dir: ~/Library/Application Support/autoheal-lab (LAB_LOCK, state/, CHANGES.md, results/). The lock holds the
# fault, UTC time, owner (AH_OWNER, default: the git branch) and category; inject refuses while it exists.
# Dead-man: inject arms a restore after AH_DEADMAN_MIN minutes (default 20): a user LaunchAgent
# (~/Library/LaunchAgents/com.autoheal.lab.deadman.plist, gui/<uid> domain), or as root a background process.
set -u
export LC_ALL=C PATH=/usr/bin:/bin:/usr/sbin:/sbin

SRC=$(cd "$(dirname "$0")" && pwd)
if [ "$(id -u)" = 0 ]; then
  LAB_USER=${SUDO_USER:-$(stat -f%Su /dev/console)}
  LAB_HOME=$(dscl . -read "/Users/$LAB_USER" NFSHomeDirectory | awk '{print $2}')
else
  LAB_USER=$(id -un) LAB_HOME=$HOME
fi
LAB_UID=$(id -u "$LAB_USER")
LAB_DIR="$LAB_HOME/Library/Application Support/autoheal-lab"
LAB_STATE="$LAB_DIR/state" LOCK="$LAB_DIR/LAB_LOCK" CHANGES="$LAB_DIR/CHANGES.md" LAB_BIN="$LAB_DIR/bin"
OWNER=${AH_OWNER:-$(git -C "$SRC" rev-parse --abbrev-ref HEAD 2>/dev/null || echo lab)}
OWNER=${OWNER//[^A-Za-z0-9._-]/_}
DM_LABEL=com.autoheal.lab.deadman DM_PLIST="$LAB_HOME/Library/LaunchAgents/com.autoheal.lab.deadman.plist"
DM_MIN=${AH_DEADMAN_MIN:-20}
mkdir -p "$LAB_STATE/snapshot" "$LAB_BIN" "$LAB_DIR/results"
# Files root writes here stay the user's, except engine-data/: the engine (AUTOHEAL_DATA there in lab runs, never
# /Library) refuses a data folder root doesn't own.
[ "$(id -u)" = 0 ] && trap 'find "$LAB_DIR" -path "$LAB_DIR/engine-data" -prune -o -exec chown "$LAB_USER" {} + 2>/dev/null' EXIT

out() { jq -cn "$@"; }
is_root() { [ "$(id -u)" = 0 ]; }
now() { date -u +%FT%TZ; }
log_change() { printf -- '- %s | %s | %s | undo: %s\n' "$(now)" "$OWNER" "$1" "$2" >> "$CHANGES"; }

for f in "$SRC"/cat-*.sh; do . "$f"; done
CATS=$(for f in "$SRC"/cat-*.sh; do f=${f##*/cat-}; echo "${f%.sh}"; done)
defined() { declare -F "$1" >/dev/null; }
faults_of() { defined "faults_$1" && "faults_$1" | cut -f1; }
cat_of() { local c; for c in $CATS; do faults_of "$c" | grep -qx "$1" && { echo "$c"; return; }; done; }
needs_root() { grep -B1 -E "^inject_$1 ?\(\)" "$SRC/cat-$2.sh" | head -1 | grep -q '^# needs-root'; }
lockline() { sed -n "${1}p" "$LOCK" 2>/dev/null; }

# --- dead-man switch -------------------------------------------------------------------------------------------
# The restore runs from a copy of the scripts (bin/<owner>/), so a branch switch or a removed worktree can't break it.
copy_scripts() {
  local d="$LAB_BIN/$OWNER"; mkdir -p "$d" && cp "$SRC"/*.sh "$SRC"/*.swift "$d"/ && echo "$d"
}
arm() {
  local d deadline=$(( $(date +%s) + DM_MIN * 60 )); d=$(copy_scripts) || return 1
  disarm
  if is_root; then
    AH_OWNER=$OWNER nohup /bin/bash "$d/lab.sh" deadman "$deadline" >> "$LAB_DIR/deadman.log" 2>&1 &
    echo $! > "$LAB_STATE/deadman.pid"
  else
    mkdir -p "${DM_PLIST%/*}"
    cat > "$DM_PLIST" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>$DM_LABEL</string>
  <key>ProgramArguments</key><array><string>/bin/bash</string><string>$d/lab.sh</string><string>deadman</string><string>$deadline</string></array>
  <key>EnvironmentVariables</key><dict><key>HOME</key><string>$LAB_HOME</string><key>AH_OWNER</key><string>$OWNER</string></dict>
  <key>RunAtLoad</key><true/>
  <key>StandardOutPath</key><string>$LAB_DIR/deadman.log</string>
  <key>StandardErrorPath</key><string>$LAB_DIR/deadman.log</string>
</dict></plist>
EOF
    launchctl bootstrap "gui/$LAB_UID" "$DM_PLIST" || { rm -f "$DM_PLIST"; return 1; }
    log_change "dead-man LaunchAgent $DM_LABEL" "launchctl bootout gui/$LAB_UID/$DM_LABEL 2>/dev/null; rm -f '$DM_PLIST'"
  fi
}
disarm() {
  local p; p=$(cat "$LAB_STATE/deadman.pid" 2>/dev/null)
  [ -n "$p" ] && ps -p "$p" -o command= 2>/dev/null | grep -q 'lab.sh deadman' && kill "$p" 2>/dev/null
  rm -f "$LAB_STATE/deadman.pid"
  # A fired dead-man must not boot itself out mid-restore: it only removes its plist and exits.
  [ -n "${AH_DEADMAN_FIRED:-}" ] || launchctl bootout "gui/$LAB_UID/$DM_LABEL" 2>/dev/null
  rm -f "$DM_PLIST"
}
deadman() {   # deadline in epoch seconds; wall-clock polling, so time asleep counts
  while [ "$(date +%s)" -lt "$1" ]; do sleep 15; done
  [ -e "$LOCK" ] || { rm -f "$DM_PLIST"; return 0; }
  echo "$(now) dead-man restore of $(lockline 1)"
  AH_DEADMAN_FIRED=1 restore ""
  rm -f "$DM_PLIST"
}

# --- snapshot / check ------------------------------------------------------------------------------------------
check_cat() { local c; c=$("check_$1" 2>/dev/null); jq -e 'type=="object" and has("healthy")' <<<"$c" >/dev/null 2>&1 && echo "$c" || out --arg c "$1" '{healthy:false, error:"check_\($c) printed no JSON"}'; }
snapshot() {
  [ -e "$LOCK" ] && { out --arg l "$(lockline 1)" --arg o "$(lockline 3)" '{snapshot:false, error:"LAB_LOCK held: \($l) by \($o)"}'; return 1; }
  local c cats=${1:-$CATS} res='{}'
  for c in $cats; do
    defined "check_$c" || { out --arg c "$c" '{snapshot:false, error:"unknown category \($c)"}'; return 1; }
    if defined "snapshot_$c"; then "snapshot_$c" > "$LAB_STATE/snapshot/$c.txt" || return 1; fi
    now > "$LAB_STATE/snapshot/$c.taken"
    res=$(jq -c --arg c "$c" --argjson k "$(check_cat "$c")" '.[$c]=$k' <<<"$res")
  done
  out --argjson r "$res" '{snapshot:true, check:$r}'
}
diff_cat() { defined "snapshot_$1" && [ -f "$LAB_STATE/snapshot/$1.txt" ] && diff "$LAB_STATE/snapshot/$1.txt" <("snapshot_$1"); }

# --- inject ----------------------------------------------------------------------------------------------------
inject() {
  local f=$1 c; c=$(cat_of "$f")
  [ -n "$c" ] || { out --arg f "$f" '{injected:false, error:"unknown fault \($f)"}'; return 1; }
  [ -f "$LAB_STATE/snapshot/$c.taken" ] || { out --arg f "$f" --arg c "$c" '{fault:$f, injected:false, error:"no snapshot of \($c): run snapshot \($c)"}'; return 1; }
  if needs_root "$f" "$c" && ! is_root; then
    out --arg f "$f" '{fault:$f, injected:false, error:"needs root: lab/macos/root-batch.sh or the lab daemon"}'; return 1
  fi
  if ! ( set -C; printf '%s\n%s\n%s\n%s\n' "$f" "$(now)" "$OWNER" "$c" > "$LOCK" ) 2>/dev/null; then
    out --arg f "$f" --arg l "$(lockline 1)" --arg o "$(lockline 3)" --arg s "$(lockline 2)" '{fault:$f, injected:false, error:"LAB_LOCK held: \($l) by \($o) since \($s)"}'; return 1
  fi
  arm || { rm -f "$LOCK"; out --arg f "$f" '{fault:$f, injected:false, error:"could not arm the dead-man switch"}'; return 1; }
  log_change "inject $f" "bash '$LAB_BIN/$OWNER/lab.sh' restore $c"
  local err; err=$("inject_$f" 2>&1 >/dev/null)
  if [ $? != 0 ]; then
    local r; r=$(restore "$c")
    out --arg f "$f" --arg e "$err" --argjson r "$r" '{fault:$f, injected:false, error:$e, restore:$r}'; return 1
  fi
  sleep "${AH_SETTLE:-2}"
  local k; k=$(check_cat "$c")
  out --arg f "$f" --arg c "$c" --argjson k "$k" --arg d "${DM_MIN}min" '{fault:$f, category:$c, injected:true, broken:($k.healthy|not), deadman:$d, check:$k}'
}

# --- restore (idempotent; reaches the snapshot even after a failed engine run) ------------------------------------
restore() {
  local cats=${1:-} c f locked; locked=$(lockline 4)
  [ -n "$cats" ] || cats=${locked:-$CATS}
  local acts=() line
  for c in $cats; do
    defined "check_$c" || { out --arg c "$c" '{restored:false, error:"unknown category \($c)"}'; return 1; }
    for f in $(faults_of "$c"); do
      defined "restore_$f" || continue
      while IFS= read -r line; do [ -n "$line" ] && acts+=("$f: $line"); done < <("restore_$f" 2>&1)
    done
  done
  local ok i diffs checks
  for i in $(seq "${AH_RESTORE_WAIT:-20}"); do
    ok=true diffs='{}' checks='{}'
    for c in $cats; do
      local k d; k=$(check_cat "$c"); d=$(diff_cat "$c")
      jq -e .healthy <<<"$k" >/dev/null || ok=false
      [ -n "$d" ] && { ok=false; diffs=$(jq -c --arg c "$c" --arg d "$d" '.[$c]=$d' <<<"$diffs"); }
      checks=$(jq -c --arg c "$c" --argjson k "$k" '.[$c]=$k' <<<"$checks")
    done
    [ $ok = true ] && break; sleep 1
  done
  if [ $ok = true ] && { [ -z "$locked" ] || [[ " $(echo $cats) " == *" $locked "* ]]; }; then
    rm -f "$LOCK"; disarm
  fi
  out --argjson ok $ok --argjson d "$diffs" --argjson k "$checks" --args '{restored:$ok, actions:$ARGS.positional, diff:$d, check:$k}' "${acts[@]+"${acts[@]}"}"
  [ $ok = true ]
}

status() {
  local dm=off; launchctl print "gui/$LAB_UID/$DM_LABEL" >/dev/null 2>&1 && [ -f "$DM_PLIST" ] && dm=launchagent
  [ -f "$LAB_STATE/deadman.pid" ] && dm="root pid $(cat "$LAB_STATE/deadman.pid")"
  local snaps='{}' c; for c in $CATS; do snaps=$(jq -c --arg c "$c" --arg t "$(cat "$LAB_STATE/snapshot/$c.taken" 2>/dev/null)" '.[$c]=$t' <<<"$snaps"); done
  out --arg f "$(lockline 1)" --arg s "$(lockline 2)" --arg o "$(lockline 3)" --arg c "$(lockline 4)" --arg dm "$dm" --arg dir "$LAB_DIR" --argjson sn "$snaps" \
    '{fault:$f, since:$s, owner:$o, category:$c, deadman:$dm, lab_dir:$dir, snapshots:$sn}'
}

list() {
  local c f d
  for c in $CATS; do
    defined "faults_$c" || continue
    "faults_$c" | while IFS=$'\t' read -r f d; do
      out --arg f "$f" --arg c "$c" --arg d "$d" --argjson r "$(needs_root "$f" "$c" && echo true || echo false)" '{fault:$f, category:$c, description:$d, needs_root:$r}'
    done
  done | jq -cs .
}

# Replays every logged undo, newest first. Safe to run twice.
undo_all() {
  [ -f "$CHANGES" ] || { echo "nothing logged"; return 0; }
  local l cmd
  grep -E '^- .*\| undo: ' "$CHANGES" | tail -r | while IFS= read -r l; do
    cmd=${l#*| undo: }; echo "undo: $cmd"
    bash -c "$cmd" </dev/null || echo "  (exit $?, continuing)"
  done
  [ -e "$LOCK" ] && { rm -f "$LOCK"; disarm; echo "LAB_LOCK removed"; }
}

case ${1:-} in
  snapshot) snapshot "${2:-}" ;;
  inject) inject "${2:-}" ;;
  restore) restore "${2:-}" ;;
  check) if [ -n "${2:-}" ]; then k=$(check_cat "$2"); echo "$k"; jq -e .healthy <<<"$k" >/dev/null
    else r='{}'; for c in $CATS; do r=$(jq -c --arg c "$c" --argjson k "$(check_cat "$c")" '.[$c]=$k' <<<"$r"); done; echo "$r"; jq -e 'all(.[]; .healthy)' <<<"$r" >/dev/null; fi ;;
  status) status ;;
  list) list ;;
  undo-all) undo_all ;;
  deadman) deadman "${2:?deadline}" ;;
  *) echo "usage: lab.sh snapshot [<category>] | inject <fault> | restore [<category>] | check [<category>] | status | list | undo-all" >&2; exit 2 ;;
esac
