#!/usr/bin/env bash
# AP-SAVE-15: a GDT another program holds open. Ctrl+S names the file in a banner with Retry and keeps the change;
# once the program lets go, Retry saves it. A script scenario because the holder is a second program. `chase check`
# runs it with the app stopped and $C, $DATA and $APP_EXE set; it launches and quits the app itself.
set -u
fail() { echo "    $*"; $C quit >/dev/null 2>&1; [ -n "${HOLDER:-}" ] && taskkill //F //PID "$HOLDER" >/dev/null 2>&1; exit 1; }
status() { $C query 'role:status' | python -c "import json,sys;print(' '.join((n.get('value') or '') for n in json.load(sys.stdin)))" | tr -d '\r'; }
# Waits (up to 10 s) for something matching the selector to be visible.
await() { for _ in $(seq 1 50); do $C query "$1" 2>/dev/null | grep -q '"visible":true' && return 0; sleep 0.2; done; return 1; }
# Nothing unsaved: the session chip and its Save button are gone (AP-SHELL-18).
gone() { for _ in $(seq 1 50); do $C query "$1" 2>/dev/null | grep -q '"visible":true' || return 0; sleep 0.2; done; return 1; }
GDT="$DATA/install/source_data/ar_an94.gdt"
WIN=$(cygpath -w "$GDT")

$C launch app >/dev/null || fail "the app didn't start"
await 'role:status'; for _ in $(seq 1 50); do status | grep -q ' / ' && break; sleep 0.2; done
$C click 'role:textinput "Name filter"' >/dev/null
$C type ar_an94_zm >/dev/null
await 'role:treeitem "ar_an94_zm"' || fail "no ar_an94_zm in the list"
$C click 'role:treeitem "ar_an94_zm"' >/dev/null
await 'role:row "Penetration"' || fail "the form didn't open"
# skip Low Ammo Vox is below the fold: scroll the form so its checkbox is on screen.
$C scroll 'role:row "Penetration"' --by 300 >/dev/null
await '#toggle-27' || fail "the checkbox isn't on screen"
$C click '#toggle-27' >/dev/null
await 'role:button "1 unsaved"' || fail "the change wasn't counted"

# The holder opens the GDT for writing and lets others only read it, as an editor with the file open would: Apex can
# read it but not replace it. It writes its pid for us to end it.
rm -f "$DATA/holder.pid"
powershell -NoProfile -Command "\$f=[IO.File]::Open('$WIN','Open','ReadWrite','Read'); Set-Content '$(cygpath -w "$DATA/holder.pid")' \$PID; Start-Sleep 300" &
for _ in $(seq 1 50); do [ -s "$DATA/holder.pid" ] && break; sleep 0.2; done
HOLDER=$(tr -d '\r\n ' < "$DATA/holder.pid")
[ -n "$HOLDER" ] || fail "the holder didn't start"

$C key ctrl-s >/dev/null
await 'role:button "Retry"' || fail "no Retry banner; status: $(status)"
banner=$($C tree 2>&1 | grep -i "Group alert-" | tr -d '')
echo "    banner: $banner"
echo "$banner" | grep -q "open in another program" || fail "the banner should say the file is open elsewhere"
$C query 'role:button "1 unsaved"' | grep -q unsaved || fail "the change should still be unsaved"
echo "    locked: Retry banner shown, change kept; status: $(status)"

taskkill //F //PID "$HOLDER" >/dev/null 2>&1; HOLDER=
sleep 0.5
$C click 'role:button "Retry"' >/dev/null
gone '#title-save' || fail "Retry didn't save; status: $(status)"
[ "$(status)" = "Saved 1 asset in 1 GDT" ] || fail "status after Retry: $(status)"
echo "    Retry saved: $(status)"
$C quit >/dev/null
