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
# #5143: chorus-go runs this from launchd, whose PATH lacks /usr/local/bin, where `aws` lives. Without
# it every aws call failed, box_id came back empty, and the ops page Start silently did nothing.
export PATH="$PATH:/usr/local/bin:/opt/homebrew/bin"
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}" AWS_REGION="${AWS_REGION:-us-east-1}"
TOKEN_PARAM="${WD_TUNNEL_PARAM:-/wine-diary-test-tunnel-token}"
SES_PARAM="${WD_SES_PARAM:-/wine-diary/ses/smtp-sender}"   # #5200: the SES sign-in the reset email is sent with (jeff-ses-sender.sh)

# The diary is served under the public path https://chorusconsulting.ai/wine-diary-aws/, so its OIDC
# issuer and CSP are configured for THAT PATH (not a bare host): the page loads from the path, the
# sign-in round-trip stays under the same path prefix, and the CSP connect-src allows it.
export WD_PUBLIC_BASE="https://chorusconsulting.ai/wine-diary-aws/"
export WD_PUBLIC_ISSUER="https://chorusconsulting.ai/wine-diary-aws/id/"
# #5147 (Jeff 12-21 "users then data", "a"): the box runs its own sign-in server, loaded with
# LIBRARY's accounts on every start. Library's issuer is the home of every WebID; the box maps its own
# WebIDs to it (CHORUS_WEBID_ALIAS, read by chorus-oidc) so each person is the same person on both.
export WD_HOME_ISSUER="${WD_HOME_ISSUER:-https://wine-diary-id.chorusconsulting.ai/}"
WD_CSS_DIR="${WD_CSS_DIR:-$HOME/CascadeProjects/shared-security/data/wine-diary-css}"
WD_BUCKET="${WD_BUCKET:-wine-diary-test-backups}"
WD_ACCOUNTS_KEY="${WD_ACCOUNTS_KEY:-data/wine-diary-css.tgz}"
# #5154: where the Start sends Library's newest nightly backup (the same keys upload-inputs uses)
WD_BACKUP_DIR="${WD_BACKUP_DIR:-/Users/wine-diary/backups}"
WD_DUMP_KEY="${WD_DUMP_KEY:-data/latest.trig}"
WD_PHOTOS_KEY="${WD_PHOTOS_KEY:-data/photos.tgz}"
export WD_PUBLIC_CSP="default-src 'self'; script-src 'self' 'sha256-NkSN/d2KtN3a/SEnPcIqIblJGPaqA10HmE8O+bR4R5k='; style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; font-src https://fonts.gstatic.com; img-src 'self' blob: data:; connect-src 'self' https://chorusconsulting.ai/wine-diary-aws/id/; object-src 'none'; base-uri 'none'; frame-ancestors 'none'"

note(){ echo "share: $*"; }
# #5143 AC2: the ops page reads `status` while it waits, so no AWS call may hang. Every call here is
# bounded: 5 s to connect, 20 s per read, at most 2 tries. The options go last so stand-ins keyed on
# the service and verb still match.
export AWS_MAX_ATTEMPTS="${AWS_MAX_ATTEMPTS:-2}"
aws(){ command aws "$@" --cli-connect-timeout 5 --cli-read-timeout 20; }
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
  # #5154 review: `aws ssm wait` gives up after ~100 s and read a longer step as failed while it still
  # ran; poll to a final status instead (up to WD_SSM_POLLS x 5 s, default 10 minutes)
  local i=0; st=Pending
  while [ "$i" -lt "${WD_SSM_POLLS:-120}" ]; do
    st=$(aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query Status --output text 2>/dev/null)
    case "$st" in Success|Failed|Cancelled|TimedOut) break ;; esac
    sleep 5; i=$((i+1))
  done
  [ "$st" = Success ] || { echo "share: FAILED ($desc) status=$st"; \
    aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query StandardErrorContent --output text 2>/dev/null | sed 's/^/  box: /'; exit 1; }
}

# Run a script ON the box and print its stdout (base64-wrapped like ssm_checked). Empty on failure.
ssm_out(){ local iid="$1" script="$2" b64 cid
  b64=$(printf '%s' "$script" | base64 | tr -d '\n')
  cid=$(aws ssm send-command --instance-ids "$iid" --document-name AWS-RunShellScript \
    --parameters "commands=[\"echo $b64 | base64 -d | sudo bash\"]" --query 'Command.CommandId' --output text 2>/dev/null) || return 1
  aws ssm wait command-executed --command-id "$cid" --instance-id "$iid" 2>/dev/null || true
  aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query StandardOutputContent --output text 2>/dev/null
}

