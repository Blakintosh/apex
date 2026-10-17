#!/usr/bin/env bash
# AP-PREV-71, -35, -38, -42, -49, -59: the scripted-verification env hooks drive a real preview, and the keys the render
# takes. On the AN-94 reload anim, each launch with one hook set: APEX_PREVIEW_ANIM_T opens paused at that time,
# _PLAY plays at once, _FP looks through the tag (the Frame chip goes), _FOV widens that view, _JOINTS draws the skeleton,
# _HANDS and _GUN fill the viewmodel fields, _PARITY plays APE's own evaluation (the skeleton-only message of an anim with no previewModel),
# APEX_PREVIEW_LIGHTSTATE sets the lighting, and _SPIN with _STATS_LOG orbits a model and logs the frame times. The 3D is read as the pixels of the render's middle (a crop that leaves the
# chips and pills out): the same hooks give the same pixels, and each one that changes the picture does change them.
# Then F frames and Home plays the first frame, which the same pixels show. A script scenario because it relaunches the
# app with each hook. `chase check` runs it with $C, $DATA and $APP_EXE set.
set -u
fail() { echo "    $*"; $C quit >/dev/null 2>&1; exit 1; }
shots="${TMPDIR:-/tmp}/ap-prev-env-$$"; mkdir -p "$shots"
status() { $C query 'role:status' | python -c "import json,sys;print(json.load(sys.stdin)[0]['value'])" | tr -d '\r'; }
await() { for _ in $(seq 1 200); do $C query "$1" 2>/dev/null | grep -q '"visible":true' && return 0; sleep 0.2; done; return 1; }
gone() { for _ in $(seq 1 50); do $C query "$1" 2>/dev/null | grep -q '"visible":true' || return 0; sleep 0.2; done; return 1; }
loaded() { for _ in $(seq 1 300); do status | grep -q "Loaded\|Restored\|Opened" && return 0; sleep 0.2; done; return 1; }
label() { $C query "$1" | python -c "import json,sys;d=json.load(sys.stdin);print(d[0]['label'] if d else '')" | tr -d '\r'; }
value() { $C query "$1" | python -c "import json,sys;d=json.load(sys.stdin);print(d[0]['value'] if d else '')" | tr -d '\r'; }
stop() { $C quit >/dev/null 2>&1; for _ in $(seq 1 50); do $C query 'role:status' >/dev/null 2>&1 || break; sleep 0.2; done; rm -rf "$DATA"/session/* 2>/dev/null; }
# The render's middle (a crop that leaves the chips and pills out), saved as $shots/<name>.png. The pictures of one view
# aren't byte for byte the same twice (the post-process settles), so two are compared by how many pixels differ.
snap() {
  $C capture --out "$shots/full.png" >/dev/null
  python - "$shots/full.png" "$shots/$1.png" <<'PY'
import sys
from PIL import Image
Image.open(sys.argv[1]).convert("RGB").crop((300, 240, 1190, 640)).save(sys.argv[2])
PY
}
pixels_differing() {
  python -W ignore - "$shots/$1.png" "$shots/$2.png" <<'PY'
import sys
from PIL import Image, ImageChops
d = ImageChops.difference(Image.open(sys.argv[1]), Image.open(sys.argv[2]))
print(sum(1 for p in d.getdata() if max(p) > 30))
PY
}
same() { [ "$(pixels_differing "$1" "$2" | tr -d '\r')" -lt 60 ]; }
differs() { [ "$(pixels_differing "$1" "$2" | tr -d '\r')" -gt 150 ]; }
# Launches with the given env (NAME=value ...), opens the anim, waits until the preview has drawn it.
run() {
  stop
  env "$@" "$C" launch app >/dev/null || fail "the app didn't start with $*"
  loaded || fail "never loaded with $*"
  $C key ctrl-p >/dev/null; sleep 0.5; $C type vm_an94_t7_reload >/dev/null; sleep 0.5; $C key enter >/dev/null
  await 'role:tab "vm_an94_t7_reload"' || fail "the anim didn't open with $*"
  await '#preview-stats' || fail "no stats line with $*"
  sleep 2.5
}

# Paused at t = 0.5 (frame 40 of 79), the baseline picture, and it is steady.
run APEX_PREVIEW_ANIM_T=0.5
[ "$(value '#note-lanes')" = "12 notes. Frame 40 of 79." ] || fail "APEX_PREVIEW_ANIM_T=0.5 opened at: $(value '#note-lanes')"
await '#preview-frame' || fail "no Frame chip at the baseline"
snap base; snap base2; same base base2 || fail "the baseline picture isn't steady"
stats=$(label '#preview-stats')
case "$stats" in authored\ motion*) ;; *) fail "baseline stats: $stats";; esac

# F frames: an orbit changes the picture, F brings back the baseline (AP-PREV-38, -59: the render takes the keys).
$C drag 740,420 0 0 >/dev/null
$C drag 740,420 -120 30 >/dev/null; sleep 1
snap moved; differs base moved || fail "a drag on the render didn't orbit"
$C key f >/dev/null; sleep 1.5
snap framed; same base framed || fail "F didn't frame back to the baseline picture ($(pixels_differing base framed) pixels differ)"
$C drag 740,420 -120 30 >/dev/null; sleep 1
snap moved2; same moved moved2 || fail "the same drag didn't give the same picture"
$C click '#preview-frame' >/dev/null; sleep 1.5
snap chipped; same base chipped || fail "the Frame chip didn't frame back to the baseline picture ($(pixels_differing base chipped) pixels differ)"
# Home goes to the first frame in an anim preview (it doesn't frame).
$C drag 740,420 -120 30 >/dev/null; sleep 1
$C key home >/dev/null
await '#note-lanes' && [ "$(value '#note-lanes')" = "12 notes. Frame 0 of 79." ] || fail "Home: $(value '#note-lanes')"
snap home; differs base home || fail "Home framed or didn't change the pose"

# APEX_PREVIEW_ANIM_FP=1: through the tag, no Frame chip; the picture differs; _FOV widens it.
run APEX_PREVIEW_ANIM_T=0.5 APEX_PREVIEW_ANIM_FP=1
gone '#preview-frame' || fail "APEX_PREVIEW_ANIM_FP=1 left the Frame chip"
snap fp; differs base fp || fail "looking through the tag changed nothing"
run APEX_PREVIEW_ANIM_T=0.5 APEX_PREVIEW_ANIM_FP=1 APEX_PREVIEW_ANIM_FOV=100
snap fov; differs fp fov || fail "APEX_PREVIEW_ANIM_FOV=100 changed nothing"
# The FOV only matters through the tag.
run APEX_PREVIEW_ANIM_T=0.5 APEX_PREVIEW_ANIM_FOV=100
snap orbit_fov; same base orbit_fov || fail "the FOV changed the orbit view"

# APEX_PREVIEW_ANIM_JOINTS=1 draws the skeleton.
run APEX_PREVIEW_ANIM_T=0.5 APEX_PREVIEW_ANIM_JOINTS=1
snap joints; differs base joints || fail "APEX_PREVIEW_ANIM_JOINTS=1 drew nothing ($(pixels_differing base joints) pixels differ)"

# APEX_PREVIEW_ANIM_PLAY=1 plays at once; the frame moves with no key.
run APEX_PREVIEW_ANIM_PLAY=1
for _ in $(seq 1 50); do [ "$(value '#note-lanes')" != "12 notes. Frame 0 of 79." ] && break; sleep 0.2; done
[ "$(value '#note-lanes')" != "12 notes. Frame 0 of 79." ] || fail "APEX_PREVIEW_ANIM_PLAY=1 didn't play"

# APEX_PREVIEW_ANIM_PARITY=1: APE's own evaluation, on the preview model only. This anim names no previewModel, so APE
# has only the skeleton to play it on and says so (the viewmodel path draws the hands and gun instead).
stop
env APEX_PREVIEW_ANIM_T=0.5 APEX_PREVIEW_ANIM_PARITY=1 "$C" launch app >/dev/null || fail "the app didn't start with the parity hook"
loaded || fail "never loaded with the parity hook"
$C key ctrl-p >/dev/null; sleep 0.5; $C type vm_an94_t7_reload >/dev/null; sleep 0.5; $C key enter >/dev/null
await 'role:tab "vm_an94_t7_reload"' || fail "the anim didn't open with the parity hook"
await '#preview-popout-chip' || fail "no preview with the parity hook"
sleep 3
# The error is drawn over the render; nothing of the viewmodel is: no stats, no Frame or First person chips.
gone '#preview-stats' || fail "APEX_PREVIEW_ANIM_PARITY=1 still shows the viewmodel's stats"
gone '#preview-frame' || fail "APEX_PREVIEW_ANIM_PARITY=1 still shows the Frame chip"

# APEX_PREVIEW_ANIM_HANDS and _GUN fill the viewmodel fields of the options flyout.
run APEX_PREVIEW_ANIM_T=0.5 APEX_PREVIEW_ANIM_HANDS=c_t7_hands_test APEX_PREVIEW_ANIM_GUN=wpn_t7_loot_ar_an94_view
$C click '#preview-fp-options' >/dev/null
await 'role:textinput "Viewhands xmodel"' || fail "no viewhands field"
hands=$(value 'role:textinput "Viewhands xmodel"'); gun=$(value 'role:textinput "Gun xmodel"')
[ "$hands" = "c_t7_hands_test" ] || fail "APEX_PREVIEW_ANIM_HANDS: the field says '$hands'"
[ "$gun" = "wpn_t7_loot_ar_an94_view" ] || fail "APEX_PREVIEW_ANIM_GUN: the field says '$gun'"

# APEX_PREVIEW_LIGHTSTATE: the chip and the picture follow it.
run APEX_PREVIEW_ANIM_T=0.5 APEX_PREVIEW_LIGHTSTATE=Night
await 'role:button "Night"' || fail "APEX_PREVIEW_LIGHTSTATE=Night didn't show on the chip"
snap night; differs base night || fail "Night draws the same picture as Morning"
# APEX_PREVIEW_SPIN with APEX_PREVIEW_STATS_LOG: 3 s after a model first draws, the camera orbits and the log gets the
# SPIN line with frame times and an fps figure.
stop
log="$(cygpath -m "$DATA")/stats.log"; rm -f "$log"
env APEX_PREVIEW_SPIN=30 APEX_PREVIEW_STATS_LOG="$log" "$C" launch app >/dev/null || fail "the app didn't start with the spin hook"
loaded || fail "never loaded with the spin hook"
$C key ctrl-p >/dev/null; sleep 0.5; $C type wpn_t7_loot_ar_an94_view_meme >/dev/null; sleep 0.5; $C key enter >/dev/null
await 'role:tab "wpn_t7_loot_ar_an94_view_meme"' || fail "the model didn't open with the spin hook"
for _ in $(seq 1 300); do grep -q "SPIN 30 frames" "$log" 2>/dev/null && break; sleep 0.2; done
grep -q "SPIN 30 frames at .*fps)" "$log" || fail "no SPIN line in the stats log: $(tail -3 "$log" 2>&1)"
echo "    spin: $(grep 'SPIN' "$log" | tail -1)"
stop
echo "    ANIM_T/PLAY/FP/FOV/JOINTS/HANDS/GUN/PARITY and LIGHTSTATE each drive a real preview; F, the Frame chip and Home work"
