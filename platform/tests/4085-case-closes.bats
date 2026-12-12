#!/usr/bin/env bats
# @test-type: integration — drives platform/scripts/alert-case against a fake door; never reaches a live door.
# @domain: alerts
# @card: #4085
# Shared setup, named so a change to it runs this suite: platform/tests/4085-alert-fake-door.bash
#
# #4085 AC6 — a case closes when its rule clears. The real door keeps caseOf as an edge
# to the Alert row and reads it back as alert-<alert> (measured 12-12 07:48: 54,303 open,
# 0 closed). This fake door does the same, which the #4957 fake did not.
# NEGATIVE PROOF: the old bare lookup opens a second case and never closes one.
#
# Asserts are simple commands, never `[[ ]]` (bash 3.2 hollow-assert, 2026-09-16).

setup() {
  ROOT="$(cd "$BATS_TEST_DIRNAME/../.." && pwd)"
  T="$BATS_TEST_TMPDIR"
  load 4085-alert-fake-door
  alert_fake_door "$T"
  CASE="$ROOT/platform/scripts/alert-case"
}

fire_twice_then_clear() {
  "$1" open crawler-error crawler-error kade "write-failures:1"
  "$1" open crawler-error crawler-error kade "write-failures:2"
  "$1" close crawler-error crawler-error
}

@test "two firings keep one case; the clear closes it" {
  run fire_twice_then_clear "$CASE"
  test "$status" -eq 0
  test "$(all_cases)" -eq 1
  test "$(open_cases)" -eq 0
  python3 -c 'import json,sys;r=json.load(open(sys.argv[1]))[0];assert r["stillTrue"] is False and r["caseClosedAt"] and r["caseCause"]=="write-failures:2", r' "$T/rows.json"
}

@test "subjects lists the open case by the form the door answers" {
  "$CASE" open crawler-error crawler-error kade "x"
  run "$CASE" subjects crawler-error
  test "$status" -eq 0
  test "$output" = "crawler-error"
}

@test "NEGATIVE PROOF: the bare lookup opens a second case and closes none" {
  OLD="$T/alert-case-old"
  old_alert_case "$CASE" "$OLD"
  run fire_twice_then_clear "$OLD"
  test "$(all_cases)" -eq 2
  test "$(open_cases)" -eq 2
}

@test "firing reads an open case: firing while open, quiet once the clear closes it" {
  run "$CASE" firing crawler-error
  test "$output" = "quiet"
  "$CASE" open crawler-error crawler-error kade "write-failures:1"
  run "$CASE" firing crawler-error
  test "$status" -eq 0
  test "$output" = "firing"
  "$CASE" close crawler-error crawler-error
  run "$CASE" firing crawler-error
  test "$output" = "quiet"
}

@test "NEGATIVE PROOF: a closed case reads quiet, and the bare lookup reads an open case as quiet" {
  echo '[{"name":"x-0","caseOf":"alert-crawler-error","caseSubject":"crawler-error","stillTrue":false,"caseClosedAt":"2026-12-12T00:00:00Z"}]' > "$T/rows.json"
  run "$CASE" firing crawler-error
  test "$output" = "quiet"
  "$CASE" open crawler-error crawler-error kade "x"
  OLD="$T/alert-case-old"
  old_alert_case "$CASE" "$OLD"
  run "$OLD" firing crawler-error
  test "$output" = "quiet"
  run "$CASE" firing crawler-error
  test "$output" = "firing"
}
