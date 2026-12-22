#!/usr/bin/env bash
# aws-wine-diary-upload-inputs.sh (#5115) — PRODUCER for the live AWS proof. Runs as jeffbridwell.
# Uploads the three inputs aws-wine-diary-box-deploy.sh consumes:
#   src/wine-diary-src.tgz   — the wine-diary source (cargo-built on the box)
#   data/latest.trig         — the newest nightly backup's TriG (Wren 18:11: the live store is 0700
#                              wine-diary and unsafe to copy live; the 04:00 backup is world-readable)
#   data/photos.tgz          — the matching nightly bytes backup (same timestamp)
# Using the backup also exercises AC3's restore (the box loads it). No HOME dependency: absolute creds.
set -uo pipefail
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}"
export AWS_REGION="${AWS_REGION:-us-east-1}"
export AWS_SHARED_CREDENTIALS_FILE="${AWS_SHARED_CREDENTIALS_FILE:-/Users/jeffbridwell/.aws/credentials}"
BUCKET="${WD_BUCKET:-wine-diary-test-backups}"
SRC_DIR="${WD_SRC_DIR:-/Users/jeffbridwell/CascadeProjects/wine-diary}"
BK="${WD_BACKUP_DIR:-/Users/wine-diary/backups}"
fail(){ echo "upload-inputs: FAIL $*" >&2; exit 1; }
command -v aws >/dev/null 2>&1 || fail "aws CLI not found"
[ -d "$SRC_DIR" ] || fail "source dir $SRC_DIR missing"
[ -d "$BK" ] || fail "backup dir $BK missing (world-readable 04:00 nightly backups)"
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT

# 1. source tarball: the wine-diary repo at the root PLUS chorus-oidc vendored at _vendor/chorus-oidc.
#    wine-diary/api's only path dep is chorus-oidc (self-contained, no further path deps); box-deploy
#    repoints the Cargo.toml at the vendored copy so the crate builds standalone on the box (BQ 16:00).
CHORUS_SRC="${WD_CHORUS_DIR:-/Users/jeffbridwell/CascadeProjects/chorus}"
OIDC="$CHORUS_SRC/platform/services/chorus-oidc"
SPARQL="$CHORUS_SRC/platform/api/src/sparql"   # chorus-oidc include_str!s ../../../api/src/sparql/principal-scope.rq
[ -d "$OIDC" ] || fail "chorus-oidc dir $OIDC missing (needed to vendor into the box source)"
[ -d "$SPARQL" ] || fail "chorus api sparql dir $SPARQL missing (chorus-oidc include_str!s principal-scope.rq from it)"
stage="$tmp/src"
# #5123 R9 (Jeff 17:32: "the behavior on mac and linux must be functionally the same") — the box builds
# the commit Library is RUNNING and serves Library's own built page, never Jeff's live checkout (which
# can be at any state; that was the drift). Library's newest installed receipt names the commit, the
# page digest and the release id; the installer writes a receipt only on a successful swap, so the
# newest receipt is the running release (aws-wine-diary-release.sh checks it against the inbox).
REL="$(bash "$(dirname "$0")/aws-wine-diary-release.sh")" || fail "no running Library release to build from"
commit="$(printf '%s\n' "$REL" | awk -F'\t' '$1=="commit"{print $2}')"
page_tar="$(printf '%s\n' "$REL" | awk -F'\t' '$1=="page_tar"{print $2}')"
git -C "$SRC_DIR" cat-file -e "$commit^{commit}" 2>/dev/null || fail "Library's running commit $commit is not in $SRC_DIR"
mkdir -p "$stage/web/dist"
git -C "$SRC_DIR" archive --format=tar "$commit" | tar xf - -C "$stage" || fail "archive wine-diary at $commit"
tar xf "$page_tar" -C "$stage/web/dist" || fail "unpack Library's page $page_tar"
printf '%s\n' "$REL" > "$stage/RELEASE"   # the box keeps it: /opt/wine-diary/RELEASE, read by the ops page
# Vendor chorus-oidc AND the chorus api/src/sparql it include_str!s, at the SAME relative layout the
# source expects (chorus-oidc/src -> ../../../api/src/sparql), so the box build resolves the include.
# #5153 AC4: committed, tracked files at chorus HEAD only (git archive), the same trees the image key
# hashes; an untracked file in the working folder is never built into the box.
mkdir -p "$stage/_vendor/chorus"
git -C "$CHORUS_SRC" archive --format=tar HEAD platform/services/chorus-oidc platform/api/src/sparql \
  | tar xf - -C "$stage/_vendor/chorus" || fail "stage chorus-oidc and its sparql from chorus HEAD"
# #5153 AC3 (Jeff 12-22 09:41 "still have css interactions in sign-in"): the sign-in gate Library runs in
# front of its sign-in server (the Wine Diary's own sign-in and consent pages), committed at
# shared-security HEAD, so the box shows the same pages. Node built-ins only: no install step.
SECURITY_SRC="${WD_SECURITY_DIR:-/Users/jeffbridwell/CascadeProjects/shared-security}"
mkdir -p "$stage/_vendor/shared-security"
git -C "$SECURITY_SRC" archive --format=tar HEAD bin/gate.js pages \
  | tar xf - -C "$stage/_vendor/shared-security" || fail "stage the sign-in gate from shared-security HEAD"
tar czf "$tmp/src.tgz" -C "$stage" . || fail "tar source"
aws s3 cp "$tmp/src.tgz" "s3://$BUCKET/src/wine-diary-src.tgz" --region "$AWS_REGION" || fail "upload source"

# 2. newest nightly backup PAIR (same timestamp): TriG + bytes
trig="$(ls -1t "$BK"/wine-diary_*.trig 2>/dev/null | head -1)"
[ -n "$trig" ] && [ -f "$trig" ] || fail "no wine-diary_*.trig backup in $BK"
ts="$(basename "$trig" .trig | sed 's/^wine-diary_//')"
bytes="$BK/wine-diary-bytes_${ts}.tar.gz"
[ -f "$bytes" ] || fail "no matching wine-diary-bytes_${ts}.tar.gz for backup $ts"
# #5154: tagged with the backup it came from, so the Start (share.sh up) does not send the same night again
aws s3 cp "$trig"  "s3://$BUCKET/${WD_DUMP_KEY:-data/latest.trig}" --metadata "backup=$ts" --region "$AWS_REGION" || fail "upload trig"
aws s3 cp "$bytes" "s3://$BUCKET/${WD_PHOTOS_KEY:-data/photos.tgz}"  --metadata "backup=$ts" --region "$AWS_REGION" || fail "upload bytes"

echo "UPLOAD OK src wine-diary-src.tgz (Library's running commit ${commit:0:12}) · dump latest.trig (from backup $ts) · photos photos.tgz"
