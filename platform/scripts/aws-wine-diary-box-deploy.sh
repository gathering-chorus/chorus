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
# MODE (#5125 AC3): what this run provisions.
#   bake — program + config ONLY (compile, CSP, systemd units, CSS install). NO data, NO seed, so the
#          snapshot the wine-diary-box-image DAG takes holds no Library data and no test account. The
#          data + the test-account seed load on a full-mode START (the live arm), never baked in.
#   full — everything, incl. data + seed (legacy single-shot; still the default for callers that pass none).
MODE="${WD_BOX_MODE:-full}"
note(){ echo "box-deploy: $*"; }
is_bake(){ [ "$MODE" = bake ]; }

# ssm_run lives in the shared lib (one path, no duplicate — gate-arch #5115). $iid is set above; the
# cargo build step passes a 480-poll (~40 min) override, everything else uses the ~10-min default.
source "$(dirname "$0")/lib/aws-wine-diary-ssm.sh"

# 1. 2GB swap (idempotent) — RocksDB C++ build needs headroom on a 2GB box
# #5143: mark the deploy running first, so the idle stop (already enabled on a box started before)
# never reads a long step as idle. Cleared as the last step; /run empties on reboot.
ssm_run "mark deploy running (idle stop waits)" 'sudo touch /run/wine-diary-deploying && echo marked' || exit 1
ssm_run "ensure 2GB swap" 'test -f /swapfile || (sudo dd if=/dev/zero of=/swapfile bs=1M count=2048 status=none && sudo chmod 600 /swapfile && sudo mkswap /swapfile >/dev/null); sudo swapon /swapfile 2>/dev/null || true; free -m | awk "/Swap/{print \"swap MB:\",\$2}"' || exit 1

# 2. toolchain (idempotent): rustup + clang/cmake for librocksdb-sys
ssm_run "ensure build toolchain" 'command -v cargo >/dev/null || (sudo dnf -y install gcc gcc-c++ clang cmake make >/dev/null 2>&1; curl -sSf https://sh.rustup.rs | sh -s -- -y >/dev/null 2>&1); ~/.cargo/bin/cargo --version 2>/dev/null || cargo --version' || exit 1

# 2b. label thumbnails (#5141): the diary shrinks label photos with ImageMagick at /usr/bin/convert on
#     Linux (sips on macOS). AL2023 packages ImageMagick 6, whose convert is at that path. Idempotent.
ssm_run "ensure ImageMagick (label thumbnails)" 'test -x /usr/bin/convert || sudo dnf -y install ImageMagick >/dev/null 2>&1; test -x /usr/bin/convert && /usr/bin/convert -version | head -1' || exit 1

# 3. source + build (cache the binary on S3 by the DETERMINISTIC SOURCE CONTENT HASH — NOT the tarball
#    ETag, which was non-deterministic and never hit, so every run recompiled; that was the #5123 run-16
#    timeout. image.sh hash is the same key the AMI is tagged with, so build + image agree on "source".)
: "${WD_SRC_KEY:?set WD_SRC_KEY to the s3 key of the uploaded source tarball (pipeline builds it)}"
ssm_run "fetch source" "set -e; aws s3 cp s3://$BUCKET/$WD_SRC_KEY /tmp/src.tgz --region $AWS_REGION; rm -rf /opt/wine-diary; sudo mkdir -p /opt/wine-diary; sudo chown ec2-user /opt/wine-diary; tar xzf /tmp/src.tgz -C /opt/wine-diary; sed -i 's#\.\./\.\./\.\./chorus/platform/services/chorus-oidc#/opt/wine-diary/_vendor/chorus/platform/services/chorus-oidc#' /opt/wine-diary/api/Cargo.toml; ls /opt/wine-diary /opt/wine-diary/_vendor/chorus/platform/services /opt/wine-diary/_vendor/chorus/platform/api/src/sparql" || exit 1
# FAIL LOUD on a hash failure (gate-quality #5125): swallowing it left sha empty, binkey became
# bin/wine-diary-api-unknown, and a broken source tree misreported as a cache miss. No silent fallback.
sha=$(bash "$(dirname "$0")/aws-wine-diary-image.sh" hash) || { echo "box-deploy: could not compute the source content hash (image.sh hash failed)" >&2; exit 1; }
[ -n "$sha" ] || { echo "box-deploy: empty source content hash — refusing (no bin/wine-diary-api-unknown)" >&2; exit 1; }
binkey="bin/wine-diary-api-$sha"
# This condition separates HIT (install) from MISS (bake-compile, or REFUSE on the start path). BOTH
# sides are proven in aws-wine-diary-image.bats: "START path (full mode) REFUSES on a cache miss" runs
# with the stub head-object a MISS and reds if a miss installs/compiles; "START path INSTALLS the
# cached binary on a HIT" runs with the stub head-object a HIT and reds if a hit refuses. Invert this
# `if` and one of those two tests goes red — the REFUSE test is NOT the only guard on this line.
if aws s3api head-object --bucket "$BUCKET" --key "$binkey" >/dev/null 2>&1; then
  note "cached binary $binkey — skipping build (install only)"
  ssm_run "install cached binary" "aws s3 cp s3://$BUCKET/$binkey /opt/wine-diary/wine-diary-api --region $AWS_REGION; chmod +x /opt/wine-diary/wine-diary-api" || exit 1
