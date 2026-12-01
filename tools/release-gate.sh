#!/bin/bash
# The release gate for the commit checked out: unit tests (cargo test --workspace), the app's checks (pnpm check, pnpm
# test), then the live suite of every tester-reported conversation on the real models (eval/gate.py: cases in
# eval/gate/cases, 3 runs each). Writes eval/results/gate-<short commit>.{md,json}; exit 0 only when all of it passed.
# tools/tag-release.sh tags a version only with a passing full report for that exact commit.
#
#   OPENROUTER_API_KEY=... tools/release-gate.sh                 # full gate
#   OPENROUTER_API_KEY=... tools/release-gate.sh --smoke         # quick live check (1 run, critical cases): never tags
#   tools/release-gate.sh --runs 5 --budget 5                    # any eval/gate.py option passes through
#
# The key is read from the environment only (never printed or saved). Run on a clean tree: a report made with
# uncommitted changes is marked dirty and does not count for tagging.
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"

keyfile=${AUTOHEAL_TEST_KEY_FILE:-$HOME/.config/autoheal/test.env}
if [ -z "${OPENROUTER_TEST_KEY:-}" ] && [ ! -f "$keyfile" ] && [ -z "${OPENROUTER_API_KEY:-}" ]; then
    echo "No test key: set OPENROUTER_TEST_KEY, or put OPENROUTER_API_KEY=... in $keyfile (a separate key from the beta service's)." >&2
    exit 2
fi
[ -n "$(git status --porcelain --untracked-files=no)" ] && echo "note: uncommitted changes; this report will not count for tagging." >&2

echo "== cargo test --workspace"
cargo test -q --workspace

echo "== app: pnpm check, pnpm test"
(cd app && pnpm -s check && pnpm -s test)

echo "== live suite (eval/gate.py $*)"
python3 -I eval/gate.py "$@"
