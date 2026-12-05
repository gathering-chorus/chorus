#!/usr/bin/env bats
# @test-type: contract — verifies domain-properties-declared uses MINUS (once per run) + store timeout, and proves the old FILTER NOT EXISTS form times out.
# @domain: policies
# @card: #5070
# @owner: borg-queen

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
PV="$ROOT/platform/scripts/policy-validate"
PJSON="$ROOT/designing/domains/policies/policy-checks-5021.json"
FX="$ROOT/platform/tests/fixtures/5021/domain-properties-declared.trig"

setup() {
  T="$BATS_TEST_TMPDIR"
  python3 - "$PJSON" "$T" <<'PY'
import json, os, sys

rows = [x for x in json.load(open(sys.argv[1])) if x["name"] == "domain-properties-declared"]
assert len(rows) == 1, f"expected 1 domain-properties-declared row, got {len(rows)}"
row = rows[0]
spec = row["checkSpec"]
assert "MINUS" in spec and "SELECT DISTINCT ?c ?p" in spec, "expected MINUS subquery in checkSpec"
assert "FILTER NOT EXISTS" not in spec, "FILTER NOT EXISTS must not be present"

tmp = sys.argv[2]
json.dump({"data": [row]}, open(os.path.join(tmp, "new.json"), "w"))

old_row = dict(row)
old_row["checkSpec"] = (
    "SELECT DISTINCT ?c ?p WHERE { GRAPH <urn:chorus:domains:{domain}> { "
    "?s a ?c ; ?p ?o FILTER(?p != rdf:type && ?p NOT IN ("
    "<http://purl.org/dc/terms/created>, <http://purl.org/dc/terms/modified>, "
    "<http://purl.org/dc/terms/creator>, <http://purl.org/dc/terms/contributor>)) } "
    "FILTER NOT EXISTS { GRAPH <urn:chorus:ontology> { "
    "?c rdfs:subClassOf* ?t . ?sh sh:targetClass ?t . "
    "{ ?sh sh:property/sh:path ?p } UNION { ?sh sh:node/sh:property/sh:path ?p } "
    "UNION { ?sh sh:or/rdf:rest*/rdf:first/sh:property/sh:path ?p } } } }"
)
json.dump({"data": [old_row]}, open(os.path.join(tmp, "old.json"), "w"))

no_decl = dict(row)
no_decl["checkSpec"] = (
    "SELECT DISTINCT ?c ?p WHERE { GRAPH <urn:chorus:domains:{domain}> { "
    "?s a ?c ; ?p ?o FILTER(?p != rdf:type) } }"
)
json.dump({"data": [no_decl]}, open(os.path.join(tmp, "no_decl.json"), "w"))
PY
}

@test "store SPARQL query carries timeout param and invalid timeout fails as BROKEN" {
  run python3 - "$PV" "$T/new.json" <<'PY'
import http.server, json, os, subprocess, sys, threading, urllib.parse

seen = {}
class H(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        n = int(self.headers.get("Content-Length", 0))
        body = self.rfile.read(n).decode()
        seen["params"] = urllib.parse.parse_qs(body)
        self.send_response(200)
        self.send_header("Content-Type", "application/sparql-results+json")
        self.end_headers()
        self.wfile.write(json.dumps({"results": {"bindings": []}}).encode())
    def log_message(self, *a): pass

srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
port = srv.server_address[1]
threading.Thread(target=srv.serve_forever, daemon=True).start()
env = dict(os.environ, POLICIES_JSON=sys.argv[2], POLICY_SPARQL_URL=f"http://127.0.0.1:{port}/query", POLICY_SPARQL_TIMEOUT="1")
env.pop("POLICY_DATA", None)
p = subprocess.run([sys.argv[1], "--domain", "x"], env=env, capture_output=True, text=True)
srv.shutdown()
assert p.returncode == 0, f"fast mock failed: {p.returncode} {p.stdout} {p.stderr}"
assert seen.get("params", {}).get("timeout") == ["1"], f"missing timeout param: {seen}"
PY
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }

  POLICY_SPARQL_TIMEOUT=bogus POLICIES_JSON="$T/new.json" POLICY_DATA="$FX" run "$PV" --domain x
  [ "$status" -eq 2 ] && echo "$output" | grep -q 'BROKEN domain-properties-declared: invalid POLICY_SPARQL_TIMEOUT' || { echo "$output"; return 1; }

  POLICY_SPARQL_TIMEOUT=0 POLICIES_JSON="$T/new.json" POLICY_DATA="$FX" run "$PV" --domain x
  [ "$status" -eq 2 ] && echo "$output" | grep -q 'BROKEN domain-properties-declared: invalid POLICY_SPARQL_TIMEOUT' || { echo "$output"; return 1; }
}

