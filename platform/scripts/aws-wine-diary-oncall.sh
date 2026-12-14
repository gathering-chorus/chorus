#!/usr/bin/env bash
# aws-wine-diary-oncall.sh (#5115 AC2) — the ON-DEMAND proof. Runs as jeffbridwell with
# AWS_PROFILE=wine-diary-test, ONCE in this card's /cw (RUN_LIVE_AWS=1), then on demand. It starts the
# mostly-off box, builds + deploys the diary ON the box (BQ 16:00: AL2023 ARM64, 2GB swapfile,
# cargo build --release -j1 for oxigraph's C++ RocksDB, vendor chorus-oidc, cache the binary on S3 so
# re-runs skip compiling), copies the data up, reaches it over an SSM port-forward (no new DNS — Wren),
# signs in as the crawler test member (sign-in via Kade's handoff, never printed) + lists bottles, then
# STOPS the box. Library is never touched. A trap stops the box on EXIT, success or fail.
set -uo pipefail
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}" AWS_REGION="${AWS_REGION:-us-east-1}"
HERE="$(cd "$(dirname "$0")" && pwd)"
note(){ echo "oncall: $*"; }

# This is the LIVE proof arm. It runs only when opted in (the card's /cw sets RUN_LIVE_AWS=1); the
# nightly and every other card leave it unset, so they never touch AWS. A skip is NOT a pass — AC2's
# bats records this arm as skipped unless RUN_LIVE_AWS=1 (the one real run is the recorded evidence).
[ "${RUN_LIVE_AWS:-}" = "1" ] || { echo "oncall: RUN_LIVE_AWS unset — live proof arm not run"; exit 0; }

iid=""
stop_box(){ [ -n "$iid" ] && { note "stopping $iid"; aws ec2 stop-instances --instance-ids "$iid" >/dev/null 2>&1 || true; }; }
trap stop_box EXIT

# 0. preflight (sts + simulate + run-instances dry-run) then resting infra (create-if-absent)
"$HERE/aws-wine-diary-preflight.sh" || { echo "FAIL preflight"; exit 1; }
"$HERE/aws-wine-diary-provision.sh" || { echo "FAIL provision"; exit 1; }

# 0b. upload the box's inputs (source + vendored chorus-oidc + newest nightly backup pair) to the
#     NOW-provisioned bucket, before box-deploy fetches them (provision must run first).
"$HERE/aws-wine-diary-upload-inputs.sh" || { echo "FAIL upload-inputs"; exit 1; }

# 1. start the tagged box, wait for it + SSM
iid=$(aws ec2 describe-instances --filters Name=tag:Project,Values=wine-diary-test \
  Name=instance-state-name,Values=pending,running,stopping,stopped \
  --query 'Reservations[].Instances[0].InstanceId' --output text)
[ -n "$iid" ] && [ "$iid" != "None" ] || { echo "FAIL: no tagged instance after provision"; exit 1; }
aws ec2 start-instances --instance-ids "$iid" >/dev/null; note "starting $iid"
aws ec2 wait instance-running --instance-ids "$iid"
online=""
for _ in $(seq 1 30); do
  online=$(aws ssm describe-instance-information --filters Key=InstanceIds,Values="$iid" \
    --query 'InstanceInformationList[0].PingStatus' --output text 2>/dev/null || true)
  [ "$online" = "Online" ] && break; sleep 10
done
[ "$online" = "Online" ] || { echo "FAIL: SSM not Online for $iid"; exit 1; }
note "SSM online for $iid"

# 2. build + deploy the diary ON the box (BQ's path), cache binary on S3. The SSM commands live in the
#    box-deploy sub-script so this driver stays readable; it is sent via ssm send-command.
"$HERE/aws-wine-diary-box-deploy.sh" "$iid" || { echo "FAIL: build/deploy on the box"; exit 1; }

# 3. reach the box over an SSM port-forward (no new DNS — Wren): diary :3510 + sign-in :3001 -> localhost.
#    Opened by the prove sub-script (it owns the session lifetime) so the forward closes with the proof.

# 4. prove on the AWS copy: sign in as the crawler test member (handoff via Kade, never printed) and
#    list bottles. Fails loud if the sign-in handoff env is not provided.
"$HERE/aws-wine-diary-prove.sh" "$iid" || { echo "FAIL: sign-in + list bottles on the AWS copy"; exit 1; }

note "AC2 proof ok — started the box, signed in + listed bottles on the AWS copy, Library untouched"
echo "ONCALL OK"
# trap stop_box runs here, stopping the box
