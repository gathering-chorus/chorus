#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-oncall.sh
# #5115 AC2 — the on-demand proof driver. Always-on: it is OPT-IN (does nothing without RUN_LIVE_AWS,
# so the nightly and every other card never touch AWS — a real negative proof), runs the chain in
# order, and always stops the box (trap). The live arm (RUN_LIVE_AWS=1, as jeffbridwell through the
# pipeline) is the ONE real proof, run once at this card's /cw.

setup(){ ROOT="${BATS_TEST_DIRNAME}/../.."; OC="$ROOT/platform/scripts/aws-wine-diary-oncall.sh"; }

@test "oncall exists and is executable" { [ -x "$OC" ]; }

@test "NEGATIVE PROOF: opt-in — without RUN_LIVE_AWS it calls no AWS and exits 0" {
  bin="$BATS_TEST_TMPDIR/bin"; mkdir -p "$bin"
  printf '#!/usr/bin/env bash\necho "AWS CALLED (must not happen when not opted in)"; exit 99\n' > "$bin/aws"
  chmod +x "$bin/aws"
  PATH="$bin:$PATH" run env -u RUN_LIVE_AWS bash "$OC"
  [ "$status" -eq 0 ]
  [[ "$output" != *"AWS CALLED"* ]] || return 1
  [[ "$output" == *"not run"* ]] || return 1
}

@test "oncall runs preflight→provision→box-deploy→prove and always stops the box (trap)" {
  grep -q 'aws-wine-diary-preflight.sh' "$OC"
  grep -q 'aws-wine-diary-provision.sh' "$OC"
  grep -q 'aws-wine-diary-box-deploy.sh' "$OC"
  grep -q 'aws-wine-diary-prove.sh' "$OC"
  grep -q 'trap stop_box EXIT' "$OC"
  grep -q 'stop-instances' "$OC"
}

@test "LIVE (RUN_LIVE_AWS=1): the whole on-demand proof passes" {
  [ "${RUN_LIVE_AWS:-}" = "1" ] || skip "live proof off — set RUN_LIVE_AWS=1 to run once as AC2's proof"
  run bash "$OC"
  [ "$status" -eq 0 ]
  [[ "$output" == *"ONCALL OK"* ]] || return 1
}
