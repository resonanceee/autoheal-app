#!/bin/bash
# Autoheal Linux category lab (Jetson AGX Orin, Ubuntu 22.04 GNOME/X11): faults for the rules categories besides
# internet (lab/lab.sh owns those). Same lock and dead-man pattern as lab.sh. One case per fault in do_inject, its
# undo in restore, its health in check_json; categories.rs tests check that every fault in its LAB table is here.
# Usage: cat-linux.sh inject <fault> | restore | check <fault> | list | status   (JSON on stdout)
# Installed root-owned at /var/lib/autoheal-lab/cat-linux.sh: the dead-man timer runs that copy as root.
# Engine runs for slow disk faults need AUTOHEAL_LAB_DISK_MIN_GB=$LAB_DISK_GB (lab builds only): the box must keep
# 10 GB free, so the lab raises the engine's "nearly full" bar instead of filling the disk below 10 GB.
set -u
[ "$(id -u)" = 0 ] || exec sudo -n bash "$0" "$@"
export LC_ALL=C PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

LAB=/var/lib/autoheal-lab LOCK=/var/lib/autoheal-lab/LAB_LOCK STATE=/var/lib/autoheal-lab/cat
# The dead-man restores with the very copy that injected (agents working in parallel install their own copies).
SELF=$(readlink -f "$0") UNIT=autoheal-cat-deadman DEADMAN=${AH_DEADMAN:-20min}
FAULTS="cpu_hog memory_hog disk_full trash_full power_saver speaker_muted speaker_volume_zero mic_muted wrong_output
sound_server_stopped mic_privacy no_cups touchpad_off bt_service_stopped bt_rfkill bt_powered_off no_battery
module_blacklisted camera_privacy night_light text_scale sticky_keys input_source"
FAULTS=$(echo $FAULTS)
# driver: a module wanted at startup, blocked by a modprobe.d file (names the engine never treats as its own).
# cuse (CUSE char devices) needs only fuse and nothing uses it here.
MOD=cuse MOD_WANT=/etc/modules-load.d/lab-autoheal-cuse.conf MOD_BLOCK=/etc/modprobe.d/lab-autoheal-blacklist-cuse.conf
GB=1073741824 LAB_DISK_GB=12 LEAVE_GB=11 MEM_LEAVE_GB=4
MARK=autoheal-lab-hog FILL=/tmp/autoheal-lab-fill TRASHED=autoheal-lab-trash.bin

