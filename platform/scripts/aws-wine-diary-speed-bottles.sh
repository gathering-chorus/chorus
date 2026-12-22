#!/usr/bin/env bash
# aws-wine-diary-speed-bottles.sh (#5154 AC2) — bring the AWS box's diary to <target> bottles for the
# phone speed check, ON THE BOX ONLY (Jeff 12-22 15:30: "AWS mirrors Library"; the 2,000 never touch
# Library). The added bottles are labelled "speed check NNNN", owned by Jeff's principal, and each names a
# wine already in the store, so the pages draw them as real rows. Every Start replaces the box's data with
# Library's backup (share.sh up), so they never outlive the check.
#   gen <dump.trig> <target> <out.trig>   write the bottles needed to reach <target> (none when already there)
#   add <target>                          on the box: stop the diary, add them, start it, print the count
set -uo pipefail
NS='https://jeffbridwell.com/wine-diary#'

gen() {
  local dump="$1" target="$2" out="$3" have need
  [ -s "$dump" ] || { echo "speed-bottles: no dump at $dump" >&2; return 1; }
  have=$(grep -oE "a <${NS}Bottle>" "$dump" | wc -l | tr -d ' ')
  grep -q "<${NS}principal-jeff>" "$dump" || { echo "speed-bottles: no principal-jeff in the store to own the bottles" >&2; return 1; }
  grep -oE "<${NS}wine-[^>]+>" "$dump" | sort -u > "$out.wines"
  [ -s "$out.wines" ] || { echo "speed-bottles: no wines in the store for the bottles to name" >&2; return 1; }
  need=$(( target - have ))
  : > "$out"
  [ "$need" -gt 0 ] || { rm -f "$out.wines"; echo 0; return 0; }
  awk -v need="$need" -v ns="$NS" 'NR==FNR { w[n++]=$0; next } END {
    print "<urn:wine-diary:domains:bottles> {"
    for (i = 1; i <= need; i++) {
      id = sprintf("%04d", i)
      printf "\t<%sbottle-speed-%s> a <%sBottle> ;\n", ns, id, ns
      printf "\t\t<%slabel> \"speed check %s\" ;\n", ns, id
      printf "\t\t<%sofWine> %s ;\n", ns, w[(i - 1) % n]
      printf "\t\t<%sownedBy> <%sprincipal-jeff> ;\n", ns, ns
      printf "\t\t<%saddedAt> \"2026-01-01T00:00:00Z\"^^<http://www.w3.org/2001/XMLSchema#dateTime> .\n", ns
    }
    print "}"
  }' "$out.wines" /dev/null >> "$out"
  rm -f "$out.wines"
  echo "$need"
}

add() {
  local target="$1" D=/opt/wine-diary/data api=/opt/wine-diary/wine-diary-api t n
  t=$(mktemp -d); trap 'rm -rf "$t"; systemctl start wine-diary-api' RETURN
  systemctl stop wine-diary-api
  WINE_DIARY_STORE_KIND=embedded WINE_DIARY_STORE_PATH="$D/store" "$api" dump "$t/now.trig" >/dev/null || return 1
  n=$(gen "$t/now.trig" "$target" "$t/add.trig") || return 1
  if [ "$n" -gt 0 ]; then WINE_DIARY_STORE_KIND=embedded WINE_DIARY_STORE_PATH="$D/store" "$api" load "$t/add.trig" >/dev/null || return 1; fi
  WINE_DIARY_STORE_KIND=embedded WINE_DIARY_STORE_PATH="$D/store" "$api" dump "$t/after.trig" >/dev/null || return 1
  echo "stored=$(grep -oE "a <${NS}Bottle>" "$t/after.trig" | wc -l | tr -d ' ') added=$n"
}

case "${1:-}" in
  gen) gen "${2:?dump}" "${3:?target}" "${4:?out}" ;;
  add) add "${2:?target}" ;;
  *) echo "usage: $0 gen <dump.trig> <target> <out.trig> | add <target>" >&2; exit 2 ;;
esac
