#!/usr/bin/env bash
# Runs every Chase scenario for Apex in one go: the top-level scenarios/*.chase and *.sh (what `chase check` runs), the
# "get me to this screen" scenarios in scenarios/to/, and with --smoke the release smoke run in scenarios/smoke/.
# Each scenario gets a fresh app on fresh fixture data (chase.toml [data]). Prints one PASS or FAIL line per scenario,
# the failing step under it, and a summary; exits 1 if anything failed.
#
#   scenarios/run-all.sh            debug build, every scenario except smoke
#   scenarios/run-all.sh --smoke    also the release smoke run (builds release first; slow)
#   scenarios/run-all.sh --no-build skip the cargo build (chase check builds anyway; this only saves the first step)
#
# Needs APEX_TEST_BO3 set to a Black Ops III install (read only: the fixture copies deffiles and GDTs from it).
# Run it from anywhere; it works in its own worktree too, because it finds rust/ from its own path.

set -u
here=$(cd "$(dirname "$0")" && pwd)
rust=$(cd "$here/.." && pwd)
smoke=0
build=1
for arg in "$@"; do
  case "$arg" in
    --smoke) smoke=1 ;;
    --no-build) build=0 ;;
    -h|--help) sed -n '2,11p' "$0"; exit 0 ;;
    *) echo "unknown option: $arg" >&2; exit 2 ;;
  esac
done

if [ -z "${APEX_TEST_BO3:-}" ]; then
  echo "Set APEX_TEST_BO3 to the Black Ops III folder (the fixture copies from it, read only)." >&2
  exit 2
fi

target=${CARGO_TARGET_DIR:-$rust/target}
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

echo "== scenarios/ (top level)"
for file in scenarios/*.chase scenarios/*.sh; do
  [ -f "$file" ] && run_one "$file"
done
echo
echo "== scenarios/to/"
for file in scenarios/to/*.chase; do
  [ -f "$file" ] && run_one "$file"
done
echo

if [ "$smoke" = 1 ]; then
  cargo build --release -q -p apex -p chase --features apex/chase || { echo "release build failed" >&2; exit 2; }
  release_chase="$target/release/chase.exe"
  [ -x "$release_chase" ] || release_chase="$target/release/chase"
  echo "== scenarios/smoke (release)"
  reap
  (cd "$rust/scenarios/smoke" && "$release_chase" check > "$log" 2>&1)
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