# #5149 AC2 — where the operations page reads what the box runs after a Start: the go store of the
# account running this (jeffbridwell; 0700, so no role can write it), found as parity-record finds it.
go_store(){ local user home
  [ -n "${WD_GO_STORE:-}" ] && { echo "$WD_GO_STORE"; return 0; }   # tests only: never the real store
  user="$(/usr/bin/id -un)"
  home="$(/usr/bin/dscl . -read "/Users/$user" NFSHomeDirectory 2>/dev/null | sed 's/^NFSHomeDirectory: *//')"
  [ -n "$home" ] && echo "$home/.chorus/go"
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

# Teardown's notes start "share: teardown:" so the ops page can tell them from the failure that caused
# the teardown (#5143: a failed Start reported "box stopped" as its reason). Returns 1 when the stop is
# not confirmed, so `down` never reads as finished for a box that is still up.
tnote(){ echo "share: teardown: $*"; }
tfail(){ echo "share: teardown: FAILED: $*"; }   # the ops page keys on this marker, not the wording
teardown(){
  # `up` passes the box it started, so its teardown never depends on a second AWS lookup
  local iid="${1:-}"
  if [ -z "$iid" ]; then iid=$(box_id) || { tfail "AWS could not say which box is up"; return 1; }; fi
  [ -n "$iid" ] && [ "$iid" != None ] || { tnote "no box"; return 0; }
  tnote "stopping tunnel on the box, then the box"
  ssm_box "$iid" "sudo systemctl stop cloudflared 2>/dev/null || pkill -f 'cloudflared tunnel' || true" >/dev/null 2>&1 || true
  aws ec2 stop-instances --instance-ids "$iid" >/dev/null 2>&1 || { tfail "box $iid: stop refused"; return 1; }
  tnote "box $iid stopping"
  # #5143: wait until it IS stopped. A start right after a stop (the bake, then the live start) hit a
  # box still "stopping": start-instances refused, and the box never came up (cicd run 2, 12-21).
  aws ec2 wait instance-stopped --instance-ids "$iid" >/dev/null 2>&1 || { tfail "box $iid: stop not confirmed"; return 1; }
  tnote "box $iid stopped"
}

case "${1:-}" in
  up)
    iid=$(box_id); [ -n "$iid" ] && [ "$iid" != None ] || { echo "no wine-diary-test box found"; exit 1; }
    HERE="$(cd "$(dirname "$0")" && pwd)"
    # #5149 AC2: Library's release and its build key need no box, so a Start that cannot know them fails
    # before the box starts (and costs nothing)
    want="$(bash "$HERE/aws-wine-diary-release.sh" | awk -F'\t' '$1=="commit"{print $2}')"
    [ -n "$want" ] || { echo "share: Library's running release could not be read, so the box's version cannot be checked"; exit 1; }
    sha="$(bash "$HERE/aws-wine-diary-image.sh" hash 2>/dev/null)" && [ -n "$sha" ] || { echo "share: the image key for Library's release could not be computed"; exit 1; }
    # #5147: LIBRARY's accounts go to the box on every start (Library is the source; no wipe is skipped).
    # The pipeline account owns Library's sign-in store: pack it at 0600, send it to a private, encrypted
    # key, delete the local copy. In the background while the box boots, so it adds nothing to the start.
    acct=$(mktemp -t wd-accounts) || exit 1
    ( bash "$(dirname "$0")/aws-wine-diary-accounts.sh" pack "$WD_CSS_DIR" "$acct" >/dev/null \
        && aws s3 cp "$acct" "s3://$WD_BUCKET/$WD_ACCOUNTS_KEY" --sse AES256 --only-show-errors >/dev/null 2>&1; rc=$?
      rm -f "$acct"; exit $rc ) &
    acct_pid=$!
    # #5154 AC1 (Jeff 12-21 "wd run exactly same on library and aws down to users"; 12-22 15:30 "AWS
    # mirrors Library"): Library's newest nightly backup (the store dump and its photos) goes to the box
    # at EVERY Start, counted here so the box's copy can be measured equal. A backup already in the
    # bucket (same night, tagged) is not sent again. Picked and counted before the box starts (costs nothing).
    dtrig="$(ls -1t "$WD_BACKUP_DIR"/wine-diary_*.trig 2>/dev/null | head -1)"
    [ -n "$dtrig" ] || { echo "share: no Library backup in $WD_BACKUP_DIR, so the box cannot be given Library's data"; exit 1; }
    dts="$(basename "$dtrig" .trig | sed 's/^wine-diary_//')"
    dbytes="$WD_BACKUP_DIR/wine-diary-bytes_${dts}.tar.gz"
    [ -s "$dbytes" ] || { echo "share: Library's backup $dts has no photos archive beside it"; exit 1; }
    # a pair still being written by the nightly is not taken: both files unchanged for 2 minutes
    for f in "$dtrig" "$dbytes"; do
      [ $(( $(date +%s) - $(stat -f %m "$f") )) -ge 120 ] || { echo "share: Library's backup $dts is still being written; start again in two minutes"; exit 1; }
    done
    libcount="$(bash "$HERE/aws-wine-diary-data-count.sh" count "$dtrig" "$dbytes")" \
      || { echo "share: Library's backup of $dts could not be counted"; exit 1; }
    note "Library's backup $dts: $libcount"
    # already in the bucket = tagged with this night AND the same size as the local file
    sent(){ [ "$(aws s3api head-object --bucket "$WD_BUCKET" --key "$1" --query '[Metadata.backup,ContentLength]' --output text 2>/dev/null)" = "$dts	$(stat -f %z "$2")" ]; }
    data_log=$(mktemp)
    ( { sent "$WD_DUMP_KEY" "$dtrig" || aws s3 cp "$dtrig" "s3://$WD_BUCKET/$WD_DUMP_KEY" --metadata "backup=$dts" --only-show-errors; } \
      && { sent "$WD_PHOTOS_KEY" "$dbytes" || aws s3 cp "$dbytes" "s3://$WD_BUCKET/$WD_PHOTOS_KEY" --metadata "backup=$dts" --only-show-errors; } ) >"$data_log" 2>&1 &
    data_pid=$!
    aws ec2 start-instances --instance-ids "$iid" >/dev/null 2>&1 || { echo "box start failed"; exit 1; }
    # the box is now RUNNING: tear it down on ANY failure exit (a bare `exit 1` used to leave it up —
    # Wren's catch). Cleared on success below, so a good `up` leaves the box up for Jeff.
    trap 'trap "" INT TERM; teardown "$iid"' EXIT   # a second signal must not cut the failure stop short
    trap 'exit 1' INT TERM   # #5143: INT/TERM exit, and EXIT tears down once (not twice)
    aws ec2 wait instance-running --instance-ids "$iid" 2>/dev/null || true
    ssm_wait_online "$iid" || { echo "share: SSM agent never came Online on $iid"; exit 1; }
    # #5143: the idle stop waits while this start runs (a box used before has its timer enabled at boot)
    ssm_box "$iid" "sudo touch /run/wine-diary-deploying" >/dev/null 2>&1 || true
    # #5149 AC2 (Jeff 12-21 "why would a start not always take the latest version?"): the box runs the
    # release Library runs. When it runs another, install Library's: the binary the build machine made
    # for it (never compiled here) and the page and RELEASE from the source uploaded for it. No ready
    # binary means the Start FAILS, naming the release; it never serves an old copy as current.
    # the box's build key, not only its commit: a chorus-oidc change keeps Library's commit and moves the key
    have="$(ssm_out "$iid" "cat /opt/wine-diary/IMAGE_KEY 2>/dev/null" | tr -d '[:space:]')"
    if [ "$have" = "$sha" ]; then
      note "box already runs Library's release ${want:0:12}"
    else
      h12="${have:0:12}"; note "box runs build ${h12:-unknown}, Library's release ${want:0:12} is build ${sha:0:12}: installing Library's release"
      binkey="bin/wine-diary-api-$sha"
      herr=$(mktemp)
      if ! aws s3api head-object --bucket "$WD_BUCKET" --key "$binkey" >/dev/null 2>"$herr"; then
        grep -qE 'Not Found|404' "$herr" \
          && { rm -f "$herr"; echo "share: the build for Library's release ${want:0:12} is not ready ($binkey); the box was not started on an old copy"; exit 1; }
        echo "share: S3 could not be asked whether the build for ${want:0:12} is ready: $(head -c 200 "$herr")"; rm -f "$herr"; exit 1
      fi
      rm -f "$herr"
      ssm_checked "$iid" "install Library's release ${want:0:12}" "$(cat <<EOF
