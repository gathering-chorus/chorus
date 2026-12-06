#!/usr/bin/env bats
# @test-type: unit — hermetic: fixture product repos in the test's tmp dir; no store, no network
# @domain: knowledge
#
# #5081 AC1 — a product conforms (exit 0); a planted field violation is dirty (exit 1) and named; output order is stable.

# Shared setup, named so a change to it runs this suite: platform/tests/5081-helpers.bash
source "$BATS_TEST_DIRNAME/5081-helpers.bash"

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
