#!/usr/bin/env bats
# @test-type: integration
# @domain: knowledge
# @card: #5096
# AC3 — the Atlas and athena-validate --product agree on definitions: an inverse field
# (sh:inversePath with no sh:class, like Wine Diary's Tasting.ofTasting) is defined by
# the rdfs:comment of the predicate it inverts, in both.
ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
# #5175 — resolve through the workspace helper (the newest build wherever it sits),
# never a fixed target/<profile>/ path (#4915: the pipeline builds to target/<account>).
. "$ROOT/platform/scripts/lib/workspace-bin.sh"
BIN="$(workspace_bin "$ROOT" release athena-validate)"
GEN="${ATHENA_GEN_BIN:-}"

setup_file() {
  # the Atlas reads a product's model through athena-gen, built from this tree (as #5065's test does)
  (cd "$ROOT" && CARGO_BUILD_JOBS=2 cargo build --offline --quiet -p athena-gen) || return 1
}

# model <with-comment: yes|no>
model() {
  local d="$PRODUCT_REPOS_DIR/inv" c=' ; rdfs:comment "The tasting this rating belongs to."'
  [ "$1" = no ] && c=''
  mkdir -p "$d/.git" "$d/designing/ontology" "$d/designing/data"
  cat > "$d/designing/ontology/inv.ttl" <<EOF
@prefix fx: <https://example.com/inv#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix owl: <http://www.w3.org/2002/07/owl#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix chorus: <https://jeffbridwell.com/chorus#> .
fx:tastings a chorus:Domain ; rdfs:label "tastings" ; chorus:definesVocabulary fx:Tasting, fx:Rating .
fx:Tasting a owl:Class ; rdfs:label "Tasting" ; rdfs:comment "One opening of a bottle." .
fx:Rating a owl:Class ; rdfs:label "Rating" ; rdfs:comment "What someone thought." .
fx:ofTasting a owl:ObjectProperty ; rdfs:domain fx:Rating ; rdfs:range fx:Tasting$c .
fx:TastingShape a sh:NodeShape ; sh:targetClass fx:Tasting ;
  sh:property [ sh:path [ sh:inversePath fx:ofTasting ] ; sh:maxCount 1 ] .
fx:RatingShape a sh:NodeShape ; sh:targetClass fx:Rating ;
  sh:property [ sh:path fx:ofTasting ; sh:maxCount 1 ; sh:class fx:Tasting ; sh:description "The tasting it rates." ] .
EOF
  printf '<urn:inv:tastings> { <https://example.com/inv#t1> a <https://example.com/inv#Tasting> . }\n' > "$d/designing/data/rows.trig"
}

# the Atlas's definition of Tasting's inverse ofTasting field ("-" when undefined)
atlas_def() {
  local gen="${GEN:-${CARGO_TARGET_DIR:-$ROOT/target}/debug/athena-gen}"
  cd "$ROOT/platform/api" && node_modules/.bin/tsx -e "
import {productAtlas, athenaGenReader} from './src/handlers/class-atlas.ts';
productAtlas('inv', athenaGenReader('$gen')).then(r => {
  const t = (r.body as any).domains?.flatMap((d: any) => d.classes).find((c: any) => c.name === 'Tasting');
  const m = t && [...t.attributes, ...t.edges].find((x: any) => x.name === 'ofTasting');
  console.log(m ? (m.definition ?? '-') : 'absent:' + JSON.stringify(r.body).slice(0, 300));
});"
}

setup() {
  export CHORUS_HOME="$ROOT"
  export PRODUCT_REPOS_DIR="$BATS_TEST_TMPDIR/repos"
  printf '{"data":[{"name":"inv","inRepository":"repository-inv"}]}' > "$BATS_TEST_TMPDIR/p.json"
  export CRAWL_PRODUCTS_JSON="$BATS_TEST_TMPDIR/p.json"
}

@test "AC3: an inverse field whose predicate is defined is defined in the Atlas and clean in validate" {
  model yes
  run "$BIN" --product inv
  echo "$output"
  [ "$status" -eq 0 ]
  [[ "$output" == *"graph-summary|0|clean"* ]] || return 1
  def=$(atlas_def); echo "atlas: $def"
  [ "$def" = "The tasting this rating belongs to." ]
}

@test "AC3 NEGATIVE PROOF: an inverse field whose predicate has no comment is undefined in both" {
  model no
  run "$BIN" --product inv
  echo "$output"
  [ "$status" -eq 1 ]
  [[ "$output" == *"ofTasting"* ]] || return 1
  def=$(atlas_def); echo "atlas: $def"
  [ "$def" = "-" ]
}
