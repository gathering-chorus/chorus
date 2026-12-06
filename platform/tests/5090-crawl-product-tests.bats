#!/usr/bin/env bats
# @test-type: unit — chorus-crawl's per-repo Test rows (fixture rows, no store)
# @domain: tests
# @card: #5090
# #5090 AC4: a product repo's tests become Test rows the way Chorus's do. A Test row's
# repo is inFile -> File.inRepository (no copy); a Chorus pass never compares or deletes a
# product's rows, and a product pass sees only its own.
# NEGATIVE PROOF (in the Rust module): unscoped, a full Chorus walk deletes the product's
# rows at the same path; scoped, it does not.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"

@test "each crawl pass sees only its own repository's Test rows, with its negative proof" {
  cd "$ROOT"
  run env CARGO_BUILD_JOBS=2 nice -n 15 cargo test --offline -p chorus-crawl --lib case_rows_in_pass_5090
  echo "$output"
  [ "$status" -eq 0 ] || return 1
  echo "$output" | grep -q "test result: ok. 2 passed" || return 1
}

@test "a product crawl runs the case pass and names its rows by repo" {
  grep -q 'existing_case_rows_in_pass(&api, &token, &home_repo, !foreign)' "$ROOT/platform/services/chorus-crawl/src/main.rs" || return 1
  grep -q 'format!("{home_repo}/{}", row.file)' "$ROOT/platform/services/chorus-crawl/src/main.rs" || return 1
  # NEGATIVE PROOF: the old product skip of the case pass is gone
  ! grep -q 'if token.is_empty() || foreign {' "$ROOT/platform/services/chorus-crawl/src/main.rs" || return 1
}
