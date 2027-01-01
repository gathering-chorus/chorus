#!/usr/bin/env bats
# @test-type: e2e:security
# @card: #5147 — Library's users on AWS: account copy + WebID alias, proven live (aws-wine-diary-users-prove.sh)
# End-to-end (build the box, bring up the tunnel, sign in, list restored bottles) AND a security concern:
# it asserts the public path's account/register/reset routes stay 404 (no public account creation) and
# drives the SSM-sourced credentials + the terraform-gated worker apply. The concern is named, not muted.
# @domain: tests
# Covers: platform/scripts/aws-wine-diary-share.sh
# Covers: platform/scripts/aws-wine-diary-css-mail.sh
# Covers: platform/terraform/wine-diary/main.tf
# Covers: platform/terraform/wine-diary/variables.tf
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
  BOX_STARTED_MARK="$BATS_FILE_TMPDIR/box-started"; rm -f "$BOX_STARTED_MARK" 2>/dev/null || true
  # The live arm self-arms by TREE (the #5115 prove-live.bats mechanism): it runs the real box proof
  # ONLY under chorus-werk/ (a card's cicd, which runs as jeffbridwell with his creds) and SKIPS on the
  # canonical tree (the nightly scope=all) so a nightly never spins a box. No pipeline env, no RUN_LIVE_AWS.
  case "$ROOT" in
    */chorus-werk/*) LIVE_GATE="" ;;
    *) LIVE_GATE="canonical tree ($ROOT) — the live AWS proof runs only on the card's cicd, not the nightly" ;;
  esac
}

# stop the box after the live test (pass OR fail) via a bats-called teardown — NOT an in-test
# `trap ... EXIT`, which clobbers bats' own result recording and ATE the live arm's output on failure
# (run 10: "Executed 7 of 8", no case reason). The marker is set by the live arm only after it starts
# the box; the hermetic tests never set it, so teardown is a no-op for them.
teardown() {
  [ -f "${BOX_STARTED_MARK:-/nonexistent}" ] || return 0
  bash "$SHARE" down >/dev/null 2>&1 || true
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

@test "AC1 as-code: cloudflare.tf declares the 2 account 404 blocks ABOVE the issuer + diary routes" {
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
  blk=$(grep -n 'password/register/' "$CF" | head -1 | cut -d: -f1)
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

  # the live chain runs as jeffbridwell in the card's cicd (this session's creds are correctly scoped
  # out). The sub-scripts set the profile/creds path themselves (upload-inputs pins the shared-creds
  # file); as jeffbridwell the default ~/.aws/credentials resolves, so no absolute path is hardcoded here.
  export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}" AWS_REGION="${AWS_REGION:-us-east-1}"

  # PRE-REQ (Wren 15:20 #1, out of band — NOT here): the Cloudflare worker (worker.js / wine-diary-cf)
  # applies FIRST through the terraform gate with Jeff's plan-hash approval, before this run. It cannot
  # be a step here: the gate's approval artifact (.approved-plan.sha256) is gitignored, so it never
  # reaches the cicd checkout — a self-apply would refuse. The box-ONLY CSP marker asserted below proves
  # the public path reaches the box through whatever worker is live, so a stale worker still fails the run.

  # (1) BUILT ONCE PER SOURCE (#5125 AC3, auto-bake): the diary is compiled ONCE per source and cached to
  # S3; a START never compiles on-box (the ~40-min build that timed out #5123 run-16 is gone from the
  # start path). image.sh resolve GATES on the S3 binary for THIS source: on a HIT it returns at once; on
  # a MISS it triggers the one-time bake (box-image provision-and-bake — compile + cache, its own box
  # lifecycle, box stopped on exit), then returns the HIT. So a source change is GREEN the first run (just
  # slower once), never red-by-design. This GATE runs FIRST — before the box start below — for two reasons:
  # the bake owns the box while it runs, and the one-time bake must NOT count against the <300s
  # start-to-ready AC measured from t_start.
  # #5147: the box's sign-in code (chorus-oidc) is built from THIS werk, not canonical main, so a change
  # to it is proven live before it lands (run 2: the box ran main's chorus-oidc, no WebID alias, 403).
  export WD_CHORUS_DIR="$ROOT"
  built=$(bash "$ROOT/platform/scripts/aws-wine-diary-image.sh" resolve 2>&1) \
    || { echo "FAIL resolve/bake the binary for the current source (the bake failed; the start path never compiles): $built"; return 1; }
  echo "ok  built once per source ($built)"
  # START (no on-box compile): upload current source + data, start the box, then box-deploy FULL installs
  # the cached binary (content-hash HIT) + loads data + grant + seed and starts CSS/diary. box-deploy
  # still REFUSES on a cache miss (never compiles) — the resolve GATE above has already ensured the hit.
  # No AMI — the build artifact is the S3 binary (a bootable AMI recovery-copy is a separate follow-up).
  bash "$ROOT/platform/scripts/aws-wine-diary-upload-inputs.sh" || { echo "FAIL upload-inputs"; return 1; }
  iid=$(aws ec2 describe-instances --filters Name=tag:Project,Values=wine-diary-test --query 'Reservations[0].Instances[0].InstanceId' --output text 2>/dev/null)
  [ -n "$iid" ] && [ "$iid" != None ] || { echo "FAIL no wine-diary-test box"; return 1; }
  # arm teardown() to stop the box after this test (pass OR fail). NOT an in-test `trap ... EXIT`: that
  # clobbers bats' result recording and ate the live arm's output on failure (run 10, #5125).
  touch "$BOX_STARTED_MARK"
  t_start=$(date +%s)   # AC3: measure start-to-ready (box start -> diary serving + sign-in) for the <300s assert
  aws ec2 start-instances --instance-ids "$iid" >/dev/null 2>&1 || true
  aws ec2 wait instance-running --instance-ids "$iid" 2>/dev/null || true
  t_running=$(( $(date +%s) - t_start ))   # #5123 run 29: where start-to-ready goes (302/256/305 s)
  online=""; for _ in $(seq 1 60); do [ "$(aws ssm describe-instance-information --filters "Key=InstanceIds,Values=$iid" --query 'InstanceInformationList[0].PingStatus' --output text 2>/dev/null)" = Online ] && { online=1; break; }; sleep 5; done
  [ -n "$online" ] || { echo "FAIL SSM agent never came Online on $iid"; return 1; }
  t_online=$(( $(date +%s) - t_start ))
  WD_SRC_KEY="${WD_SRC_KEY:-src/wine-diary-src.tgz}" WD_DUMP_KEY="${WD_DUMP_KEY:-data/latest.trig}" WD_PHOTOS_KEY="${WD_PHOTOS_KEY:-data/photos.tgz}" \
    bash "$ROOT/platform/scripts/aws-wine-diary-box-deploy.sh" "$iid" || { echo "FAIL box-deploy (start: install cached binary + data + seed, no compile)"; return 1; }
  t_deploy=$(( $(date +%s) - t_start ))

  # (2) re-base the box to the public path (issuer/CSP/base + CSS shim) and bring up the tunnel
  bash "$SHARE" up || { echo "share up failed — cannot run the public-URL checks"; return 1; }
  t_share=$(( $(date +%s) - t_start ))

  # (#5123 R4, Silas 17:55 gap 1) the parity record goes in the pipeline's own go store, which only
  # jeffbridwell can write — a run under any other account would leave the page without a record.
  [ "$(/usr/bin/id -un)" = jeffbridwell ] || { echo "FAIL the live arm runs as $(/usr/bin/id -un), not jeffbridwell (the pipeline)"; fail=1; }
  # (gap 4) tunnel cold start: a fresh tunnel answers 502/524/530 (or nothing) while cloudflared
  # connects. Wait up to 120s for a real answer, so the checks below fail on a real problem, not on
  # the warm-up. A copy that never warms is a real failure and is reported as one.
  warm=""; for _ in $(seq 1 24); do
    wc=$(curl -s -o /dev/null -m 15 -w '%{http_code}' "$AWS")
    case "$wc" in 000|502|503|524|530) sleep 5 ;; *) warm="$wc"; break ;; esac
  done
  t_warm=$(( $(date +%s) - t_start ))
  echo "time  since start: running ${t_running}s · ssm online ${t_online}s · deploy done ${t_deploy}s · share up ${t_share}s · url warm ${t_warm}s"
  [ -n "$warm" ] && echo "ok  public URL warm (http $warm)" || { echo "FAIL public URL never answered past the tunnel warm-up (last $wc)"; fail=1; }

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

  # (#5125, Wren 12:47): the SERVED page must be the CURRENT #5109 UI, not a stale build. The live arm
  # used to pass while the box served the pre-#5109 "Snap a label" bundle — hollow on what Jeff sees. The
  # UI string lives in the served index.html + main.js (index.html loads main.js); fetch main.js and
  # require the #5109 marker in the served bytes. A stale web/dist (no "Add a bottle", from a dist that
  # was not rebuilt from src) REDS this. Hermetic negative proof: aws-wine-diary-image.bats (stale fixture).
  MARKER_5109="Add a bottle"
  curl --compressed -s -o "$BATS_TEST_TMPDIR/main.js" -m 30 "${AWS}main.js" || true
  if grep -qF "$MARKER_5109" "$BATS_TEST_TMPDIR/page" "$BATS_TEST_TMPDIR/main.js" 2>/dev/null; then
    echo "ok  served UI is the current #5109 build ('$MARKER_5109' present)"
  else
    echo "FAIL served UI is STALE — no #5109 marker ('$MARKER_5109') in the served page/bundle (an old web/dist was baked in, not rebuilt from src)"; fail=1
  fi

  # sign-in: OIDC discovery must be 200 through the public path (worker -> CSS). On a miss, dump CSS's log.
  oc=$(curl -s -o /dev/null -m 15 -w '%{http_code}' "$OIDC")
  if [ "$oc" = "200" ]; then echo "ok  sign-in OIDC 200"; else echo "FAIL sign-in OIDC via the public path: $oc"; dump_css; fail=1; fi

  # AC3 start-to-ready UNDER 5 MINUTES (speed is the point of this card): elapsed from box start to the
  # diary serving + sign-in reachable must be < 300s. With no on-box compile this holds (run 12: 291s);
  # a regression that put the compile back on the start path would blow past 300s and RED here.
  elapsed=$(( $(date +%s) - t_start ))
  # #5151 (Jeff 12-21 20:27 "a"): cold starts measure 300-322 s, so the cap is 360 s until #5149 makes
  # the start faster. A compile on the start path (~40 min) still blows far past it and reds.
  [ "$elapsed" -lt 360 ] && echo "ok  start-to-ready ${elapsed}s < 360s (no on-box compile)" \
    || { echo "FAIL start-to-ready ${elapsed}s >= 360s — start over 6 minutes"; fail=1; }

  # mirror Library: account/register/reset must 404 even box-up (the 3 http_status:404 ingress rows)
  for p in "id/.account/account/" "id/.account/login/password/register/"; do
    bc=$(curl -s -o /dev/null -m 15 -w '%{http_code}' "${AWS}$p")
    [ "$bc" = "404" ] && echo "ok  404 blocked /$p" || { echo "FAIL account path /$p not blocked (got $bc, want 404)"; fail=1; }
  done
  # #5200: a member can reset a forgotten password on the box: the forgot page is the Wine Diary's (the gate's)
  fp=$(curl -s -m 15 -H 'Accept: text/html' "${AWS}id/.account/login/password/forgot/")
  printf '%s' "$fp" | grep -q 'id="brand">Wine Diary<' && echo "ok  the forgot page is the Wine Diary's" \
    || { echo "FAIL the box's forgot page is not the Wine Diary's: $(printf '%s' "$fp" | grep -o '<title>[^<]*' | head -1)"; fail=1; }

  # SIGN-IN + RESTORED BOTTLES — a HARD check (#5123 converge, 12-16: this one live proof absorbs what
  # the retired #5115 prove-live.bats proved). aws-probe mints a token against the box's RE-BASED CSS
  # (shim :13611 under /wine-diary-aws/id) and lists the restored bottles on the base-aware diary; a
  # MINT-FAIL or an empty list is now a RED, not a report. It is a headless client-credentials mint, not
  # a browser OIDC redirect — the public OIDC-discovery 200 above is the browser-reachable half.
  pid_iid=$(aws ec2 describe-instances --filters Name=tag:Project,Values=wine-diary-test --query 'Reservations[0].Instances[0].InstanceId' --output text 2>/dev/null)
  if bash "$ROOT/platform/scripts/aws-wine-diary-prove.sh" "$pid_iid" >"$BATS_TEST_TMPDIR/prove" 2>&1; then
    echo "ok  aws-probe signs in + lists the restored bottles — $(grep -o 'on-box proof ok:.*' "$BATS_TEST_TMPDIR/prove" | head -1)"
  else
    echo "FAIL aws-probe sign-in + list restored bottles: $(grep -iE 'signin_code|MINT-FAIL|bottles=' "$BATS_TEST_TMPDIR/prove" | head -2 | tr '\n' ' ')"; cat "$BATS_TEST_TMPDIR/prove"; fail=1
  fi

  # (#5123 R5/R9) SAME BEHAVIOR: the box runs the commit Library runs, and both copies answer alike.
  # The box's RELEASE names its commit; parity-record compares every collection's answer shape on both
  # public URLs and keeps the result for the operations page — written only on a full measured answer.
  source "$ROOT/platform/scripts/lib/aws-wine-diary-ssm.sh"
  ssm_run "read the box RELEASE" 'cat /opt/wine-diary/RELEASE' > "$BATS_TEST_TMPDIR/aws-release" 2>/dev/null \
    || { echo "FAIL could not read the box RELEASE"; fail=1; }
  lib_c=$(bash "$ROOT/platform/scripts/aws-wine-diary-release.sh" | awk -F'\t' '$1=="commit"{print $2}')
  aws_c=$(awk -F'\t' '$1=="commit"{print $2}' "$BATS_TEST_TMPDIR/aws-release")
  [ -n "$lib_c" ] && [ "$lib_c" = "$aws_c" ] && echo "ok  same commit on both (${lib_c:0:12})" \
    || { echo "FAIL commits differ: Library ${lib_c:-?} vs AWS ${aws_c:-?}"; fail=1; }
  if bash "$ROOT/platform/scripts/aws-wine-diary-parity-record.sh" "$BATS_TEST_TMPDIR/aws-release" > "$BATS_TEST_TMPDIR/parity" 2>&1; then
    echo "ok  same behavior on Library and AWS (record kept for the operations page)"
  else
    echo "FAIL Library and AWS do not behave alike:"; cat "$BATS_TEST_TMPDIR/parity"; fail=1
  fi

  # (#5123 R8) LABEL PHOTOS SHOW: on the box, aws-probe signs in and every label photo it can see must
  # load. Runs ON the box so the token never leaves it (the same rule as the sign-in proof above).
  lp_b64=$(base64 < "$ROOT/platform/scripts/aws-wine-diary-label-photos.sh" | tr -d '\n')
  if ssm_run "label photos load (on the box)" "printf '%s' '$lp_b64' | base64 -d > /tmp/lp.sh && WD_TOKEN=\$(/opt/wine-diary/mint-by-name.sh aws-probe) bash /tmp/lp.sh http://127.0.0.1:3510/wine-diary-aws/" > "$BATS_TEST_TMPDIR/photos" 2>&1; then
    echo "ok  every label photo loads on AWS ($(grep -c $'\tok$' "$BATS_TEST_TMPDIR/photos") photos)"
    grep '^thumb' "$BATS_TEST_TMPDIR/photos" | sed 's/^/    /'   # measured, read in the log (run 27)
  else
    echo "FAIL label photos on AWS:"; grep -v $'\tok$' "$BATS_TEST_TMPDIR/photos" | head -20; fail=1
  fi

  # (#5123 R8, back by #5151) THE PAGE A PERSON OPENS: a real browser on the box opens the public URL,
  # signs in through the real sign-in page as aws-probe, the box-only member (#5150, Jeff 12-31: diary-test's
  # sign-in is now Jeff's own, kept only as a hash; the copied accounts are proven by the alias check below),
  # and must see bottles with photos, the banner
  # cleared, and a name saved and read back. aws-probe's password is the box's own file, read on the box.
  bs_b64=$(base64 < "$ROOT/platform/scripts/aws-wine-diary-browser-signin.mjs" | tr -d '\n')
  if ssm_run "browser sign-in (on the box)" "printf '%s' '$bs_b64' | base64 -d > /opt/wine-diary/browser/signin.mjs && cd /opt/wine-diary/browser && WD_MEMBER=aws-probe WD_MEMBER_EMAIL=aws-probe@wine-diary.test WD_MEMBER_PW=\$(sudo cat /opt/wine-diary/css/aws-probe.pw) PLAYWRIGHT_BROWSERS_PATH=/opt/wine-diary/browser/ms-playwright node signin.mjs $AWS" > "$BATS_TEST_TMPDIR/browser" 2>&1; then
    echo "ok  a real browser signs in on AWS: bottles, photos, banner cleared, name saved and read back: $(tail -1 "$BATS_TEST_TMPDIR/browser" | cut -c1-200)"
  else
    echo "FAIL browser sign-in on AWS:"; grep -vE '^[║╔╚ ]*$' "$BATS_TEST_TMPDIR/browser" | tail -40; fail=1
  fi

  # #5147 Library's users on AWS: the box's sign-in server holds every account Library's does (counted
  # as account files, never read), and none still names Library's issuer. The aws-probe proof above
  # already went through the WebID alias: its Principal is home-shaped, so without the alias it is 403.
  lib_n=$(find "${WD_CSS_DIR:-$HOME/CascadeProjects/shared-security/data/wine-diary-css}" -path '*accounts/data*' -name '*.json' 2>/dev/null | wc -l | tr -d ' ')
  box_out=$(ssm_run "count accounts on the box" "sudo find /opt/wine-diary/css/data -path '*accounts/data*' -name '*.json' | wc -l; sudo grep -rlF 'https://wine-diary-id.chorusconsulting.ai/' /opt/wine-diary/css/data | wc -l" 2>&1)
  box_n=$(printf '%s\n' "$box_out" | grep -E '^[0-9]+$' | sed -n 1p); box_lib=$(printf '%s\n' "$box_out" | grep -E '^[0-9]+$' | sed -n 2p)
  # the box adds aws-probe's own account files on top of Library's
  if [ -n "$lib_n" ] && [ "$lib_n" -gt 0 ] && [ -n "$box_n" ] && [ "$box_n" -ge "$lib_n" ] && [ "${box_lib:-1}" = 0 ]; then
    echo "ok  Library's accounts are on the box ($lib_n Library account files, $box_n on the box, 0 naming Library's issuer)"
  else
    echo "FAIL Library's accounts on the box: Library $lib_n, box ${box_n:-?}, still naming Library ${box_lib:-?}"; echo "$box_out" | tail -5; fail=1
  fi

  # #5147 the live half Silas set as the green bar: a real copied account served by the box, and a
  # sign-in through the WebID alias that saves a name and reads it back, 403 with the alias off.
  if bash "$ROOT/platform/scripts/aws-wine-diary-users-prove.sh" "$pid_iid" > "$BATS_TEST_TMPDIR/users" 2>&1; then
    grep '^users: ok' "$BATS_TEST_TMPDIR/users" | sed 's/^users: /    /'
    echo "ok  Library's users on AWS: profile served, name saved through the alias, 403 without it"
  else
    echo "FAIL Library's users on AWS:"; cat "$BATS_TEST_TMPDIR/users"; fail=1
  fi

  # (#5123 R3 live) the box STOPS ITSELF and survives: run the installed idle stop with the cap at 0 so
  # its real path fires now (a shutdown inside the box). The SSM call cannot report success from a box
  # going down, so its status is ignored; the EC2 state below is the proof.
  ssm_run "idle stop fires (cap 0)" 'sudo WD_MAX_MIN=0 bash /opt/wine-diary/idle-stop.sh run' 6 >/dev/null 2>&1 || true
  st=""; for _ in $(seq 1 36); do
    st=$(aws ec2 describe-instances --instance-ids "$iid" --query 'Reservations[0].Instances[0].State.Name' --output text 2>/dev/null)
    [ "$st" = stopped ] && break; sleep 5
  done
  [ "$st" = stopped ] && echo "ok  the idle stop stopped the box, and it still exists ($iid stopped)" \
    || { echo "FAIL after the idle stop the box is '${st:-gone}', not stopped (terminated or still up)"; fail=1; }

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
  # (Silas 17:55 gap 2) no billing leak: after the run the box exists AND is stopped.
  st=$(aws ec2 describe-instances --instance-ids "$iid" --query 'Reservations[0].Instances[0].State.Name' --output text 2>/dev/null)
  [ "$st" = stopped ] && echo "ok  box exists and is stopped after the run" || { echo "FAIL box is '${st:-gone}' after the run, want stopped"; fail=1; }
  lib1=$(curl -s -o /dev/null -m 15 -w '%{http_code}' "$LIB")
  [ "$lib1" = "200" ] && echo "ok  Library untouched (after)" || { echo "FAIL Library disturbed after teardown: $lib1"; fail=1; }

  [ "$fail" = 0 ] || { echo "SHARE-LIVE: one or more checks failed (all reported above)"; return 1; }
  echo "SHARE-LIVE OK"
}

# ---- #5200: the box's sign-in server sends the Wine Diary's reset email through SES ----
css_mail_fixture() {
  M="$ROOT/platform/scripts/aws-wine-diary-css-mail.sh"; D="$BATS_TEST_TMPDIR/css"; mkdir -p "$D/data"
  printf '{"import":["css:config/identity/email/default.json","css:config/app/main/default.json"],"@graph":[]}' > "$D/file.json"
  : > "$D/reset-email.html.ejs"
}

@test "the cloudflare tunnel no longer 404s the forgot and reset pages (members can reset on the box)" {
  CF="$ROOT/platform/terraform/wine-diary-cf/cloudflare.tf"
  run grep -nE '(forgot|reset)' "$CF"
  [ "$status" -ne 0 ] || { echo "cloudflare.tf still routes forgot/reset: $output"; return 1; }
  grep -q 'password/register/' "$CF" || { echo "the register 404 is gone too (only forgot/reset should open)"; return 1; }
}

@test "the box boots file.json when no SES sender is stored" {
  css_mail_fixture
  echo stale > "$D/data.mail-sender.json"
  run bash "$M" "$D/file.json" "$D/reset-email.html.ejs" "$D" ""
  [ "$status" -eq 0 ] || { echo "the helper failed with no SES sign-in: $output"; return 1; }
  [ "$output" = "-c @css:config/file.json" ] || { echo "no SES sign-in must boot file.json, got: $output"; return 1; }
  [ ! -e "$D/data.mail-sender.json" ] || { echo "a stale sender survived an SSM miss"; return 1; }
  # the box always passes a file: an SSM miss leaves it 0 bytes, which must boot file.json too (#5200 run 3 mutant)
  : > "$D/empty"; echo stale > "$D/data.mail-sender.json"
  run bash "$M" "$D/file.json" "$D/reset-email.html.ejs" "$D" "$D/empty"
  [ "$status" -eq 0 ] && [ "$output" = "-c @css:config/file.json" ] || { echo "a 0-byte SES file must boot file.json, got $status: $output"; return 1; }
  [ ! -e "$D/data.mail-sender.json" ] || { echo "a stale sender survived a 0-byte SSM read"; return 1; }
}

ses_paths() { # $1 share.sh, $2 variables.tf: prints the two SES parameter defaults
  sed -n 's/^SES_PARAM="\${WD_SES_PARAM:-\([^}]*\)}".*/\1/p' "$1"
  awk '/variable "ses_sender_param"/{f=1} f&&/default/{gsub(/[" ]/,"",$0); sub(/default=/,""); print; exit}' "$2"
}