out() { jq -cn "$@"; }
# The person at the screen (the engine's session helper finds the same one).
SESS=$(loginctl show-seat seat0 -p ActiveSession --value 2>/dev/null)
U=$(loginctl show-session "$SESS" -p Name --value 2>/dev/null)
UID_U=$(id -u "$U" 2>/dev/null) HOME_U=$(getent passwd "$U" | cut -d: -f6)
as_user() { runuser -u "$U" -- env -i HOME="$HOME_U" USER="$U" PATH=/usr/local/bin:/usr/bin:/bin \
  XDG_RUNTIME_DIR="/run/user/$UID_U" DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$UID_U/bus" "$@"; }
free_bytes() { df -B1 --output=avail / | tail -1 | tr -d ' '; }
mem() { awk -v k="$1:" '$1==k {printf "%.0f\n", $2*1024}' /proc/meminfo; }
hog_pid() { pgrep -u "$U" -f "^python3 -c .* $MARK\$" | head -1; }
# GNOME settings faults: each dconf key's value from before the first fault that touched it ("" = never set by the
# user: restore resets it), so restore puts back exactly what was there, whatever the engine changed meanwhile.
DCONF=$STATE/dconf
A11Y="/org/gnome/desktop/a11y/keyboard/stickykeys-enable /org/gnome/desktop/a11y/keyboard/slowkeys-enable
  /org/gnome/desktop/a11y/keyboard/bouncekeys-enable /org/gnome/desktop/a11y/keyboard/mousekeys-enable
  /org/gnome/desktop/a11y/applications/screen-reader-enabled /org/gnome/desktop/a11y/applications/screen-magnifier-enabled
  /org/gnome/desktop/a11y/interface/high-contrast"
NL=/org/gnome/settings-daemon/plugins/color IS=/org/gnome/desktop/input-sources
snap() { local k; for k; do grep -q "^$k	" "$DCONF" 2>/dev/null || printf '%s\t%s\n' "$k" "$(as_user dconf read "$k")" >> "$DCONF"; done; }
dw() { as_user dconf write "$1" "$2"; }
night_k() { as_user gdbus call --session --dest org.gnome.SettingsDaemon.Color --object-path /org/gnome/SettingsDaemon/Color \
  --method org.freedesktop.DBus.Properties.Get org.gnome.SettingsDaemon.Color Temperature | grep -o '[0-9]*' | tail -1; }
first_src() { sed -E "s/^[^(]*(\('[^)]*\)).*/\1/; /^[^(]/d"; }    # "[('xkb', 'it'), …]" -> ('xkb', 'it'); "@a(ss) []" -> ""
TMP_OLD=(find /tmp -xdev -mindepth 1 -type f -mtime +10 -atime +10 ! -path '/tmp/.*' ! -path '/tmp/systemd-private-*' ! -path '/tmp/snap-private-tmp/*')
# Sound (the user's PulseAudio or pipewire-pulse), GNOME privacy switches, Bluetooth (BlueZ, D-Bus).
NULL_SINK=autoheal_lab_null
pa() { as_user pactl "$@"; }
# "<mute 0|1> <raw volume per channel>" of sink/source $2 ($1: sinks|sources).
pa_state() { as_user pactl -f json list "$1" | jq -r --arg n "$2" '.[] | select(.name == $n) as $d
  | [(if $d.mute then "1" else "0" end)] + [($d.channel_map | split(","))[] as $c | $d.volume[$c].value | tostring] | join(" ")'; }
# Default sink/source unmuted and above 5% (the engine's "all the way down").
pa_ok() { as_user pactl -f json list "$1" | jq -e --arg n "$2" '.[] | select(.name == $n) | (.mute | not) and ([.volume[].value] | max >= 3277)' >/dev/null; }
sound_units() { if as_user systemctl --user is-active -q pipewire-pulse.service; then echo pipewire-pulse.socket pipewire-pulse.service;
  else echo pulseaudio.socket pulseaudio.service; fi; }
gs() { as_user gsettings "$@"; }
bt_rfkill() { local r; for r in /sys/class/rfkill/rfkill*; do [ "$(cat "$r/type")" = bluetooth ] && { echo "${r##*rfkill}"; return; }; done; }
HCI=hci0
# `call` (not get-property) honours --auto-start=no: a check must not start a stopped bluetoothd.
bt_powered() { busctl --auto-start=no call org.bluez /org/bluez/$HCI org.freedesktop.DBus.Properties Get ss org.bluez.Adapter1 Powered 2>/dev/null | grep -qx 'v b true'; }

# --- check: is this fault's symptom gone (fixed by the engine, or restored)? ---------------------------------------
check_json() {
  local f=$1 ok=false v=""
  case $f in
    cpu_hog) local p; p=$(hog_pid); v=${p:+$(ps -o ni= -p "$p" | tr -d ' ')}
      { [ -z "$p" ] || [ "${v:-0}" -ge 10 ]; } && ok=true ;;             # gone, or in the background (nice >= 10)
    memory_hog) v=$(( $(mem MemAvailable) / 1048576 ))
      [ $(( $(mem MemAvailable) * 10 )) -ge "$(mem MemTotal)" ] && ok=true ;;
    disk_full|trash_full) v=$(( $(free_bytes) / 1048576 )); [ "$(free_bytes)" -ge $((LAB_DISK_GB * GB)) ] && ok=true ;;
    power_saver) v=$(powerprofilesctl get); [ "$v" != power-saver ] && ok=true ;;
    # Observations (nothing is injected, so nothing to heal): the engine must say so plainly.
    no_cups) v=$(systemctl show cups.service -p LoadState --value); ok=true ;;
    no_battery) v=$(cat /sys/class/power_supply/*/type 2>/dev/null | sort -u | tr '\n' ' '); ok=true ;;
    module_blacklisted) v=$([ -e /sys/module/$MOD ] && echo loaded || echo unloaded)
      { [ "$v" = loaded ] || [ ! -e "$MOD_BLOCK" ]; } && ok=true ;;
    touchpad_off) v=$(gs get org.gnome.desktop.peripherals.touchpad send-events); [ "$v" != "'disabled'" ] && ok=true ;;
    night_light) # what the engine checks: switched off (the colour then fades back over seconds), or not warm (< 5500 K)
      local e; e=$(gs get org.gnome.settings-daemon.plugins.color night-light-enabled); v="$e $(night_k)"
      { [ "$e" = false ] || [ "${v##* }" -ge 5500 ] 2>/dev/null; } && ok=true ;;
    text_scale) v=$(gs get org.gnome.desktop.interface text-scaling-factor); awk -v t="$v" 'BEGIN{exit !(t>=0.75 && t<=2)}' && ok=true ;;
    sticky_keys) v=$(gs get org.gnome.desktop.a11y.keyboard stickykeys-enable); [ "$v" = false ] && ok=true ;;
    input_source) local m s; m=$(gs get org.gnome.desktop.input-sources mru-sources | first_src); s=$(gs get org.gnome.desktop.input-sources sources | first_src)
      v="${m:-none} vs ${s:-none}"; { [ -z "$m" ] || [ "$m" = "$s" ]; } && ok=true ;;
    speaker_muted|speaker_volume_zero) v=$(pa get-default-sink 2>/dev/null); [ -n "$v" ] && v="$v $(pa_state sinks "$v")"
      pa_ok sinks "$(pa get-default-sink 2>/dev/null)" && ok=true ;;
    mic_muted) v=$(pa get-default-source 2>/dev/null); [ -n "$v" ] && v="$v $(pa_state sources "$v")"
      pa_ok sources "$(pa get-default-source 2>/dev/null)" && ok=true ;;
    wrong_output) v=$(pa get-default-sink 2>/dev/null); [ -n "$v" ] && [ "$v" != $NULL_SINK ] && ok=true ;;
    sound_server_stopped) pa info >/dev/null 2>&1 && ok=true; v=$(sound_units) ;;
    mic_privacy) v=$(gs get org.gnome.desktop.privacy disable-microphone); [ "$v" != true ] && ok=true ;;
    camera_privacy) v=$(gs get org.gnome.desktop.privacy disable-camera); [ "$v" != true ] && ok=true ;;
    bt_service_stopped) v=$(systemctl is-active bluetooth.service); [ "$v" = active ] && ok=true ;;
    bt_rfkill) local id; id=$(bt_rfkill); v=$(cat "/sys/class/rfkill/rfkill$id/soft" 2>/dev/null); [ "$v" = 0 ] && ok=true ;;
    bt_powered_off) bt_powered && ok=true; v=$ok ;;
    *) out --arg f "$f" '{error:"unknown fault \($f)"}'; return 2 ;;
  esac
  out --arg f "$f" --argjson ok $ok --arg v "$v" '{fault:$f, healthy:$ok, value:$v}'
}

# --- inject ----------------------------------------------------------------------------------------------------------
# The default output/input ($1 sinks|sources) muted or set to 0: its name, exact mute and per-channel volume saved.
level() {
  local get=get-default-sink; [ "$1" = sources ] && get=get-default-source
  local d; d=$(pa $get) && pa_ok "$1" "$d" || { echo "default $1 is not healthy now" >&2; return 1; }
  echo "$d $(pa_state "$1" "$d")" > "$STATE/$1" && pa "set-${1%s}-$2" "$d" "$3"
}
# GNOME Settings, Privacy switch $1 on; the user's own dconf value saved ('' = never set: reset on restore).
privacy() {
  [ "$(gs get org.gnome.desktop.privacy "$1")" = false ] || { echo "$1 is not false now" >&2; return 1; }
  as_user dconf read "/org/gnome/desktop/privacy/$1" > "$STATE/privacy-$1" && gs set org.gnome.desktop.privacy "$1" true
}

do_inject() {
  case $1 in
    cpu_hog) # one program with threads on 3/4 of the cores (hashlib frees the GIL), as the user, bounded to 25 min
      local n=$(( $(nproc) * 3 / 4 ))
      as_user setsid -f timeout 1500 python3 -c 'import hashlib,sys,threading
b=b"x"*(1<<20)
def burn():
    while True: hashlib.sha256(b).digest()
for _ in range(int(sys.argv[1])-1): threading.Thread(target=burn,daemon=True).start()
burn()' "$n" "$MARK" </dev/null >/dev/null 2>&1 ;;
    memory_hog) # leaves MEM_LEAVE_GB available (the brief's floor is 2 GB), as the user, bounded to 25 min
      local n=$(( ($(mem MemAvailable) - MEM_LEAVE_GB * GB) / (GB / 4) ))
      [ "$n" -ge 8 ] || { echo "not enough memory to make the fault safely" >&2; return 1; }
      as_user setsid -f timeout 1500 python3 -c 'import sys,time
keep=[b"\x01"*(1<<28) for _ in range(int(sys.argv[1]))]
time.sleep(1500)' "$n" "$MARK" </dev/null >/dev/null 2>&1
      local i; for i in $(seq 90); do [ $(( $(mem MemAvailable) * 10 )) -lt "$(mem MemTotal)" ] && break; sleep 1; done ;;
    disk_full) # old files in /tmp (what clean_temp_files may delete); refuses when someone else's old files are there
      local old; old=$("${TMP_OLD[@]}" | head -3)
      [ -z "$old" ] || { echo "old files in /tmp the engine would delete: $old" >&2; return 1; }
      local size=$(( $(free_bytes) - LEAVE_GB * GB ))
      [ $size -ge $((GB / 2)) ] || { echo "would leave less than $LEAVE_GB GB free" >&2; return 1; }
      install -d -m 700 "$FILL" && fallocate -l $size "$FILL/filler.bin" && touch -d '30 days ago' "$FILL/filler.bin" ;;
    trash_full) # a file the user deleted (gio trash, as on the desktop); only into an empty Trash
      [ -z "$(ls -A "$HOME_U/.local/share/Trash/files" 2>/dev/null)" ] || { echo "the user's Trash is not empty" >&2; return 1; }
      local size=$(( $(free_bytes) - LEAVE_GB * GB ))
      [ $size -ge $GB ] || { echo "would leave less than $LEAVE_GB GB free" >&2; return 1; }
      as_user fallocate -l $size "$HOME_U/$TRASHED" && as_user gio trash "$HOME_U/$TRASHED" ;;
    power_saver) [ "$(powerprofilesctl get)" = balanced ] || { echo "power profile is not balanced" >&2; return 1; }
      echo balanced > "$STATE/power_profile" && powerprofilesctl set power-saver ;;
    no_cups) [ "$(systemctl show cups.service -p LoadState --value)" = not-found ] || { echo "CUPS is installed here" >&2; return 1; } ;;
    no_battery) ! grep -qx Battery /sys/class/power_supply/*/type 2>/dev/null || { echo "this box has a battery" >&2; return 1; } ;;
    module_blacklisted) # only from: not loaded, no lab files, the module on disk
      [ ! -e /sys/module/$MOD ] || { echo "$MOD is loaded already" >&2; return 1; }
      [ ! -e "$MOD_WANT" ] && [ ! -e "$MOD_BLOCK" ] || { echo "lab files exist already" >&2; return 1; }
      modinfo -n $MOD >/dev/null || return 1
      touch "$STATE/module" && echo $MOD > "$MOD_WANT" && echo "blacklist $MOD" > "$MOD_BLOCK" ;;
    touchpad_off) snap /org/gnome/desktop/peripherals/touchpad/send-events
      dw /org/gnome/desktop/peripherals/touchpad/send-events "'disabled'" ;;
    night_light) # a manual schedule that started 2 h ago (no screen here: gsd-color still reports the temperature)
      local h; h=$(date +%-H); snap $NL/night-light-enabled $NL/night-light-schedule-automatic $NL/night-light-schedule-from $NL/night-light-schedule-to
      dw $NL/night-light-schedule-automatic false && dw $NL/night-light-schedule-from "$(( (h + 22) % 24 )).0" \
        && dw $NL/night-light-schedule-to "$(( (h + 3) % 24 )).0" && dw $NL/night-light-enabled true || return 1
      local i; for i in $(seq 30); do [ "$(night_k)" -lt 5500 ] 2>/dev/null && break; sleep 1; done ;;
    text_scale) snap /org/gnome/desktop/interface/text-scaling-factor; dw /org/gnome/desktop/interface/text-scaling-factor 2.5 ;;
    sticky_keys) # every helper key is kept: the engine's fix switches off all that are on (Mouse Keys is on here)
      snap $A11Y; dw /org/gnome/desktop/a11y/keyboard/stickykeys-enable true ;;
    input_source) # a second layout, and the Shell's recently-used list says it is the one in use
      snap $IS/sources $IS/mru-sources
      dw $IS/sources "[('xkb', 'us'), ('xkb', 'it')]" && dw $IS/mru-sources "[('xkb', 'it'), ('xkb', 'us')]" ;;
    speaker_muted) level sinks mute 1 ;;
    speaker_volume_zero) level sinks volume 0 ;;
    mic_muted) level sources mute 1 ;;
    wrong_output) # a null sink ("Dummy Output") made the default, as when the real one wasn't found at login
      local d; d=$(pa get-default-sink) && [ "$d" != $NULL_SINK ] || { echo "no default sink" >&2; return 1; }
      echo "$d" > "$STATE/default_sink"
      pa load-module module-null-sink sink_name=$NULL_SINK > "$STATE/null_module" && pa set-default-sink $NULL_SINK ;;
    sound_server_stopped) # the user's sound server and its socket stopped (sound in the desktop stops)
      pa info >/dev/null || { echo "sound server not answering now" >&2; return 1; }
      local u; u=$(sound_units); echo "$u" > "$STATE/sound_units"; as_user systemctl --user stop $u ;;
    mic_privacy) privacy disable-microphone ;;
    camera_privacy) privacy disable-camera ;;
    bt_service_stopped) [ "$(systemctl is-active bluetooth.service)" = active ] || { echo "bluetooth.service not active" >&2; return 1; }
      touch "$STATE/bt_service" && systemctl stop bluetooth.service ;;
    bt_rfkill) local id; id=$(bt_rfkill); [ -n "$id" ] && [ "$(cat /sys/class/rfkill/rfkill$id/soft)" = 0 ] && bt_powered \
      || { echo "no unblocked, powered Bluetooth radio" >&2; return 1; }
      echo "$id" > "$STATE/bt_rfkill" && rfkill block "$id" ;;
    bt_powered_off) bt_powered || { echo "Bluetooth adapter not powered now" >&2; return 1; }
      touch "$STATE/bt_power" && busctl set-property org.bluez /org/bluez/$HCI org.bluez.Adapter1 Powered b false ;;
    *) return 2 ;;
  esac
}

