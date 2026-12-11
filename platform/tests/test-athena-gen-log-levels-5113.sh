#!/usr/bin/env bash
# @test-type: integration — the athena-gen templates scanned, and a fixture product generated, built and run
# @domain: domains
# @card: #5113
# #5113 AC2 — every line a generated API writes carries a level: one JSON line per event on
#   stdout, `level` info / warn / error. A 4xx request line is warn, a 2xx info; a start the
#   API refuses (a relative bytes folder) is one error line. A 5xx or panic is error (the
#   reqlog unit test `a_request_line_carries_its_level_5113`, run with the crate's tests).
#   No template prints any other way: the only print sites are reqlog's emit() and
#   backup's say(), both of which write a level.
# NEGATIVE PROOF: a bare eprintln! put into a copy of a template is found by the same scan.
set -uo pipefail
# Shared setup, named so a change to it runs this suite: platform/tests/5069-helpers.bash
. "$(dirname "${BASH_SOURCE[0]}")/5069-helpers.bash"

# print macros outside the two level-writing sites (test code excluded): prints file:line
scan() { python3 -I - "$1" <<'PY'
import re, sys, pathlib
root = pathlib.Path(sys.argv[1]); hits = []
allowed = {("reqlog.rs", "emit"), ("backup.rs", "say")}
for f in sorted(list(root.glob("templates/*.rs")) + list(root.glob("src/emit.rs"))):
    if f.name.endswith("_tests.rs") or f.name == "model_test.rs": continue
    text = f.read_text()
    cut = re.search(r"^#\[cfg\(test\)\]\s*\nmod tests", text, re.M)
    if cut: text = text[:cut.start()]
    fn = None
    for i, line in enumerate(text.split("\n"), 1):
        m = re.match(r"\s*(?:pub(?:\([a-z]+\))? )?fn (\w+)", line)
        if m: fn = m.group(1)
        # Kade 08:43 — any print: the macros, dbg!, and a write straight to stdout or stderr
        code = line.split("//")[0]
        if re.search(r"\b(e?println|e?print|dbg)!|std::io::std(err|out)\(\)", code) and (f.name, fn) not in allowed:
            hits.append(f"{f.relative_to(root)}:{i}")
print(" ".join(hits))
PY
}

check "no template prints a line without a level" "$(scan "$GEN_DIR")" ""
mkdir -p "$T/np/templates" "$T/np/src"
cp "$GEN_DIR/templates/"*.rs "$T/np/templates/"; cp "$GEN_DIR/src/emit.rs" "$T/np/src/"
python3 -I - "$T/np/templates/store.rs" <<'PY'
import sys
p = sys.argv[1]; s = open(p).read()
old = 'crate::reqlog::log("error", "api.refused", &format!("{}: {m}; refusing to start", crate::model::PRODUCT));'
assert s.count(old) == 1, "the store's start refusal is not where the patch expects it"
open(p, "w").write(s.replace(old, 'eprintln!("{}: {m}; refusing to start", crate::model::PRODUCT);'))
PY
got=$(scan "$T/np")
if [ -n "$got" ]; then echo "ok   NEGATIVE PROOF: a bare eprintln! in a template is found ($got)"; else echo "FAIL NEGATIVE PROOF: the scan missed a bare eprintln!"; fail=1; fi

# every line the running API writes is JSON with a level
levels() { python3 -I -c '
import json, sys
bad, by = [], {}
for l in open(sys.argv[1]):
    l = l.strip()
    if not l: continue
    try: d = json.loads(l)
    except Exception: bad.append(l[:60]); continue
    if d.get("level") not in ("info", "warn", "error"): bad.append(l[:60])
    if d.get("event") == "api.request": by[str(d.get("status"))] = d.get("level")
print(len(bad), by.get(sys.argv[2], "none"))' "$@"; }

BIN=$(build levels 1 0) || { echo "FAIL generate/build"; exit 1; }
DATA="$T/on"; up "$BIN" "$DATA" || exit 1
ART=$(mint https://id.example/art#me)
curl -s -o /dev/null -H "Authorization: Bearer $ART" "$BASE/wine/bottles/bottles"
curl -s -o /dev/null "$BASE/wine/bottles/bottles"
curl -s -o /dev/null -X POST -H "Authorization: Bearer $ART" -H 'Content-Type: application/json' -d '{"name":"b1","note":"x"}' "$BASE/wine/bottles/bottles"
sleep 0.3; down
read -r nbad l200 < <(levels "$DATA/api.log" 200)
read -r _ l401 < <(levels "$DATA/api.log" 401)
check "every line the API wrote is JSON with a level" "$nbad" 0
check "a 2xx request line is info" "$l200" info
check "a 4xx request line is warn" "$l401" warn
# a start the API refuses is one error line
mkdir -p "$T/bad"
env -i PATH=/usr/bin:/bin HOME="$T/bad" WINE_SERVER_BIND="127.0.0.1:$(free_port)" WINE_STORE_PATH="$T/bad/store" WINE_IDENTITY_ISSUER="$ISS" \
  WINE_SERVER_BYTES_DIR="relative/bytes" "$BIN" >"$T/bad/api.log" 2>&1
check "a refused start exits 2" "$?" 2
check "  and says so as one error line" "$(python3 -I -c '
import json,sys
n=0
for l in open(sys.argv[1]):
    try: d=json.loads(l)
    except Exception: continue
    n += d.get("level")=="error" and "bytes_dir" in d.get("message","")
print(n)' "$T/bad/api.log")" 1
exit "$fail"
