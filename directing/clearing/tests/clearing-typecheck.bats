#!/usr/bin/env bats
# @test-type: unit
# @domain: messages
#
# #5175 — ts-jest now runs with isolatedModules (jest.config.js), which skips
# type-checking at test transform to cut the cold-transform cost that tipped the
# clearing suites over their 5s hook timeout under the nightly's load. The build
# tsconfig includes only src/**, so WITHOUT this suite the test files (tests/**)
# would have no type-check anywhere. This is where tests/ get it back: a full
# `tsc --noEmit` over src + tests (tsconfig.typecheck.json). Named by domain (clearing),
# not by card (#5128): one case proves the check, one proves it can fail.

clearing_dir() { cd "${BATS_TEST_DIRNAME}/.." || return 1; }  # directing/clearing
NEGPROOF="tests/zz-typecheck-negproof.ts"

teardown() { clearing_dir && rm -f "$NEGPROOF"; }

@test "clearing-typecheck: tsc --noEmit over src + tests is clean" {
  clearing_dir || return 1
  run npm run --silent typecheck
  [ "$status" -eq 0 ] || { echo "typecheck failed on a clean tree:"; echo "$output"; return 1; }
}

@test "clearing-typecheck NEGATIVE PROOF: a type error planted in a test file reds it" {
  clearing_dir || return 1
  # a test-directory .ts (not *.test.ts, so jest never runs it) with a real type error
  printf 'export const _negproof: number = "not a number";\n' > "$NEGPROOF"
  run npm run --silent typecheck
  rm -f "$NEGPROOF"
  [ "$status" -ne 0 ] || { echo "a planted type error in tests/ did NOT red the typecheck"; return 1; }
  [[ "$output" == *"$NEGPROOF"* ]] || { echo "the failure did not name the planted file: $output"; return 1; }
}
