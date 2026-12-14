#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-plan.md
# #5115 AC1 — the one-page plan Jeff reads before the first on-demand AWS run. Scope (Jeff 14:08/14:20):
# a mostly-off, on-demand CAN-run proof, no cut-over. AC2/AC3 DO create the bucket, role, budget and EC2
# ON DEMAND and stop the box after, so the plan is NOT "no AWS changes". The plan must carry the monthly
# cost in dollars, the server size, what runs on demand (start -> sign in -> list bottles -> stop), the
# data copied for the test, that Library stays live (no cut-over), and that it is mostly-off.

setup() {
  ROOT="${BATS_TEST_DIRNAME}/../.."
  DOC="$ROOT/platform/scripts/aws-wine-diary-plan.md"
}

# Print "missing:<fields>" and return 1 if any required AC1 field is absent from <doc>; else rc 0.
plan_missing_fields() {
  local d="$1" miss=""
  [ -f "$d" ] || { echo "no-such-doc"; return 1; }
  { grep -qiE 'monthly cost' "$d" && grep -qE '\$[0-9]|[0-9]+\.[0-9]{2}' "$d" && grep -qiE 'month' "$d"; } || miss="$miss cost-dollars"
  { grep -qiE 'server size' "$d" && grep -qiE 't4g|ec2' "$d" && grep -qiE '[0-9]+ ?GB' "$d"; } || miss="$miss server-size"
  { grep -qiE 'on demand' "$d" && grep -qiE 'sign in' "$d" && grep -qiE 'list bottles' "$d" && grep -qiE 'stop' "$d"; } || miss="$miss on-demand-run"
  { grep -qiE 'copied|copy' "$d" && grep -qiE 'dump' "$d" && grep -qiE 'photos' "$d"; } || miss="$miss data-copied"
  { grep -qiE 'no cut-over' "$d" && grep -qiE 'Library' "$d" && grep -qiE 'live|unaffected' "$d"; } || miss="$miss library-untouched"
  # #5115 — AC2/AC3 create the bucket, role, budget and EC2 ON DEMAND, so the plan does NOT claim
  # "no AWS changes" (the stale plan-only framing). Its defining property is mostly-off: the box is
  # stopped except during a test. A plan that omits that framing is missing a required field.
  { grep -qiE 'mostly off|stopped except|box is stopped' "$d"; } || miss="$miss mostly-off"
  miss="${miss# }"
  [ -z "$miss" ] || { echo "missing:$miss"; return 1; }
}

@test "AC1: the plan carries every required field" {
  run plan_missing_fields "$DOC"
  [ "$status" -eq 0 ] || { echo "$output"; false; }
}

@test "AC1 NEGATIVE PROOF: a plan with no dollar cost fails by name" {
  tmp="$BATS_TEST_TMPDIR/no-cost.md"
  sed -E 's/\$[0-9][0-9.]*//g; s/[0-9]+\.[0-9][0-9]//g' "$DOC" | grep -viE 'monthly cost' > "$tmp"
  run plan_missing_fields "$tmp"
  [ "$status" -eq 1 ]
  [[ "$output" == *cost-dollars* ]] || return 1
}

@test "AC1 NEGATIVE PROOF: a plan missing the no-cut-over statement fails by name" {
  tmp="$BATS_TEST_TMPDIR/no-safety.md"
  grep -viE 'no cut-over' "$DOC" > "$tmp"
  run plan_missing_fields "$tmp"
  [ "$status" -eq 1 ]
  [[ "$output" == *library-untouched* ]] || return 1
}

@test "AC1 NEGATIVE PROOF: a plan missing the mostly-off framing fails by name" {
  tmp="$BATS_TEST_TMPDIR/no-mostly-off.md"
  grep -viE 'mostly off|stopped except|box is stopped' "$DOC" > "$tmp"
  run plan_missing_fields "$tmp"
  [ "$status" -eq 1 ]
  [[ "$output" == *mostly-off* ]] || return 1
}

@test "AC1 NEGATIVE PROOF: a missing plan doc fails, never passes vacuously" {
  run plan_missing_fields "$BATS_TEST_TMPDIR/does-not-exist.md"
  [ "$status" -eq 1 ]
}
