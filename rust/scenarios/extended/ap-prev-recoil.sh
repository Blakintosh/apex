#!/usr/bin/env bash
# AP-PREV-63, -68: the recoil preview of the AN-94 (ar_an94_zm) with the fixture's sim-fixture module. The module's
# question card is asked in place (Don't load first; Esc or Enter on the preview answers it, a click on a button does too),
# "Load module…" asks again, a Load makes the controls work: A toggles Hip and ADS, Space fires, R resets. The readout
# under the controls (Climb, Drift, Settles in, Shots) isn't in the semantic tree, so it is read as pixels: the crop of its
# row is the same at rest, differs after a round and is the same again after R. A script scenario because of those crops.
# `chase check` runs it with $C, $DATA and $APP_EXE set; a fresh copy of the data has no remembered answer.
set -u
fail() { echo "    $*"; $C quit >/dev/null 2>&1; exit 1; }
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
shots="${TMPDIR:-/tmp}/ap-prev-recoil-$$"; mkdir -p "$shots"
status() { $C query 'role:status' | python -c "import json,sys;print(' '.join((n.get('value') or '') for n in json.load(sys.stdin)))" | tr -d '\r'; }
await() { for _ in $(seq 1 150); do $C query "$1" 2>/dev/null | grep -q '"visible":true' && return 0; sleep 0.2; done; return 1; }
gone() { for _ in $(seq 1 150); do $C query "$1" 2>/dev/null | grep -q '"visible":true' || return 0; sleep 0.2; done; return 1; }
loaded() { for _ in $(seq 1 200); do status | grep -q ' / '|Restored\|Opened" && return 0; sleep 0.2; done; return 1; }
selected() { $C query "$1" | grep -q '"selected"'; }
bounds() { $C query "$1" | python -c "import json,sys;print(' '.join(str(round(v)) for v in json.load(sys.stdin)[0]['bounds']))" | tr -d '\r'; }
# A hash of the readout row's pixels: under the Fire / Hip-ADS / Reset row, from Fire's left edge across the column.
readout() {
  # The pointer off the controls, so no tooltip is over the row.
  $C drag 1350,300 0 0 >/dev/null; sleep 0.6
  read -r fx fy fw fh <<<"$(bounds 'role:button "Reset"')"
  read -r px _ <<<"$(bounds 'role:button "Fire"')"
  $C capture --out "$shots/r.png" >/dev/null
  python - "$shots/r.png" "$px" "$((fy + fh + 2))" "$((px + 335))" "$((fy + fh + 40))" <<'EOF'
import sys, hashlib
from PIL import Image
im = Image.open(sys.argv[1]).convert("RGB").crop(tuple(int(v) for v in sys.argv[2:6]))
print(hashlib.md5(im.tobytes()).hexdigest()[:8])
EOF
}
keys_to_preview() { $C drag 1350,300 0 0 >/dev/null; }

$C launch app >/dev/null || fail "the app didn't start"
loaded || fail "never loaded"
$C key ctrl-p >/dev/null; $C type ar_an94_zm >/dev/null; $C key enter >/dev/null
await 'role:tab "ar_an94_zm"' || fail "the weapon didn't open"

# The question, in place: Don't load, Load and Details on a card over the render; no Load module… yet (AP-PREV-68).
await 'role:button "Don'"'"'t load"' || fail "no question card"
await 'role:button "Load"' || fail "no Load on the card"
await 'role:button "Details"' || fail "no Details on the card"
$C query 'role:button "Load module…"' 2>/dev/null | grep -q '"visible":true' && fail "Load module… shown while the question is open"
$C click 'role:button "Details"' >/dev/null
await 'role:button "Don'"'"'t load"' || fail "Details closed the card"

# With the keyboard in the preview, Esc is Don't load; Load module… then asks again, and Enter is Don't load too.
keys_to_preview
$C key escape >/dev/null
gone 'role:button "Don'"'"'t load"' || fail "Esc didn't answer the question"
await 'role:button "Load module…"' || fail "no Load module… after Don't load"
$C click 'role:button "Load module…"' >/dev/null
await 'role:button "Don'"'"'t load"' || fail "Load module… didn't ask again"
$C key enter >/dev/null
gone 'role:button "Don'"'"'t load"' || fail "Enter didn't answer the question"
await 'role:button "Load module…"' || fail "no Load module… after Enter"

# A click on Don't load answers it and the window stays alive (a declined module once asked itself for ever).
$C click 'role:button "Load module…"' >/dev/null
await 'role:button "Don'"'"'t load"' || fail "Load module… didn't ask a third time"
$C click 'role:button "Don'"'"'t load"' >/dev/null
gone 'role:button "Don'"'"'t load"' || fail "the click didn't answer the question"
await 'role:button "Load module…"' || fail "no Load module… after the click (the window hung?)"
status >/dev/null || fail "the window stopped answering after Don't load"

# Load: the question goes, so does Load module…, and the preview simulates.
$C click 'role:button "Load module…"' >/dev/null
await 'role:button "Load"' || fail "no question to Load"
$C click 'role:button "Load"' >/dev/null
gone 'role:button "Load"' || fail "Load didn't answer the question"
gone 'role:button "Load module…"' || fail "Load module… still shown after Load"
await 'role:button "Fire"' || fail "no Fire"

# Hip and ADS are one pair with one checked; A toggles it from the preview; a click on one hands the keyboard back.
selected 'role:radiobutton "Hip"' || fail "Hip isn't the one checked at first"
keys_to_preview
$C key a >/dev/null
for _ in $(seq 1 25); do selected 'role:radiobutton "ADS"' && break; sleep 0.2; done
selected 'role:radiobutton "ADS"' || fail "A didn't switch to ADS"
selected 'role:radiobutton "Hip"' && fail "Hip and ADS are both checked"
$C key a >/dev/null
for _ in $(seq 1 25); do selected 'role:radiobutton "Hip"' && break; sleep 0.2; done
selected 'role:radiobutton "Hip"' || fail "A didn't switch back to Hip"
$C click 'role:radiobutton "ADS"' >/dev/null
for _ in $(seq 1 25); do selected 'role:radiobutton "ADS"' && break; sleep 0.2; done
selected 'role:radiobutton "ADS"' || fail "a click on ADS didn't pick it"
$C key a >/dev/null    # the click gave the keyboard back to the preview, so A works at once
for _ in $(seq 1 25); do selected 'role:radiobutton "Hip"' && break; sleep 0.2; done
selected 'role:radiobutton "Hip"' || fail "after the click on ADS, A didn't toggle (the keyboard wasn't in the preview)"

# Space fires, R resets, Fire fires one round, the Reset button resets (AP-PREV-63).
keys_to_preview
$C key r >/dev/null; sleep 1.5
rest=$(readout); [ "$rest" = "$(readout)" ] || fail "the readout isn't steady at rest"
$C key space >/dev/null; sleep 2
fired=$(readout); [ "$fired" != "$rest" ] || fail "Space fired nothing: the readout didn't change"
$C key r >/dev/null; sleep 1.5
[ "$(readout)" = "$rest" ] || fail "R didn't bring the readout back to rest"
$C click 'role:button "Fire"' >/dev/null; sleep 2
[ "$(readout)" != "$rest" ] || fail "the Fire button fired nothing"
$C click 'role:button "Reset"' >/dev/null; sleep 1.5
[ "$(readout)" = "$rest" ] || fail "the Reset button didn't bring the readout back to rest"
echo "    question (Esc, Enter, click, Load), Hip/ADS, A, Space, R, Fire and Reset all answer"
$C quit >/dev/null
