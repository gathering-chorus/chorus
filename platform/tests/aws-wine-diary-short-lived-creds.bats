#!/usr/bin/env bats
# @test-type: e2e
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-creds-check.sh
# #5125 AC4 — the bot's credentials are short-lived: the wine-diary-test profile resolves via
# assume-role (STS) or SSO, with NO long-lived aws_access_key_id in ~/.aws/credentials. All hermetic
# hermetic cases use fake config/credentials files; a live case (RUN_LIVE_AWS=1) proves the REAL ~/.aws:
#   - a static aws_access_key_id for the profile FAILS (the NEGATIVE PROOF — a long-lived key)
#   - a profile with no short-lived source FAILS
#   - a profile with role_arn (assume-role) and no static key PASSES
setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  CHK="$ROOT/platform/scripts/aws-wine-diary-creds-check.sh"
  export WD_PROFILE="wine-diary-test"
  export AWS_SHARED_CREDENTIALS_FILE="$BATS_TEST_TMPDIR/credentials"
  export AWS_CONFIG_FILE="$BATS_TEST_TMPDIR/config"
  : >"$AWS_SHARED_CREDENTIALS_FILE"
  : >"$AWS_CONFIG_FILE"
}

@test "AC4 NEGATIVE PROOF: a long-lived aws_access_key_id for the profile FAILS" {
  cat >"$AWS_SHARED_CREDENTIALS_FILE" <<CRED
[wine-diary-test]
aws_access_key_id = AKIAIOSFODNN7EXAMPLE
aws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY
CRED
  run bash "$CHK"
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"long-lived aws_access_key_id"* ]] || { echo "$output"; return 1; }
}

@test "AC4 NEGATIVE PROOF: no short-lived source for the profile FAILS" {
  # no static key, but also no role_arn/sso — not short-lived, so not acceptable
  cat >"$AWS_CONFIG_FILE" <<CFG
[profile wine-diary-test]
region = us-east-1
CFG
  run bash "$CHK"
  [ "$status" -ne 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"no short-lived source"* ]] || { echo "$output"; return 1; }
}

@test "AC4 positive: assume-role profile with no static key PASSES" {
  cat >"$AWS_CONFIG_FILE" <<CFG
[profile wine-diary-test]
role_arn = arn:aws:iam::123456789012:role/wine-diary-test-bot
source_profile = default
region = us-east-1
CFG
  run bash "$CHK"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [[ "$output" == *"short-lived credentials"* ]] || { echo "$output"; return 1; }
}

@test "AC4 positive: SSO profile with no static key PASSES" {
  cat >"$AWS_CONFIG_FILE" <<CFG
[profile wine-diary-test]
sso_session = wd
sso_account_id = 123456789012
region = us-east-1
CFG
  run bash "$CHK"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
}

@test "AC4 live: the REAL wine-diary-test profile has no static key and resolves to an assumed-role" {
  [ "${RUN_LIVE_AWS:-}" = "1" ] || skip "RUN_LIVE_AWS unset — no real-creds check (nightly safety)"
  # read the REAL ~/.aws (drop the setup env-overrides), so this proves Jeff's actual profile
  run env -u AWS_SHARED_CREDENTIALS_FILE -u AWS_CONFIG_FILE bash "$CHK"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  arn=$(aws sts get-caller-identity --profile "$WD_PROFILE" --query Arn --output text 2>/dev/null || echo "")
  [[ "$arn" == *":assumed-role/"* ]] || { echo "caller is not an assumed-role (long-lived key?): $arn"; return 1; }
}

@test "AC4 positive: Roles Anywhere (credential_process) profile with no static key PASSES" {
  cat >"$AWS_CONFIG_FILE" <<CFG
[profile wine-diary-test]
credential_process = /opt/wine-diary/aws_signing_helper credential-process --certificate /etc/wine-diary/cert.pem --private-key /etc/wine-diary/key.pem --trust-anchor-arn arn:aws:rolesanywhere:us-east-1:123456789012:trust-anchor/aaaa --profile-arn arn:aws:rolesanywhere:us-east-1:123456789012:profile/bbbb --role-arn arn:aws:iam::123456789012:role/wine-diary-test-bot-role
region = us-east-1
CFG
  run bash "$CHK"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
}
