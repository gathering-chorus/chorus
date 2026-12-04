#!/usr/bin/env bats
# @test-type: integration — real git and the real werk-deploy land path in temp folders, npm and launchctl shimmed; no network.
# @domain: builds
# @card: #5060
# @owner: silas
#
# #5060 AC4 — at the land a TS dist is promoted from the commit's bundle by sha256; npm
# never builds it. NEGATIVE PROOF: a dist whose sha differs from the bundle is refused,
# canonical's dist is left as it was, and the unverified copy is not left in place.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
TGT="${CARGO_TARGET_DIR:-$ROOT/target/$(id -un)}"
M="$ROOT/platform/services/werk-deploy/Cargo.toml"

setup() {
  command -v cargo >/dev/null || skip "no cargo — UNMEASURED here, not green"
}

@test "AC4: the land places the bundle's dist, never npm-builds, and refuses a tampered one" {
  CARGO_TARGET_DIR="$TGT" run cargo test -q --manifest-path "$M" --test e2e e2e_land_promotes_ts_dist_by_sha_and_never_npm_builds
  [ "$status" -eq 0 ] && [[ "$output" == *"1 passed"* ]] || { echo "$output" | tail -20; return 1; }
}

@test "AC4: a dist is placed only when its sha is the bundle's, and its hash fails on an unreadable file" {
  CARGO_TARGET_DIR="$TGT" run cargo test -q --manifest-path "$M" --test dist_by_sha_5060
  [ "$status" -eq 0 ] && [[ "$output" == *"4 passed"* ]] || { echo "$output" | tail -20; return 1; }
}

@test "AC4: main moving under a shipped TS package refuses the land before the merge" {
  CARGO_TARGET_DIR="$TGT" run cargo test -q --manifest-path "$ROOT/platform/services/werk-merge/Cargo.toml" --test e2e land_refuses_when_main_moved_under_a_shipped_crate
  [ "$status" -eq 0 ] && [[ "$output" == *"1 passed"* ]] || { echo "$output" | tail -20; return 1; }
}
