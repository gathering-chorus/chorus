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

# Silas 18:05: the card that adds product rows owns who reads them. One rule
# (platform/services/shared/test_row_repo.rs): a Chorus reader takes a Test row only
# when inFile -> File.inRepository is chorus (an unknown file is chorus).
@test "werk-test's readers take Chorus's Test rows only, with the negative proof" {
  cd "$ROOT"
  run env CARGO_BUILD_JOBS=2 nice -n 15 cargo test --offline -p werk-test --lib chorus_test_rows_5090
  echo "$output"
  [ "$status" -eq 0 ] || return 1
  echo "$output" | grep -q "test result: ok. 2 passed" || return 1
}

# #5175 — assert the PROPERTY, not a literal call site: main.rs now calls
# fetch_chorus_tests_body in `?` form (4075), so the old `let body = match ...`
# literal was stale though the behaviour was intact. Both werk-test readers
# (main.rs selection, all_scope.rs nightly census) must read /tests ONLY through
# fetch_chorus_tests_body; a raw HTTP read of a /tests URL that is not that reader
# is a bypass. (A grep guard: it catches an inline /tests read — the realistic
# regression and the shape the negative proof plants.)
tests_read_bypass() {  # files... -> any /tests?… endpoint read not through fetch_chorus_tests_body
  # the API endpoint is /tests?<query>; requiring the "?" excludes file paths
  # (platform/tests/…) and map .get("…tests…") lookups, which carry no query. A raw
  # reader (fetch_json/reqwest/curl) of that endpoint, not the sanctioned
  # fetch_chorus_tests_body, is a bypass.
  grep -nE '/tests\?' "$@" 2>/dev/null \
    | grep -vE '^[^:]*:[0-9]+:[[:space:]]*//' \
    | grep -vE 'fetch_chorus_tests_body' \
    | grep -iE 'fetch_json|reqwest|curl' || true   # empty (no bypass) must exit 0, not grep's 1
}

@test "both werk-test readers (selection and the nightly census) go through the Chorus-only read" {
  M="$ROOT/platform/services/werk-test/src/main.rs"; A="$ROOT/platform/services/werk-test/src/all_scope.rs"
  # both readers name the Chorus-only reader (NAME only, robust to the `?` form) — so the
  # no-bypass assertion below can never pass vacuously (reader removed, no reads left)
  grep -q 'fetch_chorus_tests_body' "$M" || return 1
  grep -q 'fetch_chorus_tests_body' "$A" || return 1
  b="$(tests_read_bypass "$M" "$A")"
  [ -z "$b" ] || { echo "a /tests read bypasses fetch_chorus_tests_body:"; echo "$b"; return 1; }
  # the unscoped reads they replaced are gone
  ! grep -q 'fetch_json(&format!("{}/tests?limit=25000"' "$A" || return 1
  ! grep -q 'fn fetch_all_pages' "$M" || return 1
  # one home: both crates include the same rule file
  grep -q 'include!("../../shared/test_row_repo.rs")' "$ROOT/platform/services/chorus-crawl/src/cases.rs" || return 1
  grep -q 'include!("../../shared/test_row_repo.rs")' "$ROOT/platform/services/werk-test/src/run_record.rs" || return 1
}

@test "NEGATIVE PROOF: a raw /tests read that bypasses fetch_chorus_tests_body is caught" {
  f="$(mktemp "${BATS_TMPDIR:-/tmp}/5090neg.XXXXXX")"
  printf '    let planted = curl(&format!("{}/tests?limit=1", ctx.owlapi));\n' > "$f"
  b="$(tests_read_bypass "$f")"; rm -f "$f"
  [ -n "$b" ] || { echo "the bypass detector missed a planted raw /tests curl"; return 1; }
}