set -e
t=\$(mktemp -d); trap 'rm -rf "\$t"' EXIT
aws s3 cp s3://${WD_BUCKET}/src/wine-diary-src.tgz "\$t/src.tgz" --region ${AWS_REGION} --only-show-errors
mkdir "\$t/s"; tar xzf "\$t/src.tgz" -C "\$t/s" ./RELEASE ./web/dist
got=\$(awk -F'\t' '\$1=="commit"{print \$2}' "\$t/s/RELEASE")
[ "\$got" = '${want}' ] || { echo "the uploaded source is for \$got, not Library's ${want}" >&2; exit 1; }
aws s3 cp s3://${WD_BUCKET}/${binkey} "\$t/wine-diary-api" --region ${AWS_REGION} --only-show-errors
install -m 0755 "\$t/wine-diary-api" /opt/wine-diary/wine-diary-api
rm -rf /opt/wine-diary/web/dist; cp -R "\$t/s/web/dist" /opt/wine-diary/web/dist
cp "\$t/s/RELEASE" /opt/wine-diary/RELEASE
printf '%s' '${sha}' > /opt/wine-diary/IMAGE_KEY
EOF
)"
    fi
    # #5154 AC1: replace the box's diary data with Library's backup (never added on top: a bottle deleted
    # on Library must leave the box too), then count the box's own store and photos and FAIL the Start
    # when they differ from Library's. The diary is stopped meanwhile: its embedded store is single-writer.
    wait "$data_pid" || { echo "share: Library's backup could not be sent to the box's bucket: $(head -c 300 "$data_log")"; rm -f "$data_log"; exit 1; }
    rm -f "$data_log"
    countb64=$(base64 < "$HERE/aws-wine-diary-data-count.sh" | tr -d '\n')
    [ -n "$countb64" ] || { echo "share: the data count script could not be read"; exit 1; }
    ssm_checked "$iid" "load Library's backup $dts and measure it equal (#5154)" "$(cat <<EOF
