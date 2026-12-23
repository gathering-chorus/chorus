#!/usr/bin/env bats
# @test-type: unit — a stand-in dagu records its arguments; no live scheduler
# @domain: pipelines
# @card: 4515 · owner: wren
# Covers #5132 — AC2 case no_entry_path_reaches_cicd_without_card_check (Kade)
# What Jeff sees (2026-10-14): `chorus-<product> [stream]` starts that
# product's pipeline for a card. chorus-werk, chorus-athena and chorus-borg
# all run pipeline-start; a pipeline with no generated workflow is refused by
# name and nothing is enqueued, so nothing pretends to run.

setup() {
  export MOB_OPEN_BIN=/usr/bin/true  # #4789 — no open mob; never read the live dagu from a unit test
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  export CHORUS_HOME="$BATS_TEST_TMPDIR/home" CHORUS_WERK_BASE="$BATS_TEST_TMPDIR/werks"
  # #5098 — werk-kind (the card's repo label) answers chorus for these chorus-card fixtures
  export WERK_KIND_BIN="$BATS_TEST_TMPDIR/werk-kind"; printf '#!/bin/sh\necho chorus\n' > "$WERK_KIND_BIN"; chmod +x "$WERK_KIND_BIN"
  W="$CHORUS_WERK_BASE/wren-4515"
  mkdir -p "$CHORUS_HOME" "$W/platform/pipelines"
  for p in cicd athena borg-prove; do touch "$W/platform/pipelines/$p.yaml"; done
  # #5132 — the `card` pipeline is read from CANONICAL ($CHORUS_HOME), the pre-werk bootstrap, never the werk
  mkdir -p "$CHORUS_HOME/platform/pipelines"; touch "$CHORUS_HOME/platform/pipelines/card.yaml"
  # #4579 — cicd reads the card's diff (model changes start as athena), so the werk is a repo
  git -C "$W" init -q && git -C "$W" config user.email t@t && git -C "$W" config user.name t && git -C "$W" add -A && git -C "$W" commit -qm base && git -C "$W" update-ref refs/remotes/origin/main HEAD
  # #5132 — the cicd build-entry gate needs a card.check.passed receipt for HEAD. The other tests are not
  # testing the gate, so setup satisfies it; the gate's own test (#5132) removes/stales it to prove the refusal.
  printf '%s\n' "$(git -C "$W" rev-parse HEAD)" > "$W/.werk-check-passed"
  export DAGU="$BATS_TEST_TMPDIR/dagu"
  printf '#!/bin/sh\necho "$@" > "%s/args"\n' "$BATS_TEST_TMPDIR" > "$DAGU"; chmod +x "$DAGU"
}

@test "each product's pipeline is enqueued from the card's werk, by workflow name" {
  for p in cicd athena borg-prove; do
    rm -f "$BATS_TEST_TMPDIR/args"
    run "$ROOT/platform/scripts/pipeline-start" "$p" 4515 wren
    [ "$status" -eq 0 ] || { echo "$p: $output"; return 1; }
    args="$(cat "$BATS_TEST_TMPDIR/args")"
    [[ "$args" == *" enqueue $W/platform/pipelines/$p.yaml -- CARD=4515 ROLE=wren" ]] || { echo "$p: $args"; return 1; }
    [[ "$args" != *" start "* ]] || return 1
  done
}

# #5132 — /cw (werk-v2) DIRECT routes through the card pipeline (re-check -> fresh receipt), NOT a direct cicd
# start (that would skip the check). athena's success handler keeps the direct cicd start.
@test "#5132: werk-v2 direct routes through card.yaml; athena-handler starts cicd" {
  # direct /cw: no DAG_NAME -> pipeline-start card -> enqueue canonical card.yaml
  run "$ROOT/platform/scripts/werk-v2" 4515 wren
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$(cat "$BATS_TEST_TMPDIR/args")" == *" enqueue $CHORUS_HOME/platform/pipelines/card.yaml -- CARD=4515 ROLE=wren" ]] || { echo "$(cat "$BATS_TEST_TMPDIR/args")"; return 1; }
  # athena's success handler: DAG_NAME=athena -> re-emit the HEAD receipt, then start cicd directly (gate finds it)
  rm -f "$BATS_TEST_TMPDIR/args"
  DAG_NAME=athena DAG_RUN_ID=run-x run "$ROOT/platform/scripts/werk-v2" 4515 wren
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$(cat "$BATS_TEST_TMPDIR/args")" == *" enqueue $W/platform/pipelines/cicd.yaml -- CARD=4515 ROLE=wren" ]] || { echo "$(cat "$BATS_TEST_TMPDIR/args")"; return 1; }
  [ "$(cat "$W/.werk-check-passed")" = "$(git -C "$W" rev-parse HEAD)" ] || { echo "athena did not re-emit the HEAD receipt"; return 1; }
}