@test "the box reads the same SES parameter that IAM grants it" {
  out=$(ses_paths "$SHARE" "$ROOT/platform/terraform/wine-diary/variables.tf")
  [ "$(echo "$out" | wc -l | tr -d ' ')" = 2 ] || { echo "could not find both SES parameter defaults: $out"; return 1; }
  [ "$(echo "$out" | sort -u | wc -l | tr -d ' ')" = 1 ] || { echo "share.sh and terraform name different SES parameters: $out"; return 1; }
}

@test "NEGATIVE PROOF: a share.sh naming another SES parameter is caught" {
  sed 's#/wine-diary/ses/smtp-sender#/wine-diary/ses/other#' "$SHARE" > "$BATS_TEST_TMPDIR/share.sh"
  out=$(ses_paths "$BATS_TEST_TMPDIR/share.sh" "$ROOT/platform/terraform/wine-diary/variables.tf")
  [ "$(echo "$out" | sort -u | wc -l | tr -d ' ')" = 2 ] || { echo "a drifted SES parameter was not caught: $out"; return 1; }
}

@test "NEGATIVE PROOF: with an SES sign-in stored, the box boots the mail config and its 0600 sender instead" {
  css_mail_fixture
  printf '{"user":"U","pass":"P"}' > "$D/cred"
  run bash "$M" "$D/file.json" "$D/reset-email.html.ejs" "$D" "$D/cred"
  [ "$status" -eq 0 ] || { echo "the helper failed with an SES sign-in: $output"; return 1; }
  [ "$output" = "-c $D/file-mail.json -c $D/data.mail-sender.json" ] || { echo "wrong -c args: $output"; return 1; }
  [ "$(stat -f %Lp "$D/data.mail-sender.json" 2>/dev/null || stat -c %a "$D/data.mail-sender.json")" = 600 ] || { echo "the sender is not 0600"; return 1; }
  python3 -I - "$D/file-mail.json" "$D/reset-email.html.ejs" <<'PY' || { echo "file-mail.json is not the Wine Diary mail config"; return 1; }
import json, sys
c = json.load(open(sys.argv[1]))
assert "css:config/identity/email/default.json" not in c["import"]
o = [g for g in c["@graph"] if g.get("@id") == "urn:wine-diary:reset-email"]
assert len(o) == 1 and o[0]["overrideParameters"]["templateEngine"]["template"] == sys.argv[2]
PY
}