set -e
D=/opt/wine-diary/data; api=/opt/wine-diary/wine-diary-api
echo ${countb64} | base64 -d > /opt/wine-diary/data-count.sh
test -f /opt/wine-diary/aws-probe-grant.trig || { echo "the box has no aws-probe grant to reload" >&2; exit 1; }
# #5154 review: build the new copy BESIDE the live one and swap only when it is measured equal; a load
# or count that fails leaves the box serving its old data, never an empty or half-loaded diary
t=\$(mktemp -d); trap 'rm -rf "\$t" "\$D/store.new" "\$D/bytes.new"; systemctl start wine-diary-api' EXIT
aws s3 cp s3://${WD_BUCKET}/${WD_DUMP_KEY} "\$t/dump.trig" --region ${AWS_REGION} --only-show-errors
aws s3 cp s3://${WD_BUCKET}/${WD_PHOTOS_KEY} "\$t/photos.tgz" --region ${AWS_REGION} --only-show-errors
rm -rf "\$D/store.new" "\$D/bytes.new"; mkdir -p "\$D/store.new" "\$D/bytes.new"
# The Library archive is made on a Mac: its extra file details (xattr headers, hidden copies) mean
# nothing here, and one warning per photo filled the whole error report (#5154 runs 1 and 2)
tar --warning=no-unknown-keyword --exclude='._*' -xzf "\$t/photos.tgz" -C "\$D/bytes.new" || { echo "the photos archive did not unpack" >&2; exit 1; }
WINE_DIARY_STORE_KIND=embedded WINE_DIARY_STORE_PATH="\$D/store.new" "\$api" load "\$t/dump.trig" >/dev/null || { echo "the diary could not load the Library dump" >&2; exit 1; }
WINE_DIARY_STORE_KIND=embedded WINE_DIARY_STORE_PATH="\$D/store.new" "\$api" load /opt/wine-diary/aws-probe-grant.trig >/dev/null || { echo "the diary could not reload the aws-probe grant" >&2; exit 1; }
WINE_DIARY_STORE_KIND=embedded WINE_DIARY_STORE_PATH="\$D/store.new" "\$api" dump "\$t/after.trig" >/dev/null || { echo "the diary could not dump the loaded store to count it" >&2; exit 1; }
box=\$(bash /opt/wine-diary/data-count.sh count "\$t/after.trig" "\$D/bytes.new")
bash /opt/wine-diary/data-count.sh compare '${libcount}' "\$box" >&2
# measured equal: swap (the diary pauses only for the swap; its store is single-writer)
systemctl stop wine-diary-api
rm -rf "\$D/store" "\$D/bytes"; mv "\$D/store.new" "\$D/store"; mv "\$D/bytes.new" "\$D/bytes"
EOF
)"
    note "the box holds Library's backup $dts, measured equal ($libcount)"
    # #5143: install THIS idle stop on the box at every start. `up` boots the image and never ran
    # box-deploy, so a fix to the idle stop never reached the box.
    idleb64=$(base64 < "$(dirname "$0")/aws-wine-diary-idle-stop.sh" | tr -d '\n')
    [ -n "$idleb64" ] || { echo "share: the idle stop script could not be read"; exit 1; }
    # ssm_checked exits the script (and the EXIT trap stops the box) when the install fails
    ssm_checked "$iid" "install idle stop" "printf '%s' '$idleb64' | base64 -d | sudo tee /opt/wine-diary/idle-stop.sh >/dev/null && sudo bash /opt/wine-diary/idle-stop.sh install && systemctl is-enabled wine-diary-idle-stop.timer"
    # Every on-box step below is a PLAIN script passed to ssm_checked, which base64-wraps it — so
    # quotes/newlines never reach the SSM JSON (the diary step's raw `"$(...)"` was Jeff's dispatch break).
    cspb64=$(printf '%s' "$WD_PUBLIC_CSP" | base64 | tr -d '\n')
    # one-line node reverse-proxy (deployed in step 3b): listen :13611, forward to the sign-in gate :13612
    # (#5153; the gate reaches CSS on its socket), and set
    # the PUBLIC X-Forwarded-Host/Proto so CSS rebuilds its baseUrl (not the hidden host cloudflared sends).
    shimjs='const http=require("http");const T=13612;http.createServer((rq,rs)=>{const h=Object.assign({},rq.headers);h["x-forwarded-host"]="chorusconsulting.ai";h["x-forwarded-proto"]="https";const up=http.request({host:"127.0.0.1",port:T,method:rq.method,path:rq.url,headers:h},(r)=>{rs.writeHead(r.statusCode,r.headers);r.pipe(rs);});up.on("error",()=>{rs.writeHead(502);rs.end("shim-upstream-error");});rq.pipe(up);}).listen(13611,"127.0.0.1");'
    shimb64=$(printf '%s' "$shimjs" | base64 | tr -d '\n')
    # (1) diary (:3510): path-aware CSP + the PUBLIC issuer env. The CSP carries single quotes, so it is
    # base64-decoded ON the box; the whole script is base64'd by ssm_checked, so nothing breaks JSON.
    ssm_checked "$iid" "diary CSP/issuer/public-base env + restart" "$(cat <<EOF
