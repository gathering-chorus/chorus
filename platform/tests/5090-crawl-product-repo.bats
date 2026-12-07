#!/usr/bin/env bats
# @test-type: unit — crawl-products against fixture repos and a fixture Product list
# @domain: tests
# @card: #5090
# #5090 AC1: one Product row is the only input; the nightly crawls that product's repo.
# NEGATIVE PROOF: a repo with no Product row is not crawled; an unreadable Product list
# refuses (exit 2) instead of crawling nothing and looking fine.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
SCRIPT="$ROOT/platform/scripts/crawl-products"

setup() {
  W="$(mktemp -d)"
  mkdir -p "$W/repos"
  for r in chorus wine-diary stray; do git init -q "$W/repos/$r"; done
  printf '#!/usr/bin/env bash\necho "$1" >> %s/crawled\n' "$W" > "$W/run"
  chmod +x "$W/run"
  export CHORUS_HOME="$W/repos/chorus" PRODUCT_REPOS_DIR="$W/repos" CRAWL_PRODUCTS_RUN="$W/run"
}
teardown() { rm -rf "$W"; }

products() { python3 -c 'import json,sys;print(json.dumps({"data":[{"name":n,"inRepository":"repository-"+n} for n in sys.argv[1:]]}))' "$@" > "$W/products.json"; export CRAWL_PRODUCTS_JSON="$W/products.json"; }

@test "a product with a repo is crawled; chorus is left to the nightly's own pass" {
  products chorus wine-diary
  run "$SCRIPT"
  [ "$status" -eq 0 ]
  [ "$(cat "$W/crawled")" = "$W/repos/wine-diary" ]
  [[ "$output" == *"crawled=1 failed=0"* ]] || return 1
}

@test "NEGATIVE PROOF: a repo with no Product row is not crawled" {
  products wine-diary
  run "$SCRIPT"
  [ "$status" -eq 0 ]
  ! grep -q stray "$W/crawled" || return 1
  # and the proof can go red: give stray a row and it is crawled
  products wine-diary stray
  rm -f "$W/crawled"
  run "$SCRIPT"
  grep -q "$W/repos/stray" "$W/crawled"
}

@test "a Product with no repo is said, not crawled" {
  products athena
  run "$SCRIPT"
  [ "$status" -eq 0 ]
  [[ "$output" == *"athena — no repo at $W/repos/athena, not crawled"* ]] || return 1
  [ ! -f "$W/crawled" ]
}

@test "NEGATIVE PROOF: an unreadable Product list refuses, nothing crawled" {
  echo 'not json' > "$W/products.json"
  export CRAWL_PRODUCTS_JSON="$W/products.json"
  run "$SCRIPT"
  [ "$status" -eq 2 ]
  [ ! -f "$W/crawled" ]
}

@test "a failed product crawl fails the run" {
  products wine-diary
  printf '#!/usr/bin/env bash\nexit 1\n' > "$W/run"
  run "$SCRIPT"
  [ "$status" -ne 0 ]
  [[ "$output" == *"wine-diary — crawl FAILED"* ]] || return 1
}

@test "the nightly crawl unit runs crawl-products" {
  grep -q 'platform/scripts/crawl-products' "$ROOT/platform/launchd/com.chorus.crawl-nightly.plist"
}
