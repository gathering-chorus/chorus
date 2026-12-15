#!/usr/bin/env bash
# aws-wine-diary-creds-check.sh (#5125 AC4) — the bot's credentials must be short-lived.
#
# The wine-diary-test profile must resolve through assume-role (STS) or SSO — NO long-lived
# aws_access_key_id in ~/.aws/credentials. A static key for the profile is a hard fail (the
# NEGATIVE PROOF). Jeff owns the IAM side (create the scoped assume-role, delete the static key);
# this check is the gate that the key is gone and the profile points at a short-lived source.
set -euo pipefail

PROFILE="${WD_PROFILE:-wine-diary-test}"
CREDS="${AWS_SHARED_CREDENTIALS_FILE:-$HOME/.aws/credentials}"
CONFIG="${AWS_CONFIG_FILE:-$HOME/.aws/config}"

# 1. a long-lived key for the profile in the credentials file is a hard fail
if [ -f "$CREDS" ] && awk -v p="[$PROFILE]" '
    $0==p {inp=1; next} /^\[/{inp=0}
    inp && /^[[:space:]]*aws_access_key_id[[:space:]]*=/ {found=1}
    END {exit !found}' "$CREDS"; then
  echo "FAIL: profile $PROFILE has a long-lived aws_access_key_id in $CREDS — AC4 requires short-lived creds"
  exit 1
fi

# 2. the profile must resolve to a short-lived source: assume-role (role_arn) or SSO
if [ -f "$CONFIG" ] && awk -v p1="[profile $PROFILE]" -v p2="[$PROFILE]" '
    $0==p1 || $0==p2 {inp=1; next} /^\[/{inp=0}
    inp && /^[[:space:]]*(role_arn|sso_session|sso_start_url|credential_process)[[:space:]]*=/ {found=1}
    END {exit !found}' "$CONFIG"; then
  echo "OK: $PROFILE uses short-lived credentials (assume-role/SSO, no long-lived key)"
  exit 0
fi

echo "FAIL: profile $PROFILE has no short-lived source (role_arn/sso/credential_process) in $CONFIG"
exit 1
