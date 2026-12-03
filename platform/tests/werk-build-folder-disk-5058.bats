#!/usr/bin/env bats
# @test-type: integration — real APFS clone and a real byte copy in a temp folder; no store, no network.
# @domain: builds
# @card: #5058
# @owner: silas
#
# #5058 AC3 — each werk keeps its own build folder (Jeff 2026-12-03 06:30, option A: no
# shared cache; a shared folder ran one werk's retired test in another, the #3949/#4030
# class). The folder is seeded as an APFS clone of canonical's (#4494), so a fresh werk's
# first build costs under 3 GB of real disk, measured by the volume's free space (df), not
# du, which counts cloned blocks twice.
# NEGATIVE PROOF: a byte copy of the same folder costs its full size and fails the same check.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"

setup() { command -v cargo >/dev/null || skip "no cargo — UNMEASURED here, not green"; }

@test "AC3: a fresh werk's seeded build folder costs under the limit; a byte copy does not" {
  CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/$(id -un)}" run cargo test --manifest-path "$ROOT/platform/services/werk-build/Cargo.toml" --test seed_disk_5058 -- --nocapture
  [ "$status" -eq 0 ] || { echo "$output" | tail -20; return 1; }
  [[ "$output" == *"test result: ok. 1 passed"* ]] || return 1
  echo "$output" | grep -oE '(seed|plain copy):.*' >&3
}
