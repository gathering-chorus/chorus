#!/usr/bin/env bats
# @test-type: e2e
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-share.sh
# Covers: platform/terraform/wine-diary/main.tf
# Covers: platform/terraform/wine-diary-cf/cloudflare.tf
# Covers: platform/terraform/wine-diary-cf/versions.tf
# Covers: platform/terraform/wine-diary-cf/variables.tf
# Covers: platform/terraform/wine-diary-cf/.terraform.lock.hcl
# Covers: platform/terraform/wine-diary-cf/.gitignore
# #5123 AC1 — the AWS diary copy is reachable at a PUBLIC, shareable URL,
# https://chorusconsulting.ai/wine-diary-aws/ , served by the box's cloudflared tunnel on demand
# (box off by default; Library's /wine-diary/ untouched). The tunnel ingress is CODE (wine-diary-cf/)
# and the box's SSM read-grant is scoped to one param.
# Hermetic cases always run; the live arm (RUN_LIVE_AWS=1, the card's cicd) spins the box, else SKIPs.
setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  SHARE="$ROOT/platform/scripts/aws-wine-diary-share.sh"
}

@test "AC1 hermetic: share.sh brings up the box's cloudflared tunnel, reading the token from SSM" {
  [ -f "$SHARE" ] || { echo "share script missing at $SHARE"; return 1; }
  grep -q 'cloudflared' "$SHARE" || { echo "share.sh does not bring up a cloudflared tunnel"; return 1; }
  grep -Eq 'ssm get-parameter.*--with-decryption' "$SHARE" \
    || { echo "share.sh does not read the tunnel token from SSM SecureString"; return 1; }
}

@test "AC1 NEGATIVE PROOF: a share.sh that hardcodes the token instead of reading SSM is caught" {
  tmp="$BATS_TEST_TMPDIR/share.sh"; sed 's#aws ssm get-parameter[^;]*#TOKEN=inline#g' "$SHARE" > "$tmp"
  run grep -Eq 'ssm get-parameter.*--with-decryption' "$tmp"
  [ "$status" -ne 0 ] || { echo "the check passed on a hardcoded-token config — it cannot fail"; return 1; }
}

@test "AC1 as-code: cloudflare.tf declares the 3 account 404 blocks ABOVE the issuer + diary routes" {
  CF="$ROOT/platform/terraform/wine-diary-cf/cloudflare.tf"
  [ -f "$CF" ] || { echo "cloudflare.tf missing"; return 1; }
  grep -q 'http_status:404' "$CF" || { echo "no http_status:404 block declared"; return 1; }
  grep -q 'localhost:13611' "$CF" && grep -q 'localhost:3510' "$CF" || { echo "issuer/diary route missing"; return 1; }
  blk=$(grep -nE 'forgot\|reset' "$CF" | head -1 | cut -d: -f1)
  iss=$(grep -n 'localhost:13611' "$CF" | head -1 | cut -d: -f1)
  [ -n "$blk" ] && [ -n "$iss" ] && [ "$blk" -lt "$iss" ] \
    || { echo "the account blocks are not ordered above the issuer route (blk=$blk iss=$iss)"; return 1; }
}

@test "AC1 as-code NEGATIVE PROOF: a cloudflare.tf with no 404 block is caught" {
  CF="$ROOT/platform/terraform/wine-diary-cf/cloudflare.tf"
  tmp="$BATS_TEST_TMPDIR/cf.tf"; grep -v 'http_status:404' "$CF" > "$tmp"
  run grep -q 'http_status:404' "$tmp"
  [ "$status" -ne 0 ] || { echo "the block check passed on a config with no 404 — it cannot fail"; return 1; }
}

@test "AC1 security: the SSM read-grant in terraform is scoped to the one param ARN, not a wildcard" {
  TF="$ROOT/platform/terraform/wine-diary/main.tf"
  [ -f "$TF" ] || { echo "terraform main.tf missing"; return 1; }
  block=$(awk '/instance_tunnel_read/,/^}/' "$TF")
  echo "$block" | grep -q 'parameter/wine-diary-test-tunnel-token' || { echo "grant does not name the one param ARN"; return 1; }
  echo "$block" | grep -Eq '"\*"|ssm:\*' && { echo "grant is wider than one param (wildcard):"; echo "$block"; return 1; }
  true
}

@test "AC1 security NEGATIVE PROOF: a wildcard-resource grant is caught" {
  TF="$ROOT/platform/terraform/wine-diary/main.tf"
  tmp="$BATS_TEST_TMPDIR/wide.tf"; awk '/instance_tunnel_read/,/^}/' "$TF" | sed 's#"arn:aws:ssm:[^"]*"#"*"#' > "$tmp"
  run grep -Eq '"\*"|ssm:\*' "$tmp"
  [ "$status" -eq 0 ] || { echo "the wildcard check cannot catch a widened grant"; return 1; }
}

@test "AC1 live: the BOX serves the AWS diary at the public URL on demand, and not when off" {
  [ "${RUN_LIVE_AWS:-}" = "1" ] || skip "RUN_LIVE_AWS unset — no box spins (nightly safety); the card's cicd opts in"
  LIB="https://chorusconsulting.ai/wine-diary/"
  AWS="https://chorusconsulting.ai/wine-diary-aws/"
  # BOX-ONLY marker: the box serves a path-aware CSP naming its own issuer under /wine-diary-aws/id —
  # Library's diary never sends this, so a bare 404/200 cannot tell box-off from a matched main site;
  # this marker proves the BOX itself served it (Wren 15:48).
  MARK="wine-diary-aws/id"
  run curl -s -o /dev/null -m 15 -w '%{http_code}' "$LIB"
  [ "$output" = "200" ] || { echo "Library diary not 200 before: $output"; return 1; }
  bash "$SHARE" up || { echo "share up failed"; return 1; }
  hdr=$(curl -s -D - -o "$BATS_TEST_TMPDIR/page" -m 30 "$AWS")
  { echo "$hdr" | grep -qi "content-security-policy:.*$MARK" && grep -qi '<html' "$BATS_TEST_TMPDIR/page"; } \
    || { echo "box-up: the public URL did not serve the BOX diary (box CSP marker absent)"; echo "$hdr" | head -1; bash "$SHARE" down; return 1; }
  # mirror Library: account/register/reset must 404 even box-up (the 3 http_status:404 ingress rows)
  for p in "id/.account/account/" "id/.account/login/password/register/" "id/.account/login/password/forgot/"; do
    bc=$(curl -s -o /dev/null -m 15 -w '%{http_code}' "https://chorusconsulting.ai/wine-diary-aws/$p")
    [ "$bc" = "404" ] || { echo "account path /$p not blocked (got $bc, want 404)"; bash "$SHARE" down; return 1; }
  done
  bash "$SHARE" down
  hdr=$(curl -s -D - -o /dev/null -m 15 "$AWS")
  echo "$hdr" | grep -qi "content-security-policy:.*$MARK" \
    && { echo "box-off: the public URL still serves the box diary (marker present) — box not off"; return 1; }
  run curl -s -o /dev/null -m 15 -w '%{http_code}' "$LIB"
  [ "$output" = "200" ] || { echo "Library diary disturbed after share teardown: $output"; return 1; }
  echo "SHARE-LIVE OK"
}
