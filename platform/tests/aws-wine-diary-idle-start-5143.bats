#!/usr/bin/env bats
# @test-type: unit — the idle stop's decision and how it measures; no box, no AWS.
# @domain: tests
# @card: #5143
# @owner: wren
# Covers: platform/scripts/aws-wine-diary-idle-stop.sh, platform/scripts/aws-wine-diary-box-deploy.sh, platform/scripts/aws-wine-diary-share.sh
# #5143 AC3 — two ways the box stopped itself during its own start: it read the previous boot's last
# request as "the last use" (hours idle, so stop minutes after boot), and a long deploy step with no
# diary request read as idle. NEGATIVE PROOFS: an old deploy mark never keeps a box up.

S="${BATS_TEST_DIRNAME}/../scripts/aws-wine-diary-idle-stop.sh"
D="${BATS_TEST_DIRNAME}/../scripts/aws-wine-diary-box-deploy.sh"
SH="${BATS_TEST_DIRNAME}/../scripts/aws-wine-diary-share.sh"

@test "a running deploy keeps an idle box up" {
  run bash "$S" decide 45 50 12
  [[ "$output" == stay:*"deploy is running"* ]] || { echo "$output"; return 1; }
}

@test "NEGATIVE PROOF: the same idle box with no deploy mark stops" {
  run bash "$S" decide 45 50
  [[ "$output" == stop:*"idle 45"* ]] || { echo "$output"; return 1; }
}

@test "NEGATIVE PROOF: a deploy mark 60 min old is ignored (a failed deploy never holds the box), and the cap still stops" {
  run bash "$S" decide 45 100 60
  [[ "$output" == stop:*"idle 45"* ]] || { echo "$output"; return 1; }
  run bash "$S" decide 45 100 59
  [[ "$output" == stay:*"deploy is running"* ]] || { echo "$output"; return 1; }
  run bash "$S" decide 0 240 5
  [[ "$output" == stop:*"240-min cap"* ]] || { echo "$output"; return 1; }
}

@test "idle is read from THIS boot's journal only" {
  grep -q "journalctl -b -u wine-diary-api" "$S" || return 1
  # NEGATIVE PROOF: the check fails on the old line
  sed 's/journalctl -b -u/journalctl -u/' "$S" > "$BATS_TEST_TMPDIR/s.sh"
  ! grep -q "journalctl -b -u wine-diary-api" "$BATS_TEST_TMPDIR/s.sh" || return 1
}

@test "box deploy marks itself running first and clears the mark last" {
  first=$(grep -n 'ssm_run "' "$D" | head -1); last=$(grep -n 'ssm_run "' "$D" | tail -1)
  [[ "$first" == *"touch /run/wine-diary-deploying"* ]] || { echo "first: $first"; return 1; }
  [[ "$last" == *"rm -f /run/wine-diary-deploying"* ]] || { echo "last: $last"; return 1; }
}

@test "share up marks the start running and clears it on success" {
  grep -q 'sudo touch /run/wine-diary-deploying' "$SH" || return 1
  grep -B2 'trap - EXIT   # success' "$SH" | grep -q 'rm -f /run/wine-diary-deploying' || return 1
}
