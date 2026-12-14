#!/usr/bin/env bash
# aws-wine-diary-walk.sh (#5115 AC5 "walk") — open the AWS diary COPY in a browser on Library, with NO
# public tunnel and NO new DNS. Two modes:
#   interactive (default): start the box, forward, hand Jeff the probe sign-in, hold until Ctrl-C.
#   headless check (WD_WALK_CHECK=1): the #5115 AC5 pipeline check — start, reconfigure, forward, assert
#     the diary page (text/html) + issuer answer and the probe sign-in lists the real bottles, then run
#     the cleanup path and prove the box reverted + stopped (the negative proof). Runs as jeffbridwell.
#
# WHAT THIS PROVES vs NOT (honest, Wren #5115): the headless check proves the API substance — a
# client_credentials sign-in against the box CSS lists the real bottles — plus the page is served and the
# box reverts+stops. It does NOT exercise Jeff's browser login FORM (page -> :3611 login form -> code ->
# :3610); that real-browser e2e lives in personal-site/e2e, and Jeff's interactive walk exercises it.
#
# WHY NON-DEFAULT LOCAL PORTS (Wren): Library already serves the LIVE diary on :3510 and sign-in on :3011.
# Walk forwards the box to UNUSED local ports and REFUSES if one is taken. WHY CSS MOVES TO :3611: the
# diary verifies tokens by fetching jwks FROM identity.issuer and the token's iss must match it (auth.rs),
# so CSS must LISTEN and ADVERTISE on the forwarded issuer port. Every box change is reverted to :3011 on
# exit, so the landed prove-live path (box-local :3011) stays intact.
set -uo pipefail
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}" AWS_REGION="${AWS_REGION:-us-east-1}"
HERE="$(cd "$(dirname "$0")" && pwd)"
source "$HERE/lib/aws-wine-diary-ssm.sh"
note(){ echo "walk: $*"; }
CHECK="${WD_WALK_CHECK:-}"

# The headless check's pass/fail as a PURE function, so a bats can test it hermetically with stubbed
# inputs and a mutation of any assertion dies there (#3734). Args: page("<code> <type>"), issuer code,
# the sign-in line, box-state-after-cleanup. All four must hold; prints OK or the first FAIL reason.
walk_check_verdict(){
  case "$1" in "200 text/html"*) : ;; *) echo "FAIL: page [$1] (want 200 text/html)"; return 1 ;; esac
  [ "$2" = 200 ] || { echo "FAIL: issuer [$2] (want 200)"; return 1; }
  printf '%s' "$3" | grep -q 'signin=200' || { echo "FAIL: sign-in not 200 [$3]"; return 1; }
  case "$4" in stopping|stopped) : ;; *) echo "FAIL: box state [$4] not stopping/stopped (NP)"; return 1 ;; esac
  echo OK
}
# Hermetic entry point for the bats: `walk.sh verdict <page> <issuer> <signin> <state>` runs only the
# pure verdict and exits, touching no AWS. Must come before any port/plugin/AWS work.
[ "${1:-}" = "verdict" ] && { walk_check_verdict "${2:-}" "${3:-}" "${4:-}" "${5:-}"; exit $?; }

# Unused local ports (overridable). Box listens on 3510 (diary) + (after reconfigure) 3611 (CSS).
L_DIARY="${WD_LOCAL_DIARY:-3610}"
L_ISSUER="${WD_LOCAL_ISSUER:-3611}"
L_CRED="${WD_LOCAL_CRED:-8799}"
ISSUER_URL="http://127.0.0.1:${L_ISSUER}/"