elif is_bake; then
  # the ONLY place the ~40-min compile runs — bake mode, in the wine-diary-box-image DAG, outside the
  # cicd per-unit cap. It caches the binary to S3 under the content-hash key for every later start.
  ssm_run "cargo build --release -j1" 'cd /opt/wine-diary/api && CARGO_BUILD_JOBS=1 ~/.cargo/bin/cargo build --release -j1 2>&1 | tail -8; test -f target/release/wine-diary-api && cp target/release/wine-diary-api /opt/wine-diary/wine-diary-api' 480 || exit 1
  # the S3 binary IS the build artifact (bake mode) — a cache failure means it did not persist, so FAIL
  # LOUD rather than tolerate it: a silently swallowed miss would make the next start REFUSE, no diagnostic.
  ssm_run "cache binary to S3" "aws s3 cp /opt/wine-diary/wine-diary-api s3://$BUCKET/$binkey --region $AWS_REGION" || { echo "box-deploy: FAILED to cache the built binary to S3 — the artifact did not persist" >&2; exit 1; }
else
  # live/start path on a cache MISS: REFUSE, never compile (#5125 AC3 — the ~40-min on-box build that
  # timed out #5123 run-16 must never run inside a card's cicd). The DAG builds + caches it first.
  echo "box-deploy: REFUSE — no prebuilt binary ($binkey) for this source and not in bake mode; the start path never compiles. The wine-diary-box-image DAG must build it first." >&2
  exit 1
fi

# 4. data: fetch the latest TriG dump + photos from S3, load into the embedded (oxigraph) store,
#    untar photos into BYTES_DIR (BQ 16:36: wine-diary-api load <dump.trig> + untar photos).
#    BAKE SKIPS THIS (#5125): real Library data + Aubrey's/Kathy's photos + the aws-probe grant must
#    be in the build artifact. They load on a full-mode START (the live arm).
if is_bake; then
  note "bake mode: skipping data load + aws-probe grant (they load at BOOT, never baked into the image)"
else
: "${WD_DUMP_KEY:=data/latest.trig}"; : "${WD_PHOTOS_KEY:=data/photos.tgz}"
ssm_run "fetch data" "set -e; mkdir -p $D/store $D/bytes /opt/wine-diary/web /opt/wine-diary/backups $D; aws s3 cp s3://$BUCKET/$WD_DUMP_KEY $D/dump.trig --region $AWS_REGION; aws s3 cp s3://$BUCKET/$WD_PHOTOS_KEY /tmp/photos.tgz --region $AWS_REGION && tar xzf /tmp/photos.tgz -C $D/bytes; ls $D" || exit 1
ssm_run "load TriG into the embedded store" "WINE_DIARY_STORE_KIND=embedded WINE_DIARY_STORE_PATH=$D/store /opt/wine-diary/wine-diary-api load $D/dump.trig 2>&1 | tail -3" || exit 1
# grant aws-probe Read on Jeff's bottles — loaded NOW, BEFORE the diary service starts, because the
# embedded oxigraph store is single-writer: a load after the service holds its LOCK fails (run 15).
# aws-probe is box-only (not in people.trig), so load_at_start never overwrites it (BQ 16:48).
# #5151: diary-test is a COPIED Library sign-in (the live browser check signs in as it, through the
# copy), but not a diary member on Library; the box makes it one here, box-only, like aws-probe.
# #5147: its webId is the HOME shape: the box maps every WebID its own sign-in server issues to
# Library's issuer (CHORUS_WEBID_ALIAS), aws-probe's included.
ssm_run "load aws-probe Principal (:security) + Read grant (:access)" 'set -e
cat > /opt/wine-diary/aws-probe-grant.trig <<TRIG
@prefix wd: <https://jeffbridwell.com/wine-diary#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix acl: <http://www.w3.org/ns/auth/acl#> .
<urn:wine-diary:domains:security> {
  wd:principal-aws-probe a wd:Principal ; rdfs:label "AWS Probe" ;
    wd:webId "https://wine-diary-id.chorusconsulting.ai/aws-probe/profile/card#me"^^xsd:anyURI ;
    wd:holdsRole wd:role-member .
}
<urn:wine-diary:domains:security> {
  wd:principal-diary-test a wd:Principal ; rdfs:label "Diary Test" ;
    wd:webId "https://wine-diary-id.chorusconsulting.ai/diary-test/profile/card#me"^^xsd:anyURI ;
    wd:holdsRole wd:role-member .
}
<urn:wine-diary:domains:access> {
  wd:permission-aws-probe-reads a wd:Permission ;
    wd:agent wd:principal-aws-probe ; wd:accessTo wd:principal-jeff ;
    wd:mode acl:Read ; wd:ownedBy wd:principal-jeff .
  wd:permission-diary-test-reads a wd:Permission ;
    wd:agent wd:principal-diary-test ; wd:accessTo wd:principal-jeff ;
    wd:mode acl:Read ; wd:ownedBy wd:principal-jeff .
}
TRIG
WINE_DIARY_STORE_KIND=embedded WINE_DIARY_STORE_PATH=/opt/wine-diary/data/store /opt/wine-diary/wine-diary-api load /opt/wine-diary/aws-probe-grant.trig 2>&1 | tail -2' || exit 1
fi

