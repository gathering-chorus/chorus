#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-backup.sh
# #5115 AC3 — a nightly backup lands in S3 and one restore is shown working. Always-on: the script's
# shape + the NEGATIVE PROOF (a missing night's backup makes restore-check RED), via a stubbed aws.
# The live backup+restore against real S3 runs in the pipeline (as the diary-store account).

setup(){ ROOT="${BATS_TEST_DIRNAME}/../.."; BK="$ROOT/platform/scripts/aws-wine-diary-backup.sh"; }

@test "backup script exists and is executable" { [ -x "$BK" ]; }

@test "backup dumps + uploads a dated S3 key; restore-check loads latest + verifies bottles" {
  grep -q 'dump' "$BK"
  grep -q 'backups/' "$BK"
  grep -q 's3 cp' "$BK"
  grep -q 'restore-check' "$BK"
  grep -q 'load' "$BK"
}

@test "NEGATIVE PROOF: a missing night's backup makes restore-check RED (stubbed aws)" {
  bin="$BATS_TEST_TMPDIR/bin"; mkdir -p "$bin"
  cat > "$bin/aws" <<'STUB'
#!/usr/bin/env bash
case "$*" in
  *"list-objects-v2"*) echo "None"; exit 0 ;;   # no backups present
  *) exit 0 ;;
esac
STUB
  chmod +x "$bin/aws"
  PATH="$bin:$PATH" run bash "$BK" restore-check
  [ "$status" -eq 1 ]
  [[ "$output" == *"no backup"* ]] || return 1
}
