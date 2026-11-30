#!/usr/bin/env bats
# @test-type: unit — the model file, the rows plan against a fixture of the door (LAND_LIVE_JSON),
# and the plan file itself; dry run, no store, no network, the runner is never called
# @domain: principles
# @card: #5056 AC1-AC4 · owner: wren
# Covers: platform/scripts/land-5056-rows
# What Jeff sees on the principles page: roles named as a reader, principles' own design doc,
# the 11 decisions about principles, and no hand-written note standing in for a fold.
# The page's own drawing is proving/flows/principles-page-whole.spec.cjs; the two folds' reads
# are platform/api/tests/handlers/principles-page-whole-5056.test.ts.
# Model sources this suite reads, named so a change to either runs it:
# roles/silas/ontology/chorus.ttl roles/wren/ontology/decisions-5056.ttl

setup() {
  ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
  S="$ROOT/platform/scripts/land-5056-rows"
  PLAN="$ROOT/designing/domains/decisions/decisions-5056.json"
  MODEL="$ROOT/roles/silas/ontology/chorus.ttl"
  SHAPE="$ROOT/roles/wren/ontology/decisions-5056.ttl"
  T="$BATS_TEST_TMPDIR"
  C="https://jeffbridwell.com/chorus#"
}

# the domains that read a domain, by the model file's consumes edges, one per line
readers_of() {  # $1 model ttl, $2 domain
  riot --output=nt "$1" | grep -F "<${C}consumes> <${C}$2> ." | sed "s|^<${C}\([^>]*\)>.*|\1|" | sort -u
}

# the door as it stood on 2026-11-30 16:48: no decision rows, no design doc, Loom's link, three notes
door_before() {
  cat > "$T/live.json" <<'JSON'
{"businessdecisions": [], "documents": [],
 "domains": [{"name": "principles", "ownedBy": "principal-wren", "hasDesignDoc": "document-loom-subproduct-design",
              "foldNote": ["Decisions: 0 because none carries hasDomain", "Infrastructure: 0 because no environment row", "Services: no Service row names it yet"]}]}
JSON
  export LAND_LIVE_JSON="$T/live.json"
}

# the door once the land has run, built from the plan file
door_after() {
  python3 - "$PLAN" "$T/live.json" "$S" <<'PY'
import json, sys
plan = json.load(open(sys.argv[1]))
fields = ("label", "decisionNumber", "decidedOn", "status", "context", "decision", "rationale", "source", "appliesTo")
rows = [{"name": r["name"], **{k: r[k] for k in fields}, "hasDomain": "principles", "ownedBy": "principal-wren"} for r in plan]
# the document row exactly as the script plans it (its own DESIGN_DOC), so the two cannot drift
import importlib.machinery, importlib.util
ld = importlib.machinery.SourceFileLoader("land5056", sys.argv[3])
m = importlib.util.module_from_spec(importlib.util.spec_from_loader("land5056", ld)); ld.exec_module(m)
doc = {"name": m.DESIGN_DOC[0][1], **m.DESIGN_DOC[0][2]}
json.dump({"businessdecisions": rows, "documents": [doc],
           "domains": [{"name": "principles", "hasDesignDoc": "document-domain-design-principles"}]}, open(sys.argv[2], "w"))
PY
  export LAND_LIVE_JSON="$T/live.json"
}

# a copy of the plan with one change, for the refusals
plan_with() {  # $1 = python statement over `rows`
  python3 -c 'import json,sys; rows=json.load(open(sys.argv[1])); exec(sys.argv[3]); json.dump(rows, open(sys.argv[2],"w"))' "$PLAN" "$T/plan.json" "$1"
  export LAND_5056_PLAN="$T/plan.json"
}

@test "AC1: the model names roles as a reader of principles" {
  run readers_of "$MODEL" principles
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qx 'roles' || { echo "readers of principles: $output"; return 1; }
}

@test "AC1 NEGATIVE: without that edge the same read names no reader" {
  grep -vF 'chorus:roles chorus:consumes chorus:principles .' "$MODEL" > "$T/without.ttl"
  ! cmp -s "$MODEL" "$T/without.ttl" || { echo "the fixture did not change the file"; return 1; }
  run readers_of "$T/without.ttl" principles
  ! echo "$output" | grep -qx 'roles' || { echo "roles is still read as a reader: $output"; return 1; }
  # and the read itself still works on that file: roles still reads security there
  run readers_of "$T/without.ttl" security
  echo "$output" | grep -qx 'roles' || { echo "the read found nothing at all: $output"; return 1; }
}

@test "AC2 and AC3: on today's door the plan adds 11 decisions and the design doc, then links principles to its own doc and removes the notes" {
  door_before
  run python3 "$S"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$(echo "$output" | grep -c '^ADD    businessdecisions/dec-')" -eq 11 ] || { echo "$output"; return 1; }
  echo "$output" | grep -q '^ADD    documents/domain-design-principles  ' || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'CHANGE domains/principles  {"foldNote": null, "hasDesignDoc": "domain-design-principles"}' || { echo "$output"; return 1; }
  echo "$output" | grep -qF '12 add, 1 change, 0 delete' || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'nothing written (dry run)' || { echo "$output"; return 1; }
  # the document is written before the link that names it
  doc=$(echo "$output" | grep -n '^ADD    documents/' | cut -d: -f1); link=$(echo "$output" | grep -n '^CHANGE domains/principles' | cut -d: -f1)
  [ "$doc" -lt "$link" ] || { echo "the link (line $link) is planned before its document (line $doc)"; return 1; }
}

