#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-idle-stop.sh
# #5123 R3 — the on-demand AWS box stops itself when idle, so a forgotten box never bills overnight.
# The decision is unit-tested through --decide (no box, no shutdown): idle past the limit stops; a busy
# box stays; an uptime cap stops even a busy box. NEGATIVE PROOFS show the limits really gate.
setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  IDLE="$ROOT/platform/scripts/aws-wine-diary-idle-stop.sh"
}

@test "the idle-stop script exists and is executable" {
  [ -x "$IDLE" ] || { echo "missing or not executable: $IDLE"; return 1; }
}

@test "idle past the limit -> STOP" {
  now=1000000; last=$((now - 40*60)); boot=$((now - 50*60))  # idle 40m, uptime 50m
  run env WD_IDLE_MIN=30 WD_MAX_MIN=240 bash "$IDLE" --decide "$last" "$now" "$boot"
  [ "$status" -eq 0 ] || { echo "rc=$status: $output"; return 1; }
  [[ "$output" == STOP* ]] || { echo "want STOP: $output"; return 1; }
  [[ "$output" == *idle* ]] || { echo "want idle reason: $output"; return 1; }
}

@test "NEGATIVE PROOF: a busy box (idle 0, under cap) -> STAY (never stops a live box)" {
  now=1000000; last=$now; boot=$((now - 10*60))  # just served, uptime 10m
  run env WD_IDLE_MIN=30 WD_MAX_MIN=240 bash "$IDLE" --decide "$last" "$now" "$boot"
  [ "$status" -eq 0 ] || { echo "rc=$status: $output"; return 1; }
  [[ "$output" == STAY* ]] || { echo "a busy box must not be stopped: $output"; return 1; }
}

@test "the uptime cap stops even a busy box (backstop)" {
  now=1000000; last=$now; boot=$((now - 300*60))  # just served but up 300m
  run env WD_IDLE_MIN=30 WD_MAX_MIN=240 bash "$IDLE" --decide "$last" "$now" "$boot"
  [ "$status" -eq 0 ] || { echo "rc=$status: $output"; return 1; }
  [[ "$output" == STOP* ]] || { echo "want STOP: $output"; return 1; }
  [[ "$output" == *uptime* ]] || { echo "want uptime reason: $output"; return 1; }
}

@test "NEGATIVE PROOF: one minute under the idle limit -> STAY (the boundary really gates)" {
  now=1000000; last=$((now - 29*60)); boot=$((now - 29*60))  # idle 29m < 30
  run env WD_IDLE_MIN=30 WD_MAX_MIN=240 bash "$IDLE" --decide "$last" "$now" "$boot"
  [ "$status" -eq 0 ] || { echo "rc=$status: $output"; return 1; }
  [[ "$output" == STAY* ]] || { echo "29m is under the 30m limit; must STAY: $output"; return 1; }
}
