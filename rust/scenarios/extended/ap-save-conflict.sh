#!/usr/bin/env bash
# AP-SAVE-21: a GDT another program changed between Apex reading it and the save. Ctrl+S opens "Changed on disk" with
# the asset, Keep mine selected and nothing written; Cancel says so. Save with Take the file's drops the change; Save
# with Keep mine writes it over the file's value. A script scenario because the other program is a second program. The
# file is changed right before Ctrl+S, so the watcher's reload (which would take the new stamp) hasn't run. `chase
# check` runs it with $C, $DATA and $APP_EXE set; it launches and quits the app itself.
set -u
fail() { echo "    $*"; $C quit >/dev/null 2>&1; exit 1; }
status() { $C query 'role:status' | python -c "import json,sys;print(' '.join((n.get('value') or '') for n in json.load(sys.stdin)))" | tr -d '\r'; }
await() { for _ in $(seq 1 50); do $C query "$1" 2>/dev/null | grep -q '"visible":true' && return 0; sleep 0.2; done; return 1; }
# Nothing unsaved: the session chip and its Save button are gone (AP-SHELL-18).
gone() { for _ in $(seq 1 50); do $C query "$1" 2>/dev/null | grep -q '"visible":true' || return 0; sleep 0.2; done; return 1; }
GDT="$DATA/install/source_data/ar_an94.gdt"
# What another program did: sets skipLowAmmoVox in the file to a new value, where the user will have switched it on.
change_on_disk() { python - "$GDT" "$1" <<'PY'
import re, sys
p, v = sys.argv[1], sys.argv[2].encode()
b = open(p, 'rb').read()
open(p, 'wb').write(re.sub(rb'"skipLowAmmoVox" "[0-9]*"', b'"skipLowAmmoVox" "' + v + b'"', b, count=1))
PY
}
value_on_disk() { grep -a -m1 -o '"skipLowAmmoVox" "[0-9]*"' "$GDT" | tr -d '\r'; }
open_and_change() {
    await 'role:textinput "Name filter"'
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
}

$C launch app >/dev/null || fail "the app didn't start"
for _ in $(seq 1 50); do status | grep -q ' / ' && break; sleep 0.2; done
open_and_change

# 1. Cancel writes nothing.
change_on_disk 2
$C key ctrl-s >/dev/null
await 'role:dialog "Changed on disk"' || fail "no Changed on disk dialog; status: $(status)"
$C query 'role:radiobutton "Keep mine"' | grep -q . || fail "no Keep mine choice"
[ "$(value_on_disk)" = '"skipLowAmmoVox" "2"' ] || fail "the file was written before a choice: $(value_on_disk)"
$C key escape >/dev/null
await 'role:button "1 unsaved"' || fail "Cancel lost the change"
# (The line "Not saved. Your changes are still here." is replaced within a moment by the watcher's own reload line.)
[ "$(value_on_disk)" = '"skipLowAmmoVox" "2"' ] || fail "Cancel wrote the file"
echo "    Cancel: nothing written, change kept"

# 2. Take the file's: the change is dropped, the file keeps the other program's value.
change_on_disk 3
$C key ctrl-s >/dev/null
await 'role:dialog "Changed on disk"' || fail "no dialog the second time; status: $(status)"
$C click 'role:radiobutton "Take the file'"'"'s"' >/dev/null
$C key enter >/dev/null
gone '#title-save' || fail "Take the file's left a change; status: $(status)"
[ "$(value_on_disk)" = '"skipLowAmmoVox" "3"' ] || fail "Take the file's wrote the file: $(value_on_disk)"
status | grep -q "^Took the file's version of ar_an94_zm" || fail "status after Take the file's: $(status)"
echo "    Take the file's: $(status)"

# 3. Keep mine: the change is written over the file's value.
$C scroll 'role:row "Penetration"' --by 300 >/dev/null
await '#toggle-27' || fail "the checkbox isn't on screen"
$C click '#toggle-27' >/dev/null
await 'role:button "1 unsaved"' || fail "the second change wasn't counted"
change_on_disk 4
$C key ctrl-s >/dev/null
await 'role:dialog "Changed on disk"' || fail "no dialog the third time; status: $(status)"
$C key enter >/dev/null
gone '#title-save' || fail "Keep mine didn't save; status: $(status)"
[ "$(value_on_disk)" != '"skipLowAmmoVox" "4"' ] || fail "Keep mine left the other program's value in the file"
echo "    Keep mine: $(status)"
$C quit >/dev/null