@test "share.sh starts the box's sign-in server with the mail helper's -c args, after the gate pages are on the box" {
  SH="$ROOT/platform/scripts/aws-wine-diary-share.sh"
  grep -q 'aws-wine-diary-css-mail.sh' "$SH" || { echo "share.sh never runs the mail helper"; return 1; }
  grep -qF 'community-solid-server \${CSS_ARGS}' "$SH" || { echo "the CSS unit does not take the helper's -c args"; return 1; }
  g=$(grep -nE 'cp -R .*_vendor/shared-security/\.\" /opt/wine-diary/gate/' "$SH" | head -1 | cut -d: -f1)
  u=$(grep -n 'ExecStart=/usr/bin/env community-solid-server' "$SH" | head -1 | cut -d: -f1)
  [ -n "$g" ] && [ -n "$u" ] && [ "$g" -lt "$u" ] || { echo "the gate pages land after the CSS unit is written (gate=$g css=$u)"; return 1; }
}

@test "the box may read only the one SES sign-in parameter (no wildcard)" {
  TF="$ROOT/platform/terraform/wine-diary/main.tf"
  block=$(awk '/"instance_ses_sender_read"/,/^}/' "$TF")
  echo "$block" | grep -q 'parameter${var.ses_sender_param}' || { echo "the SES read grant does not name the one parameter"; return 1; }
  echo "$block" | grep -q 'kms:ViaService' || { echo "the SES decrypt is not limited to SSM"; return 1; }
  if echo "$block" | grep -Eq '"\*"|ssm:\*'; then echo "the SES read grant is wider than one parameter"; return 1; fi
}

