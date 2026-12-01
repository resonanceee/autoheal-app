#!/bin/bash
# Launcher + icons for an unbundled Linux build (target/release/autoheal-app, no .deb), for the desktop user, in
# ~/.local/share. GNOME matches the window to this entry by StartupWMClass (GTK's WM_CLASS instance is the binary's
# name), so the dock, Alt+Tab and the app grid show the hicolor icons instead of the window's own one.
# Usage: tools/linux/install-desktop-entry.sh [path/to/autoheal-app]   (default: this repo's release build)
# Undo:  rm ~/.local/share/applications/autoheal-app.desktop ~/.local/share/icons/hicolor/*/apps/autoheal-app.png
set -eu
repo=$(cd "$(dirname "$0")/../.." && pwd)
icons=$repo/app/src-tauri/icons
bin=$(realpath "${1:-$repo/app/src-tauri/target/release/autoheal-app}")
[ -x "$bin" ] || { echo "not an executable: $bin (build it first, see README.md)" >&2; exit 1; }
data=${XDG_DATA_HOME:-$HOME/.local/share}

for pair in 32x32:32x32.png 128x128:128x128.png 256x256:128x128@2x.png 512x512:icon.png; do
  install -Dm644 "$icons/${pair#*:}" "$data/icons/hicolor/${pair%%:*}/apps/autoheal-app.png"
done

# Exec is quoted for the Desktop Entry spec (a path with spaces); the WM class is the binary's file name.
install -Dm644 /dev/stdin "$data/applications/autoheal-app.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Autoheal
Comment=Fixes common computer problems
Exec="$bin"
Icon=autoheal-app
Terminal=false
Categories=Utility;System;
StartupNotify=true
StartupWMClass=$(basename "$bin")
EOF

# Optional caches: GNOME also notices the new files by itself.
command -v gtk-update-icon-cache >/dev/null && gtk-update-icon-cache -qtf "$data/icons/hicolor" || true
command -v update-desktop-database >/dev/null && update-desktop-database -q "$data/applications" || true
echo "installed: $data/applications/autoheal-app.desktop -> $bin"
