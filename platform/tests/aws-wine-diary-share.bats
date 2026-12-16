#!/usr/bin/env bats
# @test-type: e2e
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-share.sh
# Covers: platform/terraform/wine-diary/main.tf
# Covers: platform/terraform/wine-diary-cf/cloudflare.tf
# Covers: platform/terraform/wine-diary-cf/worker.js
# Covers: platform/terraform/wine-diary-cf/versions.tf
# Covers: platform/terraform/wine-diary-cf/variables.tf
# Covers: platform/terraform/wine-diary-cf/.terraform.lock.hcl
# Covers: platform/terraform/wine-diary-cf/.gitignore
# #5123 AC1 — the AWS diary copy is reachable at a PUBLIC, shareable URL,
# https://chorusconsulting.ai/wine-diary-aws/ , served by the box's cloudflared tunnel on demand
# (box off by default; Library's /wine-diary/ untouched). The tunnel ingress is CODE (wine-diary-cf/)
# and the box's SSM read-grant is scoped to one param.
# Hermetic cases always run; the live arm self-arms by tree — it spins the box on a card's cicd (the
# chorus-werk/ tree, as jeffbridwell) and SKIPs on the canonical tree (the nightly). No RUN_LIVE_AWS.
setup() {
  ROOT="$(cd "$(dirname "$BATS_TEST_FILENAME")/../.." && pwd)"
  SHARE="$ROOT/platform/scripts/aws-wine-diary-share.sh"
  # The live arm self-arms by TREE (the #5115 prove-live.bats mechanism): it runs the real box proof
  # ONLY under chorus-werk/ (a card's cicd, which runs as jeffbridwell with his creds) and SKIPS on the
  # canonical tree (the nightly scope=all) so a nightly never spins a box. No pipeline env, no RUN_LIVE_AWS.
  case "$ROOT" in
    */chorus-werk/*) LIVE_GATE="" ;;
    *) LIVE_GATE="canonical tree ($ROOT) — the live AWS proof runs only on the card's cicd, not the nightly" ;;
  esac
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
  # the PUBLIC path is served as CODE by a worker route → hidden host: a cloudflare_record (hidden
  # CNAME), a workers_script (the proxy), a workers_route claiming chorusconsulting.ai/wine-diary-aws/*
  grep -q 'resource "cloudflare_record"' "$CF" || { echo "no cloudflare_record (hidden-host CNAME)"; return 1; }
  grep -q 'resource "cloudflare_workers_script"' "$CF" || { echo "no cloudflare_workers_script (the public-path proxy)"; return 1; }
  grep -q 'resource "cloudflare_workers_route"' "$CF" || { echo "no cloudflare_workers_route binding the path"; return 1; }
  grep -qF 'chorusconsulting.ai/wine-diary-aws/*' "$CF" || { echo "worker route does not claim the public path chorusconsulting.ai/wine-diary-aws/*"; return 1; }
  grep -q 'wine-diary-aws.chorusconsulting.ai' "$CF" || { echo "the hidden box host is not declared (ingress/CNAME)"; return 1; }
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

@test "AC1 as-code NEGATIVE PROOF: a cloudflare.tf with no worker route is caught" {
  CF="$ROOT/platform/terraform/wine-diary-cf/cloudflare.tf"
  tmp="$BATS_TEST_TMPDIR/cf.tf"; grep -v 'resource "cloudflare_workers_route"' "$CF" > "$tmp"
  run grep -q 'resource "cloudflare_workers_route"' "$tmp"
  [ "$status" -ne 0 ] || { echo "the route check passed on a config with no worker route — it cannot fail"; return 1; }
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

@test "AC1 live: the BOX serves the public URL + sign-in on demand, and not when off" {
  [ -z "${LIVE_GATE:-}" ] || skip "$LIVE_GATE"
  LIB="https://chorusconsulting.ai/wine-diary/"
  AWS="https://chorusconsulting.ai/wine-diary-aws/"
  OIDC="${AWS}id/.well-known/openid-configuration"
  # BOX-ONLY marker: the box serves a path-aware CSP naming its own issuer under /wine-diary-aws/id —
  # Library's diary never sends this, so it proves the BOX itself served it (not a matched main site).
  MARK="chorusconsulting.ai/wine-diary-aws/id"
  # on a sign-in failure, dump CSS's own log so the cicd run is self-diagnosing (Wren 19:20).
  dump_css(){ local iid cid; iid=$(aws ec2 describe-instances --filters Name=tag:Project,Values=wine-diary-test --query 'Reservations[0].Instances[0].InstanceId' --output text 2>/dev/null)
    cid=$(aws ssm send-command --instance-ids "$iid" --document-name AWS-RunShellScript --parameters 'commands=["sudo journalctl -u wine-diary-css -n 40 --no-pager"]' --query Command.CommandId --output text 2>/dev/null)
    aws ssm wait command-executed --command-id "$cid" --instance-id "$iid" 2>/dev/null || true
    echo "=== journalctl -u wine-diary-css -n 40 ==="; aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query StandardOutputContent --output text 2>/dev/null; echo "=== end ==="; }
  # on the CSP-marker miss, dump what the diary ACTUALLY serves + stores, so the cause is on the log.
  dump_csp(){ local served="$1" iid cid
    echo "=== served CSP (public URL) ==="; echo "$served" | grep -i '^content-security-policy:' || echo "(no CSP header served)"
    iid=$(aws ec2 describe-instances --filters Name=tag:Project,Values=wine-diary-test --query 'Reservations[0].Instances[0].InstanceId' --output text 2>/dev/null)
    cid=$(aws ssm send-command --instance-ids "$iid" --document-name AWS-RunShellScript --parameters 'commands=["systemctl is-active wine-diary-api; echo stored:; grep -a WINE_DIARY_HTTP_CSP /opt/wine-diary/diary.env; echo local-served:; curl -sI http://localhost:3510/ | grep -i content-security-policy"]' --query Command.CommandId --output text 2>/dev/null)
    aws ssm wait command-executed --command-id "$cid" --instance-id "$iid" 2>/dev/null || true
    echo "=== box diary CSP state ==="; aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query StandardOutputContent --output text 2>/dev/null; echo "=== end ==="; }

  # Run EVERY check and report ALL reds in one round — never return on the first fail (Jeff 19:34).
  # Only box-up is a hard pre-req (nothing to curl without it); everything else accumulates into `fail`.
  fail=0
  lib0=$(curl -s -o /dev/null -m 15 -w '%{http_code}' "$LIB")
  [ "$lib0" = "200" ] && echo "ok  Library 200 (before)" || { echo "FAIL Library not 200 before: $lib0"; fail=1; }
  bash "$SHARE" up || { echo "share up failed — cannot run the public-URL checks"; return 1; }

  # public URL serves the BOX diary. SPLIT into independent checks so the red names the real one, and
  # fetch the body with --compressed so a gzip/br body is decoded before the <html grep (run 6 proved
  # the 200 + box CSP marker are present; the only miss was the <html grep on a compressed body).
  hdr=$(curl --compressed -H 'Accept: text/html' -s -D - -o "$BATS_TEST_TMPDIR/page" -m 30 "$AWS")
  echo "$hdr" | head -1
  if echo "$hdr" | grep -qi "content-security-policy:.*$MARK"; then
    echo "ok  box CSP marker present (the BOX served it)"
  else
    echo "FAIL box CSP marker absent"; dump_csp "$hdr"; fail=1
  fi
  if grep -qi '<html' "$BATS_TEST_TMPDIR/page"; then
    echo "ok  public URL body is the diary HTML"
  else
    echo "FAIL public URL body is not HTML"; head -c 200 "$BATS_TEST_TMPDIR/page"; echo; fail=1
  fi

  # sign-in: OIDC discovery must be 200 through the public path (worker -> CSS). On a miss, dump CSS's log.
  oc=$(curl -s -o /dev/null -m 15 -w '%{http_code}' "$OIDC")
  if [ "$oc" = "200" ]; then echo "ok  sign-in OIDC 200"; else echo "FAIL sign-in OIDC via the public path: $oc"; dump_css; fail=1; fi

  # mirror Library: account/register/reset must 404 even box-up (the 3 http_status:404 ingress rows)
  for p in "id/.account/account/" "id/.account/login/password/register/" "id/.account/login/password/forgot/"; do
    bc=$(curl -s -o /dev/null -m 15 -w '%{http_code}' "${AWS}$p")
    [ "$bc" = "404" ] && echo "ok  404 blocked /$p" || { echo "FAIL account path /$p not blocked (got $bc, want 404)"; fail=1; }
  done

  # REPORT-ONLY (Wren 20:41): does the hidden host at the app's NATIVE base load the SPA + sign in e2e?
  # These never set fail — they measure the alternative while the box is up, for Wren to read.
  HID="https://wine-diary-aws.chorusconsulting.ai"
  rc=$(curl -s --compressed -H 'Accept: text/html' -o "$BATS_TEST_TMPDIR/hid" -m 20 -w '%{http_code}' "$HID/wine-diary/" 2>/dev/null)
  if grep -qi '<html' "$BATS_TEST_TMPDIR/hid" 2>/dev/null; then
    echo "REPORT hidden /wine-diary/ = SPA HTML (code $rc)"
  else
    echo "REPORT hidden /wine-diary/ = NOT html (code $rc): $(head -c 80 "$BATS_TEST_TMPDIR/hid" 2>/dev/null | tr -d '\n')"
  fi
  od=$(curl -s -o /dev/null -m 15 -w '%{http_code}' "$HID/wine-diary-aws/id/.well-known/openid-configuration" 2>/dev/null)
  echo "REPORT hidden-host OIDC discovery code = $od"
  pid_iid=$(aws ec2 describe-instances --filters Name=tag:Project,Values=wine-diary-test --query 'Reservations[0].Instances[0].InstanceId' --output text 2>/dev/null)
  if bash "$ROOT/platform/scripts/aws-wine-diary-prove.sh" "$pid_iid" >"$BATS_TEST_TMPDIR/prove" 2>&1; then
    echo "REPORT aws-probe sign-in: OK — $(grep -o 'on-box proof ok:.*' "$BATS_TEST_TMPDIR/prove" | head -1)"
  else
    echo "REPORT aws-probe sign-in: FAIL — $(grep -iE 'signin_code|MINT-FAIL|bottles=' "$BATS_TEST_TMPDIR/prove" | head -2 | tr '\n' ' ')"
  fi

  bash "$SHARE" down
  # teardown's stop-instances is ASYNC — the box keeps serving for a bit. Poll until the public URL
  # stops carrying the box marker (up to ~90s), THEN assert off. A curl right after `down` is too soon.
  off=""
  for _ in $(seq 1 30); do
    h=$(curl -s -D - -o /dev/null -m 10 "$AWS")
    echo "$h" | grep -qi "content-security-policy:.*$MARK" || { off=1; break; }
    sleep 3
  done
  [ -n "$off" ] && echo "ok  box off (marker gone)" \
    || { echo "FAIL box-off: the public URL still serves the box diary after teardown (marker present)"; fail=1; }
  lib1=$(curl -s -o /dev/null -m 15 -w '%{http_code}' "$LIB")
  [ "$lib1" = "200" ] && echo "ok  Library untouched (after)" || { echo "FAIL Library disturbed after teardown: $lib1"; fail=1; }

  [ "$fail" = 0 ] || { echo "SHARE-LIVE: one or more checks failed (all reported above)"; return 1; }
  echo "SHARE-LIVE OK"
}