# refuse if any chosen local port is already in use on Library (don't collide with the live diary).
# This runs FIRST (before the plugin check) so the collision guard is reachable + testable hermetically.
# A port is taken if we can open a TCP connection to it on loopback. Uses bash /dev/tcp so the guard
# does NOT depend on `lsof` being on PATH (it is not, in the cicd runner — run 27 proved the lsof form
# silently returned "free" and the guard never fired).
port_taken(){ (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null && { exec 3>&- 3<&-; return 0; }; return 1; }
for p in "$L_DIARY" "$L_ISSUER" "$L_CRED"; do
  port_taken "$p" && { echo "walk: local port $p is already in use on Library. Set WD_LOCAL_DIARY / WD_LOCAL_ISSUER / WD_LOCAL_CRED to free ports and re-run."; exit 1; }
done
note "local ports free: diary=$L_DIARY issuer=$L_ISSUER cred=$L_CRED"

# The live check spins a real box, so it runs ONLY on an explicit opt-in (the card's cicd sets
# RUN_LIVE_AWS=1). Without it, SKIP here — AFTER the hermetic port guard, BEFORE any AWS call — so the
# nightly never spins a box. A skip is not a pass (prove-live's own rule). A mutant dropping this guard
# makes the nightly try AWS, which the bats no-spin NP catches.
if [ -n "$CHECK" ] && [ "${RUN_LIVE_AWS:-}" != "1" ]; then
  echo "walk-check: SKIP (RUN_LIVE_AWS unset — no box spun)"; exit 0
fi

# plugin preflight — the port-forward needs the Session Manager plugin on Library (separate install)
command -v session-manager-plugin >/dev/null 2>&1 || {
  echo "walk: session-manager-plugin is NOT installed on Library. Install it once, then re-run:"
  echo "    brew install --cask session-manager-plugin"; exit 1; }

# 1. find the box; refuse unless STOPPED (terminated = no disk; running = another session)
read -r iid state < <(aws ec2 describe-instances \
  --filters Name=tag:Project,Values=wine-diary-test \
            Name=instance-state-name,Values=pending,running,stopping,stopped \
  --query 'Reservations[].Instances[0].[InstanceId,State.Name]' --output text)
[ -n "${iid:-}" ] && [ "$iid" != "None" ] || { echo "walk: no test box (tag Project=wine-diary-test). Run the on-demand proof once to create it."; exit 1; }
case "${state:-}" in
  stopped) : ;;
  running) echo "walk: box $iid is already RUNNING — another walk/proof may be up. Close that first."; exit 1 ;;
  *) echo "walk: box $iid is '${state:-unknown}', not 'stopped' — refusing."; exit 1 ;;
esac
note "box $iid is stopped — starting (start-only, no rebuild)"

# cleanup: close forwards, REVERT the box to :3011, stop the box — on any exit (Ctrl-C included)
PF1="" PF2="" PFW=""
cleanup(){
  set +e  # never let a failed kill/step abort cleanup before revert + stop-instances run (item 2)
  note "closing port-forwards; reverting box to :3011; stopping the box"
  for p in $PF1 $PF2 $PFW; do [ -n "$p" ] && kill "$p" 2>/dev/null; done
  # surface, do not swallow: a failed revert or stop MATTERS (box left at :3611 / left running), so
  # ssm_run's own exit+stderr print and we add a WARN — cleanup still proceeds to the stop either way.
  ssm_run "revert box to :3011" "sudo sed -i \"s#WINE_DIARY_IDENTITY_ISSUER=.*#WINE_DIARY_IDENTITY_ISSUER=http://127.0.0.1:3011/#\" /etc/systemd/system/wine-diary-api.service; sudo sed -i \"s#-p ${L_ISSUER} -b ${ISSUER_URL}#-p 3011 -b http://127.0.0.1:3011/#\" /etc/systemd/system/wine-diary-css.service; sudo sed -i \"s#http://127.0.0.1:${L_ISSUER}/aws-probe#http://127.0.0.1:3011/aws-probe#\" /opt/wine-diary/aws-probe-grant.trig; [ -f /opt/wine-diary/web/config.js.walkbak ] && sudo mv -f /opt/wine-diary/web/config.js.walkbak /opt/wine-diary/web/config.js; sudo systemctl daemon-reload; echo reverted" 30 \
    || note "WARN: box revert to :3011 failed (see stderr above) — the next box-deploy regenerates the units"
  aws ec2 stop-instances --instance-ids "$iid" >/dev/null \
    || note "WARN: stop-instances failed for $iid — it may still be RUNNING; check the EC2 console"
  note "revert + stop attempted for $iid; Library untouched"
}
trap cleanup EXIT INT TERM

# 2. start + wait for SSM online
aws ec2 start-instances --instance-ids "$iid" >/dev/null
aws ec2 wait instance-running --instance-ids "$iid"
online=""
for _ in $(seq 1 30); do
  online=$(aws ssm describe-instance-information --filters Key=InstanceIds,Values="$iid" \
    --query 'InstanceInformationList[0].PingStatus' --output text 2>/dev/null || echo "")
  [ "$online" = "Online" ] && break; sleep 10
