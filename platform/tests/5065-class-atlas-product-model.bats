#!/usr/bin/env bats
# @test-type: integration — the athena-gen binary built from this tree, a fixture product repo,
# and the Class Atlas handler's jest suite over it; no store, no service
# @domain: domains
# @card: #5065
# #5065 AC7 (Jeff 16:28) — the Class Atlas shows a product's domains from that product's own
# model (wine-diary/designing/ontology), with no rows written into Chorus's graph.
# NEGATIVE PROOF: with the product's model path missing, the atlas says so (red), never an empty list.

setup() {
  ROOT="$BATS_TEST_DIRNAME/../.."
  BIN="${ATHENA_GEN_BIN:-}"
  if [ -z "$BIN" ]; then
    # Abby 17:29 — two build jobs, one shared target
    (cd "$ROOT" && CARGO_BUILD_JOBS=2 cargo build --offline --quiet -p athena-gen) >&2 || return 1
    BIN="${CARGO_TARGET_DIR:-$ROOT/target}/debug/athena-gen"
  fi
  [ -x "$BIN" ] || { echo "no athena-gen at $BIN" >&2; return 1; }
  export ATHENA_GEN_BIN="$BIN"
}

@test "athena-gen select reads a product repo's own model files" {
  mkdir -p "$BATS_TEST_TMPDIR/p/designing/ontology"
  printf '@prefix c: <https://jeffbridwell.com/chorus#> .\nc:d1 c:definesVocabulary c:A .\nc:d2 c:definesVocabulary c:B .\n' > "$BATS_TEST_TMPDIR/p/designing/ontology/m.ttl"
  run bash -c 'echo "PREFIX c: <https://jeffbridwell.com/chorus#> SELECT ?d WHERE { ?d c:definesVocabulary ?x }" | "$0" select --root "$1"' "$ATHENA_GEN_BIN" "$BATS_TEST_TMPDIR/p"
  [ "$status" -eq 0 ]
  [[ "$output" == *'"value":"https://jeffbridwell.com/chorus#d1"'* ]] || return 1
  [[ "$output" == *'"value":"https://jeffbridwell.com/chorus#d2"'* ]] || return 1
}

@test "NEGATIVE PROOF: a missing model path is refused by name, never an empty answer" {
  run bash -c 'echo "SELECT * WHERE { ?s ?p ?o }" | "$0" select --root "$1"' "$ATHENA_GEN_BIN" "$BATS_TEST_TMPDIR/nothing-here"
  [ "$status" -ne 0 ]
  [[ "$output" == *"no model files"* ]] || return 1
}

@test "the Class Atlas handler draws a product from its own model, and says so when it is missing" {
  cd "$ROOT/platform/api"
  run npx jest --runTestsByPath tests/class-atlas-product-model-5065.test.ts
  echo "$output"
  [ "$status" -eq 0 ]
  [[ "$output" == *"3 passed"* ]] || return 1
}
