#!/bin/bash
# Signs an update package with the release key: writes <file>.sig, bound to <version> (the app and the Linux service
# refuse a signature made for another version than latest.json announces).
#   tools/sign-update.sh target/macos/Autoheal-0.5.1.app.tar.gz 0.5.1
# Key: ~/.config/autoheal/updater.key and its password file (tools/updater-key.sh). TAURI_SIGNING_PRIVATE_KEY (the key
# itself) or TAURI_SIGNING_PRIVATE_KEY_PATH, and TAURI_SIGNING_PRIVATE_KEY_PASSWORD override them (CI, test keys).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
[ $# = 2 ] || { echo "usage: tools/sign-update.sh <file> <version>" >&2; exit 2; }
file=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
dir=$HOME/.config/autoheal
# A Windows setup gets its update signature after its Authenticode signature (docs/signing.md), never before: signing
# changes the file, so a .sig made earlier would not match the published setup. AUTOHEAL_UNSIGNED_SETUP=1 lets an
# unsigned one through (test builds).
if [[ "$file" == *.exe ]] && [ "${AUTOHEAL_UNSIGNED_SETUP:-}" != 1 ] && ! python3 -I - "$file" <<'EOF'
import struct, sys
d = open(sys.argv[1], "rb").read()
opt = struct.unpack_from("<I", d, 0x3C)[0] + 24  # PE header: "PE\0\0" + COFF header, then the optional header
dirs = opt + (96 if struct.unpack_from("<H", d, opt)[0] == 0x10B else 112)  # PE32 or PE32+
sys.exit(struct.unpack_from("<II", d, dirs + 4 * 8)[1] == 0)  # data directory 4: the certificate table
EOF
then
  echo "$file has no Authenticode signature: sign it on the Windows laptop first (docs/signing.md)" >&2
  exit 1
fi
if [ -z "${TAURI_SIGNING_PRIVATE_KEY:-}" ]; then
  export TAURI_SIGNING_PRIVATE_KEY_PATH=${TAURI_SIGNING_PRIVATE_KEY_PATH:-$dir/updater.key}
  [ -f "$TAURI_SIGNING_PRIVATE_KEY_PATH" ] || { echo "no update signing key at $TAURI_SIGNING_PRIVATE_KEY_PATH (tools/updater-key.sh)" >&2; exit 1; }
fi
if [ -z "${TAURI_SIGNING_PRIVATE_KEY_PASSWORD+x}" ]; then
  TAURI_SIGNING_PRIVATE_KEY_PASSWORD=$(cat "$dir/updater.key.password")
  export TAURI_SIGNING_PRIVATE_KEY_PASSWORD
fi
(cd "$root/app" && pnpm -s tauri signer sign --app-version "$2" "$file" >/dev/null)
echo "$file.sig"
