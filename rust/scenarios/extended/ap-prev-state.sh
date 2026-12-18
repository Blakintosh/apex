#!/usr/bin/env bash
# AP-PREV-42, -57: what the preview keeps across a restart, and the corner grip's size. The Lighting chip's pick is saved
# in the settings (PreviewLightState) and comes back on the chip; APEX_PREVIEW_LIGHTSTATE overrides it without
# replacing it. The grip's drag saves the right column's width and the preview's height on release, and both come back.
# A script scenario because it restarts the app and reads the settings file; the grip's
# double-click reset to 16:9 is in ap-prev-dock.chase (and the height rule is ap_set_09_*). `chase check` runs it with $C, $DATA and $APP_EXE set.
set -u
fail() { echo "    $*"; $C quit >/dev/null 2>&1; exit 1; }
status() { $C query 'role:status' | python -c "import json,sys;print(' '.join((n.get('value') or '') for n in json.load(sys.stdin)))" | tr -d '\r'; }
await() { for _ in $(seq 1 150); do $C query "$1" 2>/dev/null | grep -q '"visible":true' && return 0; sleep 0.2; done; return 1; }
loaded() { for _ in $(seq 1 200); do status | grep -q ' / '|Restored\|Opened" && return 0; sleep 0.2; done; return 1; }
ui() { python -c "import json,sys;print(json.load(open(sys.argv[1]))[sys.argv[2]])" "$DATA/settings/ui.json" "$1" | tr -d '\r'; }
grip() { $C query 'role:splitter "Resize the preview"' | python -c "import json,sys;b=json.load(sys.stdin)[0]['bounds'];print(round(b[0]),round(b[1]))" | tr -d '\r'; }
restart() { $C quit >/dev/null; for _ in $(seq 1 50); do $C query 'role:status' >/dev/null 2>&1 || break; sleep 0.2; done; }
open() { $C key ctrl-p >/dev/null; $C type "$1" >/dev/null; $C key enter >/dev/null; await "role:tab \"$1\"" || fail "$1 didn't open"; }

unset APEX_PREVIEW_LIGHTSTATE
$C launch app >/dev/null || fail "the app didn't start"
loaded || fail "never loaded"
open wpn_t7_loot_ar_an94_view_meme
await '#preview-lighting' || fail "no lighting chip"

# The lighting pick is saved, and the chip says it after a restart (AP-PREV-42).
[ "$(ui PreviewLightState)" = "Morning" ] || fail "the default state is $(ui PreviewLightState), not Morning"
$C click '#preview-lighting' >/dev/null
await 'role:menuitem "Sunset"' || fail "no Sunset in the menu"
$C click 'role:menuitem "Sunset"' >/dev/null
await 'role:button "Sunset"' || fail "the chip didn't say Sunset"
for _ in $(seq 1 50); do [ "$(ui PreviewLightState)" = "Sunset" ] && break; sleep 0.2; done
[ "$(ui PreviewLightState)" = "Sunset" ] || fail "PreviewLightState is $(ui PreviewLightState)"

# The grip: a drag of (-60, +40) widens the column and heightens the preview, and both are saved on release; a second drag
# of (-20, +10) changes the saved sizes by exactly that (a first drag may start from the unsaved default).
await 'role:splitter "Resize the preview"' || fail "no corner grip"
g0=$(grip)
$C drag 'role:splitter "Resize the preview"' -60 40 >/dev/null
for _ in $(seq 1 50); do [ "$(ui PreviewPaneHeight)" != "None" ] && break; sleep 0.2; done
[ "$(ui PreviewPaneHeight)" != "None" ] || fail "the grip's drag saved no PreviewPaneHeight"
w1=$(ui RightColumnWidth); h1=$(ui PreviewPaneHeight); g1=$(grip)
[ "$g1" != "$g0" ] || fail "the grip didn't move ($g0)"
$C drag 'role:splitter "Resize the preview"' -20 10 >/dev/null
for _ in $(seq 1 50); do [ "$(ui RightColumnWidth)" != "$w1" ] && break; sleep 0.2; done
delta() { python -c "import sys;sys.exit(0 if abs(float(sys.argv[1]) - float(sys.argv[2]) - float(sys.argv[3])) < 0.5 else 1)" "$1" "$2" "$3"; }
delta "$(ui RightColumnWidth)" "$w1" 20 || fail "RightColumnWidth $w1 -> $(ui RightColumnWidth), wanted +20"
delta "$(ui PreviewPaneHeight)" "$h1" 10 || fail "PreviewPaneHeight $h1 -> $(ui PreviewPaneHeight), wanted +10"
g1=$(grip)
sleep 0.5
restart

# After the restart: the chip, the column and the preview height come back.
$C launch app >/dev/null || fail "the app didn't restart"
loaded || fail "never loaded again"
await 'role:tab "wpn_t7_loot_ar_an94_view_meme"' || fail "the tab didn't come back"
await 'role:button "Sunset"' || fail "the lighting state didn't come back"
await 'role:splitter "Resize the preview"' || fail "no corner grip after the restart"
[ "$(grip)" = "$g1" ] || fail "the grip is at $(grip), was at $g1 (the sizes didn't come back)"
restart

# APEX_PREVIEW_LIGHTSTATE wins over the saved state, and doesn't overwrite it.
APEX_PREVIEW_LIGHTSTATE=Night $C launch app >/dev/null || fail "the app didn't restart with the override"
loaded || fail "never loaded with the override"
await 'role:button "Night"' || fail "APEX_PREVIEW_LIGHTSTATE=Night didn't show on the chip"
[ "$(ui PreviewLightState)" = "Sunset" ] || fail "the override replaced the saved state: $(ui PreviewLightState)"
echo "    lighting kept (Sunset), the grip's sizes kept, APEX_PREVIEW_LIGHTSTATE=Night wins without replacing it"
$C quit >/dev/null