sed -i '/^WINE_DIARY_HTTP_CSP=/d;/^WINE_DIARY_IDENTITY_ISSUER=/d;/^WINE_DIARY_SERVER_PUBLIC_BASE=/d;/^CHORUS_WEBID_ALIAS=/d' /opt/wine-diary/diary.env 2>/dev/null || true
{ printf 'WINE_DIARY_HTTP_CSP=%s\n' "\$(echo ${cspb64} | base64 -d)"; printf 'WINE_DIARY_IDENTITY_ISSUER=%s\n' '${WD_PUBLIC_ISSUER}'; printf 'WINE_DIARY_SERVER_PUBLIC_BASE=%s\n' '${WD_PUBLIC_BASE}'; printf 'CHORUS_WEBID_ALIAS=%s %s\n' '${WD_PUBLIC_ISSUER}' '${WD_HOME_ISSUER}'; } | tee -a /opt/wine-diary/diary.env >/dev/null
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
    wait "$acct_pid" || { echo "share: could not pack Library's accounts or send them to the box's bucket"; exit 1; }
    accb64=$(base64 < "$(dirname "$0")/aws-wine-diary-accounts.sh" | tr -d '\n')
    mailb64=$(base64 < "$(dirname "$0")/aws-wine-diary-css-mail.sh" | tr -d '\n')
    ssm_checked "$iid" "re-base wine-diary-css + load Library's accounts (idempotent re-base)" "$(cat <<EOF
set -e
U=/etc/systemd/system/wine-diary-css.service
if grep -q -- '-b ${WD_PUBLIC_ISSUER}' "\$U"; then
  echo 'css already on the public base'
else
  rm -rf /opt/wine-diary/css/data; mkdir -p /opt/wine-diary/css/data
