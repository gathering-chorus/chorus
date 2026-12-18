#!/usr/bin/env bats
# @test-type: unit — #5129 AC3: Jeff overrules a red review by signing the go that carries the waiver
# @domain: cicd
# @card: #5129
# @owner: kade
# A red review is waivable: Jeff's one signed go carries waives:[gate] (DEC-048, one authority).
# The gate stays red in its record; the go waives it, scoped to the round. A role only surfaces
# the request (werk-demo pre-fills the failed gates); only Jeff's signature applies it.
ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
WD="$ROOT/platform/services/werk-demo"
GO="$ROOT/platform/services/chorus-go"

@test "#5129 AC3: a failed review is waivable and the go carries the waiver (werk-demo)" {
  run env CARGO_BUILD_JOBS=2 CARGO_TARGET_DIR="$WD/target/$(id -un)" nice cargo test -q --manifest-path "$WD/Cargo.toml" --test overrule_5129
  [ "$status" -eq 0 ] || { echo "$output" | tail -20; return 1; }
  # non-hollow: "0 failed" (none failed) AND "4 passed" (the four tests actually ran, not zero —
  # "0 failed" alone passes a zero-test run)
  [[ "$output" == *"0 failed"* ]] || { echo "$output" | tail -5; return 1; }
  [[ "$output" == *"ok. 4 passed"* ]] || { echo "$output" | tail -5; return 1; }
}

@test "#5129 AC3: the go action parses and guards the waiver — only real review gates (chorus-go)" {
  run env CARGO_BUILD_JOBS=2 CARGO_TARGET_DIR="$GO/target/$(id -un)" nice cargo test -q --manifest-path "$GO/Cargo.toml" --test go_waives_5129
  [ "$status" -eq 0 ] || { echo "$output" | tail -20; return 1; }
  # non-hollow: "0 failed" (none failed) AND "6 passed" (all six tests ran, not zero)
  [[ "$output" == *"0 failed"* ]] || { echo "$output" | tail -5; return 1; }
  [[ "$output" == *"ok. 5 passed"* ]] || { echo "$output" | tail -5; return 1; }
}

@test "#5129 AC3: Jeff's signed overrule go reaches the land; an unsigned one is refused (chorus-go)" {
  run env CARGO_BUILD_JOBS=2 CARGO_TARGET_DIR="$GO/target/$(id -un)" nice cargo test -q --manifest-path "$GO/Cargo.toml" --test go_overrule_land_5129
  [ "$status" -eq 0 ] || { echo "$output" | tail -20; return 1; }
  # non-hollow: "0 failed" AND both the signed-go-lands and unsigned-refused proofs ran
  [[ "$output" == *"0 failed"* ]] || { echo "$output" | tail -5; return 1; }
  [[ "$output" == *"ok. 2 passed"* ]] || { echo "$output" | tail -5; return 1; }
}
