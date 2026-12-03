#!/usr/bin/env bats
# @test-type: integration — real git and the real werk-deploy/werk-test code in temp folders, with werk-build, codesign and the installer shimmed; no store, no network.
# @domain: builds
# @card: #5060
# @owner: silas
#
# #5060 AC2 — after werk-build, the steps compile nothing. The demo installs the units
# of the commit's bundle; werk-test runs the bundled build of a target the bundle holds.
# NEGATIVE PROOF: with no bundle for the commit the demo fails and werk-build is never
# called; a target the bundle does not hold is never passed off as bundled.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
TGT="${CARGO_TARGET_DIR:-$ROOT/target/$(id -un)}"

setup() {
  command -v cargo >/dev/null || skip "no cargo — UNMEASURED here, not green"
}

@test "AC2: the demo installs the commit's bundle, builds nothing, and fails with no bundle" {
  CARGO_TARGET_DIR="$TGT" run cargo test -q --manifest-path "$ROOT/platform/services/werk-deploy/Cargo.toml" --test e2e e2e_deploy_both_slots_and_guards
  [ "$status" -eq 0 ] || { echo "$output" | tail -20; return 1; }
  [[ "$output" == *"1 passed"* ]] || { echo "$output" | tail -5; return 1; }
}

@test "AC2: a config-only commit's empty bundle demos as a no-op" {
  CARGO_TARGET_DIR="$TGT" run cargo test -q --manifest-path "$ROOT/platform/services/werk-deploy/Cargo.toml" --test e2e e2e_config_only_deploy_is_explicit_noop
  [ "$status" -eq 0 ] && [[ "$output" == *"1 passed"* ]] || { echo "$output" | tail -20; return 1; }
}

@test "AC2: werk-test uses the bundled build only for a target the bundle holds" {
  CARGO_TARGET_DIR="$TGT" run cargo test -q --manifest-path "$ROOT/platform/services/werk-test/Cargo.toml" --test bundle_unit_5060
  [ "$status" -eq 0 ] && [[ "$output" == *"2 passed"* ]] || { echo "$output" | tail -20; return 1; }
}

@test "AC2: the demo path no longer calls werk-build" {
  # the target=werk path must read head_bundle; the only werk-build call left is the canonical build
  run grep -c '"werk-build",' "$ROOT/platform/services/werk-deploy/src/lib.rs"
  [ "$output" = "1" ] || { echo "werk-build calls in werk-deploy: $output"; return 1; }
  grep -q 'head_bundle(&werk_s)' "$ROOT/platform/services/werk-deploy/src/lib.rs"
}

@test "AC2: env-up uses a bundled service as built, refuses a changed one, and refuses no bundle in a run" {
  CARGO_TARGET_DIR="$TGT" run cargo test -q --manifest-path "$ROOT/platform/services/werk-deploy/Cargo.toml" --test env_up_bundle_5060
  [ "$status" -eq 0 ] && [[ "$output" == *"3 passed"* ]] || { echo "$output" | tail -20; return 1; }
}