# the browser page (localhost) fetches the issuer (CSS :13611) CROSS-ORIGIN, so the diary's CSP
# connect-src must allow it — live allows its own issuer the same way (connect-src ... wine-diary-id...).
# Delivered as an EnvironmentFile. The WHOLE value is DOUBLE-quoted: systemd's EnvironmentFile parser
# strips one outer quote layer and keeps the inner single-quoted CSP tokens ('self', 'sha256-…', 'none')
# LITERAL — without the outer quotes its EXTRACT_UNQUOTE would strip those single quotes and emit an
# invalid CSP. The on-box walk check asserts the served header keeps 'sha256- and connect-src+issuer.
# WINE_DIARY_HTTP_CSP env wins over the model default (which names chorusconsulting.ai).
csp_b64=$(base64 <<'CSPEOF' | tr -d '\n'
WINE_DIARY_HTTP_CSP="default-src 'self'; script-src 'self' 'sha256-NkSN/d2KtN3a/SEnPcIqIblJGPaqA10HmE8O+bR4R5k='; style-src 'self' 'unsafe-inline' https://fonts.googleapis.com; font-src https://fonts.gstatic.com; img-src 'self' blob: data:; connect-src 'self' http://127.0.0.1:13611; object-src 'none'; base-uri 'none'; frame-ancestors 'none'"
CSPEOF
)
ssm_run "write diary CSP env (connect-src allows the box issuer :13611)" "printf '%s' '$csp_b64' | base64 -d | sudo tee /opt/wine-diary/diary.env >/dev/null && echo csp-written" || exit 1

# 5. diary API unit :3510 — BQ's exact env (identity issuer is the CSS on :13611, a fixed non-colliding port)
ssm_run "diary systemd unit :3510" 'sudo tee /etc/systemd/system/wine-diary-api.service >/dev/null <<UNIT
[Unit]
Description=wine-diary-api
After=network-online.target wine-diary-css.service
[Service]
EnvironmentFile=/opt/wine-diary/diary.env
Environment=WINE_DIARY_STORE_KIND=embedded
Environment=WINE_DIARY_STORE_PATH=/opt/wine-diary/data/store
Environment=WINE_DIARY_SERVER_BIND=127.0.0.1:3510
Environment=WINE_DIARY_SERVER_BYTES_DIR=/opt/wine-diary/data/bytes
Environment=WINE_DIARY_SERVER_STATIC_DIR=/opt/wine-diary/web/dist
Environment=WINE_DIARY_SPINE_PATH=/opt/wine-diary/data/spine.log
Environment=WINE_DIARY_EVENTS_COMMAND=/bin/true
Environment=WINE_DIARY_BACKUP_DIR=/opt/wine-diary/backups
Environment=WINE_DIARY_IDENTITY_ISSUER=http://127.0.0.1:13611/
ExecStart=/opt/wine-diary/wine-diary-api
Restart=on-failure
[Install]
WantedBy=multi-user.target
UNIT
sudo systemctl daemon-reload && sudo systemctl enable wine-diary-api >/dev/null 2>&1; echo diary-unit-enabled' || exit 1
# START only outside bake: in bake the image carries the enabled unit but NOT a running service (it would
# start with an empty store and fail is-active — #5125 run; the service starts on a full-mode START
# (the live arm) once that run has loaded the store). In full mode start it now and verify.
is_bake || ssm_run "start diary :3510 + verify active" 'sudo systemctl restart wine-diary-api && sleep 2 && systemctl is-active wine-diary-api' || exit 1