fi
# #5200: the Wine Diary sign-in pages and reset email (shared-security, shipped in the source upload)
# land on the box BEFORE the sign-in server's unit is written, so its mail config can name the template.
t=\$(mktemp -d); ses=""; trap 'rm -rf "\$t"; [ -z "\$ses" ] || rm -f "\$ses"' EXIT   # the temp source and the SES sign-in never outlive this step
aws s3 cp s3://${WD_BUCKET}/src/wine-diary-src.tgz "\$t/src.tgz" --region ${AWS_REGION} --only-show-errors
mkdir "\$t/s"; tar xzf "\$t/src.tgz" -C "\$t/s" ./_vendor/shared-security 2>"\$t/tar.err" || { grep -v LIBARCHIVE "\$t/tar.err" >&2; echo "could not unpack the sign-in gate from the uploaded source" >&2; exit 1; }   # Library tar xattr warnings are dropped, real errors kept
for f in bin/gate.js pages/login.html pages/forgot.html pages/reset.html pages/reset-email.html.ejs; do test -f "\$t/s/_vendor/shared-security/\$f" || { echo "the uploaded source has no sign-in gate \$f" >&2; exit 1; }; done
rm -rf /opt/wine-diary/gate; mkdir -p /opt/wine-diary/gate; cp -R "\$t/s/_vendor/shared-security/." /opt/wine-diary/gate/
# #5200: the reset email goes through Amazon SES when its sign-in is stored in SSM (the box role may read
# only that parameter); with none stored the box boots file.json exactly as before (no sender).
echo ${mailb64} | base64 -d > /opt/wine-diary/css-mail.sh
ses=\$(umask 077; mktemp /root/wd-ses.XXXXXX)
# only a parameter that is not there means no email; any other failure (access, network) stops the start loudly
if ! aws ssm get-parameter --region ${AWS_REGION} --name ${SES_PARAM} --with-decryption --query Parameter.Value --output text > "\$ses" 2>"\$t/ssm.err"; then
  grep -q ParameterNotFound "\$t/ssm.err" || { echo "could not read the SES sign-in ${SES_PARAM}:" >&2; cat "\$t/ssm.err" >&2; exit 1; }
  : > "\$ses"
fi
# the sign-in server file.json, found from the installed server itself (bin/server.js -> ../config/file.json).
# the sudo secure_path omits /usr/local/bin on AL2023, where npm -g put the server (Abby 14:58)
PATH="\$PATH:/usr/local/bin"
cssbin=\$(readlink -f "\$(command -v community-solid-server)") || { echo "the box has no community-solid-server on PATH" >&2; exit 1; }
cssbase="\$(dirname "\$(dirname "\$cssbin")")/config/file.json"
[ -f "\$cssbase" ] || { echo "no CSS file.json at \$cssbase (from \$cssbin)" >&2; exit 1; }
CSS_ARGS=\$(bash /opt/wine-diary/css-mail.sh "\$cssbase" /opt/wine-diary/gate/pages/reset-email.html.ejs /opt/wine-diary/css "\$ses") || { echo "the mail config could not be built (see the line above)" >&2; exit 1; }
[ -n "\$CSS_ARGS" ] || { echo "the mail config helper printed no -c arguments" >&2; exit 1; }
rm -f "\$ses"
if [ -n "${WD_CSS_CONFIG:-}" ]; then CSS_ARGS="-c ${WD_CSS_CONFIG:-}"; fi   # a caller's own config still wins
echo "css config: \$CSS_ARGS"
# #5153 AC3: CSS listens on a Unix socket, reachable only through the sign-in gate (as on Library,
# shared-security bin/start.sh); the gate owns :13612, where the shim forwards. Written whole, every Start.
cat > "\$U" <<UNIT
[Unit]
Description=wine-diary-css
After=network-online.target
[Service]
ExecStartPre=-/bin/rm -f /opt/wine-diary/css/css.sock
ExecStart=/usr/bin/env community-solid-server \${CSS_ARGS} -f /opt/wine-diary/css/data --socket /opt/wine-diary/css/css.sock -b ${WD_PUBLIC_ISSUER} --seedConfig /opt/wine-diary/css/seed-678a.json
Restart=on-failure
WorkingDirectory=/opt/wine-diary
[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
# #5147: replace the store with Library's accounts, Library's issuer rewritten to the box's (the file
# backend stores absolute IRIs, #3669); CSS's --seedConfig adds the box-only aws-probe back on start.
echo ${accb64} | base64 -d > /opt/wine-diary/accounts.sh
acc=\$(umask 077; mktemp /root/wd-accounts.XXXXXX)
trap 'rm -f "\$acc"; systemctl start wine-diary-css' EXIT
systemctl stop wine-diary-css
aws s3 cp s3://${WD_BUCKET}/${WD_ACCOUNTS_KEY} "\$acc" --region ${AWS_REGION} --only-show-errors
bash /opt/wine-diary/accounts.sh load "\$acc" /opt/wine-diary/css/data '${WD_HOME_ISSUER}' '${WD_PUBLIC_ISSUER}'
bash /opt/wine-diary/accounts.sh boxpw /opt/wine-diary/css/data diary-test /wine-diary/diary-test/password-hash || echo "accounts: WARN diary-test has no sign-in on this start (SSM hash unreadable); the diary itself still starts (#5150)" >&2
EOF
)"
    # (3a) #5153 AC3 (Jeff 12-22 09:41 "still have css interactions in sign-in"): the SIGN-IN GATE Library
    # runs in front of its sign-in server (shared-security bin/gate.js + pages, committed at shared-security
    # HEAD and shipped in the source upload-inputs made), so the box shows the Wine Diary's own sign-in
    # pages, not the sign-in server's stock ones. It listens on :13612, where the shim forwards, and reaches
    # CSS only through its socket. GATE_PREFIX: the worker forwards /wine-diary-aws/* verbatim (worker.js),
    # so the gate sees /wine-diary-aws/id/... and strips that before matching its routes.
    ssm_checked "$iid" "deploy + start wine-diary-gate on :13612 (the Wine Diary's sign-in pages)" "$(cat <<EOF
