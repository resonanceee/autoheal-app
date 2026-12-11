#!/bin/bash
# Tags a release, only after a green release gate on that exact commit.
#
#   tools/tag-release.sh 0.4.6
#
# 1. Sets the version everywhere (Cargo.toml, app/package.json, app/src-tauri/Cargo.toml, tauri.conf.json and both
#    Cargo.lock files) and commits "Version 0.4.6", unless HEAD already has it.
# 2. Refuses unless eval/results/gate-<short HEAD>.json is a full (not smoke, not partial) run of this commit, on a clean
#    tree, that passed. Without one it says to run tools/release-gate.sh; run tag-release.sh again afterwards (the
#    version commit is kept, so the gate runs on what gets tagged).
# 3. Tags v0.4.6 (annotated). Pushing stays a separate step: git push origin phase1 v0.4.6.
# After the builds (docs/signing.md): Mac tools/build-macos.sh with the Developer ID (signs, notarizes, staples, makes the
# update .sig); Windows tools/build-installer.ps1, then sign-<version>.ps1 at the laptop (Authenticode), then
# tools/windows-setup.sh <version> here (fetches the signed setup, makes its update .sig). Copy the packages and their
# .sig files into the site's src/static/download and write its latest.json (tools/latest-json.sh) with version.json.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
v=${1:-}
[[ "$v" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "usage: tools/tag-release.sh <major.minor.patch>" >&2; exit 2; }
git rev-parse -q --verify "refs/tags/v$v" >/dev/null && { echo "tag v$v already exists" >&2; exit 1; }
[ -z "$(git status --porcelain --untracked-files=no)" ] || { echo "uncommitted changes: commit or stash them first" >&2; exit 1; }
[ -s app/src-tauri/updater.pub ] || { echo "app/src-tauri/updater.pub is empty: run tools/updater-key.sh and commit it (no update could be installed)" >&2; exit 1; }

current=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
if [ "$current" != "$v" ]; then
    echo "== version $current -> $v"
    sed -i.bak "s/^version = \"$current\"/version = \"$v\"/" Cargo.toml app/src-tauri/Cargo.toml
    sed -i.bak "s/\"version\": \"$current\"/\"version\": \"$v\"/" app/package.json app/src-tauri/tauri.conf.json
    rm -f Cargo.toml.bak app/src-tauri/Cargo.toml.bak app/package.json.bak app/src-tauri/tauri.conf.json.bak
    cargo update -q --workspace
    (cd app/src-tauri && cargo update -q -p autoheal-app)
    git add Cargo.toml Cargo.lock app/package.json app/src-tauri/Cargo.toml app/src-tauri/Cargo.lock app/src-tauri/tauri.conf.json
    git commit -q -m "Version $v"
fi

head=$(git rev-parse HEAD)
short=$(git rev-parse --short HEAD)
report=eval/results/gate-$short.json
ok=$(python3 -I - "$report" "$head" <<'EOF'
import json, sys
path, head = sys.argv[1], sys.argv[2]
try:
    r = json.load(open(path))
except (OSError, ValueError):
    print("missing"); sys.exit()
why = [w for w, bad in [("another commit", r.get("commit") != head), ("smoke run", r.get("mode") != "full"), ("partial run (--only)", bool(r.get("only"))),
                        ("uncommitted changes", r.get("dirty")), ("failed", not r.get("passed"))] if bad]
print("ok" if not why else ", ".join(why))
EOF
)
if [ "$ok" != "ok" ]; then
    echo "No green release gate for $short ($report: $ok)." >&2
    echo "Run: OPENROUTER_API_KEY=... tools/release-gate.sh   then tools/tag-release.sh $v again." >&2
    exit 1
fi
git tag -a "v$v" -m "Version $v (release gate: $report)"
echo "tagged v$v at $short (gate passed). Push: git push origin phase1 v$v"
