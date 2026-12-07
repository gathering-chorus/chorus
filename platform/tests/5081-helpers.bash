#!/usr/bin/env bash
# @test-type: helper — sourced by the #5081 5081-validate-product-ac*.bats suites
# @domain: knowledge
# @card: #5081
ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
BIN="$ROOT/target/$(id -un)/release/athena-validate"
NS="https://example.com/fx#"

# fixture <dir> <defs: all|none|no-class|no-field> <data: ok|bad>
fixture() {
  local d="$1" defs="$2" data="$3"
  mkdir -p "$d/designing/ontology" "$d/designing/data" "$d/.git"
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

# #5096: a product's repo is the Repository its Product row links, asked of crawl-products
# --root; the fixture Product row links fx to repository-fx (CRAWL_PRODUCTS_JSON seam).
setup() {
  export CHORUS_HOME="$ROOT"
  export PRODUCT_REPOS_DIR="$BATS_TEST_TMPDIR/products"
  mkdir -p "$PRODUCT_REPOS_DIR"
  printf '{"data":[{"name":"fx","inRepository":"repository-fx"},{"name":"nosuch","inRepository":"repository-nosuch"}]}' > "$BATS_TEST_TMPDIR/products.json"
  export CRAWL_PRODUCTS_JSON="$BATS_TEST_TMPDIR/products.json"
}

