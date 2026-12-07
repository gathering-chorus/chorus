#!/usr/bin/env bats
# @test-type: unit — hermetic: fixture product repos in the test's tmp dir; no store, no network
# @domain: knowledge
#
# #5081 AC2 — a product that cannot be read is UNMEASURED (exit 2), never clean; the repo root matches the Atlas.

# Shared setup, named so a change to it runs this suite: platform/tests/5081-helpers.bash
source "$BATS_TEST_DIRNAME/5081-helpers.bash"

@test "AC2 NEGATIVE PROOF: an unknown product is UNMEASURED (exit 2), never clean" {
  run "$BIN" --product nosuch
  echo "$output"
  [ "$status" -eq 2 ]
  [[ "$output" == *"graph-summary|UNMEASURED|"* ]] || return 1
}

@test "AC2 NEGATIVE PROOF: a product with an empty ontology folder is UNMEASURED (exit 2)" {
  fixture "$PRODUCT_REPOS_DIR/fx" all ok
  rm "$PRODUCT_REPOS_DIR/fx/designing/ontology/fx.ttl"
  run "$BIN" --product fx
  echo "$output"
  [ "$status" -eq 2 ]
  [[ "$output" == *"graph-summary|UNMEASURED|"* ]] || return 1
}

@test "AC2 NEGATIVE PROOF: a data file that does not parse is UNMEASURED (exit 2), not dirty" {
  fixture "$PRODUCT_REPOS_DIR/fx" all ok
  echo 'this is { not trig' > "$PRODUCT_REPOS_DIR/fx/designing/data/broken.trig"
  run "$BIN" --product fx
  echo "$output"
  [ "$status" -eq 2 ]
  [[ "$output" == *"graph-summary|UNMEASURED|"* ]] || return 1
  [[ "$output" == *"broken.trig"* ]] || return 1
}

@test "AC2 NEGATIVE PROOF: an ontology file that does not parse is UNMEASURED (exit 2), not dirty" {
  fixture "$PRODUCT_REPOS_DIR/fx" all ok
  echo 'fx:Broken a ;; .' > "$PRODUCT_REPOS_DIR/fx/designing/ontology/broken.ttl"
  run "$BIN" --product fx
  echo "$output"
  [ "$status" -eq 2 ]
  [[ "$output" == *"graph-summary|UNMEASURED|"* ]] || return 1
  [[ "$output" == *"broken.ttl"* ]] || return 1
}

@test "AC2 NEGATIVE PROOF: a product name with a path in it is refused, not followed" {
  run "$BIN" --product ../etc
  echo "$output"
  [ "$status" -eq 2 ]
  [[ "$output" == *"graph-summary|UNMEASURED|bad-product"* ]] || return 1
}

@test "AC2 parity (#5096): --product and the Atlas resolve the repo the Product row links, through crawl-products" {
  fixture "$PRODUCT_REPOS_DIR/fx" all ok
  run "$BIN" --product fx
  ours=$(echo "$output" | awk -F'|' '/^graph-target\|product\|/{print $4}')
  atlas=$(cd "$ROOT/platform/api" && node_modules/.bin/tsx -e "import {crawlProductsRoot} from './src/handlers/class-atlas.ts'; crawlProductsRoot('fx').then(r => console.log(r))")
  echo "ours=$ours atlas=$atlas"
  [ "$ours" = "$PRODUCT_REPOS_DIR/fx" ] && [ "$ours" = "$atlas" ]
}