@test "negative proof: an unknown pipeline is refused by name and never enqueued" {
  run "$ROOT/platform/scripts/pipeline-start" no-such-pipeline 4515 wren
  [ "$status" -ne 0 ]
  [[ "$output" == *"no-such-pipeline has no generated pipeline yet"* ]] || return 1
  [ ! -f "$BATS_TEST_TMPDIR/args" ]
}

@test "negative proof: borg operate has no generated pipeline, refused by name" {
  run "$ROOT/platform/scripts/pipeline-start" borg-operate 4515 wren
  [ "$status" -ne 0 ]
  [[ "$output" == *"borg-operate has no generated pipeline yet"* ]] || return 1
  [ ! -f "$BATS_TEST_TMPDIR/args" ]
}

@test "negative proof: a starter never enqueues when its workflow file is missing" {
  rm "$W/platform/pipelines/athena.yaml"
  run "$ROOT/platform/scripts/pipeline-start" athena 4515 wren
  [ "$status" -ne 0 ]
  [[ "$output" == *"no workflow at $W/platform/pipelines/athena.yaml"* ]] || return 1
  [ ! -f "$BATS_TEST_TMPDIR/args" ]
}

@test "negative proof: a bad pipeline name, card or role is refused before dagu" {
  run "$ROOT/platform/scripts/pipeline-start" '../cicd' 4515 wren
  [ "$status" -ne 0 ]
  run "$ROOT/platform/scripts/pipeline-start" cicd '' wren
  [ "$status" -ne 0 ]
  run "$ROOT/platform/scripts/pipeline-start" cicd 4515 'Wren;rm'
  [ "$status" -ne 0 ]
  run "$ROOT/platform/scripts/pipeline-start" '' 4515 wren
  [ "$status" -ne 0 ]
  [ ! -f "$BATS_TEST_TMPDIR/args" ]
}

# #4637 AC4 — the run names the Jeff line whose turn started it
@test "a run started in a turn a Jeff line woke carries that line; any other run says none" {
  printf '#!/bin/sh\necho "$@" > "%s/args"\necho '"'"'{"msg":"Enqueued dag-run","run-id":"034abc"}'"'"'\n' "$BATS_TEST_TMPDIR" > "$DAGU"; chmod +x "$DAGU"
  export CHORUS_TURN_DIR="$BATS_TEST_TMPDIR/run" CHORUS_LOG_BIN="$BATS_TEST_TMPDIR/log"
  mkdir -p "$CHORUS_TURN_DIR"
  printf '#!/bin/sh\necho "$@" >> "%s/logged"\n' "$BATS_TEST_TMPDIR" > "$CHORUS_LOG_BIN"; chmod +x "$CHORUS_LOG_BIN"
  printf '{"turn_id":"t1","woken_by_line":"57629","at":%s}' "$(date +%s)" > "$CHORUS_TURN_DIR/turn-wren.json"
  run "$ROOT/platform/scripts/pipeline-start" cicd 4515 wren
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  grep -q "pipeline.run.started wren card=4515 pipeline=cicd run_id=034abc started_by=line started_by_line=57629" "$BATS_TEST_TMPDIR/logged" || { cat "$BATS_TEST_TMPDIR/logged"; return 1; }
  # NEGATIVE PROOF: a turn no line woke (a nudge) gives the run no line
  printf '{"turn_id":"t2","woken_by_line":null,"at":%s}' "$(date +%s)" > "$CHORUS_TURN_DIR/turn-wren.json"
  run "$ROOT/platform/scripts/pipeline-start" cicd 4515 wren
  tail -1 "$BATS_TEST_TMPDIR/logged" | grep -q "started_by=none" || { cat "$BATS_TEST_TMPDIR/logged"; return 1; }
  ! tail -1 "$BATS_TEST_TMPDIR/logged" | grep -q "started_by_line" || return 1
}

# #4753 — one go per card: cicd supersedes the card's older waiting run before
# it enqueues. NEGATIVE PROOF: athena never supersedes.
@test "cicd supersedes the card's older run first; athena does not" {
  export CICD_SUPERSEDE_BIN="$BATS_TEST_TMPDIR/sup"
  printf '#!/bin/sh\necho "sup $@" >> "%s/order"\n' "$BATS_TEST_TMPDIR" > "$CICD_SUPERSEDE_BIN"; chmod +x "$CICD_SUPERSEDE_BIN"
  printf '#!/bin/sh\necho "enqueue" >> "%s/order"\n' "$BATS_TEST_TMPDIR" > "$DAGU"
  run "$ROOT/platform/scripts/pipeline-start" cicd 4515 wren
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$(cat "$BATS_TEST_TMPDIR/order")" = "$(printf 'sup 4515 wren\nenqueue')" ] || { cat "$BATS_TEST_TMPDIR/order"; return 1; }
  rm -f "$BATS_TEST_TMPDIR/order"
  run "$ROOT/platform/scripts/pipeline-start" athena 4515 wren
  [ "$(cat "$BATS_TEST_TMPDIR/order")" = "enqueue" ] || { cat "$BATS_TEST_TMPDIR/order"; return 1; }
}

