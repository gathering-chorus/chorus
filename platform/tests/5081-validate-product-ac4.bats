#!/usr/bin/env bats
# @test-type: unit — hermetic: fixture product repos in the test's tmp dir; no store, no network
# @domain: knowledge
#
# #5081 AC4 — a shaped class or field with no definition turns the run dirty, each named.

# Shared setup, named so a change to it runs this suite: platform/tests/5081-helpers.bash
source "$BATS_TEST_DIRNAME/5081-helpers.bash"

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

