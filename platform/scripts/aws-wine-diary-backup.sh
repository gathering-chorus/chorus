#!/usr/bin/env bash
# aws-wine-diary-backup.sh {backup|restore-check} (#5115 AC3) — off-box backup of the diary's data to
# S3 + a restore check. The diary already writes a nightly pair at 04:00 to /Users/wine-diary/backups
# (wine-diary_<ts>.trig + wine-diary-bytes_<ts>.tar.gz, world-readable). `backup` uploads the NEWEST such
# pair to s3://<bucket>/backups/<UTC-date>/ — it does NOT open the live store, which is single-writer and
# held by the running diary (Wren 2026-12-13 18:11). `restore-check` pulls the LATEST dated dump, loads it
# into a scratch EMBEDDED store (proving it parses + loads), and counts Bottle-typed subjects in that same
# dump, asserting >=1 — no non-existent `count` subcommand (wine-diary-api main.rs:615-624 takes only
# `load <file>` | `dump <file>`). Runs as the pipeline account (jeffbridwell). No secrets printed.
set -uo pipefail
# #5175 — this runs unattended (pipeline/cron). Guarantee CHORUS_BIN so the
# wine-diary-api bin resolves through the team bin dir (chorus-env-setup), not a
# raw $HOME/.chorus an account that does not own canonical would read empty (#4535).
[ -n "${CHORUS_BIN:-}" ] || . "$(cd "$(dirname "$0")" && pwd)/chorus-env-setup.sh"
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}" AWS_REGION="${AWS_REGION:-us-east-1}"
BUCKET="${WD_BUCKET:-wine-diary-test-backups}"
BIN="${WINE_DIARY_API_BIN:-${CHORUS_BIN:?CHORUS_BIN unset after sourcing chorus-env-setup.sh — cannot resolve wine-diary-api bin}/wine-diary-api}"
NIGHTLY_DIR="${WINE_DIARY_BACKUP_DIR:-/Users/wine-diary/backups}"
# the type IRI that marks one bottle in the dump (model NS — the same namespace the restore loads under)
BOTTLE_TYPE='a <https://jeffbridwell.com/wine-diary#Bottle>'
note(){ echo "backup: $*"; }

case "${1:-backup}" in
  backup)
    day=$(date -u +%Y-%m-%d); pfx="backups/$day"
    # newest nightly pair the diary already produced — no live-store open (single-writer, held by the diary)
    trig=$(ls -t "$NIGHTLY_DIR"/wine-diary_*.trig 2>/dev/null | head -1)
    [ -n "$trig" ] || { echo "FAIL: no nightly dump under $NIGHTLY_DIR — the 04:00 backup did not land"; exit 1; }
    photos=$(ls -t "$NIGHTLY_DIR"/wine-diary-bytes_*.tar.gz 2>/dev/null | head -1)
    aws s3 cp "$trig" "s3://$BUCKET/$pfx/dump.trig" --region "$AWS_REGION" || { echo "FAIL: upload dump"; exit 1; }
    note "uploaded dump $(basename "$trig") -> s3://$BUCKET/$pfx/dump.trig"
    if [ -n "$photos" ]; then
      aws s3 cp "$photos" "s3://$BUCKET/$pfx/photos.tgz" --region "$AWS_REGION" || { echo "FAIL: upload photos"; exit 1; }
      note "uploaded photos $(basename "$photos")"
    else
      echo "WARN: no nightly photos tar found under $NIGHTLY_DIR — uploaded dump only"
    fi
    echo "BACKUP OK $day"
    ;;
  restore-check)
    latest=$(aws s3api list-objects-v2 --bucket "$BUCKET" --prefix backups/ \
      --query 'sort_by(Contents,&LastModified)[-1].Key' --output text 2>/dev/null)
    [ -n "$latest" ] && [ "$latest" != "None" ] || { echo "FAIL: no backup under s3://$BUCKET/backups/ — a missing night is red"; exit 1; }
    note "latest backup object: $latest"
    # Freshness (Wren #5115): the latest backup's dated prefix (backups/<UTC-date>/...) must be today or
    # yesterday (UTC). Without this, a missed night never reddens — the newest-by-mtime object keeps
    # passing on a stale copy once any backup exists. A stale latest = last night's backup did not land.
    key_date=$(printf '%s\n' "$latest" | sed -n 's#^backups/\([0-9]\{4\}-[0-9]\{2\}-[0-9]\{2\}\)/.*#\1#p')
    today=$(date -u +%Y-%m-%d)
    yday=$(date -u -v-1d +%Y-%m-%d 2>/dev/null || date -u -d 'yesterday' +%Y-%m-%d)
    [ "$key_date" = "$today" ] || [ "$key_date" = "$yday" ] || { echo "FAIL: latest backup $latest is stale (dated ${key_date:-unknown}, not $today or $yday UTC) — last night's backup did not land"; exit 1; }
    scratch=$(mktemp -d); trap 'rm -rf "$scratch"' EXIT
    aws s3 cp "s3://$BUCKET/$(dirname "$latest")/dump.trig" "$scratch/dump.trig" --region "$AWS_REGION" || { echo "FAIL: pull dump"; exit 1; }
    # prove it parses + loads into a real embedded store (load is a genuine subcommand; refuses a non-embedded store)
    WINE_DIARY_STORE_KIND=embedded WINE_DIARY_STORE_PATH="$scratch/store" "$BIN" load "$scratch/dump.trig" || { echo "FAIL: restore load"; exit 1; }
    # count bottles in the dump we just loaded — Bottle-typed subjects, no non-existent subcommand
    n=$(grep -cF "$BOTTLE_TYPE" "$scratch/dump.trig")
    note "restored bottles: $n"
    [ "${n:-0}" -ge 1 ] || { echo "FAIL: restored dump has no bottles"; exit 1; }
    echo "RESTORE OK ($n bottles)"
    ;;
  *) echo "usage: $0 {backup|restore-check}"; exit 2 ;;
esac
