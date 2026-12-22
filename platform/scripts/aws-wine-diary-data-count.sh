#!/usr/bin/env bash
# aws-wine-diary-data-count.sh (#5154 AC1) — count what a Wine Diary copy holds, so Library and the AWS
# box are measured equal, never assumed (Jeff 12-18 17:37 "keep data same, all of this is test data";
# 12-21 "wd run exactly same on library and aws down to users"). Runs on Library and on the box (the
# Start ships it there), so both sides count the same way.
#   count <dump.trig> <photos: a .tar.gz or a folder>  ->  "bottles=N labelphotos=N files=N"
#   compare "<library counts>" "<box counts>"           ->  exit 0 when equal, else 1 and the difference
set -uo pipefail
NS='https://jeffbridwell.com/wine-diary#'

count() {
  local dump="$1" photos="$2" b l f
  [ -s "$dump" ] || { echo "data-count: no dump at $dump" >&2; return 1; }
  # a typed row is `a <NS#Class>` in the store's own TriG (the same serializer writes both copies)
  b=$(grep -oE "a <${NS}Bottle>" "$dump" | wc -l | tr -d ' ')
  l=$(grep -oE "a <${NS}LabelPhoto>" "$dump" | wc -l | tr -d ' ')
  if [ -d "$photos" ]; then
    # a Mac archive carries a hidden ._<name> copy of each file's details: a Mac's tar hides them, a
    # Linux tar unpacks them as files (#5154 run 2: 369 on Library, 725 on the box). Never photos.
    f=$(find "$photos" -type f ! -name '._*' | wc -l | tr -d ' ')
  elif [ -s "$photos" ]; then
    # (awk, not grep -c: grep -c exits 1 on a count of 0, which read as an unreadable archive)
    f=$(tar -tzf "$photos" | awk '!/\/$/ && !/(^|\/)\._/ {n++} END {print n+0}') || { echo "data-count: $photos is not a readable archive" >&2; return 1; }
  else
    echo "data-count: no photos at $photos" >&2; return 1
  fi
  echo "bottles=$b labelphotos=$l files=$f"
}

compare() {
  local lib="$1" box="$2"
  [ -n "$lib" ] && [ -n "$box" ] || { echo "data-count: a side was not counted (library '$lib', box '$box')"; return 1; }
  # an empty Library side is never "equal": a dump the count cannot read would match an empty box
  case "$lib" in bottles=0\ *) echo "Library's count found no bottles ($lib): its dump was not read, nothing is proven"; return 1 ;; esac
  [ "$lib" = "$box" ] && return 0
  echo "the AWS copy does not hold Library's data: Library $lib, AWS $box"
  return 1
}

case "${1:-}" in
  count) count "${2:?dump}" "${3:?photos}" ;;
  compare) compare "${2-}" "${3-}" ;;
  *) echo "usage: $0 count <dump.trig> <photos.tgz|dir> | compare <library> <box>" >&2; exit 2 ;;
esac
