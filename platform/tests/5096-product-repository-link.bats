#!/usr/bin/env bats
# @test-type: integration
# @domain: products
# @card: #5096
# AC1 — a Product row links the Repository its code lives in (chorus:inRepository), and
# crawl-products, the Atlas and athena-validate --product read that link through one
# resolver (crawl-products --root), never a folder named for the product.
ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
CP="$ROOT/platform/scripts/crawl-products"
. "$ROOT/platform/scripts/lib/workspace-bin.sh"  # #5175 — resolve binaries via the helper, not a fixed target/<profile>/

setup() {
  export CHORUS_HOME="$ROOT"
  export PRODUCT_REPOS_DIR="$BATS_TEST_TMPDIR/repos"
  mkdir -p "$PRODUCT_REPOS_DIR/cellar-code/.git" "$PRODUCT_REPOS_DIR/cellar/.git"
  printf '{"data":[{"name":"cellar","inRepository":"https://jeffbridwell.com/chorus#repository-cellar-code"},{"name":"bare"},{"name":"gone","inRepository":"repository-gone"}]}' > "$BATS_TEST_TMPDIR/p.json"
  export CRAWL_PRODUCTS_JSON="$BATS_TEST_TMPDIR/p.json"
}

@test "AC1: the model defines Product -> Repository, and Wine Diary's row names repository-wine-diary" {
  run riot --output=nt "$ROOT/roles/kade/ontology/domains-kade-3581.ttl" "$ROOT/roles/silas/ontology/chorus.ttl" "$ROOT/designing/data/product-instances.ttl"
  [ "$status" -eq 0 ]
  P='<https://jeffbridwell.com/chorus#'
  echo "$output" | grep -q "^${P}inRepository> <http://www.w3.org/2000/01/rdf-schema#comment> \".*Product" || return 1
  echo "$output" | grep -q "^_:[^ ]* <http://www.w3.org/ns/shacl#path> ${P}inRepository>" || return 1
  echo "$output" | grep -q "^${P}wine-diary> ${P}inRepository> ${P}repository-wine-diary> \.$" || return 1
}

@test "AC1: crawl-products --root follows the link, not the product's name" {
  run "$CP" --root cellar
  echo "$output"
  [ "$status" -eq 0 ]
  [ "$output" = "$PRODUCT_REPOS_DIR/cellar-code" ]
}

@test "AC1 NEGATIVE PROOF: a Product with no link is said by name, even with a folder of its name beside" {
  mkdir -p "$PRODUCT_REPOS_DIR/bare/.git"
  run "$CP" --root bare
  echo "$output"
  [ "$status" -eq 3 ]
  [[ "$output" == *"bare has no repository link"* ]] || return 1
}

@test "AC1 NEGATIVE PROOF: a Product whose linked Repository is not checked out is said by name" {
  run "$CP" --root gone
  echo "$output"
  [ "$status" -eq 3 ]
  [[ "$output" == *"gone links repository-gone, which is not checked out"* ]] || return 1
}

@test "AC1: the nightly crawl crawls the linked repo and says the unlinked product by name" {
  export CRAWL_PRODUCTS_RUN="$BATS_TEST_TMPDIR/run.sh"
  printf '#!/bin/sh\necho "$1" >> "%s/crawled"\n' "$BATS_TEST_TMPDIR" > "$CRAWL_PRODUCTS_RUN"; chmod +x "$CRAWL_PRODUCTS_RUN"
  run "$CP"
  echo "$output"
  [ "$(cat "$BATS_TEST_TMPDIR/crawled")" = "$PRODUCT_REPOS_DIR/cellar-code" ]
  [[ "$output" == *"bare — no repository link"* ]] || return 1
}

@test "AC1: athena-validate --product and the Atlas name the same linked repo" {
  BIN="$(workspace_bin "$ROOT" release athena-validate)"  # #5175 — #4915: never a fixed target/<profile>/
  run "$BIN" --product cellar
  ours=$(echo "$output" | awk -F'|' '/^graph-target\|product\|/{print $4}')
  atlas=$(cd "$ROOT/platform/api" && node_modules/.bin/tsx -e "import {crawlProductsRoot} from './src/handlers/class-atlas.ts'; crawlProductsRoot('cellar').then(r => console.log(r))")
  echo "ours=$ours atlas=$atlas"
  [ "$ours" = "$PRODUCT_REPOS_DIR/cellar-code" ] && [ "$atlas" = "$ours" ]
  run "$BIN" --product bare
  echo "$output"
  [ "$status" -eq 2 ]
  [[ "$output" == *"UNMEASURED|no-product-repository"* ]] || return 1
}
