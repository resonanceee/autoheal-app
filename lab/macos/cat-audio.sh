# Audio faults (category "audio"). Contract: lab/macos/lab.sh. Mute and volume of the default output/input device
# through Core Audio (lab/macos/ah-audio.swift, compiled into $LAB_BIN on first use): the exact properties the engine
# reads, and the exact float volume comes back on restore (osascript rounds to whole percent). Nothing needs root.
source "$(dirname "${BASH_SOURCE[0]}")/catlib.sh"

faults_audio() {
  printf 'speaker_muted\tDefault output muted\n'
  printf 'speaker_volume_zero\tDefault output volume 0\n'
  printf 'mic_muted\tDefault input muted\n'
  printf 'mic_volume_zero\tDefault input volume 0\n'
  printf 'site_mic_blocked\tLab browser profile (Vivaldi folder) blocks the microphone for Google Meet\n'
}

ah_audio() {
  local bin="$LAB_BIN/ah-audio" src; src="$(dirname "${BASH_SOURCE[0]}")/ah-audio.swift"
  if [ -f "$src" ] && { [ ! -x "$bin" ] || [ "$src" -nt "$bin" ]; }; then
    mkdir -p "$LAB_BIN" && /usr/bin/swiftc -O -o "$bin" "$src" >/dev/null 2>&1 || { echo "could not compile ah-audio" >&2; return 1; }
  fi
  as_user "$bin" "$@"
}

snapshot_audio() { ah_audio get; }

# Per default device: "out|in uid mute volume"; healthy = not muted, volume >= 0.05 (the engine's QUIET).
check_audio() {
  local s; s=$(ah_audio get) || { echo '{"healthy": false, "error": "ah-audio failed"}'; return; }
  jq -cRn --argjson b "$(lab_profile_check)" '[inputs | split(" ") | {dir:.[0], uid:.[1], muted:.[2], volume:.[3]}]
    | {healthy: (all(.[]; .muted != "1" and (.volume == "-" or (.volume | tonumber) >= 0.05)) and $b.healthy), devices: ., lab_browser: $b}' <<<"$s"
}

# $1 out|in, $2 mute|vol, $3 value, $4 fault: saves the device's line, refuses when it is not healthy now.
audio_set() {
  local line dir uid m v; line=$(ah_audio get | grep "^$1 ") || return 1
  read -r dir uid m v <<<"$line"
  [ "$uid" != - ] || { echo "no default $1 device" >&2; return 1; }
  [ "$m" != 1 ] && { [ "$v" = - ] || awk -v v="$v" 'BEGIN{exit !(v>=0.05)}'; } || { echo "$1 is muted or quiet already: $line" >&2; return 1; }
  [ "$2" = mute ] && [ "$m" = - ] && { echo "$1 device has no mute control" >&2; return 1; }
  [ "$2" = vol ] && [ "$v" = - ] && { echo "$1 device has no volume control" >&2; return 1; }
  echo "$line" | save_once "audio-$4" && ah_audio set "$1" "$uid" "$2" "$3"
}

# Puts back the exact mute and volume saved by audio_set.
audio_back() {
  local dir uid m v
  has_saved "audio-$1" || return 0
  read -r dir uid m v <<<"$(saved "audio-$1")"
  [ "$v" = - ] || ah_audio set "$dir" "$uid" vol "$v" || return 1
  [ "$m" = - ] || ah_audio set "$dir" "$uid" mute "$m" || return 1
  echo "$dir $uid mute $m volume $v"; forget "audio-$1"
}

inject_speaker_muted() { audio_set out mute 1 speaker_muted; }
inject_speaker_volume_zero() { audio_set out vol 0 speaker_volume_zero; }
inject_mic_muted() { audio_set in mute 1 mic_muted; }
inject_mic_volume_zero() { audio_set in vol 0 mic_volume_zero; }
inject_site_mic_blocked() { lab_profile media_stream_mic site; }
restore_speaker_muted() { audio_back speaker_muted; }
restore_speaker_volume_zero() { audio_back speaker_volume_zero; }
restore_mic_muted() { audio_back mic_muted; }
restore_mic_volume_zero() { audio_back mic_volume_zero; }
restore_site_mic_blocked() { lab_profile_remove; }
