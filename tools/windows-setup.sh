#!/bin/bash
# Fetches the Authenticode-signed Windows setup of <version> from the laptop, once sign-<version>.ps1 has run there
# (tools/build-installer.ps1, docs/signing.md), checks it is the very file the laptop signed and verified, then makes
# its update signature (tools/sign-update.sh). In that order: the .sig must cover the final, signed file.
#   tools/windows-setup.sh 0.8.0 [dir]     -> <dir>/Autoheal_0.8.0_x64-setup.exe + .sig (default target/windows)
# AUTOHEAL_WIN_HOST (default lab-pc) and AUTOHEAL_WIN_DIR (default C:/autoheal-dev): the laptop and its checkout.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
[ $# -ge 1 ] && [ $# -le 2 ] || { echo "usage: tools/windows-setup.sh <version> [dir]" >&2; exit 2; }
v=$1
out=${2:-$root/target/windows}
host=${AUTOHEAL_WIN_HOST:-lab-pc}
mkdir -p "$out"
scp -q "$host:${AUTOHEAL_WIN_DIR:-C:/autoheal-dev}/sign-$v.json" "$out/sign-$v.json"
# The laptop's own record: path, SHA-256 and `signtool verify /pa` of the signed setup.
rec=$(python3 -I - "$out/sign-$v.json" "$v" <<'EOF'
import json, sys
r = json.load(open(sys.argv[1], encoding="utf-8-sig"))
if r.get("version") != sys.argv[2]:
    sys.exit(f"sign-{sys.argv[2]}.json is for version {r.get('version')}")
name = r["setup"].replace("\\", "/").rsplit("/", 1)[-1]
if not r.get("verified", {}).get(name):
    sys.exit(f"{name} did not verify as signed on the laptop")
print(r["setup"].replace("\\", "/"), r["sha256"].lower())
EOF
)
read -r src sum <<<"$rec"
dest="$out/Autoheal_${v}_x64-setup.exe"
scp -q "$host:$src" "$dest"
[ "$(shasum -a 256 "$dest" | cut -d' ' -f1)" = "$sum" ] || { echo "$dest is not the file the laptop signed" >&2; exit 1; }
"$root/tools/sign-update.sh" "$dest" "$v" >/dev/null
echo "$dest"
echo "$dest.sig"
