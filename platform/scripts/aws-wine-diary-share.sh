#!/usr/bin/env bash
# aws-wine-diary-share.sh <up|down> (#5123) — put the on-demand AWS diary copy behind a PUBLIC,
# shareable URL: https://chorusconsulting.ai/wine-diary-aws/ . The public path is a Cloudflare
# dashboard path rule (Jeff's one-time step, /tmp/5123-share-setup.md) that routes
# chorusconsulting.ai/wine-diary-aws -> the box's cloudflared tunnel -> the box diary on :3510.
# No new DNS beyond the dashboard rule; Library's own /wine-diary/ is a different tunnel route and
# is never touched (no cut-over).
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
    aws ec2 wait instance-running --instance-ids "$iid" 2>/dev/null || true
    trap 'teardown' INT TERM
    # serve the path-aware issuer + CSP on the box — this is the BOX-ONLY marker the live arm asserts
    # (Library's diary never sends a /wine-diary-aws/id connect-src). base64 avoids quote-hell over
    # SSM, the same pattern box-deploy uses for its CSP env.
    cspb64=$(printf '%s' "$WD_PUBLIC_CSP" | base64)
    ssm_box "$iid" "sudo sed -i '/^WINE_DIARY_HTTP_CSP=/d;/^WINE_DIARY_IDENTITY_ISSUER=/d' /opt/wine-diary/diary.env 2>/dev/null || true; { printf 'WINE_DIARY_HTTP_CSP=%s\n' \"\$(printf %s '$cspb64' | base64 -d)\"; printf 'WINE_DIARY_IDENTITY_ISSUER=%s\n' '$WD_PUBLIC_ISSUER'; } | sudo tee -a /opt/wine-diary/diary.env >/dev/null; sudo systemctl restart wine-diary-api" >/dev/null 2>&1 || true
    # start-only boot from the prebuilt image; install cloudflared if absent (idempotent), then run
    # the tunnel reading the token FROM SSM on the box. The token is never materialised off the box.
    ssm_box "$iid" "command -v cloudflared >/dev/null || (curl -fsSL https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-linux-arm64 -o /usr/local/bin/cloudflared && sudo chmod +x /usr/local/bin/cloudflared); TOKEN=\$(aws ssm get-parameter --region $AWS_REGION --name $TOKEN_PARAM --with-decryption --query Parameter.Value --output text); sudo cloudflared service install \$TOKEN 2>/dev/null; sudo systemctl enable --now cloudflared 2>/dev/null || (cloudflared tunnel run --token \$TOKEN &)" >/dev/null 2>&1 \
      || { echo "tunnel bring-up command failed to dispatch"; exit 1; }
    note "public URL: $WD_PUBLIC_BASE (box $iid up; cloudflared tunnel from SSM token; dashboard rule routes the path)"
    ;;
  down) teardown ;;
  *) echo "usage: $0 <up|down>"; exit 2 ;;
esac
