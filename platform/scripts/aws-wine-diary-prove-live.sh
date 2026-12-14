#!/usr/bin/env bash
# aws-wine-diary-prove-live.sh (#5115 AC2) — the ONE live proof, run as jeffbridwell.
# This IS the on-demand command Wren asked to commit: the same command starts the box later.
# It pins an absolute creds path (no HOME dependency), uploads the inputs, then runs the box end to
# end via oncall.sh: start -> build -> sign in -> list bottles -> stop (oncall self-cleans on exit).
#
# GATED so the live path runs ONCE in this card's cicd and NEVER on the nightly suite (Kade: nightly
# `all` is a superset of the diff, so it PLANS prove-live too — the distinguisher is the env opt-in,
# not scope). It runs the real EC2 proof only when passed `--live` or when the live flag is set; the
# cicd prove step passes it, the nightly suite does not. Otherwise it prints SKIP and exits 0, so a
# scope=all nightly never spins a box. (A skip is not a pass — the pass is the `--live` run.)
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
if [ "${1:-}" != "--live" ] && [ "${RUN_LIVE_AWS:-}" != "1" ]; then
  echo "prove-live: SKIP (pass --live to run the real EC2 proof — no EC2 spun)"
  exit 0
fi
# Tee the whole live chain to a world-readable log so the real error is readable off-box: the chorus
# test-event logger redacts the bats output ("no reason captured"), and the inner oncall/provision
# output lives only in the bats capture, so without this a failure is invisible from another account.
LOG="${WD_PROVE_LOG:-/tmp/5115-prove-live.log}"
{ : > "$LOG"; } 2>/dev/null && chmod a+r "$LOG" 2>/dev/null || true
exec > >(tee -a "$LOG") 2>&1
echo "prove-live: live proof start $(date -u +%FT%TZ 2>/dev/null)"
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}"
export AWS_REGION="${AWS_REGION:-us-east-1}"
export AWS_SHARED_CREDENTIALS_FILE="${AWS_SHARED_CREDENTIALS_FILE:-/Users/jeffbridwell/.aws/credentials}"
export RUN_LIVE_AWS=1

# oncall provisions the bucket first, then uploads the inputs (aws-wine-diary-upload-inputs.sh), then
# starts the box and fetches them — so prove-live just hands oncall the input keys and the creds.
WD_SRC_KEY="${WD_SRC_KEY:-src/wine-diary-src.tgz}" \
WD_DUMP_KEY="${WD_DUMP_KEY:-data/latest.trig}" \
WD_PHOTOS_KEY="${WD_PHOTOS_KEY:-data/photos.tgz}" \
  bash "$here/aws-wine-diary-oncall.sh" || { echo "prove-live: FAIL oncall"; exit 1; }

echo "PROVE-LIVE OK"
