#!/usr/bin/env bash
# aws-wine-diary-walk.sh (#5115 AC5 "walk") — open the AWS diary COPY in a browser on Library, with NO
# public tunnel and NO new DNS. The box is deployed at a FIXED non-colliding base (CSS/issuer :13611,
# diary API :3510) by box-deploy, so walk does NOT reconfigure or revert anything — it just starts the
# stopped box and forwards.
#
# Two modes:
#   interactive (default): start the box, forward the diary + sign-in to local ports, hand Jeff the probe
#     sign-in, hold until Ctrl-C (which tears the forwards down — process group, so the session-manager
#     plugin child frees the port — and stops the box). Needs the Session Manager plugin.
#   headless check (WD_WALK_CHECK=1 + RUN_LIVE_AWS=1): the #5115 AC5 pipeline check. Verifies ON THE BOX
#     (via SSM run-command, like AC2 prove-live — no port-forward, no plugin) that the diary PAGE is
#     served (text/html at /wine-diary/), the issuer answers, and the probe signs in (client_credentials
#     against the box CSS :13611) and lists the REAL bottles; then stops the box and proves it stopped.
#
# WHAT THIS PROVES vs NOT (honest, Wren #5115): the check proves the box serves the page + a real sign-in
# lists the bottles + the box stops. It does NOT exercise Jeff's browser login FORM (page -> :13611 login
# form -> code -> diary); that real-browser e2e lives in personal-site/e2e, and Jeff's interactive walk
# exercises it.
set -uo pipefail
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}" AWS_REGION="${AWS_REGION:-us-east-1}"
# the Session Manager plugin lives in Homebrew/stdlocal, which the pipeline PATH may omit — resolve it
# for both `command -v` and the aws-CLI runtime lookup (the lsof-class fix).
export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"
HERE="$(cd "$(dirname "$0")" && pwd)"
source "$HERE/lib/aws-wine-diary-ssm.sh"
note(){ echo "walk: $*"; }
CHECK="${WD_WALK_CHECK:-}"

# The box's FIXED CSS/issuer port (box-deploy pins it). The issuer is forwarded 1:1 because the WebID +
# token iss are baked at this port and cannot be remapped. The diary API (:3510) forwards to any free
# local port. All overridable only if box-deploy is re-pinned.
BOX_CSS="${WD_BOX_CSS:-13611}"
L_DIARY="${WD_LOCAL_DIARY:-13610}"      # free local port for the diary page
L_ISSUER="${WD_LOCAL_ISSUER:-$BOX_CSS}" # 1:1 with the box CSS port
L_CRED="${WD_LOCAL_CRED:-13612}"        # free local port for the one-shot credential channel

