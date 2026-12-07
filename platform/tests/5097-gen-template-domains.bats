#!/usr/bin/env bats
# @test-type: unit — athena-gen emission, plus one real generate of Wine Diary's model
# @domain: domains
# @card: #5097
# #5097: a generated test carries the domain it proves, never the product's first domain.
# Measured 2026-12-06 21:00: Wine Diary's first domain is access, and every template test
# read access (17 of 30), so the crawl's covers-share gate refused it and 0 Test rows landed.
# NEGATIVE PROOF (in the Rust test): a product whose first domain is access has no test
# file tagged access; before #5097 (emit.rs `domain = p.domains.first()`) every one was.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
GENERIC="src/requirements_tests.rs src/embedded_tests.rs src/door_tests.rs src/spine_tests.rs src/reqlog.rs src/static_files.rs tests/model.rs"

@test "AC1: each generated test carries the domain it proves, never the first domain" {
  cd "$ROOT"
  run env CARGO_BUILD_JOBS=2 nice -n 15 cargo test --offline -p athena-gen --test template_domains_5097
  echo "$output"
  [ "$status" -eq 0 ] || return 1
  echo "$output" | grep -q "test result: ok. 3 passed" || return 1
}

@test "AC1: no test template is handed the first domain, and the committed crates match" {
  local emit="$ROOT/designing/services/athena-gen/src/emit.rs" n
  for n in STATIC_FILES REQLOG REQUIREMENTS EMBEDDED_TESTS DOOR_TESTS MODEL_TEST SPINE_TESTS BYTES; do
    ! grep -q "retag($n, domain)" "$emit" || { echo "FAIL $n still takes the first domain"; return 1; }
  done
  # the committed generated crates (pulse, principles) carry what the generator now writes
  local c f
  for c in directing/products/pulse/api shaping/domains/principles/api; do
    for f in $GENERIC src/bytes.rs; do
      [ "$(head -1 "$ROOT/$c/$f")" = "// @domain: tests" ] || { echo "FAIL $c/$f: $(head -1 "$ROOT/$c/$f")"; return 1; }
    done
  done
}