@test "NEGATIVE PROOF: an SES read grant widened to a wildcard is caught" {
  TF="$ROOT/platform/terraform/wine-diary/main.tf"
  tmp="$BATS_TEST_TMPDIR/wide.tf"; awk '/"instance_ses_sender_read"/,/^}/' "$TF" | sed 's#"arn:aws:ssm:[^"]*"#"*"#' > "$tmp"
  run grep -Eq '"\*"|ssm:\*' "$tmp"
  [ "$status" -eq 0 ] || { echo "the wildcard check cannot catch a widened SES grant"; return 1; }
}

# #5200 run 2: macOS bash 3.2 mis-reads a here-document inside $( ... ) by the quotes in its comments, so a
# box step can reach the box spliced or cut (run 2: "bash: line 60: syntax error near unexpected token `('").
# Every box step must render under the bash the pipeline runs and parse clean there.
render_box_steps() { # $1 = a share.sh; prints one line per step: OK or BAD <line>
  python3 -I - "$1" <<'PY'
import re, subprocess, sys
s = open(sys.argv[1]).read()
hdr = "iid=i WD_PUBLIC_ISSUER=https://x/ WD_HOME_ISSUER=https://y/ WD_BUCKET=b WD_ACCOUNTS_KEY=k AWS_REGION=us-east-1 SES_PARAM=/p TOKEN_PARAM=/t accb64=QQ== mailb64=QQ== WD_CSS_CONFIG= sha=s countb64=QQ==\n"
for m in re.finditer(r'"\$\(cat <<EOF\n', s):
    b = m.end(); e = s.index('\nEOF\n)"', b); line = s[:m.start()].count('\n') + 1
    r = subprocess.run(["/bin/bash", "-c", hdr + 'script="$(cat <<EOF\n' + s[b:e] + '\nEOF\n)"\nprintf "%s" "$script"'], capture_output=True, text=True)
    n = subprocess.run(["/bin/bash", "-n"], input=r.stdout, capture_output=True, text=True)
    print("OK" if (r.returncode == 0 and n.returncode == 0 and r.stdout.strip()) else f"BAD {line}")
PY
}

@test "every box step in share.sh renders and parses under the pipeline's bash" {
  out=$(render_box_steps "$SHARE")
  [ -n "$out" ] || { echo "no box steps found in share.sh"; return 1; }
  echo "$out" | grep -q '^BAD' && { echo "box steps that reach the box broken: $(echo "$out" | grep '^BAD' | tr '\n' ' ')"; return 1; }
  true
}

@test "NEGATIVE PROOF: a box step with an odd apostrophe in a comment is caught" {
  tmp="$BATS_TEST_TMPDIR/share.sh"
  python3 -I - "$SHARE" "$tmp" <<'PY'
import sys
s = open(sys.argv[1]).read(); k = s.index('"$(cat <<EOF\n') + len('"$(cat <<EOF\n')
open(sys.argv[2], "w").write(s[:k] + "# the box's own note\n" + s[k:])
PY
  out=$(render_box_steps "$tmp")
  echo "$out" | grep -q '^BAD' || { echo "an apostrophe that breaks bash 3.2 was not caught: $out"; return 1; }
}