# ---- pure, hermetically-testable verdict for the headless check (#3734): all four must hold ----
walk_check_verdict(){  # args: page("code type"), issuer-code, signin-line, box-state, mainjs-code, csp(OK/BAD)
  case "$1" in "200 text/html"*) : ;; *) echo "FAIL: page [$1] (want 200 text/html)"; return 1 ;; esac
  [ "$5" = 200 ] || { echo "FAIL: main.js [$5] (want 200 — the SPA bundle must serve, else only the title shows)"; return 1; }
  [ "$2" = 200 ] || { echo "FAIL: issuer [$2] (want 200)"; return 1; }
  printf '%s' "$3" | grep -q 'signin=200' || { echo "FAIL: sign-in not 200 [$3]"; return 1; }
  b=$(printf '%s' "$3" | sed -n 's/.*bottles=\([0-9][0-9]*\).*/\1/p')
  { [ -n "$b" ] && [ "$b" -ge 1 ]; } 2>/dev/null || { echo "FAIL: bottles=[${b:-none}] (want >=1 — a 0 count is a broken data-copy or probe-grant; the old on-box script hard-guarded this)"; return 1; }
  [ "$6" = OK ] || { echo "FAIL: CSP [$6] (want OK — the served Content-Security-Policy must carry connect-src + the box issuer :13611, else browser sign-in is blocked)"; return 1; }
  case "$4" in stopping|stopped) : ;; *) echo "FAIL: box state [$4] not stopping/stopped (NP)"; return 1 ;; esac
  echo OK
}
# ---- tear a port-forward down by its process GROUP so the session-manager-plugin child frees the port
#      (killing only the aws CLI parent leaks the plugin + the bound port — Wren's leak catch) ----
teardown_forward(){
  local p="${1:-}"; [ -n "$p" ] || return 0
  pkill -P "$p" 2>/dev/null   # the plugin child the aws CLI spawned
  kill "$p" 2>/dev/null       # the aws CLI parent
  return 0
}
# CSP verdict (local, so the bats can mutation-proof it): the served Content-Security-Policy is OK only
# when it carries BOTH the quoted script-src hash ('sha256-…, proving systemd did not strip the single
# quotes) AND connect-src + the box issuer (proving the browser can reach it). Two independent gates so a
# mutant dropping either grep flips a hermetic NP to OK and is caught. The on-box blob only GATHERS the
# raw header (base64, un-testable there); this verdict is computed here, where the bats exercise it.
csp_verdict(){  # $1 = raw Content-Security-Policy header value; echoes OK iff both required directives present
  printf '%s' "$1" | grep -q "'sha256-NkSN" || { echo BAD; return; }
  printf '%s' "$1" | grep -q "connect-src 'self' http://127.0.0.1:13611" || { echo BAD; return; }
  echo OK
}
# parse+verdict glue: the ONE path the live check and the bats both run, so a thin on-box line
# (signin without bottles, the run-39 bug) is caught hermetically instead of only in a live box.
walk_check_from_output(){  # $1 = on-box output line, $2 = box state
  local out="$1" st="$2" pg iss mj csp cspb64 signin bottles
  pg=$(printf '%s' "$out" | sed -n 's/.*page=\[\([^]]*\)\].*/\1/p')
  iss=$(printf '%s' "$out" | sed -n 's/.*iss=\([0-9]*\).*/\1/p')
  mj=$(printf '%s' "$out" | sed -n 's/.*mainjs=\([0-9]*\).*/\1/p')
  cspb64=$(printf '%s' "$out" | sed -n 's/.*cspb64=\([A-Za-z0-9+/=]*\).*/\1/p')
  csp=$(csp_verdict "$(printf '%s' "$cspb64" | base64 -d 2>/dev/null)")   # verdict from the raw header, local
  signin=$(printf '%s' "$out" | grep -oE 'signin=[0-9]+')         # the sign-in code
  bottles=$(printf '%s' "$out" | grep -oE 'bottles=[0-9]+')       # may be empty: a dropped count must fail the verdict
  walk_check_verdict "$pg" "$iss" "$signin $bottles" "$st" "$mj" "$csp"
}
# hermetic entry points for the bats (touch no AWS): the pure verdict, the CSP verdict, the parse glue, the teardown.
[ "${1:-}" = "verdict" ] && { walk_check_verdict "${2:-}" "${3:-}" "${4:-}" "${5:-}" "${6:-}" "${7:-}"; exit $?; }
[ "${1:-}" = "csp-verdict" ] && { csp_verdict "${2:-}"; exit 0; }
[ "${1:-}" = "check-output" ] && { walk_check_from_output "${2:-}" "${3:-}"; exit $?; }
[ "${1:-}" = "__teardown" ] && { teardown_forward "${2:-}"; exit 0; }

