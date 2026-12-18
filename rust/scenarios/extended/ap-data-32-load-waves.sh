#!/usr/bin/env bash
# AP-DATA-32, AP-BOOT-20: the install is read in waves while the window is up. The status bar shows
# "Indexing source_data · n of total files · n assets" as the waves land, with the count at its right end the assets
# read so far; once every GDT is in the line goes and the count reads "shown / total". The drain is slowed
# (APEX_LOAD_DRAIN_MS / _FILES) so a small fixture lasts long enough to see; the real values are 120 ms and 200 files.
# A script scenario because the drain settings are set before launch. `chase check` runs it with $C, $DATA and
# $APP_EXE set; it launches and quits the app itself.
set -u
fail() { echo "    $*"; $C quit >/dev/null 2>&1; exit 1; }
value() { $C query "$1" 2>/dev/null | python -c "import json,sys;print(json.load(sys.stdin)[0]['value'] or '')" 2>/dev/null | tr -d '\r'; }
status() { value 'role:status "Status"'; }
count() { value '#status-field-assets'; }

export APEX_LOAD_DRAIN_MS=600 APEX_LOAD_DRAIN_FILES=2
$C launch app >/dev/null || fail "the app didn't start"
seen=""
for _ in $(seq 1 200); do
  s=$(status)
  case "$s" in
    Indexing\ source_data\ ·*)
      [ -z "$seen" ] && seen="$s" && echo "    saw: $s" ;;
  esac
  case "$(count)" in *\ /\ *) break ;; esac
  sleep 0.1
done
[ -n "$seen" ] || fail "never saw the Indexing status"
echo "$seen" | grep -Eq '^Indexing source_data · [0-9,]+ of [0-9,]+ files · [0-9,]+ assets?$' || fail "wrong shape: $seen"
for _ in $(seq 1 100); do count | grep -q ' / ' && break; sleep 0.2; done
final=$(count)
echo "    final: $final"
echo "$final" | grep -Eq '^[0-9,]+ / [0-9,]+$' || fail "wrong final count: $final"
# Loaded, the bar says nothing about how long it took.
[ -z "$(status)" ] || status | grep -Eq '^(Opened|Restored)' || fail "the status line is not empty: $(status)"
$C quit >/dev/null
