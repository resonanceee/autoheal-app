# Trackpad/mouse faults (category "pointer"). Contract: lab/macos/lab.sh. A `defaults write` of the tracking speed only
# takes effect at the next login, so the fault is in the settings the engine reads, not felt by the user.
source "$(dirname "${BASH_SOURCE[0]}")/catlib.sh"

faults_pointer() {
  printf 'speed_extreme\tTrackpad tracking speed set to the slowest (com.apple.trackpad.scaling 0)\n'
}

snapshot_pointer() { echo "trackpad.scaling $(user_default -g com.apple.trackpad.scaling)"; }

inject_speed_extreme() {
  user_default -g com.apple.trackpad.scaling | save_once pointer_scaling
  as_user /usr/bin/defaults write -g com.apple.trackpad.scaling -float 0
}
restore_speed_extreme() {
  has_saved pointer_scaling || return 0
  restore_default -g com.apple.trackpad.scaling -float "$(saved pointer_scaling)" && echo "trackpad.scaling $(saved pointer_scaling)" && forget pointer_scaling
}

check_pointer() {
  local s ok=true; s=$(user_default -g com.apple.trackpad.scaling)
  case $s in 0|0.0|3|3.0) ok=false ;; esac
  printf '{"healthy": %s, "trackpad_scaling": "%s"}\n' "$ok" "$s"
}
