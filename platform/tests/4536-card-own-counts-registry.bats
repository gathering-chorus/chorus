#!/usr/bin/env bats
# @test-type: integration — drives the built werk-test binary against a loopback
#   tests-registry stub; no live service. (#5126, reopen of #4536)
# @domain: tests — the product domain this suite guards (#4334)
#
# #5126 AC3 — a test already in the canonical registry scores exactly as before:
# join_cases counts it as it always did, and the new card-added path adds nothing
# (no card-added line). The regression guard for the counting change.

load "$BATS_TEST_DIRNAME/../../platform/tests/lib/card-own-cov-5126.bash"

setup() { cov5126_need_bin; cov5126_start_stub; }
teardown() { cov5126_stop; }

@test "AC3: a test already in the registry scores exactly as before (card-added adds nothing)" {
  W="$T/ac3"
  cov5126_base_werk "$W"
  # the card changes the file the REGISTERED test exercises; that test runs and is
  # counted by join_cases as it always was, and no card-added case is added.
  printf '#!/bin/bash\necho other v2 CHANGED\n' > "$W/platform/scripts/other.sh"
  git -C "$W" add -A && git -C "$W" commit -qm card
  run cov5126_run_card "$W"
  echo "$output"
  [[ "$output" == *"card-coverage: covered (1 registered case(s) covering this diff ran)"* ]] || return 1
  [[ "$output" != *"card-added case(s) counted"* ]] || return 1
}
