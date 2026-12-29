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
  # origin is a bare repo holding the same main, so the fetch is real and offline
  git clone -q --bare "$T" "$BATS_TEST_TMPDIR/origin.git"
  git -C "$T" remote add origin "$BATS_TEST_TMPDIR/origin.git"
  git -C "$T" fetch -q origin main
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
  [[ "$output" == *"has commits origin/main"* ]] || return 1
}

@test "a clean tree behind origin/main is fast-forwarded to it and passes" {
  git clone -q "$BATS_TEST_TMPDIR/origin.git" "$BATS_TEST_TMPDIR/other"
  git -C "$BATS_TEST_TMPDIR/other" -c user.email=t@t -c user.name=t commit -q --allow-empty -m newer
  git -C "$BATS_TEST_TMPDIR/other" push -q origin HEAD:main
  run "$ROOT/platform/scripts/tree-on-main" "$T"
  [ "$status" -eq 0 ]
  [[ "$output" == *"fast-forwarded"* ]] || return 1
  [ "$(git -C "$T" rev-parse HEAD)" = "$(git -C "$BATS_TEST_TMPDIR/other" rev-parse HEAD)" ]
}

@test "an untracked file is left alone and does not fail the tree" {
  echo x > "$T/stray"
  run "$ROOT/platform/scripts/tree-on-main" "$T"
  [ "$status" -eq 0 ]
  [ -f "$T/stray" ]
}

@test "a fetch that cannot reach origin fails by name, never a stale green" {
  git -C "$T" remote set-url origin "$BATS_TEST_TMPDIR/nowhere.git"
  run "$ROOT/platform/scripts/tree-on-main" "$T"
  [ "$status" -eq 1 ]
  [[ "$output" == *"could not fetch origin main"* ]] || return 1
}

@test "an uncommitted edit fails by name" {
  echo x > "$T/f"; git -C "$T" add f
  run "$ROOT/platform/scripts/tree-on-main" "$T"
  [ "$status" -eq 1 ]
  [[ "$output" == *"uncommitted changes"* ]] || return 1
}
