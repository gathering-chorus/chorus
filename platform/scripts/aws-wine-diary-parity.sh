#!/usr/bin/env bash
# aws-wine-diary-parity.sh (#5123 R9 part A) — do the two live copies BEHAVE the same? Read-only.
# Jeff 17:32: "the behavior on mac and linux must be functionally the same." Silas 17:35: compare
# behaviour and shape, never specific bottles (the two copies may hold different data).
#   aws-wine-diary-parity.sh <library-base-url> <aws-base-url> <model.rs>
# <model.rs> is the diary's api/src/model.rs at the release both copies run (the collection list).
# For each probe, one line: probe<TAB>library<TAB>aws<TAB>verdict, where verdict is
#   same   — both copies answered alike
#   drift  — they answered differently (the AWS copy does not behave like Library) → exit 1
#   down   — a copy gave 5xx or no answer (cold start or outage, reported apart from drift) → exit 2
# Latency is printed per copy (`# latency`) and never decides a verdict.
set -uo pipefail
LIB="${1:?library base url}"; AWS="${2:?aws base url}"; MODEL="${3:?model.rs of the running release}"
CURL="${WD_CURL:-curl}"
LIB="${LIB%/}"; AWS="${AWS%/}"

# what one copy answers for a path: "<status> <shape>", where shape is data-free — for JSON the
# sorted top-level keys and, for an OpenAPI document, its sorted path and schema names; for HTML the
# sorted set of asset version stamps (?v=...). Latency goes to $3.
answer() {
  local base="$1" path="$2" tfile="$3" body code t
  body="$(mktemp)"
  read -r code t < <("$CURL" -s -o "$body" -w '%{http_code} %{time_total}\n' --max-time 30 "$base/$path" 2>/dev/null || echo "000 0")
  echo "$t" >> "$tfile"
  local shape
  # each copy's own base segment (wine-diary, wine-diary-aws): a document's paths are compared with it
  # removed, so two copies that each name their own base correctly are the same (#5133, Silas 19:26)
  shape="$(python3 - "$body" "${base##*/}" <<'PY' 2>/dev/null
import json, re, sys
seg = "/" + sys.argv[2] + "/"
rel = lambda p: "/" + p[len(seg):] if p.startswith(seg) else p
raw = open(sys.argv[1], encoding="utf-8", errors="replace").read()
try:
    v = json.loads(raw)
except Exception:
    print("html:" + ",".join(sorted(set(re.findall(r"\?v=[0-9a-f]+", raw)))))
    sys.exit()
if isinstance(v, dict) and "paths" in v:
    print("openapi:" + ",".join(sorted(rel(p) for p in v.get("paths", {}))) + "|" + ",".join(sorted(v.get("components", {}).get("schemas", {}))))
elif isinstance(v, dict):
    print("json:" + ",".join(sorted(k for k in v if k not in ("instance", "traceId"))))
else:
    print("json:" + type(v).__name__)
PY
)"
  rm -f "$body"
  echo "$code $shape"
}

# the probes: the page, then every collection's list (unauthenticated) and its OpenAPI document
probes=("")
while IFS= read -r route; do probes+=("${route#/}" "${route#/}/openapi.json"); done < <(
  grep -oE 'domain: "[a-z0-9-]+".*segment: "[a-z0-9-]+"' "$MODEL" \
    | sed -E 's/.*domain: "([a-z0-9-]+)".*segment: "([a-z0-9-]+)".*/\1\/\2/' | sort -u)
[ "${#probes[@]}" -gt 1 ] || { echo "parity: FAIL no collections in $MODEL" >&2; exit 2; }

tl="$(mktemp)"; ta="$(mktemp)"; trap 'rm -f "$tl" "$ta"' EXIT
drift=0; down=0
for p in "${probes[@]}"; do
  l="$(answer "$LIB" "$p" "$tl")"; a="$(answer "$AWS" "$p" "$ta")"
  lc="${l%% *}"; ac="${a%% *}"
  if [[ "$lc" =~ ^(5|000) ]] || [[ "$ac" =~ ^(5|000) ]]; then v=down; down=1
  elif [ "$l" = "$a" ]; then v=same
  else v=drift; drift=1; fi
  printf '%s\t%s\t%s\t%s\n' "${p:-/}" "$lc" "$ac" "$v"
  [ "$v" = drift ] && printf '#   library: %s\n#   aws:     %s\n' "$l" "$a"
done
printf '# latency (s, max) library %s · aws %s\n' "$(sort -n "$tl" | tail -1)" "$(sort -n "$ta" | tail -1)"
[ "$drift" -eq 0 ] || exit 1
[ "$down" -eq 0 ] || exit 2
exit 0
