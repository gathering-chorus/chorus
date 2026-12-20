#!/usr/bin/env bash
# aws-wine-diary-label-photos.sh (#5123 R8) — do the label photos SHOW on a copy? Read-only.
#   aws-wine-diary-label-photos.sh <base-url>        (the signed-in bearer token in WD_TOKEN, never printed)
# The page shows a label photo by fetching <base>wine-diary-bottles/photos/<fileSha256> with the
# sign-in token (web/src/main.ts photoUrl). So: list every label photo the signed-in member can see,
# fetch each photo's bytes the same way, and print one line per photo:
#   <label><TAB><http status><TAB>ok|missing
# Exit 0 only when every photo answered 200 and there was at least one; 1 when any did not (named);
# 2 when the list itself could not be read or held no photos (an empty check proves nothing).
set -uo pipefail
BASE="${1:?base url, e.g. https://chorusconsulting.ai/wine-diary-aws/}"; BASE="${BASE%/}/"
: "${WD_TOKEN:?the signed-in token, in WD_TOKEN (never on the command line)}"
CURL="${WD_CURL:-curl}"
auth=(-H @-)   # the token goes to curl on stdin, never argv (ps shows argv)
get() { printf 'Authorization: Bearer %s\n' "$WD_TOKEN" | "$CURL" -s --max-time 30 "${auth[@]}" "$@"; }

list="$(get "${BASE}wine-diary-bottles/labelphotos?limit=10000")" || { echo "label-photos: FAIL the photo list did not answer" >&2; exit 2; }
rows="$(printf '%s' "$list" | python3 -c '
import json, sys
try:
    v = json.load(sys.stdin)
except Exception:
    sys.exit(3)
items = v.get("data", v.get("items", [])) if isinstance(v, dict) else v
for it in items if isinstance(items, list) else []:
    sha = it.get("fileSha256", "")
    if sha:
        print(it.get("label", it.get("name", sha[:16])) + "\t" + sha)
')" || { echo "label-photos: FAIL the photo list is not JSON" >&2; exit 2; }
[ -n "$rows" ] || { echo "label-photos: FAIL no label photos to check (an empty check proves nothing)" >&2; exit 2; }

bad=0
while IFS=$'\t' read -r label sha; do
  code="$(get -o /dev/null -w '%{http_code}' "${BASE}wine-diary-bottles/photos/${sha}")"
  if [ "$code" = 200 ]; then v=ok; else v=missing; bad=1; fi
  printf '%s\t%s\t%s\n' "$label" "$code" "$v"
  # #5123 run 27 (6 of 9 thumbnails did not load in the browser): MEASURE each thumbnail, one line
  # per photo, so the cause is read, not guessed. Reported only; the exit stays the photos' verdict.
  kind="$(get "${BASE}wine-diary-bottles/photos/${sha}" | head -c 12 | od -An -tx1 | tr -d ' \n')"
  t="$(get -o /dev/null -w '%{http_code} %{time_total}' "${BASE}wine-diary-bottles/thumbs/${sha}")"
  printf 'thumb\t%s\t%s\t%ss\tfirst-bytes=%s\n' "$label" "${t%% *}" "${t#* }" "$kind"
done <<< "$rows"
exit "$bad"