done
[ "$online" = "Online" ] || { echo "walk: SSM not Online for $iid"; exit 1; }
note "SSM online"

# the page's OIDC ISSUER is baked into config.js at build (defaults to the live chorusconsulting.ai).
# Patch it to the forwarded box CSS so a browser logs in against the box. (base64 to avoid quoting.)
CFG_B64=$(printf 'export const ISSUER = "http://127.0.0.1:%s/";\n' "$L_ISSUER" | base64 | tr -d '\n')

# 3. reconfigure the box: CSS LISTENS + advertises on :$L_ISSUER; diary issuer + aws-probe grant + page
#    config.js move to match; reload the grant (diary stopped, single-writer) and restart. Config only, no
#    rebuild. The readiness curls end in `|| echo 000` so a connect-refused probe (exit 7) before CSS
#    answers becomes a plain "000" (not ready) the loop retries — it does not trip set -e, and a genuine
#    never-ready still ends in NOT-READY/exit 1, so no real failure is hidden (Wren).
ssm_run "reconfigure CSS+diary to :$L_ISSUER + reload grant" "set -e
sudo systemctl stop wine-diary-api 2>/dev/null || echo '(api was not running)'
sudo sed -i \"s#WINE_DIARY_IDENTITY_ISSUER=.*#WINE_DIARY_IDENTITY_ISSUER=${ISSUER_URL}#\" /etc/systemd/system/wine-diary-api.service
sudo sed -i \"s#-p 3011 -b http://127.0.0.1:3011/#-p ${L_ISSUER} -b ${ISSUER_URL}#\" /etc/systemd/system/wine-diary-css.service
sudo sed -i \"s#http://127.0.0.1:3011/aws-probe#http://127.0.0.1:${L_ISSUER}/aws-probe#\" /opt/wine-diary/aws-probe-grant.trig
cp /opt/wine-diary/web/config.js /opt/wine-diary/web/config.js.walkbak 2>/dev/null || echo '(no prior config.js to back up)'
printf '%s' '${CFG_B64}' | base64 -d | sudo tee /opt/wine-diary/web/config.js >/dev/null
sudo systemctl daemon-reload
sudo systemctl restart wine-diary-css
WINE_DIARY_STORE_KIND=embedded WINE_DIARY_STORE_PATH=/opt/wine-diary/data/store /opt/wine-diary/wine-diary-api load /opt/wine-diary/aws-probe-grant.trig 2>&1 | tail -2
sudo systemctl start wine-diary-api
r=\"\"; for _ in \$(seq 1 60); do a=\$(curl -s -o /dev/null -w '%{http_code}' -m 5 http://127.0.0.1:${L_ISSUER}/.account/ 2>/dev/null || echo 000); b=\$(curl -s -o /dev/null -w '%{http_code}' -m 5 http://127.0.0.1:3510/ 2>/dev/null || echo 000); [ \"\$a\" != 000 ] && [ \"\$b\" != 000 ] && { echo \"ready css=\$a diary=\$b\"; r=1; break; }; sleep 2; done; [ -n \"\$r\" ] || { echo NOT-READY; exit 1; }" 120 \
  || { echo "walk: reconfigure / services-ready failed"; exit 1; }

# 4. port-forwards to the UNUSED local ports (diary -> box :3510, CSS -> box :$L_ISSUER). Killed by cleanup.
aws ssm start-session --target "$iid" --document-name AWS-StartPortForwardingSession \
  --parameters "{\"portNumber\":[\"3510\"],\"localPortNumber\":[\"$L_DIARY\"]}" >/dev/null 2>&1 & PF1=$!
aws ssm start-session --target "$iid" --document-name AWS-StartPortForwardingSession \
  --parameters "{\"portNumber\":[\"$L_ISSUER\"],\"localPortNumber\":[\"$L_ISSUER\"]}" >/dev/null 2>&1 & PF2=$!
sleep 6
note "forwards up: localhost:$L_DIARY (diary), localhost:$L_ISSUER (sign-in)"

