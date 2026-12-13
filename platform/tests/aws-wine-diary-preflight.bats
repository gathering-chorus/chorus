#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-preflight.sh
# #5115 Slice 0 — the preflight is the FIRST AWS step: it proves the scoped key is the bot and that
# every action the proof needs is allowed, before provisioning. Always-on checks assert the script's
# shape and (NEGATIVE PROOF, stubbed aws) that a denied action fails it by name. The live run against
# real AWS is gated behind RUN_LIVE_AWS (runs as jeffbridwell in the pipeline).

setup() { ROOT="${BATS_TEST_DIRNAME}/../.."; PF="$ROOT/platform/scripts/aws-wine-diary-preflight.sh"; }

@test "preflight script exists and is executable" {
  [ -x "$PF" ]
}

@test "preflight checks the caller is the scoped bot, via sts" {
  grep -q 'get-caller-identity' "$PF"
  grep -q 'user/wine-diary-test-bot' "$PF"
}

@test "preflight simulates every needed action" {
  grep -q 'simulate-principal-policy' "$PF"
  for a in ec2:RunInstances iam:CreateRole iam:PassRole s3:PutBucketPolicy budgets:CreateBudget ssm:StartSession; do
    grep -q "$a" "$PF" || { echo "action not simulated: $a"; false; }
  done
}

@test "preflight creates nothing without the live flag" {
  grep -q 'RUN_LIVE_AWS' "$PF"
  grep -q 'dry-run' "$PF"
}

@test "a simulate not-allowed is ADVISORY — preflight still OK (provision is the real gate)" {
  # simulate-principal-policy gives false not-allowed for a region/tag/resource-scoped policy when no
  # context is passed, so it must not gate; the hard gates are the principal (sts) and the dry-run.
  bin="$BATS_TEST_TMPDIR/bin"; mkdir -p "$bin"
  cat > "$bin/aws" <<'STUB'
#!/usr/bin/env bash
case "$*" in
  *"sts get-caller-identity"*)   echo "arn:aws:iam::111122223333:user/wine-diary-test-bot"; exit 0 ;;
  *"simulate-principal-policy"*) echo "s3:PutBucketPolicy"; exit 0 ;;   # a not-allowed without context
  *)                             exit 0 ;;
esac
STUB
  chmod +x "$bin/aws"
  PATH="$bin:$PATH" run bash "$PF"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"advisory"* ]] || return 1
  [[ "$output" == *"PREFLIGHT OK"* ]] || return 1
}

@test "NEGATIVE PROOF: a wrong principal fails the preflight (stubbed aws)" {
  bin="$BATS_TEST_TMPDIR/bin2"; mkdir -p "$bin"
  cat > "$bin/aws" <<'STUB'
#!/usr/bin/env bash
case "$*" in
  *"sts get-caller-identity"*) echo "arn:aws:iam::111122223333:user/someone-else"; exit 0 ;;
  *) exit 0 ;;
esac
STUB
  chmod +x "$bin/aws"
  PATH="$bin:$PATH" run bash "$PF"
  [ "$status" -eq 1 ]
  [[ "$output" == *"unexpected principal"* ]] || return 1
}

@test "NEGATIVE PROOF: a dry-run UnauthorizedOperation fails the preflight (stubbed aws)" {
  bin="$BATS_TEST_TMPDIR/bin3"; mkdir -p "$bin"
  cat > "$bin/aws" <<'STUB'
#!/usr/bin/env bash
case "$*" in
  *"sts get-caller-identity"*)   echo "arn:aws:iam::111122223333:user/wine-diary-test-bot"; exit 0 ;;
  *"simulate-principal-policy"*) exit 0 ;;
  *"run-instances"*)             echo "An error occurred (UnauthorizedOperation) when calling RunInstances"; exit 255 ;;
  *) exit 0 ;;
esac
STUB
  chmod +x "$bin/aws"
  PATH="$bin:$PATH" RUN_LIVE_AWS=1 WD_AMI=ami-x WD_SUBNET=subnet-x run bash "$PF"
  [ "$status" -eq 1 ]
  [[ "$output" == *"UnauthorizedOperation"* ]] || return 1
}

@test "LIVE (RUN_LIVE_AWS=1): the preflight passes against real AWS" {
  [ "${RUN_LIVE_AWS:-}" = "1" ] || skip "live preflight off — set RUN_LIVE_AWS=1 to run as jeffbridwell"
  run bash "$PF"
  [ "$status" -eq 0 ]
  [[ "$output" == *"PREFLIGHT OK"* ]] || return 1
}
