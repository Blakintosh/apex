#!/usr/bin/env bash
# The design shots: every screen and state the design passes look at (docs/rust/design-direction.md), captured at
# three window widths in graphite, and at the middle width in light as well. Run from rust/ after
#   cargo build -q -p apex -p chase --features apex/chase
#
#   scenarios/design/shots.sh <out-dir> [state-prefix]     e.g. target/chase/p1, or target/chase/p1 s02 for one state
#
# Needs APEX_TEST_BO3 (the fixture copies from it). Each width gets a fresh app on a fresh fixture, so no state leaks.
set -u
out=${1:?out dir}
only=${2:-}
here=$(cd "$(dirname "$0")" && pwd)
C=target/debug/chase
mkdir -p "$out"

q() { "$C" "$@" >/dev/null 2>&1; }
pause() { powershell -NoProfile -Command "Start-Sleep -Milliseconds ${1:-400}"; }
size() { powershell -NoProfile -ExecutionPolicy Bypass -File "$here/resize.ps1" -ProcessId "$(cat target/debug/chase-sessions/current)" -Width "$1" -Height "$2"; pause 500; }
shot() { # shot <state>: the current theme at this width
  [ -n "$only" ] && case "$1" in "$only"*) ;; *) return ;; esac
  # The pointer rests on the status bar unless the state is about the pointer, so no hover or tooltip leaks in.
  case "$1" in *hover*|*menu*) ;; *) q hover '#menu-bar' ;; esac
  pause 350
  q capture --out "$out/$1-$W.png"
  if [ "$W" = 1600 ]; then q set theme light; pause 350; q capture --out "$out/$1-$W-light.png"; q set theme graphite; fi
}
open() { q key ctrl-p; q type "$1"; pause 500; q key enter; q wait "role:tab \"$1\""; q double-click "role:tab \"$1\""; pause 600; }
cmd() { q key ctrl-shift-p; q type "$1"; pause 400; q key enter; pause 300; }
esc() { q key escape; q key escape; }

run() {
  W=$1
  q quit
  q launch app --fresh --size 1600x950
  q wait '#status-field-assets'
  q set theme graphite
  size "$1" "$2"

  shot s01-empty

  # The asset list with every group shut, then one open; a long list.
  q click 'role:rowheader "ar_an94"'; q click 'role:rowheader "bulletweapon"'
  shot s02-list-open
  q hover 'role:treeitem "ar_an94_zm"'
  shot s03-list-hover

  # A filter that matches nothing, then Clear.
  q click 'role:textinput "Name filter"'; q type zzzz_nothing_matches
  shot s04-list-no-match
  q key ctrl-a; q type an94
  shot s05-list-filtered
  q click 'role:button "Clear"'

  # A weapon: the long form.
  open ar_an94_zm
  q click "role:button \"Don't load\""
  shot s06-weapon
  q click 'role:textinput "Display Name"'
  shot s07-field-focus
  q type " with a very long display name that runs past the end of its field to see what overflow does here"
  shot s08-field-long-changed
  q key ctrl-z; q key ctrl-z
  q key ctrl-f; q type reload
  shot s09-form-filtered
  q key ctrl-a; q type zzzz
  shot s10-form-no-match
  esc
  cmd "Show properties with problems"
  shot s11-problems
  cmd "Show changed properties"
  shot s11b-changed-empty
  cmd "Show all properties"

  # Floating layers.
  q key ctrl-p; q type an94; pause 500
  shot s12-palette
  esc
  q key ctrl-shift-p; pause 400
  shot s13-commands
  esc
  q click '#menu-view'; q hover 'role:menuitem "Theme"'
  shot s14-menu
  esc
  q key ctrl-n; pause 400
  shot s15-new-asset
  esc

  # Compare, other asset types.
  q key ctrl-d; q wait '#compare-grid'
  shot s16-compare
  esc; q key escape
  open t7_loot_melee_bowie_view_ub
  shot s17-xmodel
  open mtl_fan_palm_tree_bark_01
  shot s18-material
  open entity_rifle_player
  shot s19-matrix
  open vm_an94_t7_reload
  shot s20-xanim
  open h1_ak47_mp
  shot s21-kick-table
  # Many tabs open: the strip's overflow.
  shot s22-many-tabs
  q quit
}

run 1100 720
run 1600 950
run 2200 1250
ls "$out" | wc -l
