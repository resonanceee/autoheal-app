# Bluetooth faults (category "bluetooth"). Contract: lab/macos/lab.sh. Never unpairs anything and never switches the
# radio: the fault freezes the Bluetooth daemon (SIGSTOP), which connected devices feel as a dropout until restore
# (SIGCONT) or the engine's restart. Run it only while no Bluetooth keyboard or mouse is in use.
source "$(dirname "${BASH_SOURCE[0]}")/catlib.sh"

faults_bluetooth() {
  printf 'bt_daemon_stopped\tbluetoothd frozen with SIGSTOP (it stops answering)\n'
}

# State letters of the running bluetoothd (whatever its pid: launchd respawns it after a restart); empty = not running.
# ps lives in /bin on macOS.
bt_state() { local p; p=$(/usr/bin/pgrep -x bluetoothd | head -1); [ -n "$p" ] && /bin/ps -o stat= -p "$p" 2>/dev/null | tr -d ' '; }

# needs-root
inject_bt_daemon_stopped() {
  /usr/bin/pgrep -x bluetoothd >/dev/null || { echo "bluetoothd is not running" >&2; return 1; }
  echo stopped | save_once bt_stopped
  /usr/bin/pkill -STOP -x bluetoothd
}
# needs-root
restore_bt_daemon_stopped() {
  has_saved bt_stopped || return 0
  # As the user this can't signal root's bluetoothd; it only matters while it is still stopped (check says so).
  /usr/bin/pkill -CONT -x bluetoothd 2>/dev/null; echo "bluetoothd continued"; forget bt_stopped
}

# Healthy: bluetoothd runs and is not stopped (state T).
check_bluetooth() {
  local st ok=true; st=$(bt_state)
  case $st in ''|T*) ok=false ;; esac
  printf '{"healthy": %s, "bluetoothd_state": "%s"}\n' "$ok" "$st"
}
