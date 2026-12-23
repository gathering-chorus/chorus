#!/usr/bin/env bats
# @test-type: unit — temp werks and a stub dagu, no live service
# @domain: pipelines
# What Jeff sees (#4522 AC12): a wine-diary card's cicd run reaches its demo. A chorus
# card's run still starts the demo from its own werk (#4502); a card whose werk is
# another repo (werk-kind: its card's repo:<name> label, #5098 AC2) starts canonical
# chorus's, which it has none of its own. werk-kind is stubbed here; its decision is
# proven in werk-test/tests/suites_retired_5098.rs.

setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  PC="$ROOT/platform/scripts/pipeline-child"
  export CHORUS_HOME="$BATS_TEST_TMPDIR/chorus"
  export CHORUS_WERK_BASE="$BATS_TEST_TMPDIR/werks"
  mkdir -p "$CHORUS_HOME/platform/pipelines" "$CHORUS_HOME/platform/config" "$CHORUS_WERK_BASE"
  echo "name: demo" > "$CHORUS_HOME/platform/pipelines/demo.yaml"
  # a chorus card's werk, with its own demo
  mkdir -p "$CHORUS_WERK_BASE/silas-1/platform/pipelines"
  echo "name: demo" > "$CHORUS_WERK_BASE/silas-1/platform/pipelines/demo.yaml"
  # a target repo's werk: no platform/
  mkdir -p "$CHORUS_WERK_BASE/silas-2/designing/tests"
  echo "#!/bin/sh" > "$CHORUS_WERK_BASE/silas-2/designing/tests/test-shapes.sh"
  # werk-kind, stubbed: silas-1 is chorus, silas-2 a target, anything else cannot be told
  export WERK_KIND_BIN="$BATS_TEST_TMPDIR/werk-kind"
  printf '#!/bin/sh
case "$1" in */silas-1) echo chorus ;; */silas-2) echo "target wine-diary" ;; *) echo "refused card-unreadable" >&2; exit 2 ;; esac
' > "$WERK_KIND_BIN"
  chmod +x "$WERK_KIND_BIN"
  # a stub dagu that says what it was asked
  mkdir -p "$BATS_TEST_TMPDIR/bin"
  printf '#!/bin/sh\necho "dagu $*"\n' > "$BATS_TEST_TMPDIR/bin/dagu"
  chmod +x "$BATS_TEST_TMPDIR/bin/dagu"
  export PATH="$BATS_TEST_TMPDIR/bin:$PATH"
}

@test "a chorus card's demo comes from its own werk" {
  run "$PC" path demo 1 silas
  [ "$status" -eq 0 ]
  [ "$output" = "$CHORUS_WERK_BASE/silas-1/platform/pipelines/demo.yaml" ]
}

@test "a target repo card's demo comes from canonical chorus" {
  run "$PC" path demo 2 silas
  [ "$status" -eq 0 ]
  [ "$output" = "$CHORUS_HOME/platform/pipelines/demo.yaml" ]
}

@test "start hands dagu that file with the card, the role and the extra params" {
  run "$PC" start demo 2 silas TRACE=t-1
  [ "$status" -eq 0 ]
  [ "$output" = "dagu --config $CHORUS_HOME/platform/config/dagu.yaml start $CHORUS_HOME/platform/pipelines/demo.yaml -- CARD=2 ROLE=silas TRACE=t-1" ]
}

@test "negative proof: a chorus werk missing its demo is refused, never canonical's" {
  rm "$CHORUS_WERK_BASE/silas-1/platform/pipelines/demo.yaml"
  run "$PC" start demo 1 silas TRACE=t
  [ "$status" -eq 1 ]
  [[ "$output" == *"the card's own werk"* ]] || return 1
  [[ "$output" != *"dagu --config"* ]] || return 1
}

@test "negative proof: a werk werk-kind cannot tell gets no workflow, never canonical's or its own" {
  mkdir -p "$CHORUS_WERK_BASE/silas-3/platform/pipelines"
  echo "name: demo" > "$CHORUS_WERK_BASE/silas-3/platform/pipelines/demo.yaml"
  run "$PC" start demo 3 silas TRACE=t
  [ "$status" -eq 1 ]
  [[ "$output" == *"cannot tell"* ]] || return 1
  [[ "$output" != *"dagu --config"* ]] || return 1
}

