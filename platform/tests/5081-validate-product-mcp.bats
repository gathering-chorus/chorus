#!/usr/bin/env bats
# @test-type: unit — hermetic: a fixture product in the test's tmp dir; no store, no network
# @domain: knowledge
#
# #5081 AC3 — the MCP athena-validate tool takes `--product <name>`. The tool is
# generated from the skill row (inputShape AthenaVerbInput, arguments "{args}"): it
# passes its args list to the verb as-is, so the binary's known_args is the ONE list
# of flags. chorus-runner/tests/athena_args_5081.rs proves the tool's argv is the list
# unchanged; this suite runs that same argv through the verb.

ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
BIN="$ROOT/target/$(id -un)/release/athena-validate"

@test "AC3: the skill row passes its args through (no second list of flags)" {
  row=$(curl -sf --max-time 5 "http://127.0.0.1:3360/v1/skills/skills?limit=500" \
    | python3 -c 'import json,sys; r=[x for x in json.load(sys.stdin)["data"] if x["name"]=="athena-validate"]; print(r[0]["arguments"], r[0]["inputShape"]) if r else print("missing")') \
    || skip "model door not reachable"
  echo "$row"
  [ "$row" = "{args} AthenaVerbInput" ]
}

@test "AC3: the tool's argv for --product runs the product validation" {
  export PRODUCT_REPOS_DIR="$BATS_TEST_TMPDIR/products"
  mkdir -p "$PRODUCT_REPOS_DIR"
  run "$BIN" --product nosuch
  echo "$output"
  [ "$status" -eq 2 ]
  [[ "$output" == *"graph-target|product|nosuch|"* ]] || return 1
}

@test "AC3 NEGATIVE PROOF: an unknown flag through the tool is refused by name" {
  run "$BIN" --bogus
  echo "$output"
  [ "$status" -eq 2 ]
  [[ "$output" == *"unknown argument '--bogus'"* ]] || return 1
  [[ "$output" == *"--product <name>"* ]] || return 1
}

@test "AC3: the runner's own argv cases pass (tool path adds and drops nothing)" {
  cd "$ROOT"
  run env CARGO_TARGET_DIR="target/$(id -un)" cargo test --release -q -p chorus-runner --test athena_args_5081
  echo "$output"
  [ "$status" -eq 0 ]
  [[ "$output" == *"2 passed"* ]] || return 1
}
