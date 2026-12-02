#!/usr/bin/env bats
# @test-type: contract — the real policy-validate runs the planned check over TriG fixtures with arq; no store, no network.
# @domain: policies
# @card: #5059
# @owner: silas
#
# #5059 AC1 — one-home-per-subject counts a thing typed in ANY two chorus storage graphs. It
# named only ontology and instances, and instances holds nothing now, so it passed whatever the
# store held (113 two-home subjects on 2026-12-02, uncounted).

# Shared setup, named so a change to it runs this suite: platform/tests/5059-helpers.bash
load 5059-helpers

setup() { command -v arq >/dev/null || skip "arq not installed — UNMEASURED here, not green"; }

@test "negative proof: a machine typed in infrastructure and ontology, instances empty, is counted" {
  policy_as one-home-per-subject 0
  POLICY_DATA="$ROOT/platform/tests/fixtures/5059/one-home-any-two-graphs.trig" run "$PV"
  [ "$status" -eq 1 ] || { echo "$output"; return 1; }
  [[ "$output" == *"FAIL one-home-per-subject 1 > 0"* ]] || { echo "$output"; return 1; }
}

@test "the old two-graph query counts 0 on the same fixture (the state this card fixes)" {
  cat > "$BATS_TEST_TMPDIR/old.rq" <<'RQ'
SELECT DISTINCT ?s WHERE { GRAPH <urn:chorus:ontology> { ?s a ?t1 } GRAPH <urn:chorus:instances> { ?s a ?t2 } }
RQ
  n=$(arq --results csv --query "$BATS_TEST_TMPDIR/old.rq" --data "$ROOT/platform/tests/fixtures/5059/one-home-any-two-graphs.trig" | tail -n +2 | grep -c . || true)
  [ "$n" -eq 0 ]
}

@test "one home each, or a second type outside urn:chorus:, is clean" {
  cat > "$BATS_TEST_TMPDIR/clean.trig" <<'TRIG'
@prefix c: <https://jeffbridwell.com/chorus#> .
<urn:chorus:domains:infrastructure> { c:m1 a c:Machine . }
<urn:chorus:ontology> { c:Machine a <http://www.w3.org/2002/07/owl#Class> . }
<urn:gathering:people> { c:m1 a c:Machine . }
TRIG
  policy_as one-home-per-subject 0
  POLICY_DATA="$BATS_TEST_TMPDIR/clean.trig" run "$PV"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
}

@test "the #4256 fixture still counts its four (the old class is not lost)" {
  policy_as one-home-per-subject 3
  POLICY_DATA="$ROOT/platform/tests/fixtures/one-home-per-subject-violations.trig" run "$PV"
  [[ "$output" == *"FAIL one-home-per-subject 4 > 3"* ]] || { echo "$output"; return 1; }
}