@test "fixture x=1, y=0, z=1 (inherited size allowed, stray caught)" {
  command -v arq >/dev/null || { echo "arq not installed — UNMEASURED" >&2; return 1; }
  POLICIES_JSON="$T/new.json" POLICY_DATA="$FX" run "$PV" --domain x
  [ "$status" -eq 1 ] && echo "$output" | grep -q '^FAIL domain-properties-declared 1 > 0' || { echo "$output"; return 1; }

  POLICIES_JSON="$T/new.json" POLICY_DATA="$FX" run "$PV" --domain y
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }

  POLICIES_JSON="$T/new.json" POLICY_DATA="$FX" run "$PV" --domain z
  [ "$status" -eq 1 ] && echo "$output" | grep -q 'chorus#SubThing https://jeffbridwell.com/chorus#stray' || { echo "$output"; return 1; }
  ! echo "$output" | grep -q 'chorus#SubThing https://jeffbridwell.com/chorus#size' || { echo "$output"; return 1; }
}

@test "negative proof: removing MINUS flags clean domain y" {
  command -v arq >/dev/null || { echo "arq not installed — UNMEASURED" >&2; return 1; }
  POLICIES_JSON="$T/no_decl.json" POLICY_DATA="$FX" run "$PV" --domain y
  [ "$status" -eq 1 ] || { echo "$output"; return 1; }
}

@test "negative proof: MINUS catches stray in <10s; old FILTER NOT EXISTS exceeds 10s limit" {
  command -v arq >/dev/null || { echo "arq not installed — UNMEASURED" >&2; return 1; }
  python3 - "$T/heavy.trig" <<'PY'
import sys
lines = [
    "@prefix c: <https://jeffbridwell.com/chorus#> .",
    "@prefix sh: <http://www.w3.org/ns/shacl#> .",
    "@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .",
    "@prefix rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> .",
    "<urn:chorus:ontology> {",
]
prev = "c:Root"
for i in range(1, 26):
    cur = f"c:Sub{i}"
    lines.append(f"  {cur} rdfs:subClassOf {prev} .")
    prev = cur
or_elems = " ".join(f"[ sh:property [ sh:path c:p{j} ] ]" for j in range(1, 12))
lines.append(f"  c:RootShape a sh:NodeShape ; sh:targetClass c:Root ; sh:property [ sh:path c:p0 ] ; sh:or ( {or_elems} ) .")
lines.append("}")
lines.append("<urn:chorus:domains:fast> {")
for i in range(25000):
    props = " ; ".join(f"c:p{j} \"v\"" for j in range(12))
    lines.append(f"  c:row{i} a c:Sub25 ; {props} .")
lines.append("  c:bad a c:Sub25 ; c:p0 \"a\" ; c:stray \"x\" .")
lines.append("}")
open(sys.argv[1], "w").write("\n".join(lines))
PY

  POLICY_SPARQL_TIMEOUT=10 POLICIES_JSON="$T/new.json" POLICY_DATA="$T/heavy.trig" run "$PV" --domain fast
  [ "$status" -eq 1 ] && echo "$output" | grep -q '^FAIL domain-properties-declared 1 > 0' && echo "$output" | grep -q 'chorus#Sub25 https://jeffbridwell.com/chorus#stray' || { echo "$output"; return 1; }

  POLICY_SPARQL_TIMEOUT=10 POLICIES_JSON="$T/old.json" POLICY_DATA="$T/heavy.trig" run "$PV" --domain fast
  [ "$status" -eq 2 ] && echo "$output" | grep -qi 'timed out' || { echo "$output"; return 1; }
}
