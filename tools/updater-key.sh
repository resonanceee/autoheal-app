#!/bin/bash
# Makes the release key for Autoheal's updates, once, on the release Mac:
#   ~/.config/autoheal/updater.key           private key (password protected), 600
#   ~/.config/autoheal/updater.key.password  its password, 600
#   ~/.config/autoheal/updater.key.pub       public key, also written to app/src-tauri/updater.pub: commit that file.
# Every update is checked against app/src-tauri/updater.pub (the app on Windows and macOS, the service on Linux).
# Never commit, copy or print the private key or its password. Losing them means no app already installed can be
# updated again: keep a backup somewhere safe. Refuses when the key exists.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
dir=$HOME/.config/autoheal
[ -e "$dir/updater.key" ] && { echo "$dir/updater.key exists already" >&2; exit 1; }
mkdir -p "$dir"
chmod 700 "$dir"
umask 077
openssl rand -base64 33 | tr -d '\n' >"$dir/updater.key.password"
(cd "$root/app" && pnpm -s tauri signer generate --ci -w "$dir/updater.key" -p "$(cat "$dir/updater.key.password")" >/dev/null)
chmod 600 "$dir/updater.key" "$dir/updater.key.password"
cp "$dir/updater.key.pub" "$root/app/src-tauri/updater.pub"
echo "Release key made in $dir; public key written to app/src-tauri/updater.pub (commit it)."
echo "Linux CI signing (.github/workflows/linux-deb.yml):"
echo "  gh secret set TAURI_SIGNING_PRIVATE_KEY -R <owner>/<private-repo> < $dir/updater.key"
echo "  gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD -R <owner>/<private-repo> < $dir/updater.key.password"
