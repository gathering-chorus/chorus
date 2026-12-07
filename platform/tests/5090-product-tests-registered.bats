#!/usr/bin/env bats
# @test-type: unit — 5090-product-suites.bats against fixture products
# @domain: tests
# @card: #5090
# #5090 AC2: the nightly's product-suites file names every product suite as its own case.
# NEGATIVE PROOF: a failing product suite is "not ok" by product and suite; a product whose
# suites the registry cannot give fails; an unreadable Product list fails. None reads green.
# The registry's pick (werk-test registry-suites) is stubbed here; its rule is proven in
# werk-test/tests/product_registry_5098.rs.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
SUITES="$ROOT/platform/tests/5090-product-suites.bats"

setup() {
  W="$(mktemp -d)"
  mkdir -p "$W/repos"
  git init -q "$W/repos/chorus"
  git init -q "$W/repos/cellar"
  mkdir -p "$W/repos/cellar/t"
  printf 'echo fine\n' > "$W/repos/cellar/t/good.sh"
  printf 'echo "FAIL the shelf is empty"; exit 1\n' > "$W/repos/cellar/t/bad.sh"
  # the registry, stubbed: cellar holds two suites; bare's are refused, as an empty repo's are
  # (#5098 AC7: like werk-test, it names a non-suite on stderr; that line must never become a case)
  printf '#!/bin/sh\ncase "$2" in cellar) echo "not a suite: api/src/rules.rs" >&2; printf "t/good.sh\\nt/bad.sh\\n" ;; *) echo "refused target-repo-no-suites"; exit 2 ;; esac\n' > "$W/registry-suites"
  chmod +x "$W/registry-suites"
  export REGISTRY_SUITES_BIN="$W/registry-suites"
  git init -q "$W/repos/bare"
  printf '{"data":[{"name":"chorus","inRepository":"repository-chorus"},{"name":"cellar","inRepository":"repository-cellar"},{"name":"bare","inRepository":"repository-bare"}]}' > "$W/products.json"
  export CHORUS_HOME="$W/repos/chorus" PRODUCT_REPOS_DIR="$W/repos" CRAWL_PRODUCTS_JSON="$W/products.json"
}
teardown() { rm -rf "$W"; }

@test "every product suite is its own case, named by product and suite" {
  run bats "$SUITES"
  [[ "$output" == *"ok 1 cellar: t/good.sh"* ]] || return 1
  [[ "$output" == *"cellar: t/bad.sh"* ]] || return 1
  [[ "$output" != *"chorus:"* ]] || return 1
}

@test "NEGATIVE PROOF: a failing product suite is not ok by name, and the file fails" {
  run bats "$SUITES"
  [ "$status" -ne 0 ]
  [[ "$output" == *"not ok 2 cellar: t/bad.sh"* ]] || return 1
  [[ "$output" == *"FAIL the shelf is empty"* ]] || return 1
  # the proof can go red: fix the suite and the file passes for cellar
  printf 'echo fixed\n' > "$W/repos/cellar/t/bad.sh"
  printf '{"data":[{"name":"cellar","inRepository":"repository-cellar"}]}' > "$W/products.json"
  run bats "$SUITES"
  [ "$status" -eq 0 ]
}

@test "NEGATIVE PROOF: a product whose suites the registry cannot give fails, never green" {
  run bats "$SUITES"
  [[ "$output" == *"not ok 3 bare: no registry suites"* ]] || return 1
}

@test "NEGATIVE PROOF: an unreadable Product list fails, never zero cases" {
  echo 'not json' > "$W/products.json"
  run bats "$SUITES"
  [ "$status" -ne 0 ]
  [[ "$output" == *"not ok 1 product list unreadable"* ]] || return 1
}

@test "NEGATIVE PROOF: no product repo at all fails, never zero cases" {
  printf '{"data":[{"name":"chorus","inRepository":"repository-chorus"}]}' > "$W/products.json"
  run bats "$SUITES"
  [ "$status" -ne 0 ]
  [[ "$output" == *"not ok 1 no product repo found"* ]] || return 1
}

@test "#5098 AC7 NEGATIVE PROOF: a stderr not-a-suite note is never read as a suite" {
  run bats "$SUITES"
  [[ "$output" != *"not a suite: api/src/rules.rs"* ]] || return 1
  [[ "$output" != *"cellar: not a suite"* ]] || return 1
  [[ "$output" == *"ok 1 cellar: t/good.sh"* ]] || return 1
}
