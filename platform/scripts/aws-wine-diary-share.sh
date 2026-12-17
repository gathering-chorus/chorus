#!/usr/bin/env bash
# aws-wine-diary-share.sh <up|down> (#5123) — put the on-demand AWS diary copy behind a PUBLIC,
# shareable URL: https://chorusconsulting.ai/wine-diary-aws/ . The public path is served by a
# Cloudflare WORKER ROUTE (code in terraform/wine-diary-cf): the route claims
# chorusconsulting.ai/wine-diary-aws/* at the edge and proxies the FULL path (no strip) to the box's
# cloudflared tunnel (hidden host) -> the base-aware box diary on :3510 (#5133: it serves under
# /wine-diary-aws/). Library's own /wine-diary/ is a different tunnel route and is never touched.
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
    # one-line node reverse-proxy (deployed in step 3b): listen :13611, forward to CSS :13612, and set
    # the PUBLIC X-Forwarded-Host/Proto so CSS rebuilds its baseUrl (not the hidden host cloudflared sends).
    shimjs='const http=require("http");const T=13612;http.createServer((rq,rs)=>{const h=Object.assign({},rq.headers);h["x-forwarded-host"]="chorusconsulting.ai";h["x-forwarded-proto"]="https";const up=http.request({host:"127.0.0.1",port:T,method:rq.method,path:rq.url,headers:h},(r)=>{rs.writeHead(r.statusCode,r.headers);r.pipe(rs);});up.on("error",()=>{rs.writeHead(502);rs.end("shim-upstream-error");});rq.pipe(up);}).listen(13611,"127.0.0.1");'
    shimb64=$(printf '%s' "$shimjs" | base64 | tr -d '\n')
    # (1) diary (:3510): path-aware CSP + the PUBLIC issuer env. The CSP carries single quotes, so it is
    # base64-decoded ON the box; the whole script is base64'd by ssm_checked, so nothing breaks JSON.
    ssm_checked "$iid" "diary CSP/issuer/public-base env + restart" "$(cat <<EOF
sed -i '/^WINE_DIARY_HTTP_CSP=/d;/^WINE_DIARY_IDENTITY_ISSUER=/d;/^WINE_DIARY_SERVER_PUBLIC_BASE=/d' /opt/wine-diary/diary.env 2>/dev/null || true
{ printf 'WINE_DIARY_HTTP_CSP=%s\n' "\$(echo ${cspb64} | base64 -d)"; printf 'WINE_DIARY_IDENTITY_ISSUER=%s\n' '${WD_PUBLIC_ISSUER}'; printf 'WINE_DIARY_SERVER_PUBLIC_BASE=%s\n' '${WD_PUBLIC_BASE}'; } | tee -a /opt/wine-diary/diary.env >/dev/null
systemctl restart wine-diary-api
EOF
)"
    # (2) the page's baked OIDC target must be the PUBLIC issuer — a public browser cannot reach the
    # box's 127.0.0.1:13611 that box-deploy baked.
    ssm_checked "$iid" "repoint web/dist/config.js at the public issuer" "$(cat <<EOF
printf 'export const ISSUER = "%s";\n' '${WD_PUBLIC_ISSUER}' > /opt/wine-diary/web/dist/config.js
EOF
)"
    # (3) sign-in CSS: baseUrl = the PUBLIC issuer (else OIDC iss mismatches) AND move it to :13612, so a
    # shim can own :13611 (where the tunnel points). cloudflared presents the HIDDEN host in
    # X-Forwarded-Host and CSS trusts that header (it is DESIGNED to — Solid's own proxy guides set XFH
    # to the public host), so a shim in front of CSS must rewrite XFH to chorusconsulting.ai. IDEMPOTENT:
    # re-base + move-port + wipe + reseed ONLY when the unit isn't already on the public base + :13612
    # (#3669: a base change needs the reseed via the unit --seedConfig; a repeat must preserve aws-probe).
    ssm_checked "$iid" "re-base wine-diary-css to the public issuer + move to :13612 (idempotent)" "$(cat <<EOF
set -e
U=/etc/systemd/system/wine-diary-css.service
if grep -q -- '-b ${WD_PUBLIC_ISSUER}' "\$U" && grep -q -- '-p 13612' "\$U"; then
  echo 'css already re-based + on :13612; preserving accounts'
