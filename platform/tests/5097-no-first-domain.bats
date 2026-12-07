#!/usr/bin/env bats
# @test-type: unit — athena-gen emission, plus one real generate of Wine Diary's model
# @domain: domains
# @card: #5097 (AC3)
# #5097: a generated test carries the domain it proves, never the product's first domain.
# Measured 2026-12-06 21:00: Wine Diary's first domain is access, and every template test
# read access (17 of 30), so the crawl's covers-share gate refused it and 0 Test rows landed.
# NEGATIVE PROOF (in the Rust test): a product whose first domain is access has no test
# file tagged access; before #5097 (emit.rs `domain = p.domains.first()`) every one was.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"

@test "AC3 NEGATIVE PROOF: a product whose first domain is access has no test tagged access" {
  cd "$ROOT"
  run env CARGO_BUILD_JOBS=2 nice -n 15 cargo test --offline -p athena-gen --test template_domains_5097 negative_proof_no_generated_test_takes_the_first_domain_5097
  echo "$output"
  [ "$status" -eq 0 ] || return 1
  echo "$output" | grep -q "test result: ok. 1 passed" || return 1
}
