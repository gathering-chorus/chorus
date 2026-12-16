#!/usr/bin/env bash
# aws-wine-diary-share.sh <up|down> (#5123) — put the on-demand AWS diary copy behind a PUBLIC,
# shareable URL: https://chorusconsulting.ai/wine-diary-aws/ . The public path is served by a
# Cloudflare WORKER ROUTE (code in terraform/wine-diary-cf): the route claims
# chorusconsulting.ai/wine-diary-aws/* at the edge, strips the prefix, and proxies to the box's
# cloudflared tunnel (hidden host) -> the box diary on :3510. Library's own /wine-diary/ is a
# different tunnel route and is never touched (no cut-over).
#
# The tunnel TOKEN is a secret: it lives in SSM SecureString (/wine-diary-test-tunnel-token), is read
# ONLY on the box (the instance role has ssm:GetParameter on it), and never touches Library, this
# script's output, the card, or a commit. The box boots from the PREBUILT image — no on-box compile.
set -uo pipefail
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}" AWS_REGION="${AWS_REGION:-us-east-1}"
TOKEN_PARAM="${WD_TUNNEL_PARAM:-/wine-diary-test-tunnel-token}"

# The diary is served under the public path https://chorusconsulting.ai/wine-diary-aws/, so its OIDC
# issuer and CSP are configured for THAT PATH (not a bare host): the page loads from the path, the
# sign-in round-trip stays under the same path prefix, and the CSP connect-src allows it.
export WD_PUBLIC_BASE="https://chorusconsulting.ai/wine-diary-aws/"
export WD_PUBLIC_ISSUER="https://chorusconsulting.ai/wine-diary-aws/id/"
export WD_PUBLIC_CSP="default-src 'self'; script-src 'self' 'sha256-NkSN/d2KtN3a/SEnPcIqIblJGPaqA10HmE8O+bR4R5k='; style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; font-src https://fonts.gstatic.com; img-src 'self' blob: data:; connect-src 'self' https://chorusconsulting.ai/wine-diary-aws/id/; object-src 'none'; base-uri 'none'; frame-ancestors 'none'"

note(){ echo "share: $*"; }
box_id(){ aws ec2 describe-instances --filters Name=tag:Project,Values=wine-diary-test \
  --query 'Reservations[0].Instances[0].InstanceId' --output text 2>/dev/null; }

# Run a command ON the box via SSM. The token is fetched FROM SSM on the box (never printed here).
ssm_box(){ local iid="$1" cmd="$2"
  aws ssm send-command --instance-ids "$iid" --document-name AWS-RunShellScript \
    --parameters "commands=[\"$cmd\"]" --query 'Command.CommandId' --output text 2>/dev/null; }

# Run a SCRIPT ON the box and FAIL LOUD if it does not succeed. The script is base64-wrapped so its
# quotes/newlines can NEVER break the SSM commands=["..."] JSON (that raw-quote break was the diary
# dispatch failure on Jeff's run — so EVERY command goes through here, base64'd). No `|| true`. On a
# dispatch failure it prints the aws stderr; on an execution failure it prints the on-box stderr.
ssm_checked(){ local iid="$1" desc="$2" script="$3" b64 cid st err
  b64=$(printf '%s' "$script" | base64 | tr -d '\n')
  err=$(mktemp)
  cid=$(aws ssm send-command --instance-ids "$iid" --document-name AWS-RunShellScript \
    --parameters "commands=[\"echo $b64 | base64 -d | sudo bash\"]" --query 'Command.CommandId' --output text 2>"$err")
  if [ -z "$cid" ] || [ "$cid" = None ]; then
    echo "share: FAILED to dispatch ($desc):"; sed 's/^/  aws: /' "$err" 2>/dev/null; rm -f "$err"; exit 1
  fi
  rm -f "$err"
  aws ssm wait command-executed --command-id "$cid" --instance-id "$iid" 2>/dev/null || true
  st=$(aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query Status --output text 2>/dev/null)
  [ "$st" = Success ] || { echo "share: FAILED ($desc) status=$st"; \
    aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query StandardErrorContent --output text 2>/dev/null | sed 's/^/  box: /'; exit 1; }
}

# Wait for the SSM agent to register after a box start — there is no AWS waiter for this, and sending
# a command before the agent is Online is exactly the second dispatch failure Jeff hit.
ssm_wait_online(){ local iid="$1" i
  for i in $(seq 1 60); do
    [ "$(aws ssm describe-instance-information --filters "Key=InstanceIds,Values=$iid" --query 'InstanceInformationList[0].PingStatus' --output text 2>/dev/null)" = Online ] && return 0
    sleep 5
  done
  return 1
}

teardown(){
  local iid; iid=$(box_id); [ -n "$iid" ] && [ "$iid" != None ] || { note "no box"; return 0; }
  note "stopping tunnel on the box, then the box"
  ssm_box "$iid" "sudo systemctl stop cloudflared 2>/dev/null || pkill -f 'cloudflared tunnel' || true" >/dev/null 2>&1 || true
  aws ec2 stop-instances --instance-ids "$iid" >/dev/null 2>&1 && note "box $iid stopping" || true
}