else
  sed -i 's#-b http://127.0.0.1:13611/#-b ${WD_PUBLIC_ISSUER}#; s#-p 13611#-p 13612#; s#-b http://127.0.0.1:13612/#-b ${WD_PUBLIC_ISSUER}#' "\$U"
  rm -rf /opt/wine-diary/css/data; mkdir -p /opt/wine-diary/css/data
  systemctl daemon-reload
fi
systemctl restart wine-diary-css
EOF
)"
    # (3b) the SHIM on :13611 → CSS :13612, injecting the PUBLIC X-Forwarded-Host/Proto. This is the
    # Solid-idiomatic reverse-proxy pattern (cloudflared overwrites XFH with the hidden host; the shim
    # corrects it on the box). node is already present (CSS runs on it); no new dependency, no CF change.
    ssm_checked "$iid" "deploy + start wine-diary-css-shim on :13611 (sets XFH/XFP to the public host)" "$(cat <<EOF
echo ${shimb64} | base64 -d > /opt/wine-diary/css-shim.js
cat > /etc/systemd/system/wine-diary-css-shim.service <<UNIT
[Unit]
Description=wine-diary-css-shim
After=network-online.target wine-diary-css.service
[Service]
ExecStart=/usr/bin/env node /opt/wine-diary/css-shim.js
Restart=always
[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable wine-diary-css-shim >/dev/null 2>&1 || true
systemctl restart wine-diary-css-shim
EOF
)"
    # (4) health-check THROUGH the shim on :13611 (it injects XFH/XFP, so no manual headers here). Require
    # 200 on OIDC discovery — a non-000 is not enough (a 500 would pass). This proves shim → CSS end to end.
    ssm_checked "$iid" "wine-diary-css-shim serves 200 OIDC discovery (shim -> CSS)" "$(cat <<EOF
for _ in \$(seq 1 45); do
  c=\$(curl -s -o /dev/null -m 5 -w '%{http_code}' http://127.0.0.1:13611/wine-diary-aws/id/.well-known/openid-configuration 2>/dev/null)
  [ "\$c" = 200 ] && exit 0
  sleep 2
done
echo 'shim+CSS did not serve 200 OIDC discovery on :13611' >&2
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
    # (5) #5123 R3: install the idle-stop timer so the box stops itself once the diary is idle, and a
    # forgotten box never bills overnight. It calls `shutdown` — the instance's shutdown behavior is the
    # EC2 default "stop" (terraform does not set it to terminate), so the box stops and needs no EC2
    # right of its own. Base64'd like the shim; runs once a minute.
    idleb64=$(base64 < "$(dirname "$0")/aws-wine-diary-idle-stop.sh" | tr -d '\n')
    ssm_checked "$iid" "install the idle-stop timer (box stops itself when idle)" "$(cat <<EOF
echo ${idleb64} | base64 -d > /opt/wine-diary/idle-stop.sh && chmod +x /opt/wine-diary/idle-stop.sh
cat > /etc/systemd/system/wine-diary-idle-stop.service <<UNIT
[Unit]
Description=wine-diary-aws idle-stop
[Service]
Type=oneshot
Environment=WD_IDLE_MIN=${WD_IDLE_MIN:-30}
Environment=WD_MAX_MIN=${WD_MAX_MIN:-240}
ExecStart=/bin/bash /opt/wine-diary/idle-stop.sh
UNIT
cat > /etc/systemd/system/wine-diary-idle-stop.timer <<UNIT
[Unit]
Description=run wine-diary-aws idle-stop every minute
[Timer]
OnBootSec=5min
OnUnitActiveSec=1min
[Install]
WantedBy=timers.target
UNIT
systemctl daemon-reload
systemctl enable --now wine-diary-idle-stop.timer
EOF
)"
    trap - EXIT   # success — leave the box UP for Jeff (teardown no longer fires on exit)
    note "public URL: $WD_PUBLIC_BASE (box $iid up; diary :3510 + CSS :13611; cloudflared tunnel from SSM token; the worker route serves the path)"
    ;;
  down) teardown ;;
  *) echo "usage: $0 <up|down>"; exit 2 ;;
esac
