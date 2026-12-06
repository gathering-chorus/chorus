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

@test "AC2 parity: --product resolves the same repo root as the Atlas's productRoot, override and default" {
  fixture "$PRODUCT_REPOS_DIR/fx" all ok
  run "$BIN" --product fx
  ours=$(echo "$output" | awk -F'|' '/^graph-target\|product\|/{print $4}')
  atlas=$(cd "$ROOT/platform/api" && node_modules/.bin/tsx -e "import {productRoot} from './src/handlers/class-atlas.ts'; console.log(productRoot('fx'))")
  echo "ours=$ours atlas=$atlas"
  [ -n "$ours" ] && [ "$ours" = "$atlas" ]
  # the default (no override): both read CHORUS_HOME's parent
  unset PRODUCT_REPOS_DIR
  export CHORUS_HOME="$BATS_TEST_TMPDIR/home/chorus"
  run "$BIN" --product fx
  ours=$(echo "$output" | awk -F'|' '/^graph-target\|product\|/{print $4}')
  atlas=$(cd "$ROOT/platform/api" && node_modules/.bin/tsx -e "import {productRoot} from './src/handlers/class-atlas.ts'; console.log(productRoot('fx'))")
  echo "ours=$ours atlas=$atlas"
  [ "$ours" = "$BATS_TEST_TMPDIR/home/fx" ] && [ "$ours" = "$atlas" ]
}

