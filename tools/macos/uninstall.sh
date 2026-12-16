#!/bin/bash
# Removes Autoheal from this Mac: the background service (launchd daemon, its exe copy, log and socket folder), the app,
# the installer's receipt, scratch files, and the signed-in user's caches and downloaded speech model. History, undo
# records, the account sign-in and settings (/Library/Application Support/Autoheal and the user's app data) are kept,
# unless --delete-data, like the Windows uninstaller's "Also remove my data" checkbox.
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
rm -rf /var/run/autoheal "/Library/Application Support/Autoheal/tmp"
/usr/bin/pkill -x autoheal-app
rm -rf /Applications/Autoheal.app
/usr/sbin/pkgutil --forget com.autoheal.pkg >/dev/null 2>&1
user=$(/usr/bin/stat -f %Su /dev/console)
home=$(/usr/bin/dscl . -read "/Users/$user" NFSHomeDirectory 2>/dev/null | awk '{print $2}')
lib=
[ -n "$home" ] && [ -d "$home/Library" ] && lib=$home/Library
if [ -n "$lib" ]; then
  rm -rf "$lib/Caches/com.autoheal.app" "$lib/Application Support/com.autoheal.app/models"
  rmdir "$lib/Application Support/com.autoheal.app" 2>/dev/null
fi
if [ "$delete" = 1 ]; then
  rm -rf "/Library/Application Support/Autoheal"
  if [ -n "$lib" ]; then
    for d in "WebKit/com.autoheal.app" "HTTPStorages/com.autoheal.app" "HTTPStorages/com.autoheal.app.binarycookies" \
      "Application Support/com.autoheal.app" "Saved Application State/com.autoheal.app.savedState" \
      "Preferences/com.autoheal.app.plist"; do
      rm -rf "$lib/$d"
    done
  fi
  echo "Autoheal and its data were removed."
else
  echo "Autoheal was removed. Its history is kept in /Library/Application Support/Autoheal (--delete-data removes it)."
fi