set -e
# the gate files were put on the box before the sign-in server started (#5200, step 3)
for f in bin/gate.js pages/login.html; do test -f "/opt/wine-diary/gate/\$f" || { echo "the box has no sign-in gate \$f"; exit 1; }; done
cat > /etc/systemd/system/wine-diary-gate.service <<UNIT
[Unit]
Description=wine-diary-gate
After=network-online.target wine-diary-css.service
[Service]
Environment=GATE_PORT=13612
Environment=GATE_HOST=127.0.0.1
Environment=GATE_PREFIX=/wine-diary-aws/id
Environment=GATE_CSS_SOCKET=/opt/wine-diary/css/css.sock
Environment=GATE_CSS_DATA=/opt/wine-diary/css/data
Environment=GATE_LEDGER=/opt/wine-diary/css/invite-ledger.json
Environment=GATE_NEXT_ORIGIN=https://chorusconsulting.ai
Environment=GATE_DIARY_URL=https://chorusconsulting.ai/wine-diary-aws/
Environment=GATE_DIARY_CHECK_URL=http://127.0.0.1:3510/wine-diary-aws/wine-diary-access/invite-codes/check
ExecStart=/usr/bin/env node /opt/wine-diary/gate/bin/gate.js
Restart=always
[Install]
WantedBy=multi-user.target
UNIT
systemctl daemon-reload
systemctl enable wine-diary-gate >/dev/null 2>&1 || true
systemctl restart wine-diary-gate
EOF
)"
    # (3b) the SHIM on :13611 → the gate :13612, injecting the PUBLIC X-Forwarded-Host/Proto. This is the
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
    # (4b) #5153 AC3: the sign-in page a browser gets is the Wine Diary's own (through shim -> gate), never
    # the sign-in server's stock "Log in" page. NEGATIVE PROOF: a box without the gate fails here.
    ssm_checked "$iid" "the sign-in page is the Wine Diary's own (shim -> gate -> CSS)" "$(cat <<EOF
