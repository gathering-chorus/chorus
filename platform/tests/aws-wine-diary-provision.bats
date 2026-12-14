#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-provision.sh
# #5115 AC2 — the provisioner create-if-absent's the resting infra (bucket/role/budget/box), tagged
# and named wine-diary-test-*, as jeffbridwell. Always-on checks assert the shape and (NEGATIVE PROOF,
# stubbed aws) that a re-run against existing resources CREATES NOTHING. No real AWS.

setup() { ROOT="${BATS_TEST_DIRNAME}/../.."; PV="$ROOT/platform/scripts/aws-wine-diary-provision.sh"; }

@test "provisioner exists and is executable" {
  [ -x "$PV" ]
}

@test "provisioner names only wine-diary-test-* and attaches SSM core only" {
  grep -q 'wine-diary-test-backups' "$PV"
  grep -q 'wine-diary-test-instance' "$PV"
  grep -q 'AmazonSSMManagedInstanceCore' "$PV"
  # the role never gets an inline/arbitrary policy — box S3 read comes from the bucket policy
  ! grep -q 'put-role-policy' "$PV" || return 1
  grep -q 'put-bucket-policy' "$PV"
}

@test "provisioner is create-if-absent (checks existence before each create)" {
  grep -q 'head-bucket' "$PV"
  grep -q 'get-role' "$PV"
  grep -q 'get-instance-profile' "$PV"
  grep -q 'describe-budget' "$PV"
  grep -q 'describe-instances' "$PV"
}

@test "provisioner tags Project=wine-diary-test and a \$10 budget, box left stopped" {
  grep -q 'Project=wine-diary-test' "$PV"
  grep -q '"Amount":"10"' "$PV"
  grep -qi 'stopped' "$PV"
}

@test "NEGATIVE PROOF: a re-run against existing resources creates nothing (stubbed aws)" {
  bin="$BATS_TEST_TMPDIR/bin"; mkdir -p "$bin"
  export CALLS="$BATS_TEST_TMPDIR/calls.log"; : > "$CALLS"
  cat > "$bin/aws" <<'STUB'
#!/usr/bin/env bash
echo "$*" >> "$CALLS"
case "$*" in
  *head-bucket*)           exit 0 ;;                 # bucket exists
  *get-role*)              echo '{}'; exit 0 ;;      # role exists
  *get-instance-profile*)  echo '{}'; exit 0 ;;      # profile exists
  *describe-budget*)       echo '{}'; exit 0 ;;      # budget exists
  *"get-caller-identity"*) echo "111122223333"; exit 0 ;;
  *describe-instances*)    echo "i-0abc123"; exit 0 ;; # instance exists
  *put-bucket-policy*)     exit 0 ;;
  *get-parameter*)         echo "ami-0abc"; exit 0 ;;
  *)                       exit 0 ;;
esac
STUB
  chmod +x "$bin/aws"
  PATH="$bin:$PATH" run bash "$PV"
  [ "$status" -eq 0 ]
  [[ "$output" == *"PROVISION OK"* ]] || return 1
  # idempotent: no create/launch calls were made
  ! grep -qE 'create-bucket|create-role|create-instance-profile|create-budget|run-instances' "$CALLS" || return 1
}
