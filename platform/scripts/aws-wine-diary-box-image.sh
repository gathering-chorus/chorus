#!/usr/bin/env bash
# aws-wine-diary-box-image.sh (#5125 AC3) — BUILD ONCE per source: provision the AWS box in BAKE mode so
# box-deploy compiles the diary and caches the binary to S3 under the DETERMINISTIC content-hash key.
# This is the ONE place the ~40-min compile runs — OUTSIDE the cicd per-unit cap. It is run OUT-OF-BAND
# with AWS access (a Jeff touch) until a generated pipeline that triggers it on diary-land + nightly
# lands (ADR-062: a dagu pipeline must be chorus-make-generated — that is a follow-up on Wren's list).
# Every later START (the live arm) hits that S3 binary via `image.sh resolve` and never compiles.
#
# No AMI / no ec2:CreateImage (Wren 2026-12-17): the artifact is the S3 binary, which the bot role can
# already write; a bootable AMI recovery-copy is a separate IAM-gated follow-up on Wren's list. The box
# is ALWAYS stopped on exit by the trap below, so a failed build never leaves it running and billing.
set -uo pipefail
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}" AWS_REGION="${AWS_REGION:-us-east-1}"
HERE="$(cd "$(dirname "$0")" && pwd)"
note(){ echo "box-image: $*"; }

# stop the box via the shared teardown (stops the tunnel then stop-instances) — no duplicate stop logic.
stop_box(){ bash "$HERE/aws-wine-diary-share.sh" down >/dev/null 2>&1 || true; }

case "${1:-}" in
  provision-and-bake)
    note "upload current source to S3 (so the content-hash + cache key match the live arm)"
    bash "$HERE/aws-wine-diary-upload-inputs.sh" || { echo "upload-inputs failed" >&2; exit 1; }
    iid=$(aws ec2 describe-instances --filters Name=tag:Project,Values=wine-diary-test \
      --query 'Reservations[0].Instances[0].InstanceId' --output text 2>/dev/null)
    [ -n "$iid" ] && [ "$iid" != None ] || { echo "no wine-diary-test box" >&2; exit 1; }
    # the box is about to run: stop it on ANY exit of this script — the sole stop path (no DAG now).
    # NEGATIVE PROOF: aws-wine-diary-image.bats "box-image STOPS the box when a step fails" stubs AWS,
    # fails ec2 start-instances right after this trap arms, and asserts ec2:stop-instances IS logged —
    # remove/no-op this trap and that test reds (no stop-instances). The suite is NOT AWS-callless.
    trap 'stop_box' EXIT INT TERM
    note "start box $iid"
    aws ec2 start-instances --instance-ids "$iid" >/dev/null 2>&1 || { echo "box start failed" >&2; exit 1; }
    aws ec2 wait instance-running --instance-ids "$iid" 2>/dev/null || true
    note "wait for the SSM agent to come Online"
    online=""
    for _ in $(seq 1 60); do
      [ "$(aws ssm describe-instance-information --filters "Key=InstanceIds,Values=$iid" --query 'InstanceInformationList[0].PingStatus' --output text 2>/dev/null)" = Online ] && { online=1; break; }
      sleep 5
    done
    [ -n "$online" ] || { echo "SSM agent never came Online on $iid" >&2; exit 1; }
    # BAKE mode: box-deploy compiles the diary and caches the binary to S3 (content-hash key). This is
    # the one-time ~40-min build; every later start installs the cached binary and never compiles.
    note "build (BAKE mode): box-deploy compiles + caches the binary to S3 under the content-hash key"
    WD_SRC_KEY="${WD_SRC_KEY:-src/wine-diary-src.tgz}" WD_BOX_MODE=bake \
      bash "$HERE/aws-wine-diary-box-deploy.sh" "$iid" || { echo "box-deploy (build) failed" >&2; exit 1; }
    note "build-cache OK — the S3 binary for this source now exists; the box will be stopped on exit"
    ;;
  *)
    echo "usage: $(basename "$0") provision-and-bake"
    exit 2
    ;;
esac
