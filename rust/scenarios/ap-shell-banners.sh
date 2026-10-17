#!/usr/bin/env bash
# AP-SHELL-40, AP-SHELL-11, AP-SHELL-12, AP-DOCK-10: with Windows' decimal symbol a comma, one error banner names it, it
# floats over the editor column, and Esc dismisses it. A script scenario because the machine's setting is an environment
# variable of the app. `chase check` runs it with the app stopped and $C, $DATA and $APP_EXE set.
set -u
fail() { echo "    $*"; $C quit >/dev/null 2>&1; exit 1; }
await() { for _ in $(seq 1 50); do $C query "$1" 2>/dev/null | grep -q '"visible":true' && return 0; sleep 0.2; done; return 1; }

export APEX_DECIMAL_SYMBOL=","
$C launch app >/dev/null || fail "the app didn't start"
await 'role:status'
await 'role:button "Dismiss message"' || fail "no decimal-comma banner"
tree=$($C tree 2>&1 | tr -d '')
echo "$tree" | grep -q "Windows is set to use a comma as the decimal symbol" || fail "the banner should name the comma"
[ "$(echo "$tree" | grep -c 'Group alert-')" = 1 ] || fail "exactly one banner"
await 'role:button "Open Region settings"' || fail "the banner has no Open Region settings button"
echo "    banner: shown once, with its action"

# The palette is ignored while the install is still indexing, so wait for the load to finish first.
for _ in $(seq 1 100); do $C query 'role:status' 2>/dev/null | grep -q 'Loaded' && break; sleep 0.2; done

# Esc unwinds one layer at a time, in 0.4.4's order (AP-DOCK-10): table mode comes before the banner.
visible() { $C query "$1" 2>/dev/null | grep -q '"visible":true'; }
$C key ctrl-shift-p >/dev/null
$C type "Open results as table" >/dev/null
sleep 0.5
$C key enter >/dev/null
await '#table-close' || fail "the table didn't open"
$C key escape >/dev/null
sleep 0.5
visible '#table-close' && fail "the first Esc should close the table"
visible 'role:button "Dismiss message"' || fail "the banner should still be there after the table closed"
echo "    Esc 1: table closed, banner kept"
$C key escape >/dev/null
sleep 0.5
visible 'role:button "Dismiss message"' && fail "the second Esc should dismiss the banner"
echo "    Esc 2: banner gone"
$C quit >/dev/null
