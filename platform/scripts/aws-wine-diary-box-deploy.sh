#!/usr/bin/env bash
# aws-wine-diary-box-deploy.sh <instance-id> (#5115 AC2) — build + deploy the diary ON the box, via
# SSM (no SSH), as jeffbridwell/AWS_PROFILE=wine-diary-test. BQ 16:00/16:36: AL2023 ARM64, 2GB swap,
# cargo build --release -j1 (oxigraph C++ RocksDB), vendor chorus-oidc, cache the built binary on S3
# so re-runs skip compiling; run config is BQ's exact live values (embedded store, API :3510, CSS on
# :3011 = the identity issuer; :3001 on Library is a different app). Idempotent per source hash.
set -uo pipefail
iid="${1:?usage: box-deploy.sh <instance-id>}"
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}" AWS_REGION="${AWS_REGION:-us-east-1}"
BUCKET="${WD_BUCKET:-wine-diary-test-backups}"
D=/opt/wine-diary/data
note(){ echo "box-deploy: $*"; }

# Run a shell command on the box via SSM; wait; print its stdout; non-zero unless Status=Success.
ssm_run(){ # <description> <shell-command>
  local desc="$1" cmd="$2" params cid st
  params=$(python3 -c 'import json,sys; print(json.dumps({"commands":[sys.argv[1]]}))' "$cmd")
  cid=$(aws ssm send-command --instance-ids "$iid" --document-name AWS-RunShellScript \
        --timeout-seconds 3600 --comment "$desc" --parameters "$params" \
        --query 'Command.CommandId' --output text) || return 1
  # poll up to ~40 min for a terminal status — the oxigraph/RocksDB cargo build on t4g.small -j1 runs
  # far longer than the CLI's command-executed waiter (~100s), which read a still-running build as InProgress.
  st="Pending"
  for _ in $(seq 1 480); do
    st=$(aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query 'Status' --output text 2>/dev/null || echo Pending)
    case "$st" in Success|Failed|Cancelled|TimedOut) break ;; esac
    sleep 5
  done
  aws ssm get-command-invocation --command-id "$cid" --instance-id "$iid" --query 'StandardOutputContent' --output text 2>/dev/null
  [ "$st" = "Success" ] || { echo "box-deploy: SSM step FAILED ($st): $desc"; return 1; }
}

# 1. 2GB swap (idempotent) — RocksDB C++ build needs headroom on a 2GB box
ssm_run "ensure 2GB swap" 'test -f /swapfile || (sudo dd if=/dev/zero of=/swapfile bs=1M count=2048 status=none && sudo chmod 600 /swapfile && sudo mkswap /swapfile >/dev/null); sudo swapon /swapfile 2>/dev/null || true; free -m | awk "/Swap/{print \"swap MB:\",\$2}"' || exit 1

# 2. toolchain (idempotent): rustup + clang/cmake for librocksdb-sys
ssm_run "ensure build toolchain" 'command -v cargo >/dev/null || (sudo dnf -y install gcc gcc-c++ clang cmake make >/dev/null 2>&1; curl -sSf https://sh.rustup.rs | sh -s -- -y >/dev/null 2>&1); ~/.cargo/bin/cargo --version 2>/dev/null || cargo --version' || exit 1

# 3. source + build (cache the binary on S3 by the source tarball's hash; a cached binary skips cargo)
: "${WD_SRC_KEY:?set WD_SRC_KEY to the s3 key of the uploaded source tarball (pipeline builds it)}"
ssm_run "fetch source" "set -e; aws s3 cp s3://$BUCKET/$WD_SRC_KEY /tmp/src.tgz --region $AWS_REGION; rm -rf /opt/wine-diary; sudo mkdir -p /opt/wine-diary; sudo chown ec2-user /opt/wine-diary; tar xzf /tmp/src.tgz -C /opt/wine-diary; sed -i 's#\.\./\.\./\.\./chorus/platform/services/chorus-oidc#/opt/wine-diary/_vendor/chorus/platform/services/chorus-oidc#' /opt/wine-diary/api/Cargo.toml; ls /opt/wine-diary /opt/wine-diary/_vendor/chorus/platform/services /opt/wine-diary/_vendor/chorus/platform/api/src/sparql" || exit 1
sha=$(aws s3api head-object --bucket "$BUCKET" --key "$WD_SRC_KEY" --query ETag --output text 2>/dev/null | tr -d '"')
binkey="bin/wine-diary-api-${sha:-unknown}"
if [ -n "$sha" ] && aws s3api head-object --bucket "$BUCKET" --key "$binkey" >/dev/null 2>&1; then
  note "cached binary $binkey — skipping build"
  ssm_run "install cached binary" "aws s3 cp s3://$BUCKET/$binkey /opt/wine-diary/wine-diary-api --region $AWS_REGION; chmod +x /opt/wine-diary/wine-diary-api" || exit 1
