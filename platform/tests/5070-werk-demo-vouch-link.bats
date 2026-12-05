#!/usr/bin/env bats
# @test-type: unit — runs werk-demo vouch link acceptance/refusal test
# @domain: decisions
# @card: #5070
# #5070 AC2: the owner vouch for a Wine Diary demo accepts the LAN link and still refuses a localhost link.

setup() {
  ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
  cd "$ROOT"
}

@test "owner vouch for Wine Diary demo accepts LAN link and refuses localhost" {
  run env CARGO_BUILD_JOBS=2 nice -n 15 cargo test --offline -p werk-demo --test demo_order_4875 the_wine_diary_owner_vouch_accepts_lan_link_and_refuses_localhost_5070
  echo "$output"
  [ "$status" -eq 0 ]
  [[ "$output" == *"1 passed"* ]] || return 1
}
