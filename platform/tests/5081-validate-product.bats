#!/usr/bin/env bats
# @test-type: unit — hermetic: fixture product repos in the test's tmp dir; no store, no network
# @domain: knowledge
#
# #5081 — `athena-validate --product <name>` validates a product's own model:
# its designing/data/* against its designing/ontology/*.ttl shapes, and every
# shaped class and field carries a definition (rdfs:comment, or sh:description on
# the field). Exit 0 clean, 1 dirty, 2 UNMEASURED — a product that could not be
# read is never clean.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
BIN="$ROOT/target/$(id -un)/release/athena-validate"
NS="https://example.com/fx#"

# fixture <dir> <defs: all|none|no-class|no-field> <data: ok|bad>
fixture() {
  local d="$1" defs="$2" data="$3"
  mkdir -p "$d/designing/ontology" "$d/designing/data"
  local cc='; rdfs:comment "A bottle on the shelf."' pc='; rdfs:comment "When it was added."'
  case "$defs" in
    none) cc=""; pc="" ;;
    no-class) cc="" ;;
    no-field) pc="" ;;
  esac
  cat > "$d/designing/ontology/fx.ttl" <<EOF
@prefix fx: <$NS> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix owl: <http://www.w3.org/2002/07/owl#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
fx:Bottle a owl:Class ; rdfs:label "Bottle" $cc .
fx:addedAt a owl:DatatypeProperty $pc .
fx:BottleShape a sh:NodeShape ; sh:targetClass fx:Bottle ;
  sh:property [ sh:path fx:addedAt ; sh:minCount 1 ; sh:maxCount 1 ; sh:datatype xsd:dateTime ] .
EOF
  local v='"2026-12-06T10:00:00Z"^^<http://www.w3.org/2001/XMLSchema#dateTime>'
  [ "$data" = bad ] && v='"not a date"'
  # TriG on purpose: SHACL reads one default graph, so the named graph must be flattened
  cat > "$d/designing/data/rows.trig" <<EOF
<urn:fx:bottles> {
  <${NS}b-1> a <${NS}Bottle> ; <${NS}addedAt> $v .
}
EOF
}

setup() {
  export PRODUCT_REPOS_DIR="$BATS_TEST_TMPDIR/products"
  mkdir -p "$PRODUCT_REPOS_DIR"
}

@test "AC1: a clean product conforms and exits 0" {
  fixture "$PRODUCT_REPOS_DIR/fx" all ok
  run "$BIN" --product fx
  echo "$output"
  [ "$status" -eq 0 ]
  [[ "$output" == *"graph-summary|0|"* ]] || return 1
}

@test "AC1 NEGATIVE PROOF: one planted field violation exits 1 and names the row and the field" {
  fixture "$PRODUCT_REPOS_DIR/fx" all bad
  run "$BIN" --product fx
  echo "$output"
  [ "$status" -eq 1 ]
  [[ "$output" == *"graph-issue|shape|"*"b-1"*"addedAt"* ]] || return 1
}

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

@test "AC4 NEGATIVE PROOF: a shaped class with no definition alone turns the run dirty, named" {
  fixture "$PRODUCT_REPOS_DIR/fx" no-class ok
  run "$BIN" --product fx
  echo "$output"
  [ "$status" -eq 1 ]
  [[ "$output" == *"graph-issue|definition|Bottle|-|"* ]] || return 1
  [[ "$output" != *"graph-issue|definition|Bottle|addedAt|"* ]] || return 1
}

@test "AC4 NEGATIVE PROOF: a field with no definition alone turns the run dirty, named" {
  fixture "$PRODUCT_REPOS_DIR/fx" no-field ok
  run "$BIN" --product fx
  echo "$output"
  [ "$status" -eq 1 ]
  [[ "$output" == *"graph-issue|definition|Bottle|addedAt|"* ]] || return 1
  [[ "$output" != *"graph-issue|definition|Bottle|-|"* ]] || return 1
}

@test "AC1: the same model prints the same lines every run (issue order is stable)" {
  fixture "$PRODUCT_REPOS_DIR/fx" all ok
  # two bad rows and a missing definition, so there is an order to get wrong
  cat >> "$PRODUCT_REPOS_DIR/fx/designing/data/rows.trig" <<EOF
<urn:fx:bottles> {
  <${NS}b-2> a <${NS}Bottle> ; <${NS}addedAt> "nope" .
  <${NS}b-3> a <${NS}Bottle> .
  <${NS}b-4> a <${NS}Bottle> ; <${NS}addedAt> "also nope" .
}
EOF
  a=$("$BIN" --product fx | grep '^graph-issue' | shasum)
  for _ in 1 2 3 4; do
    b=$("$BIN" --product fx | grep '^graph-issue' | shasum)
    [ "$a" = "$b" ] || { echo "run differed: $a vs $b"; return 1; }
  done
  # NEGATIVE PROOF: the lines are in sorted order, so a shuffle would show
  run "$BIN" --product fx
  issues=$(echo "$output" | grep '^graph-issue|shape')
  [ "$(echo "$issues" | wc -l | tr -d ' ')" -eq 3 ]
  [ "$issues" = "$(echo "$issues" | sort)" ]
}
