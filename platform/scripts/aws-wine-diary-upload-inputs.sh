#!/usr/bin/env bash
# aws-wine-diary-upload-inputs.sh (#5115) — PRODUCER for the live AWS proof. Runs as jeffbridwell.
# Builds the three inputs aws-wine-diary-box-deploy.sh consumes and uploads them to the test bucket:
#   src/wine-diary-src.tgz   — the wine-diary source (cargo-built on the box)
#   data/latest.trig         — a dump of the LIVE Library diary store
#   data/photos.tgz          — the live photo bytes
# No HOME dependency: creds via an absolute AWS_SHARED_CREDENTIALS_FILE + AWS_PROFILE (the step runs
# as jeffbridwell; his creds file is 0600). BQ to confirm: the `wine-diary-api dump` signature and the
# live store / bytes paths (WD_LIVE_STORE / WD_LIVE_BYTES).
set -uo pipefail
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}"
export AWS_REGION="${AWS_REGION:-us-east-1}"
export AWS_SHARED_CREDENTIALS_FILE="${AWS_SHARED_CREDENTIALS_FILE:-/Users/jeffbridwell/.aws/credentials}"
BUCKET="${WD_BUCKET:-wine-diary-test-backups}"
SRC_DIR="${WD_SRC_DIR:-/Users/jeffbridwell/CascadeProjects/wine-diary}"
LIVE_STORE="${WD_LIVE_STORE:-}"    # live diary store path (WINE_DIARY_STORE_PATH on Library)
LIVE_BYTES="${WD_LIVE_BYTES:-}"    # live diary photo bytes dir
API="${WD_API:-wine-diary-api}"
fail(){ echo "upload-inputs: FAIL $*" >&2; exit 1; }
command -v aws >/dev/null 2>&1 || fail "aws CLI not found"
[ -d "$SRC_DIR" ] || fail "source dir $SRC_DIR missing"
tmp="$(mktemp -d)"; trap 'rm -rf "$tmp"' EXIT

# 1. source tarball (exclude build / VCS noise)
tar czf "$tmp/src.tgz" -C "$SRC_DIR" --exclude .git --exclude target --exclude node_modules . || fail "tar source"
aws s3 cp "$tmp/src.tgz" "s3://$BUCKET/src/wine-diary-src.tgz" --region "$AWS_REGION" || fail "upload source"

# 2. live data dump (TriG)
[ -n "$LIVE_STORE" ] || fail "set WD_LIVE_STORE to the live diary store path to dump"
WINE_DIARY_STORE_KIND=embedded WINE_DIARY_STORE_PATH="$LIVE_STORE" "$API" dump "$tmp/latest.trig" || fail "dump store"
aws s3 cp "$tmp/latest.trig" "s3://$BUCKET/data/latest.trig" --region "$AWS_REGION" || fail "upload dump"

# 3. photos (empty tar is acceptable for the proof if no bytes dir is given)
if [ -n "$LIVE_BYTES" ] && [ -d "$LIVE_BYTES" ]; then
  tar czf "$tmp/photos.tgz" -C "$LIVE_BYTES" . || fail "tar photos"
else
  : > "$tmp/.keep"; tar czf "$tmp/photos.tgz" -C "$tmp" .keep || fail "tar empty photos"
fi
aws s3 cp "$tmp/photos.tgz" "s3://$BUCKET/data/photos.tgz" --region "$AWS_REGION" || fail "upload photos"

echo "UPLOAD OK src=src/wine-diary-src.tgz dump=data/latest.trig photos=data/photos.tgz"
