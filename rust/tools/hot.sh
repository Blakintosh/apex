#!/bin/sh
# Runs Apex under `dx serve --hot-patch`: it builds once, then every change saved to the `apex` crate is compiled and
# patched into the running app in seconds, with its state kept (docs/rust/hot-patching.md). An agent (or you) edits
# files in this checkout while you use the app.
#
#   sh tools/hot.sh              # your own install and settings, as Apex.exe would use them
#   sh tools/hot.sh --fixture    # the scratch install Chase scenarios use (needs APEX_TEST_BO3, as for `chase check`)
#   sh tools/hot.sh -- --interactive false   # anything after `--` goes to dx
#
# Chase is wired in: once the app is up, the line "chase: …" names the chase.exe to drive it with
# (`<that path> tree`, `shot`, `click`, …), so an agent can see the running window. Press `r` in dx to rebuild (a change
# to a struct's fields, to `main`, or to an `ap-*` crate or Titanium needs one); Ctrl+C ends it.
#
# Needs dx from titanium-kit's `sh tools/install-dx.sh` (dioxus-cli 0.7.10 with its Windows fix; stock dx crashes Apex
# on the first patch). Cargo runs 4 jobs, so the machine stays usable; set CARGO_BUILD_JOBS to change it.
set -u
RUST="$(cd "$(dirname "$0")/.." && pwd)"
cd "$RUST" || exit 1
command -v dx >/dev/null 2>&1 || { echo "hot: dx not found; run titanium-kit's sh tools/install-dx.sh"; exit 2; }
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"

FIXTURE=""
[ "${1:-}" = "--fixture" ] && { FIXTURE=1; shift; }
[ "${1:-}" = "--" ] && shift
if [ -n "$FIXTURE" ]; then
  # The variables chase.toml's [env] sets, on the folder `chase launch app` uses; made from APEX_TEST_BO3 if missing.
  DATA="$RUST/target/chase-data/Apex"
  if [ ! -d "$DATA/install" ]; then
    [ -n "${APEX_TEST_BO3:-}" ] || { echo "hot: set APEX_TEST_BO3 to the Black Ops III folder the fixture copies from"; exit 2; }
    mkdir -p "$DATA"
    powershell -NoProfile -ExecutionPolicy Bypass -File xtask/fake-install/make.ps1 -Data "$(cygpath -w "$DATA")" || exit 1
  fi
  W="$(cygpath -w "$DATA")"
  export APEX_FIXTURE_DIR="$W" STOCKLIB_PATH="$W\\stocklib" BO3MODTOOLS_STOCK_DIR="$W\\stock" APEX_BO3_ROOT="$W\\install" \
    APEX_WRITE_ROOT="$W" APEX_DATA_DIR="$W\\data" APEX_SETTINGS_DIR="$W\\settings" APEX_SESSION_DIR="$W\\session" \
    APEX_BACKUP_DIR="$W\\backups" APEX_TOOLSGFX_CACHE_DIR="$W\\toolsgfx" APEX_LINK_PIPE="Apex.Links.hot" \
    APEX_EXTENSIONS_DIR="$W\\extensions" GSCODE_UPDATE_FEED="$W\\update-feed.json"
fi

# Chase: its CLI finds the app's probe beside its own exe, and `current` names the session to talk to (what
# `chase launch` writes). dx starts the app from its own folder, so chase.exe is copied there and `current` follows
# each start of the app (a rebuild starts a new process).
APP="$RUST/target/dx/Apex/debug/windows/app"
# Built as chase.toml builds it (`-p chase` alone trips cargo over the kit's `paths` override).
[ -x "$RUST/target/debug/chase.exe" ] || cargo build -q -p apex -p chase --features apex/chase || exit 1
(
  last=""
  while kill -0 $$ 2>/dev/null; do
    sleep 2
    [ -d "$APP/chase-sessions" ] || continue
    [ -f "$APP/chase.exe" ] || cp "$RUST/target/debug/chase.exe" "$APP/"
    newest="$(ls -t "$APP"/chase-sessions/*.json 2>/dev/null | head -1)"
    [ -n "$newest" ] && [ "$newest" != "$last" ] || continue
    basename "$newest" .json > "$APP/chase-sessions/current"
    last="$newest"
    echo "chase: $APP/chase.exe (session $(basename "$newest" .json))"
  done
) &

dx serve --hot-patch -p apex --features "hot-reload chase" --platform windows \
  "--rustc-args=-Clink-arg=/STACK:33554432" "$@"
