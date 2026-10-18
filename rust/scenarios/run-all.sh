#!/usr/bin/env bash
# Runs the Chase scenarios for Apex in one go, each on a fresh app and fresh fixture data (chase.toml [data]). Three groups:
#   ui        scenarios/smoke/*.chase except smoke.chase: the ~10 tier-2 smoke scenarios (`cargo xtask smoke-ui` runs these)
#   extended  scenarios/extended/: the per-area scenarios and the .sh ones that restart or change the app's environment
#   to        scenarios/to/: the "get me to this screen" scenarios `chase hot` uses
# With --smoke it also runs the release smoke in scenarios/smoke/smoke.chase. Prints one PASS or FAIL line per scenario,
# the failing step under it, and a summary; exits 1 if anything failed.
#
#   scenarios/run-all.sh                          every group, debug build
#   scenarios/run-all.sh --only extended          just the named group(s); repeat --only for more (ui, extended, to)
#   scenarios/run-all.sh --smoke                  also the release smoke run (builds release first; slow)
#   scenarios/run-all.sh --no-build               skip the cargo build (chase check builds anyway; this only saves the first step)
#
# Needs APEX_TEST_BO3 set to a Black Ops III install (read only: the fixture copies deffiles and GDTs from it).
# Run it from anywhere; it works in its own worktree too, because it finds rust/ from its own path.

set -u
here=$(cd "$(dirname "$0")" && pwd)
rust=$(cd "$here/.." && pwd)
smoke=0
build=1
groups=()
while [ $# -gt 0 ]; do
  case "$1" in
    --smoke) smoke=1 ;;
    --no-build) build=0 ;;
    --only) shift; case "${1:-}" in ui|extended|to) groups+=("$1") ;; *) echo "--only takes ui, extended or to" >&2; exit 2 ;; esac ;;
    -h|--help) sed -n '2,15p' "$0"; exit 0 ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
  shift
done
[ ${#groups[@]} = 0 ] && groups=(ui extended to)
wants() { local g; for g in "${groups[@]}"; do [ "$g" = "$1" ] && return 0; done; return 1; }

if [ -z "${APEX_TEST_BO3:-}" ]; then
  echo "Set APEX_TEST_BO3 to the Black Ops III folder (the fixture copies from it, read only)." >&2
  exit 2
fi

# The target folder may be shared by every workspace (build.target-dir): ask cargo rather than assume rust/target.
target=${CARGO_TARGET_DIR:-$(cd "$rust" && cargo metadata --format-version 1 --no-deps --offline | python -c "import json,sys;print(json.load(sys.stdin)['target_directory'])")}
target=${target:-$rust/target}
export CARGO_NET_GIT_FETCH_WITH_CLI=true
# titanium-kit isn't pushed: point the git dependency at the local checkout (see docs/chase.md).
if [ -z "${GIT_CONFIG_COUNT:-}" ]; then
  export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0="url.file:///J:/Github/titanium-kit.insteadOf" \
    GIT_CONFIG_VALUE_0="https://github.com/Blakintosh/titanium-kit"
fi

cd "$rust" || exit 2
if [ "$build" = 1 ]; then
  cargo build -q -p apex -p chase --features apex/chase || { echo "build failed" >&2; exit 2; }
fi
chase="$target/debug/chase.exe"
[ -x "$chase" ] || chase="$target/debug/chase"
[ -x "$chase" ] || { echo "no chase binary under $target/debug" >&2; exit 2; }

log=$(mktemp)
trap 'rm -f "$log"' EXIT
total=0
failed_runs=0
results=()

# Ends any app or stocklib helper this target folder started (a helper can outlive a quit and hold the fixture open,
# which makes the next run's fresh fixture fail). Matches by process name and by its path under this target folder,
# so the shell running this script is never one of them.
target_win=$(cygpath -w "$target" 2>/dev/null || echo "$target")
reap() {
  powershell.exe -NoProfile -Command "Get-CimInstance Win32_Process | Where-Object { \$_.Name -in 'Apex.exe','stocklib.exe','chase.exe' -and \$_.CommandLine -like '*${target_win}*' } | ForEach-Object { Stop-Process -Id \$_.ProcessId -Force -ErrorAction SilentlyContinue }" >/dev/null 2>&1
  sleep 2
}

# Runs one scenario file (or several) as its own `chase check`, so each starts from a clean app and fixture, and
# folds its PASS/FAIL lines into the totals. A file is a separate run so one stuck app can't stop the rest.
run_one() {
  local file=$1
  reap
  # Output goes to a file, not a pipe: an app a scenario leaves running holds a pipe open and would block the loop.
  "$chase" check "$file" > "$log" 2>&1
  local status=$?
  tr -d '\r' < "$log"
  total=$((total + $(grep -cE '^(PASS|FAIL) ' "$log")))
  if [ "$status" != 0 ]; then failed_runs=$((failed_runs + 1)); fi
  results+=("$(grep -E '^(PASS|FAIL) ' "$log")")
}

if wants ui; then
  echo "== scenarios/smoke/ (ui smoke)"
  for file in scenarios/smoke/*.chase; do
    [ -f "$file" ] && [ "$(basename "$file")" != smoke.chase ] && run_one "$file"
  done
  echo
fi
if wants extended; then
  echo "== scenarios/extended/"
  for file in scenarios/extended/*.chase scenarios/extended/*.sh; do
    [ -f "$file" ] && run_one "$file"
  done
  echo
fi
if wants to; then
  echo "== scenarios/to/"
  for file in scenarios/to/*.chase; do
    [ -f "$file" ] && run_one "$file"
  done
  echo
fi

if [ "$smoke" = 1 ]; then
  cargo build --release -q -p apex -p chase --features apex/chase || { echo "release build failed" >&2; exit 2; }
  release_chase="$target/release/chase.exe"
  [ -x "$release_chase" ] || release_chase="$target/release/chase"
  echo "== scenarios/smoke (release)"
  reap
  (cd "$rust/scenarios/smoke" && "$release_chase" check smoke.chase > "$log" 2>&1)
  status=$?
  tr -d '\r' < "$log"
  cd "$rust" || exit 2
  total=$((total + $(grep -cE '^(PASS|FAIL) ' "$log")))
  if [ "$status" != 0 ]; then failed_runs=$((failed_runs + 1)); fi
  results+=("$(grep -E '^(PASS|FAIL) ' "$log")")
  echo
fi

echo "== summary"
passed=$(printf '%s\n' "${results[@]}" | grep -c '^PASS ' || true)
failed=$(printf '%s\n' "${results[@]}" | grep -c '^FAIL ' || true)
printf '%s\n' "${results[@]}" | grep -E '^(PASS|FAIL) ' | sed -E 's/ \(.*\)$//; s#\\#/#g' | awk '{printf "  %-4s %s\n", $1, $2}'
echo "$total scenarios: $passed passed, $failed failed"
[ "$failed" = 0 ] && [ "$failed_runs" = 0 ]
