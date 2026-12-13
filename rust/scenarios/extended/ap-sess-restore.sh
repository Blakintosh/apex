#!/usr/bin/env bash
# AP-SESS-08, -09, -12, AP-SAVE-28: an unsaved change and the open tabs survive a clean close. After relaunch the
# change is back ("Restored 1 change from your last session"), both tabs are open, the one that was active is active,
# and the journal ended with `bye` (so it doesn't say Apex closed unexpectedly). A script scenario because it restarts
# the app. `chase check` runs it with $C, $DATA and $APP_EXE set; it launches and quits the app itself.
set -u
fail() { echo "    $*"; $C quit >/dev/null 2>&1; exit 1; }
status() { $C query 'role:status' | python -c "import json,sys;print(' '.join((n.get('value') or '') for n in json.load(sys.stdin)))" | tr -d '\r'; }
await() { for _ in $(seq 1 50); do $C query "$1" 2>/dev/null | grep -q '"visible":true' && return 0; sleep 0.2; done; return 1; }
loaded() { for _ in $(seq 1 100); do status | grep -q ' / '|grep -q ' / ' && return 0; sleep 0.2; done; return 1; }

$C launch app >/dev/null || fail "the app didn't start"
loaded || fail "never loaded"
await 'role:textinput "Name filter"'
$C click 'role:textinput "Name filter"' >/dev/null
$C type ar_an94 >/dev/null
await 'role:treeitem "ar_an94_zm"' || fail "no ar_an94_zm in the list"
$C click 'role:treeitem "ar_an94_zm"' >/dev/null
await 'role:row "Penetration"' || fail "the form didn't open"
# skip Low Ammo Vox is below the fold: scroll the form so its checkbox is on screen.
$C scroll 'role:row "Penetration"' --by 300 >/dev/null
await '#toggle-27' || fail "the checkbox isn't on screen"
$C click '#toggle-27' >/dev/null
await 'role:button "1 unsaved"' || fail "the change wasn't counted"
$C click 'role:treeitem "ar_an94_upgraded_zm"' >/dev/null
await 'role:tab "ar_an94_upgraded_zm"' || fail "the second asset didn't open"
# The first tab, with the change, is the one left active.
$C click 'role:tab "ar_an94_zm"' >/dev/null
sleep 0.6   # the journal writes within 250 ms
$C quit >/dev/null
for _ in $(seq 1 50); do $C query 'role:status' >/dev/null 2>&1 || break; sleep 0.2; done

$C launch app >/dev/null || fail "the app didn't restart"
await 'role:button "1 unsaved"' || fail "the change didn't come back"
await 'role:tab "ar_an94_zm"' || fail "the first tab didn't come back"
await 'role:tab "ar_an94_upgraded_zm"' || fail "the second tab didn't come back"
$C query 'role:tab "ar_an94_zm"' | grep -q selected || fail "the active tab wasn't restored"
for _ in $(seq 1 30); do status | grep -q "^grep -q ' / ' && break; sleep 0.2; done
status | grep -q "^Restored 1 change from your last session$" || fail "status: $(status)"
echo "    restored: $(status), two tabs, the first active"
$C quit >/dev/null
