#!/bin/bash
# Removes Autoheal from this Mac: the background service (launchd daemon, its exe copy, log and socket folder), the app
# and the installer's receipt. History and undo records in /Library/Application Support/Autoheal are kept, unless
# --delete-data (then also the signed-in user's app caches/WebKit data), like the Windows uninstaller's checkbox.
# Shipped as Autoheal.app/Contents/Resources/uninstall.sh:
#   sudo /Applications/Autoheal.app/Contents/Resources/uninstall.sh [--delete-data]
set -u
[ "$(id -u)" = 0 ] || { echo "Run it with sudo in front." >&2; exit 1; }
delete=0
case "${1:-}" in
  --delete-data) delete=1 ;;
  "") ;;
  *) echo "usage: $0 [--delete-data]" >&2; exit 2 ;;
esac
helper=/Library/PrivilegedHelperTools/autoheal
if [ -x "$helper" ]; then
  "$helper" service uninstall
fi
# Leftovers of an install whose helper is gone or failed.
/bin/launchctl bootout system/com.autoheal.service 2>/dev/null
rm -f /Library/LaunchDaemons/com.autoheal.service.plist "$helper" /var/log/autoheal.log
rm -rf /var/run/autoheal
/usr/bin/pkill -x autoheal-app
rm -rf /Applications/Autoheal.app
/usr/sbin/pkgutil --forget com.autoheal.pkg >/dev/null 2>&1
if [ "$delete" = 1 ]; then
  rm -rf "/Library/Application Support/Autoheal"
  user=$(/usr/bin/stat -f %Su /dev/console)
  home=$(/usr/bin/dscl . -read "/Users/$user" NFSHomeDirectory 2>/dev/null | awk '{print $2}')
  if [ -n "$home" ] && [ -d "$home/Library" ]; then
    for d in "Caches/com.autoheal.app" "WebKit/com.autoheal.app" "Application Support/com.autoheal.app" \
      "Saved Application State/com.autoheal.app.savedState" "Preferences/com.autoheal.app.plist"; do
      rm -rf "$home/Library/$d"
    done
  fi
  echo "Autoheal and its data were removed."
else
  echo "Autoheal was removed. Its history is kept in /Library/Application Support/Autoheal (--delete-data removes it)."
fi