@test "#4752 AC6: a paired card's fix commit is refused as a direct cicd run, naming the navigator's green; nothing enqueued" {
  export PAIR_RERUN_BIN="$BATS_TEST_TMPDIR/pair"
  printf '#!/bin/sh\necho "pair: refused: #4515 is paired; its fix commit goes back through silas'"'"'s green (pair run p2)"; exit 3\n' > "$PAIR_RERUN_BIN"; chmod +x "$PAIR_RERUN_BIN"
  run "$ROOT/platform/scripts/pipeline-start" cicd 4515 wren
  [ "$status" -eq 1 ]
  [[ "$output" == *"silas's green (pair run p2); nothing was enqueued"* ]] || return 1
  [ ! -f "$BATS_TEST_TMPDIR/args" ]
}

@test "#4752 AC6 negative proof: a re-run the pair allows (or no pair) is enqueued, and the pair is asked for the card and role" {
  export PAIR_RERUN_BIN="$BATS_TEST_TMPDIR/pair"
  printf '#!/bin/sh\necho "$@" > "%s/pair-args"\n' "$BATS_TEST_TMPDIR" > "$PAIR_RERUN_BIN"; chmod +x "$PAIR_RERUN_BIN"
  run "$ROOT/platform/scripts/pipeline-start" cicd 4515 wren
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$(cat "$BATS_TEST_TMPDIR/pair-args")" = "rerun 4515 wren" ] || return 1
  [[ "$(cat "$BATS_TEST_TMPDIR/args")" == *" enqueue $W/platform/pipelines/cicd.yaml"* ]] || return 1
}

# #5132 — pipeline-start reads the `card` bootstrap pipeline from CANONICAL ($CHORUS_HOME), every other
# pipeline from the werk. Scoped to pipeline==card so a stale canonical copy can never bypass the werk.
@test "#5132: pipeline-start card enqueues canonical card.yaml; a werk card.yaml never bypasses it" {
  run "$ROOT/platform/scripts/pipeline-start" card 4515 wren
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$(cat "$BATS_TEST_TMPDIR/args")" == *" enqueue $CHORUS_HOME/platform/pipelines/card.yaml -- CARD=4515 ROLE=wren" ]] || { echo "$(cat "$BATS_TEST_TMPDIR/args")"; return 1; }
  # NEGATIVE PROOF: `card` reads CANONICAL only — remove the canonical card.yaml but PUT one in the werk;
  # card still refuses (it never reads the werk copy), so a werk card.yaml can't bootstrap the pipeline.
  rm -f "$CHORUS_HOME/platform/pipelines/card.yaml"; touch "$W/platform/pipelines/card.yaml"; rm -f "$BATS_TEST_TMPDIR/args"
  run "$ROOT/platform/scripts/pipeline-start" card 4515 wren
  [ "$status" -ne 0 ]
  [[ "$output" == *"no canonical workflow"* ]] || { echo "$output"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/args" ]
}

# #5132 AC2/AC3 — the full invariant at the cicd build-entry: a card reaches cicd ONLY carrying a
# card.check.passed receipt for its CURRENT HEAD (every path PRODUCES it via werk-check-receipt; the gate
# REFUSES without one or on a stale HEAD). cicd-land is a separate pipeline and never passes this entry.
@test "#5132: cicd enqueues with a HEAD receipt; refused with none, refused on a stale HEAD" {
  # positive: setup wrote the receipt for HEAD -> cicd passes the gate and enqueues
  run "$ROOT/platform/scripts/pipeline-start" cicd 4515 wren
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$(cat "$BATS_TEST_TMPDIR/args")" == *" enqueue $W/platform/pipelines/cicd.yaml -- CARD=4515 ROLE=wren" ]] || return 1

  # NEGATIVE PROOF 1: no receipt -> refused by name, nothing enqueued
  rm -f "$W/.werk-check-passed" "$BATS_TEST_TMPDIR/args"
  run "$ROOT/platform/scripts/pipeline-start" cicd 4515 wren
  [ "$status" -ne 0 ]
  [[ "$output" == *"no card.check.passed receipt"* ]] || { echo "$output"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/args" ]

  # NEGATIVE PROOF 2: a receipt for a stale HEAD (a commit landed since the check) -> refused, nothing enqueued
  printf '%s\n' "$(git -C "$W" rev-parse HEAD)" > "$W/.werk-check-passed"
  git -C "$W" commit -q --allow-empty -m "unchecked fix commit"
  rm -f "$BATS_TEST_TMPDIR/args"
  run "$ROOT/platform/scripts/pipeline-start" cicd 4515 wren
  [ "$status" -ne 0 ]
  [[ "$output" == *"must be re-checked before cicd"* ]] || { echo "$output"; return 1; }
  [ ! -f "$BATS_TEST_TMPDIR/args" ]
}
