#!/usr/bin/env bats
# @test-type: integration — real git worktrees in a temp folder, then a read of the werk base.
# @domain: builds
# @card: #5058
# @owner: silas
#
# #5058 AC4 — the land clears the werk's target/. werk-accept's teardown removes the
# worktree with its ignored build folder (the group ACL lets the land's account delete the
# role's files), so no closed werk keeps build output.
# NEGATIVE PROOFS: a refused teardown leaves target/ and the teardown test sees it; a closed
# werk folder that still holds a target/ is found by the sweep.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
CANON="$(dirname "$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir)")"   # canonical, also from inside a werk
WERK_BASE="${CHORUS_WERK_BASE:-$(dirname "$CANON")/chorus-werk}"

# closed_with_target <repo> <werk-base> — werk folders that are not live worktrees but hold a target/
closed_with_target() {
  local live; live=$(git -C "$1" worktree list --porcelain | sed -n 's/^worktree //p')
  for d in "$2"/*/; do
    d="${d%/}"
    grep -qxF "$d" <<<"$live" && continue
    [ -d "$d/target" ] && echo "$d"
  done
  return 0
}

setup() { command -v cargo >/dev/null || skip "no cargo — UNMEASURED here, not green"; }

@test "AC4: a landed werk's build folder is gone; a refused teardown keeps it (werk-teardown's tests)" {
  CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target/$(id -un)}" run cargo test --manifest-path "$ROOT/platform/services/werk-teardown/Cargo.toml" --test teardown -- build_folder
  [ "$status" -eq 0 ] || { echo "$output" | tail -20; return 1; }
  [[ "$output" == *"test result: ok. 2 passed"* ]] || return 1
}

@test "AC4: no closed werk keeps a build folder" {
  [ -d "$WERK_BASE" ] || skip "no werk base here — UNMEASURED, not green"
  run closed_with_target "$CANON" "$WERK_BASE"
  [ -z "$output" ] || { echo "closed werks holding target/: $output"; return 1; }
}

@test "AC4 NEGATIVE: a closed werk folder holding a target/ is found" {
  T="$BATS_TEST_TMPDIR"; git init -q "$T/repo"; git -C "$T/repo" commit -q --allow-empty -m x
  mkdir -p "$T/base/kade-1/target/kade/release" "$T/base/kade-2/node_modules"
  run closed_with_target "$T/repo" "$T/base"
  [ "$output" = "$T/base/kade-1" ] || { echo "got: $output"; return 1; }
}