@test "AC2 and AC3: once the land has run there is nothing left to write" {
  door_after
  run python3 "$S"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF '0 add, 0 change, 0 delete; 13 same' || { echo "$output"; return 1; }
}

@test "AC2: the design doc the row names is in the repo, and says what the domain is now and what is next" {
  f="$ROOT/designing/docs/principles-domain-design.html"
  [ -s "$f" ] || { echo "missing $f"; return 1; }
  grep -q '<h2>Now</h2>' "$f" || return 1
  grep -q '<h2>Next</h2>' "$f" || return 1
}

@test "AC3: each planned decision is about principles, is named after its number, and cites a file that exists" {
  run python3 - "$PLAN" "$ROOT" <<'PY'
import json, os, re, sys
rows = json.load(open(sys.argv[1]))
bad = []
for r in rows:
    if r["hasDomain"] != ["principles"]: bad.append(f'{r["name"]}: hasDomain {r["hasDomain"]}')
    if r["name"] != r["decisionNumber"].lower(): bad.append(f'{r["name"]}: named off its number {r["decisionNumber"]}')
    if not re.fullmatch(r"DEC-[0-9]+", r["decisionNumber"]): bad.append(f'{r["name"]}: number {r["decisionNumber"]}')
    if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", r["decidedOn"]): bad.append(f'{r["name"]}: decidedOn {r["decidedOn"]}')
    if r["status"] not in ("proposed", "accepted", "superseded", "retired"): bad.append(f'{r["name"]}: status {r["status"]}')
    for k in ("context", "decision", "rationale"):
        if len(r[k]) < 20: bad.append(f'{r["name"]}: {k} is shorter than the shape allows')
    if not os.path.isfile(os.path.join(sys.argv[2], r["source"])): bad.append(f'{r["name"]}: source {r["source"]} is not in the repo')
print(len(rows)); print("\n".join(bad))
sys.exit(1 if bad else 0)
PY
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$(echo "$output" | head -1)" = "11" ] || { echo "$output"; return 1; }
}

@test "AC3: the Decision model names both kinds, carries the domain link, and sets no pattern on a row's name" {
  riot --output=nt "$SHAPE" > "$T/shape.nt"
  grep -qF "<${C}BusinessDecision> <http://www.w3.org/2000/01/rdf-schema#subClassOf> <${C}Decision>" "$T/shape.nt" || return 1
  grep -qF "<${C}ArchitectureDecision> <http://www.w3.org/2000/01/rdf-schema#subClassOf> <${C}Decision>" "$T/shape.nt" || return 1
  grep -qF "<http://www.w3.org/ns/shacl#path> <${C}hasDomain>" "$T/shape.nt" || return 1
  # a name pattern the door's mint does not match makes every row unreadable by name (#5047):
  # the three shapes themselves carry no sh:pattern (their fields do)
  ! grep -E "^<${C}(Decision|BusinessDecision|ArchitectureDecision)Shape> <http://www.w3.org/ns/shacl#pattern>" "$T/shape.nt" || return 1
}

@test "AC3 NEGATIVE: a decision named off its number stops the plan, nothing planned" {
  door_before
  plan_with 'rows[0]["name"] = "3749"'
  run python3 "$S"
  [ "$status" -eq 2 ] || { echo "status $status"; echo "$output"; return 1; }
  echo "$output" | grep -qF 'a row is named after its number (dec-3749)' || { echo "$output"; return 1; }
  ! echo "$output" | grep -q '^ADD' || return 1
}

@test "AC3 NEGATIVE: two decisions sharing a name, or a source file that is not in the repo, stop the plan" {
  door_before
  plan_with 'rows[1]["name"] = rows[0]["name"]'
  run python3 "$S"
  [ "$status" -eq 2 ] || { echo "status $status"; echo "$output"; return 1; }
  echo "$output" | grep -qF 'two planned decisions share a name' || { echo "$output"; return 1; }
  plan_with 'rows[0]["source"] = "roles/wren/ontology/no-such-file.ttl"'
  run python3 "$S"
  [ "$status" -eq 2 ] || { echo "status $status"; echo "$output"; return 1; }
  echo "$output" | grep -qF 'is not in the repo' || { echo "$output"; return 1; }
  ! echo "$output" | grep -q '^ADD' || return 1
}

@test "AC4: a principles row that carries no fold note is not written for one" {
  cat > "$T/live.json" <<'JSON'
{"businessdecisions": [], "documents": [], "domains": [{"name": "principles", "hasDesignDoc": "document-loom-subproduct-design"}]}
JSON
  LAND_LIVE_JSON="$T/live.json" run python3 "$S"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'CHANGE domains/principles  {"hasDesignDoc": "domain-design-principles"}' || { echo "$output"; return 1; }
  ! echo "$output" | grep -q 'foldNote' || return 1
}

@test "the model deploy loads the Decision model: it is in athena-deploy's set" {
  grep -qF 'roles/wren/ontology/decisions-5056.ttl' "$ROOT/platform/services/athena-deploy/src/lib.rs" || return 1
  riot --validate "$SHAPE"
}
