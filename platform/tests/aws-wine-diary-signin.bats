#!/usr/bin/env bats
# @test-type: unit
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-share.sh
# Covers: platform/scripts/aws-wine-diary-terraform.sh
# #5123 AC2 — sign-in works at the PUBLIC PATH: the diary's OIDC issuer + CSP are configured for
# /wine-diary-aws/ (not a bare host), and the Cloudflare API credential that manages the tunnel is
# loaded from env (SSM) in the gate, never a tfstate-leaking data source. Hermetic (no AWS/network).
setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  SHARE="$ROOT/platform/scripts/aws-wine-diary-share.sh"
}

@test "AC2 hermetic: the share config sets issuer + CSP for the /wine-diary-aws/ path" {
  [ -f "$SHARE" ] || { echo "share script missing at $SHARE"; return 1; }
  # the public issuer and the CSP connect-src must carry the path, not a bare 127.0.0.1 host
  grep -q 'chorusconsulting.ai/wine-diary-aws' "$SHARE" \
    || { echo "share config names no https://chorusconsulting.ai/wine-diary-aws issuer/CSP"; return 1; }
}

@test "AC2 NEGATIVE PROOF: a host-only CSP/issuer (no path) is caught" {
  tmp="$BATS_TEST_TMPDIR/share.sh"; sed 's#chorusconsulting.ai/wine-diary-aws#chorusconsulting.ai#g' "$SHARE" > "$tmp"
  run grep -q 'chorusconsulting.ai/wine-diary-aws' "$tmp"
  [ "$status" -ne 0 ] || { echo "the check passed on a host-only config — it cannot fail"; return 1; }
}

@test "AC2 security: the CF credential loads from env in the gate, and no SSM data source is in the CF terraform (no tfstate leak)" {
  GATE="$ROOT/platform/scripts/aws-wine-diary-terraform.sh"
  TFD="$ROOT/platform/terraform/wine-diary-cf"
  grep -q 'CLOUDFLARE_API_TOKEN' "$GATE" || { echo "gate does not load CLOUDFLARE_API_TOKEN from SSM into env"; return 1; }
  n=$(grep -rE 'data[[:space:]]+"aws_ssm_parameter"' "$TFD" | wc -l | tr -d ' ')
  [ "$n" = "0" ] || { echo "an aws_ssm_parameter data source would write the decrypted value to tfstate ($n found)"; return 1; }
}

@test "AC2 security NEGATIVE PROOF: an aws_ssm_parameter data source is caught" {
  d="$BATS_TEST_TMPDIR/tfd"; mkdir -p "$d"; printf 'data "aws_ssm_parameter" "cf" { name = "x" }\n' > "$d/leak.tf"
  n=$(grep -rE 'data[[:space:]]+"aws_ssm_parameter"' "$d" | wc -l | tr -d ' ')
  [ "$n" != "0" ] || { echo "the data-source leak check cannot catch a credential data source"; return 1; }
}
