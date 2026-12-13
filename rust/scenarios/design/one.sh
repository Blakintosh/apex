#!/usr/bin/env bash
# A quick look while fixing: opens one asset at 1600 wide and captures it.  scenarios/design/one.sh <out.png> [asset]
C=target/debug/chase; q() { "$C" "$@" >/dev/null 2>&1; }
here=$(cd "$(dirname "$0")" && pwd)
q quit; q launch app --fresh --size 1600x950; q wait '#status-field-assets'
powershell -NoProfile -ExecutionPolicy Bypass -File "$here/resize.ps1" -ProcessId "$(cat target/debug/chase-sessions/current)" -Width ${W:-1600} -Height ${H:-950}
q click 'role:rowheader "ar_an94"'; q click 'role:rowheader "bulletweapon"'
q key ctrl-p; q type "${2:-ar_an94_zm}"; powershell -NoProfile -Command "Start-Sleep -Milliseconds 500"; q key enter; q wait "role:tab \"${2:-ar_an94_zm}\""
q click "role:button \"Don't load\""; powershell -NoProfile -Command "Start-Sleep -Milliseconds 2500"
q capture --out "$1"
