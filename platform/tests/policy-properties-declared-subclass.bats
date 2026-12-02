#!/usr/bin/env bats
# @test-type: contract — the real policy-validate runs the planned check over a TriG fixture with arq; no store, no network.
# @domain: policies
# @card: #5059
# @owner: silas
#
# #5059, folded in (Jeff 12-02 16:44): domain-properties-declared reads a shape the way SHACL
# does — sh:targetClass covers the target's subclasses. #5056's BusinessDecision rows carry
# DecisionShape's fields and were counted as undeclared (main 215 -> 222). The fix must not
# hide a field no shape declares on a subclass row.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
PV="$ROOT/platform/scripts/policy-validate"
FX="$ROOT/platform/tests/fixtures/5021/domain-properties-declared.trig"

setup() {
  command -v arq >/dev/null || skip "arq not installed — UNMEASURED here, not green"
  python3 - "$ROOT" "$BATS_TEST_TMPDIR/p.json" <<'PY'
import json, sys
r = [x for x in json.load(open(sys.argv[1] + "/designing/domains/policies/policy-checks-5021.json")) if x["name"] == "domain-properties-declared"]
json.dump({"data": r}, open(sys.argv[2], "w"))
PY
  export POLICIES_JSON="$BATS_TEST_TMPDIR/p.json" POLICY_DATA="$FX"
}

@test "negative proof: an undeclared field on a subclass row still counts, and only it" {
  run "$PV" --domain z
  [ "$status" -eq 1 ] || { echo "$output"; return 1; }
  echo "$output" | grep -q '^FAIL domain-properties-declared 1 > 0' || { echo "$output"; return 1; }
  echo "$output" | grep -q 'chorus#SubThing https://jeffbridwell.com/chorus#stray' || { echo "$output"; return 1; }
}

@test "a field the superclass's shape declares is declared on the subclass row" {
  run "$PV" --domain z
  ! echo "$output" | grep -q 'chorus#SubThing https://jeffbridwell.com/chorus#size' || { echo "$output"; return 1; }
}

@test "the plan's query follows subClassOf* to the shape's target" {
  grep -q 'rdfs:subClassOf\* ?t . ?sh sh:targetClass ?t' "$BATS_TEST_TMPDIR/p.json" || return 1
}
