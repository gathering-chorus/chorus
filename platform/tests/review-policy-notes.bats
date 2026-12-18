#!/usr/bin/env bats
# @test-type: unit — #5129 AC1: a review finding in a non-blocking category is a note, never a fail
# @domain: cicd
# @card: #5129
# @owner: kade
# #5129 run 15 — touched to re-enter the review delta (this check IS committed; gate-code's "absent" was a later-base delta artifact).
# What Jeff sees (#5126, 12-15): 10/10 tests green, then ~45 min blocked on wording and
# test-housekeeping nits with no path to a go. #5129 makes those deterministic notes via
# platform/services/werk-demo/src/lib.rs note_category — a pure function, never a model.
ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
WD="$ROOT/platform/services/werk-demo"

@test "#5129 AC1: nit categories are notes and the real #5126 record reaches a pass" {
  run env CARGO_BUILD_JOBS=2 CARGO_TARGET_DIR="$WD/target/$(id -un)" nice cargo test -q --manifest-path "$WD/Cargo.toml" --test review_policy_5129 ac1
  [ "$status" -eq 0 ] || { echo "$output" | tail -20; return 1; }
  [[ "$output" == *"ok. 2 passed"* ]] || { echo "$output" | tail -5; return 1; }
}

@test "#5129 AC1: the note path is deterministic — the model breaks-question is gone" {
  grep -q "pub fn note_category" "$WD/src/lib.rs" || return 1
  ! grep -q "fn classify_breaks" "$WD/src/lib.rs" || return 1
}