inject() {
  local f=${1:-}
  case " $FAULTS " in *" $f "*) ;; *) out --arg f "$f" '{injected:false, error:"unknown fault \($f)"}'; return 1 ;; esac
  [ -e "$LOCK" ] && { out --arg f "$f" --arg l "$(head -1 "$LOCK")" '{fault:$f, injected:false, error:"LAB_LOCK held: \($l)"}'; return 1; }
  [ -n "$U" ] && [ -n "$HOME_U" ] || { out --arg f "$f" '{fault:$f, injected:false, error:"nobody is signed in at the screen"}'; return 1; }
  install -d -m 700 "$STATE"
  printf '%s\n%s\n%s\n' "$f" "$(date -u +%FT%TZ)" "${AH_OWNER:-cat-linux}" > "$LOCK"
  # Dead-man switch first: if this session is lost, the box heals itself.
  systemctl stop "$UNIT.timer" >/dev/null 2>&1; systemctl reset-failed "$UNIT.service" >/dev/null 2>&1
  systemd-run --quiet --collect --unit="$UNIT" --on-active="$DEADMAN" --timer-property=AccuracySec=5s \
    /bin/bash -c "[ -e $LOCK ] && exec /bin/bash $SELF restore" \
    || { rm -f "$LOCK"; out --arg f "$f" '{fault:$f, injected:false, error:"could not arm the dead-man timer"}'; return 1; }
  local err; err=$(do_inject "$f" 2>&1)
  if [ $? != 0 ]; then
    local r; r=$(restore)
    out --arg f "$f" --arg e "$err" --argjson r "$r" '{fault:$f, injected:false, error:$e, restore:$r}'; return 1
  fi
  sleep 3
  local c; c=$(check_json "$f")
  out --arg f "$f" --argjson c "$c" --arg d "$DEADMAN" '{fault:$f, injected:true, broken:($c.healthy|not), deadman:$d, check:$c}'
}

