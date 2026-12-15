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
# Covers: platform/scripts/aws-wine-diary-terraform.sh
# #5123 — the AWS diary copy is reachable at a PUBLIC, shareable URL,
# https://chorusconsulting.ai/wine-diary-aws/ (a path on the main domain, reusing the existing
# Gathering edge tunnel — NO new DNS, NO new tunnel). The box is off by default and comes up on
# demand; Library's own diary (/wine-diary/) stays live and untouched.
#
# Hermetic (always run — dry-run + nightly safe, no AWS, no network):
#   AC1: the edge Caddyfile routes /wine-diary-aws/* to the share forward. NP: remove it → caught.
#   AC2: the share config sets the diary's issuer + CSP for the /wine-diary-aws/ PATH (not a bare
#        host). NP: a host-only CSP/issuer (no path) is caught.
#   AC3: aws-wine-diary-share.sh has a start (box + forward) AND a teardown, and NO on-box compile
#        (boots from the prebuilt image — the #5115 AC3 guard). NP: a compile line is caught.
# Live arm (AC1/AC3 end-to-end) runs ON THE CARD'S cicd as jeffbridwell (RUN_LIVE_AWS=1, which starts
# the box); it SKIPs only when that opt-in is absent, so the nightly spins no box. A skip is not a
# pass — the pass is "SHARE-LIVE OK". (#5115 tunnel-demo pattern, so borg-prove measures the real run.)
setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  SHARE="$ROOT/platform/scripts/aws-wine-diary-share.sh"
}

@test "AC1 hermetic: share.sh brings up the box's cloudflared tunnel, reading the token from SSM" {
  [ -f "$SHARE" ] || { echo "share script missing at $SHARE"; return 1; }
  # the public path is served by the box's cloudflared tunnel (the Cloudflare dashboard rule routes
  # chorusconsulting.ai/wine-diary-aws -> that tunnel); the token is read from SSM SecureString ON the box
  grep -q 'cloudflared' "$SHARE" || { echo "share.sh does not bring up a cloudflared tunnel"; return 1; }
  grep -Eq 'ssm get-parameter.*--with-decryption' "$SHARE" \
    || { echo "share.sh does not read the tunnel token from SSM SecureString"; return 1; }
}

@test "AC1 NEGATIVE PROOF: a share.sh that hardcodes the token instead of reading SSM is caught" {
  tmp="$BATS_TEST_TMPDIR/share.sh"; sed 's#aws ssm get-parameter[^;]*#TOKEN=inline#g' "$SHARE" > "$tmp"
  run grep -Eq 'ssm get-parameter.*--with-decryption' "$tmp"
  [ "$status" -ne 0 ] || { echo "the check passed on a hardcoded-token config — it cannot fail"; return 1; }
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

@test "AC3 hermetic: share.sh has a start and a teardown, and boots from the image (no on-box compile)" {
  [ -f "$SHARE" ] || { echo "share script missing at $SHARE"; return 1; }
  grep -Eq 'start|up\)' "$SHARE" || { echo "no start path in share.sh"; return 1; }
  grep -Eq 'teardown|trap |stop-instances|kill' "$SHARE" || { echo "no teardown in share.sh"; return 1; }
  # no on-box compile in the share boot path — reuse the prebuilt image (strip comments first, #3725)
  compile=$(grep -vE '^[[:space:]]*#' "$SHARE" | grep -nE 'cargo build|cargo install|rustup|npm (ci|install|run build)' || true)
  [ -z "$compile" ] || { echo "on-box compile in share path:"; echo "$compile"; return 1; }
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

@test "AC2 security: the CF credential loads from env in the gate, and no SSM data source is in the terraform (no tfstate leak)" {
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

@test "AC1/AC3 live: the BOX serves the AWS diary at the public URL on demand, and not when off" {
  [ "${RUN_LIVE_AWS:-}" = "1" ] || skip "RUN_LIVE_AWS unset — no box spins (nightly safety); the card's cicd opts in"
  LIB="https://chorusconsulting.ai/wine-diary/"
  AWS="https://chorusconsulting.ai/wine-diary-aws/"
  # BOX-ONLY marker: the box serves a path-aware CSP whose connect-src names the box's own issuer
  # under /wine-diary-aws/id — Library's diary never sends this. A bare 404/200 cannot tell box-off
  # from a route that matched the main site; this marker proves the BOX itself served it (Wren 15:48).
  MARK="wine-diary-aws/id"
  # Library answers throughout (no cut-over)
  run curl -s -o /dev/null -m 15 -w '%{http_code}' "$LIB"
  [ "$output" = "200" ] || { echo "Library diary not 200 before: $output"; return 1; }
  # box up -> the public URL serves the BOX diary: 200 HTML AND the box-only CSP marker present
  bash "$SHARE" up || { echo "share up failed"; return 1; }
  hdr=$(curl -s -D - -o "$BATS_TEST_TMPDIR/page" -m 30 "$AWS")
  { echo "$hdr" | grep -qi "content-security-policy:.*$MARK" && grep -qi '<html' "$BATS_TEST_TMPDIR/page"; } \
    || { echo "box-up: the public URL did not serve the BOX diary (box CSP marker absent)"; echo "$hdr" | head -1; bash "$SHARE" down; return 1; }
  # mirror Library: account/register/reset must 404 even box-up (the 3 dashboard http_status:404 rows)
  for p in "id/.account/account/" "id/.account/login/password/register/" "id/.account/login/password/forgot/"; do
    bc=$(curl -s -o /dev/null -m 15 -w '%{http_code}' "https://chorusconsulting.ai/wine-diary-aws/$p")
    [ "$bc" = "404" ] || { echo "account path /$p not blocked (got $bc, want 404)"; bash "$SHARE" down; return 1; }
  done
  # teardown -> whatever answers, it is NOT the box diary (marker absent); Library still serves
  bash "$SHARE" down
  hdr=$(curl -s -D - -o /dev/null -m 15 "$AWS")
  echo "$hdr" | grep -qi "content-security-policy:.*$MARK" \
    && { echo "box-off: the public URL still serves the box diary (marker present) — box not off"; return 1; }
  run curl -s -o /dev/null -m 15 -w '%{http_code}' "$LIB"
  [ "$output" = "200" ] || { echo "Library diary disturbed after share teardown: $output"; return 1; }
  echo "SHARE-LIVE OK"
}
