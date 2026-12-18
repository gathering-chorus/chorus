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
# Build the frontend bundle FROM SOURCE so the box serves the CURRENT UI. web/dist is gitignored (a
# build artifact), so without this the tar below carries whatever STALE web/dist is on disk and the box
# shows an old layout (#5125: Jeff saw the pre-#5109 "Snap a label" UI while web/src had "Add a bottle").
# Build in the source tree where node_modules lives; the tar (which excludes node_modules) then carries
# the fresh dist. Library serves a current UI for exactly this reason — it rebuilds dist from src.
# Build when web/ is present (a real wine-diary checkout always is); a present web/ that fails to build
# is a HARD fail. When web/ is absent (a stubbed fixture), skip — the live arm's #5109 served-UI marker
# assertion (aws-wine-diary-share.bats) is the gate that REDs a missing/stale dist, so this never passes
# a stale UI silently.
if [ -f "$SRC_DIR/web/package.json" ]; then
  ( cd "$SRC_DIR/web" && { [ -d node_modules ] || npm ci; } && npm run build ) >&2 || fail "frontend build (web/dist from web/src)"
fi
# Vendor chorus-oidc AND the chorus api/src/sparql it include_str!s, at the SAME relative layout the
# source expects (chorus-oidc/src -> ../../../api/src/sparql), so the box build resolves the include.
mkdir -p "$stage/_vendor/chorus/platform/services/chorus-oidc" "$stage/_vendor/chorus/platform/api/src/sparql"
tar cf - -C "$SRC_DIR" --exclude .git --exclude target --exclude node_modules . | tar xf - -C "$stage" || fail "stage wine-diary"
tar cf - -C "$OIDC" --exclude .git --exclude target . | tar xf - -C "$stage/_vendor/chorus/platform/services/chorus-oidc" || fail "stage chorus-oidc"
tar cf - -C "$SPARQL" . | tar xf - -C "$stage/_vendor/chorus/platform/api/src/sparql" || fail "stage chorus sparql"
tar czf "$tmp/src.tgz" -C "$stage" . || fail "tar source"
aws s3 cp "$tmp/src.tgz" "s3://$BUCKET/src/wine-diary-src.tgz" --region "$AWS_REGION" || fail "upload source"

# 2. newest nightly backup PAIR (same timestamp): TriG + bytes
trig="$(ls -1t "$BK"/wine-diary_*.trig 2>/dev/null | head -1)"
[ -n "$trig" ] && [ -f "$trig" ] || fail "no wine-diary_*.trig backup in $BK"
ts="$(basename "$trig" .trig | sed 's/^wine-diary_//')"
bytes="$BK/wine-diary-bytes_${ts}.tar.gz"
[ -f "$bytes" ] || fail "no matching wine-diary-bytes_${ts}.tar.gz for backup $ts"
aws s3 cp "$trig"  "s3://$BUCKET/data/latest.trig" --region "$AWS_REGION" || fail "upload trig"
aws s3 cp "$bytes" "s3://$BUCKET/data/photos.tgz"  --region "$AWS_REGION" || fail "upload bytes"

echo "UPLOAD OK src wine-diary-src.tgz · dump latest.trig (from backup $ts) · photos photos.tgz"