# --- restore (idempotent: undoes every fault, whatever the engine did) --------------------------------------------
restore() {
  local acts=() f
  pkill -u "$U" -f "^python3 -c .* $MARK\$" && acts+=("hog stopped")
  [ -e "$FILL" ] && rm -rf "$FILL" && acts+=("$FILL removed")
  [ -e "$HOME_U/$TRASHED" ] && rm -f "$HOME_U/$TRASHED" && acts+=("$TRASHED removed")
  for f in "$HOME_U/.local/share/Trash/files/$TRASHED"*; do
    [ -e "$f" ] && rm -f "$f" "$HOME_U/.local/share/Trash/info/${f##*/}.trashinfo" && acts+=("${f##*/} removed from the Trash")
  done
  if [ -f "$STATE/power_profile" ]; then
    [ "$(powerprofilesctl get)" = "$(cat "$STATE/power_profile")" ] || { powerprofilesctl set "$(cat "$STATE/power_profile")" && acts+=("power profile back"); }
    rm -f "$STATE/power_profile"
  fi
  [ -e "$MOD_WANT" ] && rm -f "$MOD_WANT" && acts+=("$MOD_WANT removed")
  [ -e "$MOD_BLOCK" ] && rm -f "$MOD_BLOCK" && acts+=("$MOD_BLOCK removed")
  if [ -f "$STATE/module" ]; then   # it was not loaded before the fault
    [ -e /sys/module/$MOD ] && rmmod $MOD && acts+=("$MOD unloaded")
    rm -f "$STATE/module"
  fi
  if [ -f "$DCONF" ]; then
    local k v bad=0
    while IFS=$'\t' read -r k v; do
      if [ -z "$v" ]; then as_user dconf reset "$k"; else as_user dconf write "$k" "$v"; fi && acts+=("$k back to ${v:-default}") || bad=1
    done < "$DCONF"
    [ $bad = 0 ] && rm -f "$DCONF"
  fi
  if [ -f "$STATE/sound_units" ]; then as_user systemctl --user start $(cat "$STATE/sound_units") && acts+=("sound server started"); rm -f "$STATE/sound_units"; fi
  local kind d m vols
  for kind in sinks sources; do
    [ -f "$STATE/$kind" ] || continue
    read -r d m vols < "$STATE/$kind"
    pa "set-${kind%s}-mute" "$d" "$m" && pa "set-${kind%s}-volume" "$d" $vols && acts+=("$d mute $m volume $vols")
    rm -f "$STATE/$kind"
  done
  if [ -f "$STATE/default_sink" ]; then pa set-default-sink "$(cat "$STATE/default_sink")" && acts+=("default sink back"); rm -f "$STATE/default_sink"; fi
  if [ -f "$STATE/null_module" ]; then pa unload-module "$(cat "$STATE/null_module")" && acts+=("null sink removed"); rm -f "$STATE/null_module"; fi
  local k
  for k in disable-microphone disable-camera; do
    [ -f "$STATE/privacy-$k" ] || continue
    if [ -s "$STATE/privacy-$k" ]; then gs set org.gnome.desktop.privacy $k "$(cat "$STATE/privacy-$k")"; else gs reset org.gnome.desktop.privacy $k; fi
    acts+=("$k back"); rm -f "$STATE/privacy-$k"
  done
  if [ -f "$STATE/bt_service" ]; then systemctl start bluetooth.service && acts+=("bluetooth started"); rm -f "$STATE/bt_service"; fi
  if [ -f "$STATE/bt_rfkill" ]; then rfkill unblock "$(cat "$STATE/bt_rfkill")" && acts+=("bluetooth unblocked"); rm -f "$STATE/bt_rfkill"; touch "$STATE/bt_power"; sleep 2; fi
  if [ -f "$STATE/bt_power" ]; then bt_powered || { busctl set-property org.bluez /org/bluez/$HCI org.bluez.Adapter1 Powered b true && acts+=("bluetooth powered on"); }; rm -f "$STATE/bt_power"; fi
  local ok=false i held; held=$(head -1 "$LOCK" 2>/dev/null)
  for i in $(seq 30); do
    # Free space is the box's own baseline (it can sit under the lab bar): only a disk fault's restore waits for it.
    ok=true; for f in $FAULTS; do
      [[ $f == *_full && $held != *_full ]] && continue
      check_json "$f" | jq -e .healthy >/dev/null || ok=false
    done
    [ $ok = true ] && break; sleep 2
  done
  if [ $ok = true ]; then
    rm -f "$LOCK"
    systemctl stop "$UNIT.timer" >/dev/null 2>&1; systemctl reset-failed "$UNIT.service" >/dev/null 2>&1
  fi
  out --argjson ok $ok --args '{restored:$ok, actions:$ARGS.positional}' "${acts[@]}"
  [ $ok = true ]
}

status() {
  local f="" s="" o="" c
  [ -e "$LOCK" ] && { f=$(sed -n 1p "$LOCK"); s=$(sed -n 2p "$LOCK"); o=$(sed -n 3p "$LOCK"); }
  c=$(for x in $FAULTS; do check_json "$x"; done | jq -cs .)
  out --arg f "$f" --arg s "$s" --arg o "$o" --arg u "$U" --arg t "$(systemctl is-active "$UNIT.timer" 2>/dev/null)" --argjson c "$c" \
    '{fault:$f, since:$s, owner:$o, user:$u, deadman:$t, checks:$c}'
}

case ${1:-} in
  inject) inject "${2:-}" ;;
  restore) restore ;;
  check) c=$(check_json "${2:-}") || { echo "$c"; exit 2; }; echo "$c"; jq -e .healthy <<<"$c" >/dev/null ;;
  list) out --arg f "$FAULTS" --argjson gb $LAB_DISK_GB '{faults:($f|split(" ")), engine_env:{AUTOHEAL_LAB_DISK_MIN_GB:$gb}}' ;;
  status) status ;;
  *) echo "usage: cat-linux.sh inject <fault> | restore | check <fault> | list | status" >&2; exit 2 ;;
esac