else
  ssm_run "cargo build --release -j1" 'cd /opt/wine-diary/api && CARGO_BUILD_JOBS=1 ~/.cargo/bin/cargo build --release -j1 2>&1 | tail -8; test -f target/release/wine-diary-api && cp target/release/wine-diary-api /opt/wine-diary/wine-diary-api' || exit 1
  [ -n "$sha" ] && ssm_run "cache binary to S3" "aws s3 cp /opt/wine-diary/wine-diary-api s3://$BUCKET/$binkey --region $AWS_REGION" || true
fi

# 4. data: fetch the latest TriG dump + photos from S3, load into the embedded (oxigraph) store,
#    untar photos into BYTES_DIR (BQ 16:36: wine-diary-api load <dump.trig> + untar photos).
: "${WD_DUMP_KEY:=data/latest.trig}"; : "${WD_PHOTOS_KEY:=data/photos.tgz}"
ssm_run "fetch data" "set -e; mkdir -p $D/store $D/bytes /opt/wine-diary/web /opt/wine-diary/backups $D; aws s3 cp s3://$BUCKET/$WD_DUMP_KEY $D/dump.trig --region $AWS_REGION; aws s3 cp s3://$BUCKET/$WD_PHOTOS_KEY /tmp/photos.tgz --region $AWS_REGION && tar xzf /tmp/photos.tgz -C $D/bytes; ls $D" || exit 1
ssm_run "load TriG into the embedded store" "WINE_DIARY_STORE_KIND=embedded WINE_DIARY_STORE_PATH=$D/store /opt/wine-diary/wine-diary-api load $D/dump.trig 2>&1 | tail -3" || exit 1
# grant aws-probe Read on Jeff's bottles — loaded NOW, BEFORE the diary service starts, because the
# embedded oxigraph store is single-writer: a load after the service holds its LOCK fails (run 15).
# aws-probe is box-only (not in people.trig), so load_at_start never overwrites it (BQ 16:48).
ssm_run "load aws-probe Principal (:security) + Read grant (:access)" 'set -e
cat > /opt/wine-diary/aws-probe-grant.trig <<TRIG
@prefix wd: <https://jeffbridwell.com/wine-diary#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix acl: <http://www.w3.org/ns/auth/acl#> .
<urn:wine-diary:domains:security> {
  wd:principal-aws-probe a wd:Principal ; rdfs:label "AWS Probe" ;
    wd:webId "http://127.0.0.1:3011/aws-probe/profile/card#me"^^xsd:anyURI ;
    wd:holdsRole wd:role-member .
}
<urn:wine-diary:domains:access> {
  wd:permission-aws-probe-reads a wd:Permission ;
    wd:agent wd:principal-aws-probe ; wd:accessTo wd:principal-jeff ;
    wd:mode acl:Read ; wd:ownedBy wd:principal-jeff .
}
TRIG
WINE_DIARY_STORE_KIND=embedded WINE_DIARY_STORE_PATH=/opt/wine-diary/data/store /opt/wine-diary/wine-diary-api load /opt/wine-diary/aws-probe-grant.trig 2>&1 | tail -2' || exit 1

# 5. diary API unit :3510 — BQ's exact env (identity issuer is the CSS on :3011)
ssm_run "diary systemd unit :3510" 'sudo tee /etc/systemd/system/wine-diary-api.service >/dev/null <<UNIT
[Unit]
Description=wine-diary-api
After=network-online.target wine-diary-css.service
[Service]
Environment=WINE_DIARY_STORE_KIND=embedded
Environment=WINE_DIARY_STORE_PATH=/opt/wine-diary/data/store
Environment=WINE_DIARY_SERVER_BIND=127.0.0.1:3510
Environment=WINE_DIARY_SERVER_BYTES_DIR=/opt/wine-diary/data/bytes
Environment=WINE_DIARY_SERVER_STATIC_DIR=/opt/wine-diary/web
Environment=WINE_DIARY_SPINE_PATH=/opt/wine-diary/data/spine.log
Environment=WINE_DIARY_EVENTS_COMMAND=/bin/true
Environment=WINE_DIARY_BACKUP_DIR=/opt/wine-diary/backups
Environment=WINE_DIARY_IDENTITY_ISSUER=http://127.0.0.1:3011/
ExecStart=/opt/wine-diary/wine-diary-api
Restart=on-failure
[Install]
WantedBy=multi-user.target
UNIT
sudo systemctl daemon-reload && sudo systemctl enable wine-diary-api >/dev/null 2>&1; sudo systemctl restart wine-diary-api && sleep 2 && systemctl is-active wine-diary-api' || exit 1

