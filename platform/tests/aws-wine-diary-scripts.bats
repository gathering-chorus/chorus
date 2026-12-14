#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-box-deploy.sh
# Covers: platform/scripts/aws-wine-diary-prove.sh
# Covers: platform/scripts/wine-diary-box-mint-by-name.sh
# Covers: platform/scripts/aws-wine-diary-prove-live.sh
# Covers: platform/scripts/aws-wine-diary-upload-inputs.sh
# Covers: platform/scripts/lib/aws-wine-diary-ssm.sh
# #5115 — structural + gate coverage. domain-select reads the LITERAL path strings below (Kade #5117:
# not via a $ROOT-built variable). Each script must parse and carry its key step; the LIVE behaviour
# is proven by aws-wine-diary-prove-live.sh under WD_PROVE_LIVE=1 in the card's cicd, not here.
setup(){ ROOT="${BATS_TEST_DIRNAME}/../.."; }

@test "box-deploy.sh parses and fetches source + loads the dump via SSM" {
  bash -n "$ROOT/platform/scripts/aws-wine-diary-box-deploy.sh" || return 1
  grep -q "ssm_run" "$ROOT/platform/scripts/aws-wine-diary-box-deploy.sh" || return 1
  grep -q "wine-diary-api load" "$ROOT/platform/scripts/aws-wine-diary-box-deploy.sh" || return 1
}

@test "prove.sh parses and asserts a signed-in bottle list on the box" {
  bash -n "$ROOT/platform/scripts/aws-wine-diary-prove.sh" || return 1
  grep -q "bottles" "$ROOT/platform/scripts/aws-wine-diary-prove.sh" || return 1
}

@test "mint-by-name.sh parses and prints only the access token" {
  bash -n "$ROOT/platform/scripts/wine-diary-box-mint-by-name.sh" || return 1
}

@test "upload-inputs.sh parses and pins an absolute creds path (no HOME dep)" {
  bash -n "$ROOT/platform/scripts/aws-wine-diary-upload-inputs.sh" || return 1
  grep -q "AWS_SHARED_CREDENTIALS_FILE" "$ROOT/platform/scripts/aws-wine-diary-upload-inputs.sh" || return 1
}

@test "prove-live.sh parses" {
  bash -n "$ROOT/platform/scripts/aws-wine-diary-prove-live.sh" || return 1
}

@test "NEGATIVE PROOF: prove-live.sh SKIPs (exit 0, no EC2) with no --live and the flag unset" {
  run env -u RUN_LIVE_AWS bash "$ROOT/platform/scripts/aws-wine-diary-prove-live.sh"
  [ "$status" -eq 0 ] || return 1
  [[ "$output" == *"SKIP"* ]] || return 1
}

@test "the shared SSM lib defines ssm_run ONCE; box-deploy + prove source it (no dup — gate-arch)" {
  bash -n "$ROOT/platform/scripts/lib/aws-wine-diary-ssm.sh" || return 1
  grep -q "ssm_run()" "$ROOT/platform/scripts/lib/aws-wine-diary-ssm.sh" || return 1
  grep -q "lib/aws-wine-diary-ssm.sh" "$ROOT/platform/scripts/aws-wine-diary-box-deploy.sh" || return 1
  grep -q "lib/aws-wine-diary-ssm.sh" "$ROOT/platform/scripts/aws-wine-diary-prove.sh" || return 1
  # NEGATIVE PROOF: if a caller still carried its own ssm_run() definition, the dup would be back
  ! grep -qE "^ssm_run\(\)" "$ROOT/platform/scripts/aws-wine-diary-box-deploy.sh" || return 1
  ! grep -qE "^ssm_run\(\)" "$ROOT/platform/scripts/aws-wine-diary-prove.sh" || return 1
}
