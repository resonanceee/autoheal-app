# Shared helpers for lab/macos/cat-<category>.sh (sourced, not run). The dispatcher (lab/macos/lab.sh) sets LAB_DIR
# and holds LAB_LOCK; the cat files only define inject_<fault>, restore_<fault>, check_<category> and
# faults_<category> (fault_id<TAB>description lines). `# needs-root` above an inject/restore: root only.
: "${LAB_DIR:=$HOME/Library/Application Support/autoheal-lab}"
LAB_STATE="$LAB_DIR/state"
mkdir -p "$LAB_STATE"

# The user signed in at the screen (owner of /dev/console).
console_user() { /usr/bin/stat -f %Su /dev/console; }

# Runs argv as the console user: directly when we are that user, through launchctl asuser + sudo -u as root.
as_user() {
  local u uid
  u=$(console_user)
  uid=$(/usr/bin/id -u "$u")
  if [ "$(/usr/bin/id -u)" = "$uid" ]; then "$@"; else /bin/launchctl asuser "$uid" /usr/bin/sudo -n -u "$u" -- "$@"; fi
}

# Saves stdin as state/<name> unless already saved (a second inject must not overwrite the real baseline).
save_once() { if [ -e "$LAB_STATE/$1" ]; then cat >/dev/null; else cat > "$LAB_STATE/$1"; fi; }
saved() { cat "$LAB_STATE/$1" 2>/dev/null; }
has_saved() { [ -e "$LAB_STATE/$1" ]; }
forget() { rm -f "$LAB_STATE/$1"; }

# `defaults read` of one key as the user, or the literal "unset" when the key doesn't exist.
user_default() { as_user /usr/bin/defaults read "$1" "$2" 2>/dev/null || echo unset; }

# Puts a saved `user_default` value back (type: -bool, -int, -float): deletes the key when it was unset.
restore_default() {
  local domain=$1 key=$2 type=$3 v=$4
  # `defaults read` prints booleans as 1/0, `defaults write -bool` takes true/false.
  [ "$type" = -bool ] && case $v in 1) v=true ;; 0) v=false ;; esac
  if [ "$v" = unset ]; then as_user /usr/bin/defaults delete "$domain" "$key" 2>/dev/null; else as_user /usr/bin/defaults write "$domain" "$key" "$type" "$v"; fi
}

# A lab browser profile for the site-permission faults (audio, camera): Vivaldi's folder, used only while Vivaldi has
# no real profile on this Mac, so the user's own browsers are never touched. Chromium Preferences that block Google
# Meet (`site`) or every website (`all`); $1 is media_stream_mic or media_stream_camera.
LAB_BROWSER_DIR="${LAB_HOME:-$HOME}/Library/Application Support/Vivaldi"
lab_profile() {
  if [ -e "$LAB_BROWSER_DIR" ] && ! has_saved lab_profile; then echo "Vivaldi has a real profile on this Mac; refusing to use its folder" >&2; return 1; fi
  echo created | save_once lab_profile
  mkdir -p "$LAB_BROWSER_DIR/Default"
  if [ "$2" = all ]; then
    printf '{"browser":{"lab":true},"profile":{"name":"autoheal-lab","default_content_setting_values":{"%s":2}}}' "$1" > "$LAB_BROWSER_DIR/Default/Preferences"
  else
    printf '{"browser":{"lab":true},"profile":{"name":"autoheal-lab","content_settings":{"exceptions":{"%s":{"https://meet.google.com:443,*":{"last_modified":"13370000000000000","setting":2}}}}}}' "$1" > "$LAB_BROWSER_DIR/Default/Preferences"
  fi
  # As root: the profile must be the user's, as a real one is (the engine never edits another account's files).
  [ "$(/usr/bin/id -u)" = 0 ] && /usr/sbin/chown -R "$(console_user)" "$LAB_BROWSER_DIR"
  /bin/chmod 600 "$LAB_BROWSER_DIR/Default/Preferences"
}
# Removes the lab profile (only one this lab made). Idempotent.
lab_profile_remove() { has_saved lab_profile || return 0; rm -rf "$LAB_BROWSER_DIR" && forget lab_profile && echo "removed the lab Vivaldi profile"; }
# One JSON object: healthy when no lab profile is left or it blocks nothing any more (the engine's fix removes the block).
lab_profile_check() {
  local p="$LAB_BROWSER_DIR/Default/Preferences" exists=false ok=true
  has_saved lab_profile && [ -e "$p" ] && exists=true
  [ "$exists" = true ] && grep -Eq '"setting":2|"media_stream_(mic|camera)":2' "$p" && ok=false
  printf '{"healthy": %s, "lab_profile": %s}\n' "$ok" "$exists"
}
