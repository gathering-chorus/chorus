#!/usr/bin/env bats
# @test-type: contract — the real policy-validate runs the planned check over TriG fixtures with arq; no store, no network.
# @domain: policies
# @card: #5059
# @owner: silas
#
# #5059 AC2 — step-implemented reads the steps where they are stored. It read
# urn:chorus:instances; the steps moved to urn:chorus:domains:value-streams, so it read nothing.

# Shared setup, named so a change to it runs this suite: platform/tests/5059-helpers.bash
load 5059-helpers

setup() { command -v arq >/dev/null || skip "arq not installed — UNMEASURED here, not green"; }

@test "negative proof: a werk step in value-streams with no implementer is counted, and only it" {
  policy_as step-implemented 0
  POLICY_DATA="$ROOT/platform/tests/fixtures/5059/step-implemented-value-streams.trig" run "$PV"
  [ "$status" -eq 1 ] || { echo "$output"; return 1; }
  [[ "$output" == *"FAIL step-implemented 1 > 0"* ]] || { echo "$output"; return 1; }
}

@test "the plan's query names no graph, so the next move cannot empty it" {
  run "$PCF" step-implemented checkSpec
  [ "$status" -eq 0 ] || return 1
  [[ "$output" != *"<urn:chorus:"* ]] || { echo "$output"; return 1; }
}

@test "an implementer stored in another graph counts as implemented" {
  cat > "$BATS_TEST_TMPDIR/split.trig" <<'TRIG'
@prefix c: <https://jeffbridwell.com/chorus#> .
<urn:chorus:domains:value-streams> { c:s1 a c:ValueStreamStep ; c:inStream c:value-stream-athena . }
<urn:chorus:domains:skills> { c:s1 c:implementedBy "athena-gen" . }
TRIG
  policy_as step-implemented 0
  POLICY_DATA="$BATS_TEST_TMPDIR/split.trig" run "$PV"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
}
