#!/usr/bin/env bats
# @test-type: integration — drives the built werk-test binary against a loopback
#   tests-registry stub; no live service. (#5126, reopen of #4536)
# @domain: tests — the product domain this suite guards (#4334)
#
# #5126 AC1 — a card's own new test counts toward its run's coverage when it RAN
# and exercised a changed unit. Before this, step_report's join_cases joined
# executed cases only against the canonical registry, so a card that added the
# only test of its diff scored zero and could never self-prove (#5125 run 5: 0/4).

load "$BATS_TEST_DIRNAME/../../platform/tests/lib/card-own-cov-5126.bash"

setup() { cov5126_need_bin; cov5126_start_stub; }
teardown() { cov5126_stop; }

@test "AC1: a card-added .bats that ran and exercised the card's diff counts as coverage" {
  W="$T/ac1"
  cov5126_base_werk "$W"
  printf '#!/bin/bash\necho foo v2 CHANGED\n' > "$W/platform/scripts/foo.sh"
  cat > "$W/platform/tests/5126-x.bats" <<'B'
#!/usr/bin/env bats
# @domain: tests
# exercises platform/scripts/foo.sh
@test "x5126" { run true; [ "$status" -eq 0 ]; }
B
  git -C "$W" add -A && git -C "$W" commit -qm card
  run cov5126_run_card "$W"
  echo "$output"
  # only the card-added 5126-x.bats exercises the changed foo.sh; with the old
  # registry-only join this scored zero-coverage. Now: covered, with a card-added line.
  [[ "$output" == *"card-coverage: covered"* ]] || return 1
  [[ "$output" == *"+1 card-added case(s) counted toward coverage"* ]] || return 1
}
