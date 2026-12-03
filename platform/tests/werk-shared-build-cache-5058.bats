#!/usr/bin/env bats
# @test-type: integration — real cargo on a tiny std-only crate in two scratch werks; no store, no network.
# @domain: builds
# @card: #5058
# @owner: silas
#
# #5058 AC3 — werks share one build folder per account. A werk holds only the binaries it
# runs, not the workspace's build output; and a test retired in one werk never runs in
# another (the #3949 / #4030 class the old shared nightly folder had).
# NEGATIVE PROOFS: with sharing off (the build folder inside the werk) the werk grows by the
# whole build; and the retired test's binary IS in the shared folder, so the isolation
# check could see it if the run picked binaries by scanning the folder.

# Shared setup, named so a change to it runs this suite: platform/tests/5058-helpers.bash
load 5058-helpers

setup() { T="$BATS_TEST_TMPDIR"; command -v cargo >/dev/null || skip "no cargo — UNMEASURED here, not green"; }

@test "AC3: the resolver, the werk copy and the stale-binary guard (werk-build's own tests)" {
  CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/$(id -un)}" run cargo test --manifest-path "$ROOT/platform/services/werk-build/Cargo.toml" --test shared_target_5058 --test concurrent_builds_5058
  [ "$status" -eq 0 ] || { echo "$output" | tail -20; return 1; }
}

@test "AC3: a werk building into the shared folder grows by far less than one that builds inside itself" {
  tiny_werk "$T/a" no; tiny_werk "$T/b" no
  before=$(kb "$T/a")
  (cd "$T/a/tiny" && CARGO_TARGET_DIR="$T/shared" cargo build -q --tests)
  shared_growth=$(( $(kb "$T/a") - before ))
  before=$(kb "$T/b")
  (cd "$T/b/tiny" && CARGO_TARGET_DIR="$T/b/target" cargo build -q --tests)
  local_growth=$(( $(kb "$T/b") - before ))
  echo "werk growth: shared ${shared_growth} KB, sharing off ${local_growth} KB" >&3
  [ "$shared_growth" -lt 3145728 ] || return 1           # the AC's 3 GB, in KB
  [ "$local_growth" -gt $(( shared_growth * 10 + 100 )) ] || return 1   # negative proof: sharing off costs the build
}

@test "AC3: a test retired in one werk never runs in another sharing the folder" {
  tiny_werk "$T/a" yes; tiny_werk "$T/b" no
  (cd "$T/a/tiny" && CARGO_TARGET_DIR="$T/shared" cargo test -q 2>&1) | grep -q "test result: ok. 2 passed" || return 1
  run sh -c "cd '$T/b/tiny' && CARGO_TARGET_DIR='$T/shared' cargo test 2>&1"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" != *retired_case* ]] || { echo "werk B ran werk A's retired test: $output"; return 1; }
  [[ "$output" == *kept_case* ]] || return 1
  # negative proof: the retired test's binary is still in the shared folder
  grep -lq retired_case "$T"/shared/debug/deps/tiny5058-* 2>/dev/null || { echo "no stale binary to guard against"; return 1; }
}