# ---- headless AC5 check: page (text/html) + issuer + probe sign-in lists bottles, then revert + stop (NP) ----
if [ -n "$CHECK" ]; then
  pg=$(curl -s -o /dev/null -w '%{http_code} %{content_type}' -m 10 "http://localhost:${L_DIARY}/wine-diary/" 2>/dev/null) \
    || { echo "WALK-CHECK FAIL: diary page unreachable at localhost:${L_DIARY}/wine-diary/"; exit 1; }
  iss=$(curl -s -o /dev/null -w '%{http_code}' -m 10 "http://localhost:${L_ISSUER}/.account/" 2>/dev/null) \
    || { echo "WALK-CHECK FAIL: issuer unreachable at localhost:${L_ISSUER}"; exit 1; }
  # on-box sign-in as the probe (base64'd to dodge quoting): client_credentials via mint-by-name against
  # the box CSS at :L_ISSUER (Kade's crawler sign-in), then list the real bottles with that token.
  CHK_B64=$(cat <<'ONBOX' | base64 | tr -d '\n'
set -e
tok=$(/opt/wine-diary/mint-by-name.sh aws-probe 2>/tmp/mint.err) || { echo "MINT-FAIL $(tr '\n' ' ' </tmp/mint.err | tail -c 300)"; exit 1; }
code=$(curl -s -o /tmp/b.json -w '%{http_code}' -H "Authorization: Bearer $tok" 'http://127.0.0.1:3510/wine-diary/wine-diary-bottles/bottles?limit=1000')
n=$(python3 -c 'import json;print(len(json.load(open("/tmp/b.json")).get("data",[])))' 2>/dev/null || echo 0)
echo "signin=$code bottles=$n"
[ "$code" = 200 ] && [ "$n" -ge 1 ]
ONBOX
)
  signin=$(ssm_run "check: probe client_credentials sign-in + list bottles" "printf '%s' '${CHK_B64}' | base64 -d | WD_CSS_URL=http://127.0.0.1:${L_ISSUER} bash" 60) \
    || { echo "WALK-CHECK FAIL: probe sign-in — $signin"; exit 1; }
  echo "walk-check: page=[$pg] issuer=$iss $(printf '%s' "$signin" | tr '\n' ' ')"
  # revert + stop (the Ctrl-C/cleanup path), then read the box state — a describe FAILURE is a HARD fail,
  # never a sentinel a mutant could flip to look 'stopped' (item 7).
  trap - EXIT INT TERM
  cleanup
  sleep 3
  st2=$(aws ec2 describe-instances --instance-ids "$iid" --query 'Reservations[].Instances[0].State.Name' --output text 2>/dev/null) \
    || { echo "WALK-CHECK FAIL: could not read box state after cleanup"; exit 1; }
  echo "walk-check: post-cleanup box state=$st2"
  # the PURE verdict decides pass/fail; the same function is mutation-tested hermetically in the bats
  v=$(walk_check_verdict "$pg" "$iss" "$signin" "$st2") || { echo "WALK-CHECK $v"; exit 1; }
  echo "PROVE-WALK OK"
  exit 0
fi

# ---- interactive: hand Jeff the probe sign-in over the ENCRYPTED forward only, then hold ----
ssm_run "arm one-shot probe-credential channel (prints no secret)" \
  'd=$(mktemp -d); cp /opt/wine-diary/css/aws-probe.pw "$d/pw"; cd "$d"; nohup timeout 120 python3 -m http.server 8799 --bind 127.0.0.1 >/dev/null 2>&1 & echo cred-armed' \
  || { echo "walk: could not arm the credential channel"; exit 1; }
aws ssm start-session --target "$iid" --document-name AWS-StartPortForwardingSession \
  --parameters "{\"portNumber\":[\"8799\"],\"localPortNumber\":[\"$L_CRED\"]}" >/dev/null 2>&1 & PFW=$!
sleep 5
pw=$(curl -s -m 10 "http://localhost:${L_CRED}/pw" 2>/dev/null)
[ -n "$PFW" ] && kill "$PFW" 2>/dev/null; PFW=""

cat <<EOF

  == Open the AWS copy of your diary (NOT the live one) ==========
   URL:    http://localhost:${L_DIARY}/wine-diary/
   Sign in (probe member, read-only on your real bottles):
     email:    aws-probe@wine-diary.test
     password: ${pw:-<unavailable - credential fetch failed; Ctrl-C and re-run>}
  ================================================================
   Library's live diary (:3510/:3011) is untouched. This box
   auto-stops on Ctrl-C, or after 30 minutes, whichever first.

EOF

( sleep 1800; note "30-min cap reached — stopping"; kill -INT $$ 2>/dev/null ) &
note "holding — press Ctrl-C to close the tunnels and stop the box"
wait "$PF1" "$PF2"