# 6. CSS sign-in + invite gate on :13611 (the issuer — a fixed port below 49152, non-colliding with
#    Library's live diary on :3011/:3510 so walk can forward it 1:1). The CSS file backend stores
#    ABSOLUTE IRIs (#3669), so we WIPE css/data and re-seed FRESH at :13611 — a base flip would not
#    rewrite stale :3011 pod docs. box-deploy WRITES seed-678a.json (box-generated password, never
#    leaves the box) and SHIPS the reviewed mint helper (base64); then runs the server with the seed.
: "${WD_CSS_CONFIG:=@css:config/file.json}"
ssm_run "install community-solid-server (-g)" 'command -v node >/dev/null || sudo dnf -y install nodejs20 >/dev/null 2>&1 || true; sudo npm install -g @solid/community-server >/dev/null 2>&1 || npm install -g @solid/community-server >/dev/null 2>&1; command -v community-solid-server >/dev/null && echo css-installed' || exit 1
# box-only member aws-probe (NOT named in people.trig, so load_at_start never overwrites it — BQ 16:48).
# BAKE SKIPS THE SEED: the test account must not be in the build artifact; it is written on a full-mode
# START (the live arm) and CSS seeds it on start. The CSS unit references the seed path, written then.
is_bake || ssm_run "write seed (box-only aws-probe, local WebID)" 'set -e; mkdir -p /opt/wine-diary/css; PW=$(openssl rand -hex 24); printf "%s" "$PW" > /opt/wine-diary/css/aws-probe.pw; chmod 600 /opt/wine-diary/css/aws-probe.pw; printf "[{\"email\":\"aws-probe@wine-diary.test\",\"password\":\"%s\",\"pods\":[{\"name\":\"aws-probe\"}]}]" "$PW" > /opt/wine-diary/css/seed-678a.json; chmod 600 /opt/wine-diary/css/seed-678a.json; echo seed-written' || exit 1
# (the aws-probe Principal + Read grant are loaded in the data phase above, before the diary service
# holds the store LOCK — run 15 showed a post-service load fails "Resource temporarily unavailable")
mint_b64=$(base64 < "$(dirname "$0")/wine-diary-box-mint-by-name.sh" | tr -d '\n')
ssm_run "install mint-by-name.sh on the box" "printf '%s' '$mint_b64' | base64 -d | sudo tee /opt/wine-diary/mint-by-name.sh >/dev/null && sudo chmod +x /opt/wine-diary/mint-by-name.sh && echo mint-installed" || exit 1
ssm_run "CSS :13611 systemd unit + start" "sudo tee /etc/systemd/system/wine-diary-css.service >/dev/null <<UNIT
[Unit]
Description=wine-diary-css
After=network-online.target
[Service]
ExecStart=/usr/bin/env community-solid-server -c $WD_CSS_CONFIG -f /opt/wine-diary/css/data -p 13611 -b http://127.0.0.1:13611/ --seedConfig /opt/wine-diary/css/seed-678a.json
Restart=on-failure
WorkingDirectory=/opt/wine-diary
[Install]
WantedBy=multi-user.target
UNIT
sudo systemctl daemon-reload && sudo systemctl enable wine-diary-css >/dev/null 2>&1; echo css-unit-enabled" || exit 1
# START only outside bake: in bake the image carries the enabled CSS unit but no running server and no
# seeded pods (the seed + pods are written/seeded on a full-mode START, the live arm). Full mode starts + waits ready.
# NO `set -e` here: the readiness loop's early curls fail (exit 7, conn refused while CSS boots) and
# set -e would abort on the first one before the retry — the start-CSS exit-7 red on #5125 run 10/11.
# The loop + the final `[ -n "$r" ] || exit 1` are the readiness gate (as the original single step did).
is_bake || ssm_run "start CSS :13611 + wait ready" 'sudo rm -rf /opt/wine-diary/css/data; sudo mkdir -p /opt/wine-diary/css/data; sudo systemctl restart wine-diary-css; r=; for _ in $(seq 1 45); do code=$(curl -s -o /dev/null -m 5 -w "%{http_code}" http://127.0.0.1:13611/.account/ 2>/dev/null); [ "$code" != 000 ] && [ -n "$code" ] && { r=1; echo "css-ready http=$code"; break; }; sleep 2; done; [ -n "$r" ] || { echo CSS-NOT-READY; systemctl is-active wine-diary-css; journalctl -u wine-diary-css --no-pager 2>/dev/null | tail -25; exit 1; }' || exit 1

