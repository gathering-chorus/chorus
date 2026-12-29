#!/usr/bin/env bats
# @test-type: unit — a throwaway git repo in the test dir is fixture data; no live service
# @domain: tests
# Covers: platform/scripts/tree-on-main
# #5189 (Kade 08:57) — a product's own nightly tests its checkout only when it is clean and exactly
# at origin/main; otherwise the run would quietly narrow to a diff. NEGATIVE PROOFS: a local
# commit and an uncommitted edit each fail by name; only the clean, at-main tree passes.
setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  T="$BATS_TEST_TMPDIR/tree"
  git init -q -b main "$T"
  git -C "$T" -c user.email=t@t -c user.name=t commit -q --allow-empty -m base
  git -C "$T" update-ref refs/remotes/origin/main HEAD
}

@test "a clean tree at origin/main passes" {
  run "$ROOT/platform/scripts/tree-on-main" "$T"
  [ "$status" -eq 0 ]
  [[ "$output" == *"clean, at origin/main"* ]] || return 1
}

@test "a local commit ahead of origin/main fails by name" {
  git -C "$T" -c user.email=t@t -c user.name=t commit -q --allow-empty -m local
  run "$ROOT/platform/scripts/tree-on-main" "$T"
  [ "$status" -eq 1 ]
  [[ "$output" == *"is not origin/main"* ]] || return 1
}

@test "an uncommitted edit fails by name" {
  echo x > "$T/f"; git -C "$T" add f
  run "$ROOT/platform/scripts/tree-on-main" "$T"
  [ "$status" -eq 1 ]
  [[ "$output" == *"uncommitted changes"* ]] || return 1
}