@test "pipeline-start enqueues a target repo card's cicd from canonical, without athena's model routing" {
  W="$CHORUS_WERK_BASE/silas-2"
  echo "name: cicd" > "$CHORUS_HOME/platform/pipelines/cicd.yaml"
  git -C "$W" init -q && git -C "$W" config user.email t@t && git -C "$W" config user.name t
  git -C "$W" add -A && git -C "$W" commit -qm base && git -C "$W" update-ref refs/remotes/origin/main HEAD
  # a model file changes on the card: in chorus that routes to athena; here it must not
  mkdir -p "$W/designing/ontology" && echo "# rule" > "$W/designing/ontology/tastings.ttl"
  git -C "$W" add -A && git -C "$W" commit -qm card
  # #5132 — a target-repo card carries its OWN card.check.passed receipt: its pull routes through
  # werk-card → werk-check-receipt (Silas 12-23), so the cicd build-entry gate finds a receipt for HEAD.
  # The gate is NOT exempt for target repos — wine-diary is the main case #5132 protects — so seed it.
  git -C "$W" rev-parse HEAD > "$W/.werk-check-passed"
  export MOB_OPEN_BIN=/usr/bin/true CICD_SUPERSEDE_BIN=/usr/bin/true PAIR_RERUN_BIN=/nonexistent CHORUS_LOG_BIN=/usr/bin/true
  export ATHENA_DEPLOY="$BATS_TEST_TMPDIR/bin/athena-deploy"
  printf '#!/bin/sh\necho "athena-deploy was asked" >&2\necho "model|designing/ontology/tastings.ttl"\n' > "$ATHENA_DEPLOY"; chmod +x "$ATHENA_DEPLOY"
  export DAGU="$BATS_TEST_TMPDIR/bin/dagu-enq"
  printf '#!/bin/sh\necho "$@" > "%s/args"\n' "$BATS_TEST_TMPDIR" > "$DAGU"; chmod +x "$DAGU"
  run "$ROOT/platform/scripts/pipeline-start" cicd 2 silas
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$(cat "$BATS_TEST_TMPDIR/args")" == *" enqueue $CHORUS_HOME/platform/pipelines/cicd.yaml -- CARD=2 ROLE=silas" ]] || return 1
  [[ "$output" != *"athena-deploy was asked"* ]] || return 1
  # NEGATIVE PROOF: the same werk told as chorus is a chorus-shaped werk, so the
  # model change routes to athena, and with no athena pass it is refused
  printf '#!/bin/sh\necho chorus\n' > "$WERK_KIND_BIN"
  mkdir -p "$W/platform/pipelines"; echo "name: cicd" > "$W/platform/pipelines/cicd.yaml"
  rm -f "$BATS_TEST_TMPDIR/args"
  ATHENA_PASS_DIR="$BATS_TEST_TMPDIR/none" run "$ROOT/platform/scripts/pipeline-start" cicd 2 silas
  [ "$status" -ne 0 ]
  [[ "$output" == *"changes the model"* ]] || return 1
  [ ! -f "$BATS_TEST_TMPDIR/args" ]
}

# #5132 NEGATIVE PROOF (companion to the receipt seed above): a target-repo card with NO card.check.passed
# receipt is refused at the cicd build-entry gate — the gate is not exempt for target repos. Remove the
# seed in the positive case and it goes red here, so the receipt is load-bearing, not green-paint (#3734).
@test "#5132 NEGATIVE: a target-repo card with no check receipt is refused at the build-entry gate" {
  W="$CHORUS_WERK_BASE/silas-2"
  echo "name: cicd" > "$CHORUS_HOME/platform/pipelines/cicd.yaml"
  git -C "$W" init -q && git -C "$W" config user.email t@t && git -C "$W" config user.name t
  git -C "$W" add -A && git -C "$W" commit -qm base && git -C "$W" update-ref refs/remotes/origin/main HEAD
  export MOB_OPEN_BIN=/usr/bin/true CICD_SUPERSEDE_BIN=/usr/bin/true PAIR_RERUN_BIN=/nonexistent CHORUS_LOG_BIN=/usr/bin/true
  export DAGU="$BATS_TEST_TMPDIR/bin/dagu-enq"
  printf '#!/bin/sh\necho "$@" > "%s/args"\n' "$BATS_TEST_TMPDIR" > "$DAGU"; chmod +x "$DAGU"
  # deliberately NO .werk-check-passed written for this HEAD
  run "$ROOT/platform/scripts/pipeline-start" cicd 2 silas
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"no card.check.passed receipt"* ]] || { echo "$output"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/args" ]
}

@test "a missing werk or bad arguments refuse" {
  run "$PC" path demo 9 silas
  [ "$status" -eq 1 ]
  run "$PC" go demo 1 silas
  [ "$status" -eq 1 ]
}

@test "#5098 werk-kind passes werk-test's answer through and refuses anything else" {
  WK="$ROOT/platform/scripts/werk-kind"
  stub="$BATS_TEST_TMPDIR/werk-test"
  printf '#!/bin/sh\necho "target wine-diary"\n' > "$stub"; chmod +x "$stub"
  run env WERK_TEST_BIN="$stub" "$WK" /w/silas-2
  [ "$status" -eq 0 ] && [ "$output" = "target wine-diary" ]
  printf '#!/bin/sh\necho chorus\n' > "$stub"
  run env WERK_TEST_BIN="$stub" "$WK" /w/silas-1
  [ "$status" -eq 0 ] && [ "$output" = "chorus" ]
  # NEGATIVE PROOF: a refusal, and a werk-test too old to know werk-kind, both refuse by name
  printf '#!/bin/sh\necho "refused repo-label-no-row: atlas"; exit 2\n' > "$stub"
  run env WERK_TEST_BIN="$stub" "$WK" /w/silas-3
  [ "$status" -eq 2 ] && [[ "$output" == *"repo-label-no-row"* ]]
  printf '#!/bin/sh\necho "werk-test: REFUSED — no werk at werk-kind"; exit 2\n' > "$stub"
  run env WERK_TEST_BIN="$stub" "$WK" /w/silas-4
  [ "$status" -eq 2 ] && [[ "$output" == *"gave no answer"* ]]
}