case "${1:-}" in
  up)
    iid=$(box_id); [ -n "$iid" ] && [ "$iid" != None ] || { echo "no wine-diary-test box found"; exit 1; }
    aws ec2 start-instances --instance-ids "$iid" >/dev/null 2>&1 || { echo "box start failed"; exit 1; }
    # the box is now RUNNING: tear it down on ANY failure exit (a bare `exit 1` used to leave it up —
    # Wren's catch). Cleared on success below, so a good `up` leaves the box up for Jeff.
    trap 'teardown' EXIT INT TERM
    aws ec2 wait instance-running --instance-ids "$iid" 2>/dev/null || true
    ssm_wait_online "$iid" || { echo "share: SSM agent never came Online on $iid"; exit 1; }
    # Every on-box step below is a PLAIN script passed to ssm_checked, which base64-wraps it — so
    # quotes/newlines never reach the SSM JSON (the diary step's raw `"$(...)"` was Jeff's dispatch break).
    cspb64=$(printf '%s' "$WD_PUBLIC_CSP" | base64 | tr -d '\n')
    # (1) diary (:3510): path-aware CSP + the PUBLIC issuer env. The CSP carries single quotes, so it is
    # base64-decoded ON the box; the whole script is base64'd by ssm_checked, so nothing breaks JSON.
    ssm_checked "$iid" "diary CSP/issuer env + restart" "$(cat <<EOF
sed -i '/^WINE_DIARY_HTTP_CSP=/d;/^WINE_DIARY_IDENTITY_ISSUER=/d' /opt/wine-diary/diary.env 2>/dev/null || true
{ printf 'WINE_DIARY_HTTP_CSP=%s\n' "\$(echo ${cspb64} | base64 -d)"; printf 'WINE_DIARY_IDENTITY_ISSUER=%s\n' '${WD_PUBLIC_ISSUER}'; } | tee -a /opt/wine-diary/diary.env >/dev/null
systemctl restart wine-diary-api
EOF
)"
    # (2) the page's baked OIDC target must be the PUBLIC issuer — a public browser cannot reach the
    # box's 127.0.0.1:13611 that box-deploy baked.
    ssm_checked "$iid" "repoint web/dist/config.js at the public issuer" "$(cat <<EOF
printf 'export const ISSUER = "%s";\n' '${WD_PUBLIC_ISSUER}' > /opt/wine-diary/web/dist/config.js
EOF
)"
    # (3) sign-in CSS (:13611): baseUrl MUST be the public issuer (else OIDC iss mismatches); CSS couples
    # baseUrl to the served path, so it serves under /wine-diary-aws/id/ and the worker forwards /id
    # UNSTRIPPED. IDEMPOTENT: re-base + wipe + reseed ONLY when -b isn't already the public issuer — a
    # repeated `up` must NOT wipe aws-probe (#3669: a base change needs a reseed via the unit --seedConfig).
    ssm_checked "$iid" "re-base wine-diary-css to the public issuer (idempotent; reseed only on change)" "$(cat <<EOF
set -e
U=/etc/systemd/system/wine-diary-css.service
if grep -q -- '-b ${WD_PUBLIC_ISSUER}' "\$U"; then
  echo 'css already re-based to the public issuer; preserving accounts'
else
  sed -i 's#-b http://127.0.0.1:13611/#-b ${WD_PUBLIC_ISSUER}#' "\$U"
  rm -rf /opt/wine-diary/css/data; mkdir -p /opt/wine-diary/css/data
  systemctl daemon-reload
fi
systemctl restart wine-diary-css
EOF
)"
    # (4) health-check CSS: require a 200 on OIDC discovery (a non-000 is not enough — a 500 would pass).
    # CSS is strict-host (#3669): send Host + X-Forwarded-Proto=https, exactly what the tunnel presents.
    ssm_checked "$iid" "wine-diary-css serves 200 OIDC discovery at the public base" "$(cat <<EOF
for _ in \$(seq 1 45); do
  c=\$(curl -s -H 'Host: chorusconsulting.ai' -H 'X-Forwarded-Proto: https' -o /dev/null -m 5 -w '%{http_code}' http://127.0.0.1:13611/wine-diary-aws/id/.well-known/openid-configuration 2>/dev/null)
  [ "\$c" = 200 ] && exit 0
  sleep 2
done
echo 'CSS did not serve 200 OIDC discovery on :13611' >&2
exit 1
EOF
)"
    # start-only boot from the prebuilt image; install cloudflared if absent (idempotent), then run the
    # tunnel reading the token FROM SSM on the box (never materialised off the box). Checked + base64'd.
    ssm_checked "$iid" "cloudflared tunnel bring-up (token read on-box from SSM)" "$(cat <<EOF
command -v cloudflared >/dev/null || { curl -fsSL https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-arm64 -o /usr/local/bin/cloudflared && chmod +x /usr/local/bin/cloudflared; }
TOKEN=\$(aws ssm get-parameter --region ${AWS_REGION} --name ${TOKEN_PARAM} --with-decryption --query Parameter.Value --output text)
cloudflared service install \$TOKEN 2>/dev/null || true
systemctl enable --now cloudflared 2>/dev/null || (cloudflared tunnel run --token \$TOKEN >/dev/null 2>&1 &)
exit 0
EOF
)"
    trap - EXIT   # success — leave the box UP for Jeff (teardown no longer fires on exit)
    note "public URL: $WD_PUBLIC_BASE (box $iid up; diary :3510 + CSS :13611; cloudflared tunnel from SSM token; the worker route serves the path)"
    ;;
  down) teardown ;;
  *) echo "usage: $0 <up|down>"; exit 2 ;;
esac