# 7. point the page's baked OIDC issuer (web/dist/config.js — the BUILT bundle the server serves from
#    STATIC_DIR) at the box CSS (:13611) so a browser logs in against the box, not chorusconsulting.ai.
cfg_b64=$(printf 'export const ISSUER = "http://127.0.0.1:13611/";\n' | base64 | tr -d '\n')
ssm_run "point web/dist/config.js at the box issuer :13611" "printf '%s' '$cfg_b64' | base64 -d | sudo tee /opt/wine-diary/web/dist/config.js >/dev/null && echo config-pointed" || exit 1

# 8. #5123 R3 — the box stops itself: 30 min with no diary request, or 4 h up, whichever first. START
#    mode only (see below). Its stop is a `shutdown` inside the box, which main.tf makes a STOP.
idle_b64=$(base64 < "$(dirname "$0")/aws-wine-diary-idle-stop.sh" | tr -d '\n')
# NOT in bake mode (run 20, 12-19): the bake box is up 30+ min compiling with no diary request, so the
# timer read it as idle and shut it down mid-step (the browser install died with exit 129, SIGHUP).
# The image doesn't need it: every full-mode START installs it here before anyone uses the box.
if is_bake; then
  note "bake mode: skipping idle stop (a 30+ min compile reads as idle; it installs on START)"
else
  ssm_run "install idle stop (30 min idle, 4 h cap)" "printf '%s' '$idle_b64' | base64 -d | sudo tee /opt/wine-diary/idle-stop.sh >/dev/null && sudo bash /opt/wine-diary/idle-stop.sh install && systemctl is-enabled wine-diary-idle-stop.timer" || exit 1
fi

# 9. #5123 R8 — a headless browser ON the box, so the browser sign-in check signs in as aws-probe with
#    the password the box itself generated: it never leaves the box (Silas 17:59). Every mode (the bake
#    carries it). Same playwright line the repo pins. The system libraries are the AL2023 (dnf) names of
#    what Chromium loads; playwright's own install-deps knows only apt (run 19: libatspi missing).
#    #5143: the live check moved to #5080 (Jeff 12-21); the browser stays installed for it to run there.
#    #5143: a box booted from the image already has it; skip the reinstall (run 10 missed 300s by 1s).
ssm_run "install headless browser (sign-in check)" 'ls /opt/wine-diary/browser/ms-playwright 2>/dev/null | grep -q chromium && { echo browser-installed; exit 0; }; set -e; command -v node >/dev/null || sudo dnf -y install nodejs20 >/dev/null 2>&1; sudo dnf -y install nss atk at-spi2-atk at-spi2-core cups-libs libdrm libxkbcommon libXcomposite libXdamage libXrandr libXfixes libXext libX11 libxcb mesa-libgbm pango cairo alsa-lib >/tmp/pw-dnf.log 2>&1 || { tail -20 /tmp/pw-dnf.log >&2; exit 1; }; sudo mkdir -p /opt/wine-diary/browser; cd /opt/wine-diary/browser; sudo npm install --no-save playwright-core@1.60 playwright@1.60 >/tmp/pw-npm.log 2>&1 || { tail -20 /tmp/pw-npm.log >&2; exit 1; }; sudo PLAYWRIGHT_BROWSERS_PATH=/opt/wine-diary/browser/ms-playwright npx playwright install chromium >/tmp/pw-install.log 2>&1 || { tail -20 /tmp/pw-install.log >&2; exit 1; }; ls /opt/wine-diary/browser/ms-playwright | grep -q chromium && echo browser-installed' 240 || exit 1

# NOTE(BQ note 1): people::load_at_start seeds the public chorusconsulting.ai WebIDs. aws-probe (used by
# prove-live + walk) is seeded box-only with its own Read grant, so it does not depend on the people data.
# #5123: its Principal webId above is the PUBLIC one (https://chorusconsulting.ai/wine-diary-aws/id/
# aws-probe/...) — share.sh re-bases CSS to that same issuer, so the pod CSS reseeds and the token it
# mints carry the matching public webid; prove runs after that re-base.
ssm_run "clear the deploy mark (idle stop counts again)" 'sudo rm -f /run/wine-diary-deploying && echo cleared' || exit 1
note "built + deployed: embedded store $D/store, API :3510, CSS/gate+issuer :13611 (fixed, non-colliding), seed 678a + mint helper"
echo "BOX-DEPLOY OK"
