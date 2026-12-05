#!/bin/bash
# Builds the experimental Linux .deb (Ubuntu/Debian, the host's architecture): the GUI (/usr/bin/autoheal-app, desktop
# entry, icons) and the root service (/usr/bin/autoheal, systemd unit autoheal.service; enabled and started by postinst,
# stopped by prerm; purge deletes /var/lib/autoheal but keeps per-user data: ~/.local/share/com.autoheal.app,
# ~/.local/state/autoheal). Release build only: never the `lab` or `baked-key` features; the
# assistant uses the hosted proxy. Build on the oldest Ubuntu to support (22.04) so the glibc floor stays low.
# Needs: cargo, pnpm, the Tauri prerequisites (libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev
# libxdo-dev libssl-dev build-essential file), and for the chat's speech to text libasound2-dev (ALSA, cpal), cmake and
# clang (whisper.cpp, whisper-rs-sys). The deb depends on ALSA's runtime (libasound2t64 since Ubuntu 24.04).
# Output: app/src-tauri/target/release/bundle/deb/Autoheal_<ver>_<arch>.deb
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
deb=$root/tools/linux/deb
target=${CARGO_TARGET_DIR:-$root/target}
unset AUTOHEAL_BAKED_OPENROUTER_KEY
# The service checks "Update now" packages against the release key (crates/cli/src/update.rs). A test build sets
# AUTOHEAL_UPDATE_BASE (its own server) and AUTOHEAL_UPDATE_PUBKEY (its own key); never publish one.
[ -s "$root/app/src-tauri/updater.pub" ] || [ -n "${AUTOHEAL_UPDATE_PUBKEY:-}" ] || { echo "app/src-tauri/updater.pub is empty: run tools/updater-key.sh" >&2; exit 1; }
export AUTOHEAL_BUILD
AUTOHEAL_BUILD="$(git -C "$root" rev-parse --short HEAD 2>/dev/null || echo local)-$(date -u +%Y%m%d%H%M%S)"

cargo build --release --locked -p autoheal --manifest-path "$root/Cargo.toml"
exe=$target/release/autoheal
# Release gate (as tools/build-macos.sh): a lab build pauses the watcher on LAB_LOCK and serves other sockets.
for bad in LAB_LOCK autoheal-lab AUTOHEAL_PIPE sk-or-v1; do
  if LC_ALL=C grep -q -a -F "$bad" "$exe"; then echo "$exe contains '$bad': lab or key-baked build, refusing to ship it" >&2; exit 1; fi
done

cfg=$(cat <<EOF
{"bundle": {
  "publisher": "Autoheal",
  "category": "Utility",
  "shortDescription": "Autoheal (experimental beta): finds and fixes common computer problems",
  "longDescription": "Experimental beta for Linux. A desktop app and a root service (autoheal.service) that find and fix common computer problems.",
  "linux": {"deb": {
    "section": "admin",
    "depends": ["libasound2t64 | libasound2"],
    "files": {
      "/usr/bin/autoheal": "$exe",
      "/usr/lib/systemd/system/autoheal.service": "$deb/autoheal.service"
    },
    "postInstallScript": "$deb/postinst",
    "preRemoveScript": "$deb/prerm",
    "postRemoveScript": "$deb/postrm"
  }}
}}
EOF
)
# tauri.conf.json's beforeBuildCommand builds the frontend (pnpm build).
cd "$root/app"
pnpm install --frozen-lockfile
pnpm tauri build --ci --bundles deb --config "$cfg"
ls "$root"/app/src-tauri/target/release/bundle/deb/*.deb