p=\$(curl -s -m 10 -H 'Accept: text/html' http://127.0.0.1:13611/wine-diary-aws/id/.account/login/password/)
printf '%s' "\$p" | grep -q 'Sign in to the Wine Diary' && exit 0
echo "the sign-in page is not the Wine Diary's: \$(printf '%s' "\$p" | grep -o '<title>[^<]*</title>' | head -1)" >&2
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
    # #5149 AC2: what the box runs now, for the operations page ("same as Library" or the difference)
    gs="$(go_store)" && [ -n "$gs" ] && mkdir -p "$gs/ops" && chmod 700 "$gs" "$gs/ops" \
      && printf '{"commit":"%s","key":"%s","at":%s}\n' "$want" "$sha" "$(date +%s)" > "$gs/ops/wine-diary-aws-release.json" \
      && chmod 600 "$gs/ops/wine-diary-aws-release.json" \
      || note "WARNING: could not record the box's release for the operations page"
    ssm_box "$iid" "sudo rm -f /run/wine-diary-deploying" >/dev/null 2>&1 || true
    trap - EXIT   # success — leave the box UP for Jeff (teardown no longer fires on exit)
    note "public URL: $WD_PUBLIC_BASE (box $iid up; diary :3510 + CSS :13611; cloudflared tunnel from SSM token; the worker route serves the path)"
    ;;
  serve)
    # One-command LIVE bring-up for a human to SEE the diary (Jeff, 2026-12-18). Chains the proven steps:
    # resolve (build-once; AUTO-BAKES on a cache miss) -> upload source+data -> start the box -> box-deploy
    # FULL (install the cached binary + data + seed, NO compile) -> `up` (re-base to the public path +
    # tunnel) -> print the sign-in URL and the member password ON THIS TERMINAL ONLY.
    # INTERACTIVE ONLY, never a pipeline step: it prints a password, so run it from a human shell (as
    # jeffbridwell) in a terminal that is not captured — never where a log or the spine records stdout.
    HERE2="$(cd "$(dirname "$0")" && pwd)"
    member="${2:-aws-probe}"
    bash "$HERE2/aws-wine-diary-image.sh" resolve >&2 || { echo "serve: resolve/bake failed"; exit 1; }
    bash "$HERE2/aws-wine-diary-upload-inputs.sh" >&2 || { echo "serve: upload-inputs failed"; exit 1; }
    iid=$(box_id); [ -n "$iid" ] && [ "$iid" != None ] || { echo "serve: no wine-diary-test box"; exit 1; }
    aws ec2 start-instances --instance-ids "$iid" >/dev/null 2>&1 || true
    aws ec2 wait instance-running --instance-ids "$iid" 2>/dev/null || true
    ssm_wait_online "$iid" || { echo "serve: SSM agent never came Online on $iid"; exit 1; }
    WD_SRC_KEY="${WD_SRC_KEY:-src/wine-diary-src.tgz}" WD_DUMP_KEY="${WD_DUMP_KEY:-data/latest.trig}" WD_PHOTOS_KEY="${WD_PHOTOS_KEY:-data/photos.tgz}" \
      bash "$HERE2/aws-wine-diary-box-deploy.sh" "$iid" >&2 || { echo "serve: box-deploy (install cached binary + data) failed"; exit 1; }
    "$0" up >&2 || { echo "serve: public bring-up (up) failed"; exit 1; }
    # member password, SCREEN-ONLY: read the seeded .pw from the box via SSM (CSS_DIR matches
    # wine-diary-box-mint-by-name.sh; it lives outside css/data, so the re-base wipe never removes it).
    # Never written to a file here, never echoed to a log.
    cid=$(aws ssm send-command --instance-ids "$iid" --document-name AWS-RunShellScript \
      --comment "serve read member pw" \
      --parameters commands="cat /opt/wine-diary/css/${member}.pw" \
      --query Command.CommandId --output text 2>/dev/null) || { echo "serve: pw read dispatch failed"; exit 1; }
    aws ssm wait command-executed --command-id "$cid" --instance-id "$iid" 2>/dev/null || true
    pw=$(aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query StandardOutputContent --output text 2>/dev/null)
    [ -n "$pw" ] && [ "$pw" != None ] || { echo "serve: no password for member '${member}' at /opt/wine-diary/css/${member}.pw"; exit 1; }
    printf '\n=== WINE DIARY is live — sign in (ON YOUR SCREEN ONLY; nothing is logged) ===\n'
    printf 'URL:      %s\n' "$WD_PUBLIC_BASE"
    printf 'Member:   %s\n' "$member"
    printf 'Password: %s\n' "$pw"
    printf '===========================================================================\n'
    ;;
  down) teardown || exit 1 ;;
  # #5123 R5 — read-only: the box's EC2 state (running, stopped, stopping, pending…), "none" when no box
  # exists. Exit 1 and "unknown" when AWS cannot be asked, so the operations page never guesses.
  status)
    # #5143: a failed aws call (no binary, no credentials, no network) is "unknown", never "none":
    # "none" reads as stopped on the page, which is how a broken Start looked like a stopped box.
    iid=$(box_id) || { echo unknown; exit 1; }
    [ -n "$iid" ] && [ "$iid" != None ] || { echo none; exit 0; }
    st=$(aws ec2 describe-instances --instance-ids "$iid" --query 'Reservations[0].Instances[0].State.Name' --output text 2>/dev/null)
    [ -n "$st" ] && [ "$st" != None ] || { echo unknown; exit 1; }
    echo "$st"
    ;;
  # #5143 AC2 — read-only: what the cost estimate needs, `<instance type>\t<launch unix secs>`. The
  # price itself is applied by the ops page from list prices (an estimate, never billing). Exit 1 and
  # nothing printed when AWS cannot be asked.
  cost)
    iid=$(box_id) || exit 1
    [ -n "$iid" ] && [ "$iid" != None ] || exit 1
    out=$(aws ec2 describe-instances --instance-ids "$iid" --query 'Reservations[0].Instances[0].[InstanceType,LaunchTime]' --output text 2>/dev/null) || exit 1
    typ=$(printf '%s' "$out" | awk '{print $1}'); at=$(printf '%s' "$out" | awk '{print $2}')
    secs=$(python3 -c 'import sys,datetime;print(int(datetime.datetime.fromisoformat(sys.argv[1].replace("Z","+00:00")).timestamp()))' "$at" 2>/dev/null) || exit 1
    printf '%s\t%s\n' "$typ" "$secs"
    ;;
  *) echo "usage: $0 <up|down|serve [member]|status|cost>"; exit 2 ;;
esac
