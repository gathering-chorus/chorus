#!/usr/bin/env bats
# @test-type: unit — the pure stop/stay decision; no box, no AWS.
# @domain: tests
# @card: #5123
# @owner: wren
# Covers: platform/scripts/aws-wine-diary-idle-stop.sh
# #5123 R3 — the box stops after N idle minutes (WD_IDLE_MIN, default 30) with a hard uptime cap
# (WD_MAX_MIN, default 240). NEGATIVE PROOFS: a busy box stays; one minute under the idle limit stays;
# an unreadable measurement never stops the box on a guess.

S="${BATS_TEST_DIRNAME}/../../platform/scripts/aws-wine-diary-idle-stop.sh"

@test "R3: idle past the limit stops" {
  run bash "$S" decide 30 45
  [[ "$output" == stop:*"idle 30 min"* ]] || { echo "$output"; return 1; }
}

@test "R3: the uptime cap stops even a busy box" {
  run bash "$S" decide 0 240
  [[ "$output" == stop:*"240-min cap"* ]] || { echo "$output"; return 1; }
}

@test "R3 NEGATIVE PROOF: a busy box under the cap stays" {
  run bash "$S" decide 0 10
  [[ "$output" == stay:* ]] || { echo "$output"; return 1; }
}

@test "R3 NEGATIVE PROOF: one minute under each limit stays" {
  run bash "$S" decide 29 239
  [[ "$output" == stay:* ]] || { echo "$output"; return 1; }
}

@test "R3: the limits are settable" {
  run env WD_IDLE_MIN=5 WD_MAX_MIN=60 bash "$S" decide 5 10
  [[ "$output" == stop:*"limit 5"* ]] || { echo "$output"; return 1; }
}

@test "R3 NEGATIVE PROOF: an unreadable measurement never stops the box" {
  for args in "x 10" "10 x" "'' 10"; do
    eval "run bash \"\$S\" decide $args"
    [[ "$output" == stay:*"never stops on a guess"* ]] || { echo "$args → $output"; return 1; }
  done
}

@test "R3: the stop is a shutdown (EC2 stop), never a terminate or an AWS call from the box" {
  grep -q '/usr/sbin/shutdown -h now' "$S" || return 1
  ! grep -qE 'terminate-instances|stop-instances' "$S" || return 1
}

@test "R3 (Silas 17:53): the box's own shutdown STOPS it — the terraform names stop, so the box survives" {
  grep -qE '^\s*instance_initiated_shutdown_behavior\s*=\s*"stop"' "${BATS_TEST_DIRNAME}/../../platform/terraform/wine-diary/main.tf" || return 1
  # NEGATIVE PROOF: a terraform that says terminate is caught by the same check
  sed 's/= "stop"/= "terminate"/' "${BATS_TEST_DIRNAME}/../../platform/terraform/wine-diary/main.tf" > "$BATS_TEST_TMPDIR/t.tf"
  ! grep -qE '^\s*instance_initiated_shutdown_behavior\s*=\s*"stop"' "$BATS_TEST_TMPDIR/t.tf" || return 1
}

@test "R3 (Silas 17:53): idle is measured from diary REQUESTS only, not any journal line" {
  grep -q "journalctl -b -u wine-diary-api .*-g '(GET|POST|PUT|PATCH|DELETE) /'" "$S" || return 1
}
