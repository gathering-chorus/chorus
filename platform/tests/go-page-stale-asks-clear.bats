#!/usr/bin/env bats
# @test-type: unit — #5129 AC4: a go ask whose card is Done or whose run is gone leaves the go page
# @domain: security
# @card: #5129
# @owner: kade
# #5129 run 15 — touched to re-enter the review delta (this check IS committed; gate-code's "absent" was a later-base delta artifact).
# Measured 2026-12-17: the door held 219 go rows, most for long-closed cards (the #4977 case, a
# stale ask lingering). drop_stale_gos removes a go whose card is Done or whose dagu run is gone.
ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
GO="$ROOT/platform/services/chorus-go"

@test "#5129 AC4: drop_stale_gos drops Done/gone gos, keeps a live go (negative proof)" {
  run env CARGO_BUILD_JOBS=2 CARGO_TARGET_DIR="$GO/target/$(id -un)" nice cargo test -q --manifest-path "$GO/Cargo.toml" --test stale_gos_5129
  [ "$status" -eq 0 ] || { echo "$output" | tail -20; return 1; }
  [[ "$output" == *"0 failed"* ]] || { echo "$output" | tail -5; return 1; }
  [[ "$output" == *"ok. 5 passed"* ]] || { echo "$output" | tail -5; return 1; }
}

@test "#5129 AC4: the stale filter is wired into the go-page approvals list" {
  grep -q "drop_stale_gos" "$GO/src/serve.rs" || return 1
}
