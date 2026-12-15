#!/bin/bash
# Writes latest.json, the update manifest at https://autoheal.app/latest.json (next to version.json), from the signed
# update packages of <version> in <dir> (the site's src/static/download):
#   Autoheal-<v>.app.tar.gz + .sig                     macOS, Apple silicon (tools/build-macos.sh)
#   Autoheal_<v>_x64-setup.exe + .sig                   Windows (tools/build-installer.ps1, its sign-<v>.ps1 at the
#                                                       laptop, then tools/windows-setup.sh <v> on this Mac)
#   Autoheal_<v>_amd64.deb + .sig, Autoheal_<v>_arm64.deb + .sig   Linux (the v* CI run, linux-deb.yml)
# One static file serves every OS: Tauri's updater (Windows, macOS) takes `<os>-<arch>`, the Linux service
# `linux-<arch>-deb` (crates/cli/src/update.rs). Each .sig must be made for <version>. A package that is missing is left
# out with a warning (that OS then finds no update).
#   tools/latest-json.sh 0.5.1 ../autoheal-site/src/static/download > ../autoheal-site/src/static/latest.json
# AUTOHEAL_UPDATE_BASE (default https://autoheal.app): where the packages are served, for a test server.
set -euo pipefail
[ $# = 2 ] || { echo "usage: tools/latest-json.sh <version> <dir>" >&2; exit 2; }
python3 -I - "$1" "$2" "${AUTOHEAL_UPDATE_BASE:-https://autoheal.app}" <<'EOF'
import base64, datetime, json, os, sys
version, folder, base = sys.argv[1:]
packages = {
    # One universal app (tools/build-macos.sh): Apple silicon and Intel Macs ask for their own key.
    "darwin-aarch64": f"Autoheal-{version}.app.tar.gz",
    "darwin-x86_64": f"Autoheal-{version}.app.tar.gz",
    "windows-x86_64": f"Autoheal_{version}_x64-setup.exe",
    "linux-x86_64-deb": f"Autoheal_{version}_amd64.deb",
    "linux-aarch64-deb": f"Autoheal_{version}_arm64.deb",
}
platforms = {}
for key, name in packages.items():
    path = os.path.join(folder, name)
    if not os.path.isfile(path):
        print(f"latest.json: no {name}, {key} gets no update", file=sys.stderr)
        continue
    try:
        sig = open(path + ".sig").read().strip()
    except OSError:
        sys.exit(f"{name} has no .sig: tools/sign-update.sh {path} {version}")
    # Not a check of the signature itself (the app does that), just that it was made for this version.
    if f"\tversion:{version}\n" not in base64.b64decode(sig).decode():
        sys.exit(f"{name}.sig was not signed for {version}")
    platforms[key] = {"signature": sig, "url": f"{base}/download/{name}"}
if not platforms:
    sys.exit(f"no update packages for {version} in {folder}")
now = datetime.datetime.now(datetime.timezone.utc).replace(microsecond=0).isoformat().replace("+00:00", "Z")
print(json.dumps({"version": version, "pub_date": now, "platforms": platforms}, indent=2))
EOF
