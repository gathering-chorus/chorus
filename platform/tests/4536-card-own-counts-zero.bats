#!/usr/bin/env bats
# @test-type: integration — drives the built werk-test binary against a loopback
#   tests-registry stub; no live service. (#5126, reopen of #4536)
# @domain: tests — the product domain this suite guards (#4334)
#
# #5126 AC2 (negative proof) — a card-added test that ran but exercised no changed
# unit must NOT count: the gate still goes zero-coverage. Widening the count to
# "every card test" (not only exercisers) would make this go green wrongly.

load "$BATS_TEST_DIRNAME/../../platform/tests/lib/card-own-cov-5126.bash"

setup() { cov5126_need_bin; cov5126_start_stub; }
teardown() { cov5126_stop; }

@test "AC2 (negative proof): a card-added test that exercised no changed unit still scores zero-coverage" {
  W="$T/ac2"
  cov5126_base_werk "$W"
  # the card adds ONLY a test, and it names nothing else in the diff: it runs, but
  # exercises no changed unit, so it must not count — the gate still goes zero.
  cat > "$W/platform/tests/5126-none.bats" <<'B'
#!/usr/bin/env bats
# @domain: tests
@test "n5126" { run true; [ "$status" -eq 0 ]; }
B
  git -C "$W" add -A && git -C "$W" commit -qm card
  run cov5126_run_card "$W"
  echo "$output"
  [[ "$output" == *"card-coverage: zero-coverage"* ]] || return 1
  # the card-added line is printed only when a card test counted; here none did
  [[ "$output" != *"card-added case(s) counted"* ]] || return 1
}
