# Printer faults (category "printer"). Contract: lab/macos/lab.sh. A throwaway queue "autoheal_lab" (Generic PPD,
# socket:// to a closed local port, so nothing ever prints); the user's own printers are never touched. lpadmin,
# cupsdisable and cupsreject work without sudo for a member of the admin group (checked 2026-11-28, macOS 26.7.3).
# lpstat text is localized even with LC_ALL=C (CUPS follows the user's language), so state comes from
# `lpoptions -p` (raw IPP attributes) and queue names from `lpstat -e`.
source "$(dirname "${BASH_SOURCE[0]}")/catlib.sh"
LAB_QUEUE=autoheal_lab
LAB_PPD=/System/Library/Frameworks/ApplicationServices.framework/Versions/A/Frameworks/PrintCore.framework/Resources/Generic.ppd
# The engine calls a job stuck after 10 minutes (macos/printer.rs JOB_MAX_AGE_S); the lab waits a little longer.
STUCK_WAIT_S=630

faults_printer() {
  printf 'printer_paused\tA lab print queue, paused\n'
  printf 'printer_rejecting\tA lab print queue that refuses documents\n'
  printf 'print_job_stuck\tA lab document queued for over 10 minutes (inject waits ~10.5 min)\n'
}

ipp() { /usr/bin/lpoptions -p "$1" 2>/dev/null | tr ' ' '\n' | sed -n "s/^$2=//p"; }
has_queue() { /usr/bin/lpstat -e 2>/dev/null | grep -qx "$LAB_QUEUE"; }
add_queue() {
  has_queue && { echo "$LAB_QUEUE exists already" >&2; return 1; }
  log_change "lab print queue $LAB_QUEUE" "cancel -a $LAB_QUEUE 2>/dev/null; lpadmin -x $LAB_QUEUE 2>/dev/null; true"
  /usr/sbin/lpadmin -p "$LAB_QUEUE" -v socket://127.0.0.1:9 -P "$LAB_PPD" -E 2>/dev/null && save_once printer-queue </dev/null
}
# Every printer fault is undone by removing the lab queue with its jobs.
del_queue() {
  has_saved printer-queue || has_queue || return 0
  /usr/bin/cancel -a "$LAB_QUEUE" 2>/dev/null
  /usr/sbin/lpadmin -x "$LAB_QUEUE" && echo "$LAB_QUEUE removed" && forget printer-queue
}

snapshot_printer() {
  local q; for q in $(/usr/bin/lpstat -e 2>/dev/null); do
    echo "$q paused=$([ "$(ipp "$q" printer-state)" = 5 ] && echo yes || echo no) accepting=$(ipp "$q" printer-is-accepting-jobs)"
  done
}

# Healthy: cupsd answers, no queue paused or refusing, no lab document waiting. (The lab queue itself is not a
# symptom: the engine's fix leaves it in place; restore removes it and the snapshot diff shows if it stayed.)
check_printer() {
  local up=false lab=false bad jobs=0
  [ -S /private/var/run/cupsd ] && /usr/bin/lpstat -r >/dev/null 2>&1 && up=true
  has_queue && { lab=true; jobs=$(/usr/bin/lpstat -o "$LAB_QUEUE" 2>/dev/null | wc -l | tr -d ' '); }
  bad=$(snapshot_printer | grep -E 'paused=yes|accepting=false' | tr '\n' ';')
  printf '{"healthy": %s, "cupsd": %s, "lab_queue": %s, "lab_jobs": %s, "bad_queues": "%s"}\n' \
    "$({ [ $up = true ] && [ "$jobs" = 0 ] && [ -z "$bad" ]; } && echo true || echo false)" "$up" "$lab" "$jobs" "$bad"
}

inject_printer_paused() { add_queue && /usr/sbin/cupsdisable "$LAB_QUEUE"; }
inject_printer_rejecting() { add_queue && /usr/sbin/cupsreject "$LAB_QUEUE"; }
# The backend keeps retrying the closed port, so the job stays "processing" until it is old enough to count as stuck.
inject_print_job_stuck() {
  add_queue || return 1
  echo "autoheal lab page" | /usr/bin/lp -d "$LAB_QUEUE" -t autoheal-lab >/dev/null || return 1
  sleep "$STUCK_WAIT_S"
}
restore_printer_paused() { del_queue; }
restore_printer_rejecting() { del_queue; }
restore_print_job_stuck() { del_queue; }
