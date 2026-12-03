#!/usr/bin/env bats
# @test-type: integration — two real cargo builds at once into one shared folder; no store, no network.
# @domain: builds
# @card: #5058
# @owner: silas
#
# #5058 AC4 — two werks building at once into the account's shared folder both succeed, and
# the wait is measured and stated. werk-build, env_up and werk-test hold the folder's lock
# (with_build_lock) across the build and the copy of its binaries; cargo's own lock orders
# the builds inside. NEGATIVE PROOF (werk-build's concurrent_builds_5058): a second build waits
# for the first, and a build into another folder does not.

# Shared setup, named so a change to it runs this suite: platform/tests/5058-helpers.bash
load 5058-helpers

setup() { T="$BATS_TEST_TMPDIR"; command -v cargo >/dev/null || skip "no cargo — UNMEASURED here, not green"; }

@test "AC4: two werks build at once into one folder; both succeed; the wait is stated" {
  tiny_werk "$T/a" no; tiny_werk "$T/b" no
  s=$(date +%s)
  (cd "$T/a/tiny" && CARGO_TARGET_DIR="$T/shared" cargo build --release 2>"$T/a.err"; echo $? > "$T/a.rc") &
  (cd "$T/b/tiny" && CARGO_TARGET_DIR="$T/shared" cargo build --release 2>"$T/b.err"; echo $? > "$T/b.rc") &
  wait
  [ "$(cat "$T/a.rc")" = 0 ] && [ "$(cat "$T/b.rc")" = 0 ] || { cat "$T/a.err" "$T/b.err"; return 1; }
  waited=$(cat "$T/a.err" "$T/b.err" | grep -c "Blocking waiting for file lock" || true)
  echo "both built in $(( $(date +%s) - s ))s; cargo lock waits seen: $waited" >&3
}

@test "AC4: the folder lock orders builds and states the wait (werk-build's tests)" {
  CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/$(id -un)}" run cargo test --manifest-path "$ROOT/platform/services/werk-build/Cargo.toml" --test concurrent_builds_5058
  [ "$status" -eq 0 ] || { echo "$output" | tail -20; return 1; }
  [[ "$output" == *"test result: ok. 3 passed"* ]] || return 1
}
