# Keyboard faults (category "keyboard"). Contract: lab/macos/lab.sh. Settings written as the user with `defaults`;
# writing com.apple.universalaccess needs the writing app to have Full Disk Access on recent macOS.
source "$(dirname "${BASH_SOURCE[0]}")/catlib.sh"

faults_keyboard() {
  printf 'sticky_keys\tSticky Keys on (com.apple.universalaccess stickyKey)\n'
  printf 'key_repeat_off\tKey repeat off (NSGlobalDomain KeyRepeat 300000; takes effect at the next login)\n'
}

snapshot_keyboard() {
  echo "stickyKey $(user_default com.apple.universalaccess stickyKey)"
  echo "KeyRepeat $(user_default -g KeyRepeat)"
}

inject_sticky_keys() {
  user_default com.apple.universalaccess stickyKey | save_once kb_sticky
  as_user /usr/bin/defaults write com.apple.universalaccess stickyKey -bool true
}
restore_sticky_keys() {
  has_saved kb_sticky || return 0
  restore_default com.apple.universalaccess stickyKey -bool "$(saved kb_sticky)" && echo "stickyKey $(saved kb_sticky)" && forget kb_sticky
}

inject_key_repeat_off() {
  user_default -g KeyRepeat | save_once kb_repeat
  as_user /usr/bin/defaults write -g KeyRepeat -int 300000
}
restore_key_repeat_off() {
  has_saved kb_repeat || return 0
  restore_default -g KeyRepeat -int "$(saved kb_repeat)" && echo "KeyRepeat $(saved kb_repeat)" && forget kb_repeat
}

check_keyboard() {
  local s r ok=true
  s=$(user_default com.apple.universalaccess stickyKey); r=$(user_default -g KeyRepeat)
  case $s in 1|true) ok=false ;; esac
  [ "$r" != unset ] && [ "$r" -gt 120 ] 2>/dev/null && ok=false
  printf '{"healthy": %s, "stickyKey": "%s", "KeyRepeat": "%s"}\n' "$ok" "$s" "$r"
}