# 6. CSS sign-in + invite gate on :3011 (the issuer). npm -g install the server (npx prompts/slow-fetches,
#    BQ 16:42); box-deploy WRITES seed-678a.json (box-generated password, never leaves the box; pod
#    crawler-678a → local WebID http://127.0.0.1:3011/crawler-678a/profile/card#me, matching ISSUER) and
#    SHIPS the reviewed mint helper (base64, no quoting); then runs the installed server with the seed.
: "${WD_CSS_CONFIG:=@css:config/file.json}"
ssm_run "install community-solid-server (-g)" 'command -v node >/dev/null || sudo dnf -y install nodejs20 >/dev/null 2>&1 || true; sudo npm install -g @solid/community-server >/dev/null 2>&1 || npm install -g @solid/community-server >/dev/null 2>&1; command -v community-solid-server >/dev/null && echo css-installed' || exit 1
# box-only member aws-probe (NOT named in people.trig, so load_at_start never overwrites it — BQ 16:48)
ssm_run "write seed (box-only aws-probe, local WebID)" 'set -e; mkdir -p /opt/wine-diary/css; PW=$(openssl rand -hex 24); printf "%s" "$PW" > /opt/wine-diary/css/aws-probe.pw; chmod 600 /opt/wine-diary/css/aws-probe.pw; printf "[{\"email\":\"aws-probe@wine-diary.test\",\"password\":\"%s\",\"pods\":[{\"name\":\"aws-probe\"}]}]" "$PW" > /opt/wine-diary/css/seed-678a.json; chmod 600 /opt/wine-diary/css/seed-678a.json; echo seed-written' || exit 1
# (the aws-probe Principal + Read grant are loaded in the data phase above, before the diary service
# holds the store LOCK — run 15 showed a post-service load fails "Resource temporarily unavailable")
mint_b64=$(base64 < "$(dirname "$0")/wine-diary-box-mint-by-name.sh" | tr -d '\n')
ssm_run "install mint-by-name.sh on the box" "printf '%s' '$mint_b64' | base64 -d | sudo tee /opt/wine-diary/mint-by-name.sh >/dev/null && sudo chmod +x /opt/wine-diary/mint-by-name.sh && echo mint-installed" || exit 1
ssm_run "CSS :3011 systemd unit + start" "sudo tee /etc/systemd/system/wine-diary-css.service >/dev/null <<UNIT
[Unit]
Description=wine-diary-css
After=network-online.target
[Service]
ExecStart=/usr/bin/env community-solid-server -c $WD_CSS_CONFIG -f /opt/wine-diary/css/data -p 3011 -b http://127.0.0.1:3011/ --seedConfig /opt/wine-diary/css/seed-678a.json
Restart=on-failure
WorkingDirectory=/opt/wine-diary
[Install]
WantedBy=multi-user.target
UNIT
sudo mkdir -p /opt/wine-diary/css/data; sudo systemctl daemon-reload && sudo systemctl enable wine-diary-css >/dev/null 2>&1; sudo systemctl restart wine-diary-css; r=; for _ in \$(seq 1 45); do code=\$(curl -s -o /dev/null -m 5 -w '%{http_code}' http://127.0.0.1:3011/.account/ 2>/dev/null); [ \"\$code\" != 000 ] && [ -n \"\$code\" ] && { r=1; echo \"css-ready http=\$code\"; break; }; sleep 2; done; [ -n \"\$r\" ] || { echo CSS-NOT-READY; systemctl is-active wine-diary-css; journalctl -u wine-diary-css --no-pager 2>/dev/null | tail -25; exit 1; }" || exit 1

# NOTE(BQ note 1): people::load_at_start seeds the public chorusconsulting.ai WebIDs; with ISSUER=:3011
# the box's loaded people data must carry 678a's LOCAL WebID (http://127.0.0.1:3011/crawler-678a/profile/card#me)
# for its Read grant to apply. Confirm: does the dump/load rewrite the issuer, or is a box people.trig needed?
note "built + deployed: embedded store $D/store, API :3510, CSS/gate+issuer :3011, seed 678a + mint helper"
echo "BOX-DEPLOY OK"
