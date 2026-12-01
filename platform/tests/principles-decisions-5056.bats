#!/usr/bin/env bats
# @test-type: unit — the model file or the rows plan against a fixture of the door (LAND_LIVE_JSON);
# dry run, no store, no network, the runner is never called
# @domain: principles
# @card: #5056 AC3 · owner: wren
# Covers: platform/scripts/land-5056-rows
# What Jeff sees on the principles page: the decisions about principles, each a row linked to the domain.
# Model source this suite reads, named so a change to it runs this suite: roles/wren/ontology/decisions-5056.ttl
# Shared setup, named so a change to it runs this suite: platform/tests/5056-helpers.bash

load 5056-helpers

setup() { setup_5056; }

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

@test "the model deploy loads the Decision model: it is in athena-deploy's set" {
  grep -qF 'roles/wren/ontology/decisions-5056.ttl' "$ROOT/platform/services/athena-deploy/src/lib.rs" || return 1
  riot --validate "$SHAPE"
}

# Silas, 2026-11-30 20:36: the land reads each written row back by name and fails on a miss
# (#5047's rows were written and could not be read by name). The door is stood in by a file.
read_back_door() {  # $1 = python statement over `seen`, the {collection/name: status} the door answers
  python3 - "$PLAN" "$T/seen.json" "$1" <<'PY'
import json, sys
seen = {f'businessdecisions/{r["name"]}': 200 for r in json.load(open(sys.argv[1]))}
seen["documents/domain-design-principles"] = 200
seen["domains/principles"] = 200
exec(sys.argv[3])
json.dump(seen, open(sys.argv[2], "w"))
PY
  export LAND_5056_READ_BACK="$T/seen.json"
}

@test "AC3: after the writes every row is read back by name: 11 decisions, the document and the domain row" {
  read_back_door 'pass'
  run python3 "$S" --read-back
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'read back by name: 13 of 13' || { echo "$output"; return 1; }
  ! echo "$output" | grep -q '^UNREAD' || return 1
}

@test "AC3 NEGATIVE: a written row the door cannot find by name fails the land and is named" {
  read_back_door 'seen["businessdecisions/dec-4358"] = 404'
  run python3 "$S" --read-back
  [ "$status" -eq 1 ] || { echo "status $status"; echo "$output"; return 1; }
  echo "$output" | grep -qF 'UNREAD businessdecisions/dec-4358: read by name answered 404' || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'read back by name: 12 of 13' || { echo "$output"; return 1; }
}

@test "AC3 NEGATIVE: a row the door has never heard of, or an answer that is not 200, is unread too" {
  read_back_door 'del seen["documents/domain-design-principles"]; seen["businessdecisions/dec-3749"] = 502'
  run python3 "$S" --read-back
  [ "$status" -eq 1 ] || { echo "status $status"; echo "$output"; return 1; }
  echo "$output" | grep -qF 'UNREAD documents/domain-design-principles: read by name answered 404' || { echo "$output"; return 1; }
  echo "$output" | grep -qF 'UNREAD businessdecisions/dec-3749: read by name answered 502' || { echo "$output"; return 1; }
}

@test "AC3 NEGATIVE: a business decision numbered anything but DEC-N stops the plan" {
  door_before
  plan_with 'rows[0]["decisionNumber"] = "ADR-3749"; rows[0]["name"] = "adr-3749"'
  run python3 "$S"
  [ "$status" -eq 2 ] || { echo "status $status"; echo "$output"; return 1; }
  echo "$output" | grep -qF 'a business decision is numbered DEC-N, not ADR-3749' || { echo "$output"; return 1; }
  ! echo "$output" | grep -q '^ADD' || return 1
}

@test "AC3: on today's door the plan adds the 11 decisions, and once the land has run none is written again" {
  door_before
  run python3 "$S"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$(echo "$output" | grep -c '^ADD    businessdecisions/dec-')" -eq 11 ] || { echo "$output"; return 1; }
  door_after
  run python3 "$S"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$(echo "$output" | grep -c '^SAME   businessdecisions/dec-')" -eq 11 ] || { echo "$output"; return 1; }
  ! echo "$output" | grep -q '^ADD' || return 1
}
