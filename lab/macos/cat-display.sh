# Display faults (category "display"). Contract: lab/macos/lab.sh. Brightness and Night Shift through the same private
# calls the engine's fixes use (JavaScript for Automation, in the user's session). too_dark dims the screen to 5%
# (still readable): keep the lock short.
source "$(dirname "${BASH_SOURCE[0]}")/catlib.sh"

faults_display() {
  printf 'too_dark\tBuilt-in screen brightness at 5%%\n'
  printf 'night_shift_on\tNight Shift switched on now (its schedule stays as it is)\n'
}

DS='ObjC.import("Foundation"); $.NSBundle.bundleWithPath("/System/Library/PrivateFrameworks/DisplayServices.framework").load;'
CB='ObjC.import("Foundation"); $.NSBundle.bundleWithPath("/System/Library/PrivateFrameworks/CoreBrightness.framework").load;'
jxa() { as_user /usr/bin/osascript -l JavaScript -e "$1"; }
get_brightness() { jxa "$DS"' ObjC.bindFunction("DisplayServicesGetBrightness", ["int", ["unsigned int", "float *"]]); var b = Ref(); $.DisplayServicesGetBrightness(1, b); b[0]'; }
set_brightness() { jxa "$DS"' ObjC.bindFunction("DisplayServicesSetBrightness", ["int", ["unsigned int", "float"]]); $.DisplayServicesSetBrightness(1, '"$1"')' >/dev/null; }
night_shift() { as_user /usr/libexec/corebrightnessdiag nightshift | /usr/bin/awk '$1=="BlueReductionEnabled"{gsub(";","",$3); print $3}'; }
set_night_shift() { jxa "$CB"' $.NSClassFromString("CBBlueLightClient").alloc.init.setEnabled('"$1"'); 0' >/dev/null; }

snapshot_display() { echo "night_shift $(night_shift)"; }

inject_too_dark() { get_brightness | save_once display_brightness; set_brightness 0.05; }
restore_too_dark() {
  has_saved display_brightness || return 0
  set_brightness "$(saved display_brightness)" && echo "brightness $(saved display_brightness)" && forget display_brightness
}

inject_night_shift_on() { night_shift | save_once display_night_shift; set_night_shift true; }
restore_night_shift_on() {
  has_saved display_night_shift || return 0
  local v; v=$(saved display_night_shift)
  if [ "$v" = 1 ]; then set_night_shift true; else set_night_shift false; fi && echo "night_shift $v" && forget display_night_shift
}

# Healthy: brightness above 10% (the engine's DARK), and Night Shift as it was before the fault (it may be on by schedule).
check_display() {
  local b ns ok=true
  b=$(get_brightness); ns=$(night_shift)
  awk -v b="$b" 'BEGIN{exit !(b>0.10)}' || ok=false
  has_saved display_night_shift && [ "$ns" != "$(saved display_night_shift)" ] && ok=false
  printf '{"healthy": %s, "brightness": "%s", "night_shift": "%s"}\n' "$ok" "$b" "$ns"
}
