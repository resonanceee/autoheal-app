# Battery faults (category "battery"). Contract: lab/macos/lab.sh. Battery hardware faults can't be made safely; the
# one fault is the Low Power Mode setting.
source "$(dirname "${BASH_SOURCE[0]}")/catlib.sh"

faults_battery() {
  printf 'low_power_always\tLow Power Mode on for battery and AC (pmset -b/-c lowpowermode 1)\n'
}

lowpower_settings() { /usr/bin/pmset -g custom | /usr/bin/awk '/^Battery Power/{s="b"} /^AC Power/{s="c"} $1=="lowpowermode"{print s, $2}'; }
snapshot_battery() { lowpower_settings; }

# needs-root
inject_low_power_always() {
  lowpower_settings | save_once battery_lowpower
  /usr/bin/pmset -a lowpowermode 1
}
# needs-root
restore_low_power_always() {
  has_saved battery_lowpower || return 0
  local s v
  saved battery_lowpower | while read -r s v; do /usr/bin/pmset -"$s" lowpowermode "$v" && echo "pmset -$s lowpowermode $v"; done
  forget battery_lowpower
}

# Healthy: Low Power Mode is not on for AC power (on battery only is the user's choice).
check_battery() {
  local ac ok=true; ac=$(lowpower_settings | /usr/bin/awk '$1=="c"{print $2}')
  [ "$ac" = 1 ] && ok=false
  printf '{"healthy": %s, "ac_lowpowermode": "%s"}\n' "$ok" "$ac"
}