# ---- headless CHECK: verify ON THE BOX (no forward, no plugin), then stop + prove stopped ----
if [ -n "$CHECK" ]; then
  # opt-in: spins a real box, so run ONLY when the card's cicd sets RUN_LIVE_AWS=1; else SKIP (no spin).
  [ "${RUN_LIVE_AWS:-}" = "1" ] || { echo "walk-check: SKIP (RUN_LIVE_AWS unset — no box spun)"; exit 0; }
  # the box is SHARED with AC2's prove-live. Don't trust suite order (serial vs parallel in werk-test is
  # not guaranteed, Wren): WAIT (bounded, ~10 min) for the box to reach 'stopped' — if AC2 is still
  # holding it (parallel), we wait for AC2 to finish + stop it, then start-only; if already stopped
  # (serial), we proceed at once.
  iid=""; state=""
  for _ in $(seq 1 60); do
    read -r iid state < <(aws ec2 describe-instances --filters Name=tag:Project,Values=wine-diary-test \
      Name=instance-state-name,Values=pending,running,stopping,stopped \
      --query 'Reservations[].Instances[0].[InstanceId,State.Name]' --output text)
    [ -n "${iid:-}" ] && [ "$iid" != "None" ] || { echo "WALK-CHECK FAIL: no test box (run the proof once to create it)"; exit 1; }
    [ "$state" = "stopped" ] && break
    sleep 10
  done
  [ "$state" = "stopped" ] || { echo "WALK-CHECK FAIL: box never reached 'stopped' (last state '$state') — AC2 may still hold it"; exit 1; }
  stop_box(){ aws ec2 stop-instances --instance-ids "$iid" >/dev/null 2>&1 || note "WARN: stop-instances failed for $iid — check the EC2 console"; }
  trap stop_box EXIT INT TERM
  aws ec2 start-instances --instance-ids "$iid" >/dev/null
  aws ec2 wait instance-running --instance-ids "$iid"
  online=""
  for _ in $(seq 1 30); do
    online=$(aws ssm describe-instance-information --filters Key=InstanceIds,Values="$iid" \
      --query 'InstanceInformationList[0].PingStatus' --output text 2>/dev/null || echo "")
    [ "$online" = "Online" ] && break; sleep 10
  done
  [ "$online" = "Online" ] || { echo "WALK-CHECK FAIL: SSM not Online for $iid"; exit 1; }
  note "SSM online for $iid"
  # start-only boots the enabled units, but they need a few seconds — wait for CSS :13611 + diary :3510
  # to answer before the on-box check (box-deploy waits at deploy; start-only must wait too). The curls
  # end in `|| echo 000` so a connect-refused probe is "not ready yet", retried, not a hard error.
  ssm_run "wait for CSS :$BOX_CSS + diary :3510 ready" "r=\"\"; for _ in \$(seq 1 45); do a=\$(curl -s -o /dev/null -w '%{http_code}' -m 5 http://127.0.0.1:$BOX_CSS/.account/ 2>/dev/null); b=\$(curl -s -o /dev/null -w '%{http_code}' -m 5 http://127.0.0.1:3510/ 2>/dev/null); [ \"\$a\" = 200 ] && [ \"\$b\" = 200 ] && { echo \"ready css=\$a diary=\$b\"; r=1; break; }; sleep 2; done; [ -n \"\$r\" ] || { echo \"NOT-READY css=\$a diary=\$b\"; for u in wine-diary-css wine-diary-api; do echo \"== \$u status ==\"; systemctl is-active \$u 2>/dev/null; journalctl -u \$u --no-pager 2>/dev/null | tail -20; done; exit 1; }" 60 \
    || { echo "WALK-CHECK FAIL: services not ready on the box after start"; exit 1; }
  # one on-box script (base64, no quoting): page served as text/html, issuer answers, probe signs in and
  # lists the real bottles. mint-by-name defaults to the box CSS :13611 (set by box-deploy).
  CHK_B64=$(cat <<'ONBOX' | base64 | tr -d '\n'
set -e
pg=$(curl -s -o /dev/null -w '%{http_code} %{content_type}' -m 10 http://127.0.0.1:3510/wine-diary/ || echo "curl-failed")
iss=$(curl -s -o /dev/null -w '%{http_code}' -m 10 http://127.0.0.1:13611/.account/ || echo "curl-failed")
mj=$(curl -s -o /dev/null -w '%{http_code}' -m 10 http://127.0.0.1:3510/wine-diary/main.js || echo "curl-failed")
# GATHER the raw served Content-Security-Policy header and ship it base64 (a single token, no spaces);
# walk.sh computes OK/BAD locally via csp_verdict, where the bats can mutation-proof it. The box only
# reports a fact here — it never decides the verdict (an on-box decision cannot be hermetically tested).
csphdr=$(curl -sI -m 10 http://127.0.0.1:3510/wine-diary/ | tr -d '\r' | grep -i '^content-security-policy:')
cspb64=$(printf '%s' "$csphdr" | base64 | tr -d '\n')
tok=$(/opt/wine-diary/mint-by-name.sh aws-probe 2>/tmp/mint.err) || { echo "page=[$pg] mainjs=$mj cspb64=$cspb64 iss=$iss signin=MINT-FAIL $(tr '\n' ' ' </tmp/mint.err | tail -c 300)"; exit 0; }
code=$(curl -s -o /tmp/b.json -w '%{http_code}' -H "Authorization: Bearer $tok" 'http://127.0.0.1:3510/wine-diary/wine-diary-bottles/bottles?limit=1000')
n=$(python3 -c 'import json;print(len(json.load(open("/tmp/b.json")).get("data",[])))' 2>/dev/null || echo 0)
echo "page=[$pg] mainjs=$mj cspb64=$cspb64 iss=$iss signin=$code bottles=$n"
ONBOX
)
  out=$(ssm_run "check: page + issuer + probe sign-in (on-box)" "printf '%s' '${CHK_B64}' | base64 -d | bash" 60) \
    || { echo "WALK-CHECK FAIL: on-box check did not run — $out"; exit 1; }
  echo "walk-check: $(printf '%s' "$out" | tr '\n' ' ')"
  # stop the box (the NP: a left-running box fails the verdict), then read its state
  trap - EXIT INT TERM
  stop_box
  sleep 3
  st2=$(aws ec2 describe-instances --instance-ids "$iid" --query 'Reservations[].Instances[0].State.Name' --output text 2>/dev/null) \
    || { echo "WALK-CHECK FAIL: could not read box state after stop"; exit 1; }
  echo "walk-check: post-stop box state=$st2"
  # show the CSP verdict computed LOCALLY (csp_verdict, hermetically proofed) from the raw header the box returned
  cspb64=$(printf '%s' "$out" | sed -n 's/.*cspb64=\([A-Za-z0-9+/=]*\).*/\1/p')
  echo "walk-check: csp=$(csp_verdict "$(printf '%s' "$cspb64" | base64 -d 2>/dev/null)")"
  v=$(walk_check_from_output "$out" "$st2") || { echo "WALK-CHECK $v"; exit 1; }
  echo "PROVE-WALK OK"
  exit 0
fi

# ---- interactive: forward the box to Jeff's browser, hold until Ctrl-C ----
# port guard FIRST (before the plugin check) so a taken local port refuses before anything else and the
# guard is testable without the plugin. /dev/tcp probe, not lsof (not on every PATH — the run-27 miss).
port_taken(){ (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null && { exec 3>&- 3<&-; return 0; }; return 1; }
for p in "$L_DIARY" "$L_ISSUER" "$L_CRED"; do
  port_taken "$p" && { echo "walk: local port $p is already in use on Library. Set WD_LOCAL_DIARY / WD_LOCAL_ISSUER / WD_LOCAL_CRED to free ports and re-run."; exit 1; }
done
command -v session-manager-plugin >/dev/null 2>&1 || {
  echo "walk: session-manager-plugin is NOT installed on Library. Install it once, then re-run:"
  echo "    brew install --cask session-manager-plugin"; exit 1; }
read -r iid state < <(aws ec2 describe-instances --filters Name=tag:Project,Values=wine-diary-test \
  Name=instance-state-name,Values=pending,running,stopping,stopped \
  --query 'Reservations[].Instances[0].[InstanceId,State.Name]' --output text)
[ -n "${iid:-}" ] && [ "$iid" != "None" ] || { echo "walk: no test box (tag Project=wine-diary-test). Run the on-demand proof once to create it."; exit 1; }
case "${state:-}" in
  stopped) : ;;
  running) echo "walk: box $iid is already RUNNING — another walk may be up. Close that first."; exit 1 ;;
  *) echo "walk: box $iid is '${state:-unknown}', not 'stopped' — refusing."; exit 1 ;;
esac
note "box $iid is stopped — starting (start-only, no rebuild, no reconfigure)"

PF1="" PF2="" PFW=""
cleanup(){
  set +e
  note "tearing down forwards (process group) + stopping the box"
  for p in $PF1 $PF2 $PFW; do teardown_forward "$p"; done
  aws ec2 stop-instances --instance-ids "$iid" >/dev/null \
    || note "WARN: stop-instances failed for $iid — it may still be RUNNING; check the EC2 console"
  note "stopped $iid — Library untouched"
}
trap cleanup EXIT INT TERM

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
# wait for the box's CSS + diary to answer before forwarding, so Jeff's browser doesn't hit a cold start
ssm_run "wait for CSS :$BOX_CSS + diary :3510 ready" "r=\"\"; for _ in \$(seq 1 45); do a=\$(curl -s -o /dev/null -w '%{http_code}' -m 5 http://127.0.0.1:$BOX_CSS/.account/ 2>/dev/null); b=\$(curl -s -o /dev/null -w '%{http_code}' -m 5 http://127.0.0.1:3510/ 2>/dev/null); [ \"\$a\" = 200 ] && [ \"\$b\" = 200 ] && { echo \"ready css=\$a diary=\$b\"; r=1; break; }; sleep 2; done; [ -n \"\$r\" ] || { echo \"NOT-READY css=\$a diary=\$b\"; for u in wine-diary-css wine-diary-api; do echo \"== \$u status ==\"; systemctl is-active \$u 2>/dev/null; journalctl -u \$u --no-pager 2>/dev/null | tail -20; done; exit 1; }" 60 \
  || { echo "walk: services not ready on the box after start"; exit 1; }

aws ssm start-session --target "$iid" --document-name AWS-StartPortForwardingSession \
  --parameters "{\"portNumber\":[\"3510\"],\"localPortNumber\":[\"$L_DIARY\"]}" >/dev/null 2>&1 & PF1=$!
aws ssm start-session --target "$iid" --document-name AWS-StartPortForwardingSession \
  --parameters "{\"portNumber\":[\"$BOX_CSS\"],\"localPortNumber\":[\"$L_ISSUER\"]}" >/dev/null 2>&1 & PF2=$!
sleep 6
note "forwards up: localhost:$L_DIARY (diary), localhost:$L_ISSUER (sign-in)"

# hand Jeff the probe sign-in over the ENCRYPTED forward only (never chat, never run-command output)
ssm_run "arm one-shot probe-credential channel (prints no secret)" \
  'd=$(mktemp -d); cp /opt/wine-diary/css/aws-probe.pw "$d/pw"; cd "$d"; nohup timeout 120 python3 -m http.server 8799 --bind 127.0.0.1 >/dev/null 2>&1 & echo cred-armed' \
  || { echo "walk: could not arm the credential channel"; exit 1; }
aws ssm start-session --target "$iid" --document-name AWS-StartPortForwardingSession \
  --parameters "{\"portNumber\":[\"8799\"],\"localPortNumber\":[\"$L_CRED\"]}" >/dev/null 2>&1 & PFW=$!
sleep 5
pw=$(curl -s -m 10 "http://localhost:${L_CRED}/pw" 2>/dev/null)
teardown_forward "$PFW"; PFW=""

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
