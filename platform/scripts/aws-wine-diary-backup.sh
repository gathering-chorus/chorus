#!/usr/bin/env bash
# aws-wine-diary-backup.sh {backup|restore-check} (#5115 AC3) — nightly backup of the diary's data to
# S3 + a restore check. DEFAULT shape (Wren 16:35: default, BQ corrects): `backup` dumps the live diary
# (wine-diary-api dump, TriG) + tars its photos and uploads to s3://<bucket>/backups/<UTC-date>/;
# `restore-check` pulls the LATEST dated backup into a scratch embedded store and verifies it loads with
# >=1 bottle. Runs as the account that can read the diary's store (wine-diary user / pipeline). No secrets printed.
set -uo pipefail
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}" AWS_REGION="${AWS_REGION:-us-east-1}"
BUCKET="${WD_BUCKET:-wine-diary-test-backups}"
BIN="${WINE_DIARY_API_BIN:-$HOME/.chorus/bin/wine-diary-api}"
note(){ echo "backup: $*"; }

case "${1:-backup}" in
  backup)
    day=$(date -u +%Y-%m-%d); pfx="backups/$day"
    tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
    "$BIN" dump > "$tmp/dump.trig" || { echo "FAIL: dump"; exit 1; }
    tar czf "$tmp/photos.tgz" -C "${WINE_DIARY_SERVER_BYTES_DIR:-$HOME/.gathering/wine-diary/bytes}" . 2>/dev/null || true
    aws s3 cp "$tmp/dump.trig" "s3://$BUCKET/$pfx/dump.trig" --region "$AWS_REGION" || { echo "FAIL: upload dump"; exit 1; }
    aws s3 cp "$tmp/photos.tgz" "s3://$BUCKET/$pfx/photos.tgz" --region "$AWS_REGION" || true
    note "uploaded s3://$BUCKET/$pfx/"
    echo "BACKUP OK $day"
    ;;
  restore-check)
    latest=$(aws s3api list-objects-v2 --bucket "$BUCKET" --prefix backups/ \
      --query 'sort_by(Contents,&LastModified)[-1].Key' --output text 2>/dev/null)
    [ -n "$latest" ] && [ "$latest" != "None" ] || { echo "FAIL: no backup under s3://$BUCKET/backups/ — a missing night is red"; exit 1; }
    note "latest backup object: $latest"
    scratch=$(mktemp -d); trap 'rm -rf "$scratch"' EXIT
    aws s3 cp "s3://$BUCKET/$(dirname "$latest")/dump.trig" "$scratch/dump.trig" --region "$AWS_REGION" || { echo "FAIL: pull dump"; exit 1; }
    WINE_DIARY_STORE_KIND=embedded WINE_DIARY_STORE_PATH="$scratch/store" "$BIN" load "$scratch/dump.trig" || { echo "FAIL: restore load"; exit 1; }
    n=$(WINE_DIARY_STORE_KIND=embedded WINE_DIARY_STORE_PATH="$scratch/store" "$BIN" count bottles 2>/dev/null || echo 0)  # DEFAULT count cmd — BQ confirm
    note "restored bottles: $n"
    [ "${n:-0}" -ge 1 ] && echo "RESTORE OK ($n bottles)" || { echo "FAIL: restore has no bottles"; exit 1; }
    ;;
  *) echo "usage: $0 {backup|restore-check}"; exit 2 ;;
esac
