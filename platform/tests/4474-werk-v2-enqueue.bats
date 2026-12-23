#!/usr/bin/env bats
# @test-type: unit — a stand-in dagu records its arguments; no live scheduler
# @domain: cicd
# @card: 4474 · owner: kade
# What Jeff sees: a v2 run keeps going after the session that started it exits
# (#4474 run 10 died with the shell that ran `dagu start`).

setup() {
  export MOB_OPEN_BIN=/usr/bin/true  # #4789 — no open mob; never read the live dagu from a unit test
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  export CHORUS_HOME="$BATS_TEST_TMPDIR/home" CHORUS_WERK_BASE="$BATS_TEST_TMPDIR/werks"
  # #5098 — werk-kind (the card's repo label) answers chorus for these chorus-card fixtures
  export WERK_KIND_BIN="$BATS_TEST_TMPDIR/werk-kind"; printf '#!/bin/sh\necho chorus\n' > "$WERK_KIND_BIN"; chmod +x "$WERK_KIND_BIN"
  mkdir -p "$CHORUS_HOME" "$CHORUS_WERK_BASE/kade-4474/platform/pipelines"
  touch "$CHORUS_WERK_BASE/kade-4474/platform/pipelines/cicd.yaml"
  export DAGU="$BATS_TEST_TMPDIR/dagu"
  printf '#!/bin/sh\necho "$@" > "%s/args"\n' "$BATS_TEST_TMPDIR" > "$DAGU"; chmod +x "$DAGU"
}

@test "a v2 run is handed to the scheduler, never run from this shell" {
  # #4579 — cicd reads the card's diff (model changes start as athena), so the werk is a repo
  git -C "$CHORUS_WERK_BASE/kade-4474" init -q && git -C "$CHORUS_WERK_BASE/kade-4474" config user.email t@t && git -C "$CHORUS_WERK_BASE/kade-4474" config user.name t && git -C "$CHORUS_WERK_BASE/kade-4474" add -A && git -C "$CHORUS_WERK_BASE/kade-4474" commit -qm base && git -C "$CHORUS_WERK_BASE/kade-4474" update-ref refs/remotes/origin/main HEAD
  # #5132 — werk-v2's direct path now routes to the card pipeline (proven by the AC1 e2e); the enqueue-not-
  # inline property this suite guards lives in pipeline-start, so drive it directly. Seed the card.check
  # receipt (the card pull emits it) so the build-entry gate passes and the enqueue is reached.
  git -C "$CHORUS_WERK_BASE/kade-4474" rev-parse HEAD > "$CHORUS_WERK_BASE/kade-4474/.werk-check-passed"
  run "$ROOT/platform/scripts/pipeline-start" cicd 4474 kade
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  args="$(cat "$BATS_TEST_TMPDIR/args")"
  [[ "$args" == *" enqueue $CHORUS_WERK_BASE/kade-4474/platform/pipelines/cicd.yaml -- CARD=4474 ROLE=kade" ]] || return 1
  [[ "$args" != *" start "* ]] || return 1
}

@test "negative proof: no card, a bad role or no workflow is refused before dagu" {
  # #5132 — these refusals (bad card/role, no workflow) live in pipeline-start, which werk-v2 execs; drive
  # it directly now that the direct werk-v2 path routes to the card pipeline (proven by the AC1 e2e).
  run "$ROOT/platform/scripts/pipeline-start" cicd "" kade
  [ "$status" -ne 0 ]
  run "$ROOT/platform/scripts/pipeline-start" cicd 4474 'Kade;rm'
  [ "$status" -ne 0 ]
  run "$ROOT/platform/scripts/pipeline-start" cicd 9999 kade
  [ "$status" -ne 0 ]
  [[ "$output" == *"no workflow"* ]] || return 1
  [ ! -f "$BATS_TEST_TMPDIR/args" ]
}

# #4492 — a stale slot verb is refreshed from the installed one before enqueue,
# unless the card changes that verb (then the card's own build stays).
slot_fixture() {
  W="$CHORUS_WERK_BASE/kade-4474"
  git -C "$W" init -q && git -C "$W" config user.email t@t && git -C "$W" config user.name t
  git -C "$W" add -A && git -C "$W" commit -qm base && git -C "$W" update-ref refs/remotes/origin/main HEAD
  mkdir -p "$W/platform/services/werk-test/src"
  printf '[package]\nname = "werk-test"\n' > "$W/platform/services/werk-test/Cargo.toml"
  echo x > "$W/platform/services/werk-test/src/main.rs"
  git -C "$W" add -A && git -C "$W" commit -qm card
  export CHORUS_BIN="$BATS_TEST_TMPDIR/bin"; mkdir -p "$CHORUS_BIN" "$CHORUS_WERK_BASE/kade-bin"
  printf 'NEW-build' > "$CHORUS_BIN/werk-build-bin"; printf 'NEW-test' > "$CHORUS_BIN/werk-test-bin"
  printf 'OLD-build' > "$CHORUS_WERK_BASE/kade-bin/werk-build"
  printf 'CARD-test' > "$CHORUS_WERK_BASE/kade-bin/werk-test"
}

@test "a stale slot verb the card does not change is refreshed before enqueue" {
  slot_fixture
  # #5132 — slot refresh lives in the cicd path (werk-v2's direct path now routes to the card pipeline,
  # which skips it; card-routing is proven by the AC1 e2e). Drive pipeline-start cicd and seed the receipt.
  git -C "$W" rev-parse HEAD > "$W/.werk-check-passed"
  run "$ROOT/platform/scripts/pipeline-start" cicd 4474 kade
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$(cat "$CHORUS_WERK_BASE/kade-bin/werk-build")" = "NEW-build" ] || return 1
  [[ "$output" == *"refreshed kade-bin/werk-build"* ]] || return 1
}

@test "negative proof: a verb the card changes keeps the card's own build" {
  slot_fixture
  git -C "$W" rev-parse HEAD > "$W/.werk-check-passed"
  run "$ROOT/platform/scripts/pipeline-start" cicd 4474 kade
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "$(cat "$CHORUS_WERK_BASE/kade-bin/werk-test")" = "CARD-test" ] || return 1
  [[ "$output" != *"refreshed kade-bin/werk-test"* ]] || return 1
}
