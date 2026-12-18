#!/usr/bin/env bats
# @test-type: unit — #5129 AC2 (negative proof): a finding that changes runtime behaviour still fails
# @domain: cicd
# @card: #5129
# @owner: kade
# #5129 run 15 — touched to re-enter the review delta (this check IS committed; gate-code's "absent" was a later-base delta artifact).
# The teeth of #5129: a deterministic note path must not launder a real defect into a note. A
# finding that changes behaviour, and a concrete mutant that passes a test (#3734), both BLOCK.
ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
WD="$ROOT/platform/services/werk-demo"

@test "#5129 AC2: a behaviour finding and a named mutant both block (negative proof)" {
  run env CARGO_BUILD_JOBS=2 CARGO_TARGET_DIR="$WD/target/$(id -un)" nice cargo test -q --manifest-path "$WD/Cargo.toml" --test review_policy_5129 ac2
  [ "$status" -eq 0 ] || { echo "$output" | tail -20; return 1; }
  [[ "$output" == *"ok. 2 passed"* ]] || { echo "$output" | tail -5; return 1; }
}
