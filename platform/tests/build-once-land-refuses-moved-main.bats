#!/usr/bin/env bats
# @test-type: integration — real git repos and the real werk-merge / werk-deploy code in temp folders, gh and installer shimmed; no network.
# @domain: builds
# @card: #5060
# @owner: silas
#
# #5060 AC3 — at the land, if main moved under a shipped unit, the land is refused before
# the merge and the card re-runs on current main; it is never rebuilt with a warning.
# NEGATIVE PROOF: the moved-main fixture lands nothing (main unchanged), and deploy-prod,
# the backstop after the merge, refuses the same case without building.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
TGT="${CARGO_TARGET_DIR:-$ROOT/target/$(id -un)}"

setup() {
  command -v cargo >/dev/null || skip "no cargo — UNMEASURED here, not green"
}

@test "AC3: werk-merge refuses a land when main moved under a shipped crate, and lands nothing" {
  CARGO_TARGET_DIR="$TGT" run cargo test -q --manifest-path "$ROOT/platform/services/werk-merge/Cargo.toml" --test e2e land_refuses_when_main_moved_under_a_shipped_crate
  [ "$status" -eq 0 ] && [[ "$output" == *"1 passed"* ]] || { echo "$output" | tail -20; return 1; }
}

@test "AC3: deploy-prod refuses main moved under the crate and never builds (backstop)" {
  CARGO_TARGET_DIR="$TGT" run cargo test -q --manifest-path "$ROOT/platform/services/werk-deploy/Cargo.toml" --test e2e e2e_deploy_both_slots_and_guards
  [ "$status" -eq 0 ] && [[ "$output" == *"1 passed"* ]] || { echo "$output" | tail -20; return 1; }
}

@test "AC3: a change on main counts only under a unit's own inputs, a TS package's file: deps included" {
  CARGO_TARGET_DIR="$TGT" run cargo test -q --manifest-path "$ROOT/platform/services/werk-merge/Cargo.toml" --lib moved_under
  [ "$status" -eq 0 ] && [[ "$output" == *"2 passed"* ]] || { echo "$output" | tail -20; return 1; }
}
