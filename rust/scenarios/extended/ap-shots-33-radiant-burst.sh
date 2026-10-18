#!/usr/bin/env bash
# AP-SHOTS-33: a burst of edits tells Radiant once, with the last value (the app waits 250 ms after the last change)
# (Apex.Shots/RadiantSyncChecks.cs: "a burst of edits sends its last value once"). A script scenario because it reads
# the install's gdtDB\live\changes.log. `chase check` runs it with the app stopped, $C (chase), $DATA (a fresh data
# folder: its install is APEX_BO3_ROOT) and $APP_EXE set; it launches and quits the app itself.
set -u
fail() { echo "    $*"; "$C" quit >/dev/null 2>&1; exit 1; }
log="$DATA/install/gdtDB/live/changes.log"
mkdir -p "$DATA/install/gdtDB/live"
rm -f "$log"
lines() { [ -f "$log" ] && tr -d '\r' < "$log" | grep -c . || echo 0; }
text() { tr -d '\r' < "$log"; }

"$C" launch app >/dev/null || fail "the app didn't start"
for _ in $(seq 1 100); do "$C" query 'role:status' | grep -q 'Loaded' && break; sleep 0.3; done
"$C" key ctrl-p >/dev/null; "$C" type ar_an94_zm >/dev/null; "$C" key enter >/dev/null
for _ in $(seq 1 50); do "$C" query 'role:tab "ar_an94_zm"' | grep -q '"visible":true' && break; sleep 0.2; done
"$C" click 'role:row "In-Game Name"' >/dev/null || fail "no In-Game Name row to edit"
[ "$(lines)" = 0 ] || fail "the log had lines before any edit"

# Three commits in one request (the field, emptied first, holds a, then ab, then abc): one line carries where it ended. (Whether it is
# sent 250 ms after the last change isn't asserted: a shell round trip is itself about that long.)
"$C" key ctrl-a >/dev/null
"$C" key a enter b enter c enter >/dev/null
sleep 0.8
n=$(lines)
[ "$n" = 1 ] || fail "the burst should be one line, found $n: $(text)"
text | grep -Eq ' 0 bulletweapon ar_an94_zm [A-Za-z]+ abc$' || fail "the line should end with the burst's last value: $(text)"
echo "    three commits in one request: one line with the last value: $(text | cut -c18-)"

# A later edit is its own line. (Enter leaves the field, so click the row to edit again.)
"$C" click 'role:row "In-Game Name"' >/dev/null
"$C" key ctrl-a >/dev/null
"$C" key d enter >/dev/null
sleep 0.8
[ "$(lines)" = 2 ] || fail "a later edit should add a line, found $(lines): $(text)"
echo "    a later edit adds a second line"
"$C" quit >/dev/null 2>&1
