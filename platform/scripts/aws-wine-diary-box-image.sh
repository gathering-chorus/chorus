#!/usr/bin/env bash
# aws-wine-diary-box-image.sh — BUILD ONCE per source, on a SEPARATE large build machine (#5149 AC1).
#
# #5125 built the diary on the serving box (t4g.small, -j1): ~40 min per diary change (measured 12-21).
# #5149 (Jeff 12-21 "40 minutes seems long… cant we give the build more juice"): the build runs on its
# own large arm64 machine, launched for the build and TERMINATED after, so the serving box is never
# building and never resized. The pipeline's AWS account already has ec2:RunInstances, iam:PassRole and
# ec2:TerminateInstances (aws-wine-diary-preflight.sh); it has no ec2:ModifyInstanceAttribute, so a
# resize of the serving box would need an IAM change only Jeff can make. A separate machine needs none.
#
# The artifact is unchanged: the binary in S3 under bin/wine-diary-api-<source content hash>, which
# every Start installs (box-deploy refuses a miss and never compiles). Compiled dependencies are kept in
# S3 under cache/target-<sha256 of Cargo.lock>.tgz, so a diary change rebuilds only the diary's crates.
#
# A build machine never outlives the build: the EXIT trap terminates it, the machine shuts itself down
# after WD_BUILD_WATCHDOG_MIN minutes (default 90), and it is launched with shutdown = terminate, so even
# a Mac that dies mid-build leaves nothing billing.
set -uo pipefail
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}" AWS_REGION="${AWS_REGION:-us-east-1}"
HERE="$(cd "$(dirname "$0")" && pwd)"
BUCKET="${WD_BUCKET:-wine-diary-test-backups}"
TYPE="${WD_BUILD_TYPE:-c7g.4xlarge}"              # 16 arm64 cores, same architecture as the t4g box
PROFILE_NAME="${WD_BUILD_PROFILE:-wine-diary-test-instance}"
WATCHDOG_MIN="${WD_BUILD_WATCHDOG_MIN:-90}"
note(){ echo "box-image: $*"; }

case "${1:-}" in
  provision-and-bake)
    t0=$(date +%s)
    sha="${WD_SRC_HASH:-}"
    [ -n "$sha" ] || sha=$(bash "$HERE/aws-wine-diary-image.sh" hash) || { echo "box-image: could not compute the source content hash" >&2; exit 1; }
    [ -n "$sha" ] || { echo "box-image: empty source content hash — refusing" >&2; exit 1; }
    binkey="bin/wine-diary-api-$sha"

    note "upload Library's release source to S3 (the build machine fetches it)"
    bash "$HERE/aws-wine-diary-upload-inputs.sh" || { echo "upload-inputs failed" >&2; exit 1; }

    ami=$(aws ec2 describe-images --owners amazon \
      --filters "Name=name,Values=al2023-ami-2023.*-arm64" "Name=state,Values=available" \
      --query 'sort_by(Images,&CreationDate)[-1].ImageId' --output text 2>/dev/null)
    [ -n "$ami" ] && [ "$ami" != None ] || { echo "box-image: no AL2023 arm64 image found" >&2; exit 1; }
    subnet=$(aws ec2 describe-subnets --filters "Name=default-for-az,Values=true" \
      --query 'Subnets[0].SubnetId' --output text 2>/dev/null)
    [ -n "$subnet" ] && [ "$subnet" != None ] || { echo "box-image: no default subnet found" >&2; exit 1; }

    note "launch a $TYPE build machine (terminated after the build)"
    # the watchdog is armed at boot by user-data, before any SSM step, so a Mac that dies right after the
    # launch still leaves a machine that shuts itself down (shutdown = terminate) within WATCHDOG_MIN.
    # #5153 AC4: plain text. The AWS CLI base64-encodes --user-data itself; encoding it here as well
    # handed cloud-init a base64 string instead of a script, so the watchdog never armed.
    ud=$(printf '#!/bin/bash\nshutdown -h +%s\n' "$WATCHDOG_MIN")
    rierr=$(mktemp)
    # tagged wine-diary-build, NOT wine-diary-test: share.sh and box-deploy find the serving box by its
    # tag, so the build machine can never be mistaken for it.
    iid=$(aws ec2 run-instances --image-id "$ami" --instance-type "$TYPE" --subnet-id "$subnet" \
      --iam-instance-profile Name="$PROFILE_NAME" \
      --instance-initiated-shutdown-behavior terminate --user-data "$ud" \
      --block-device-mappings 'DeviceName=/dev/xvda,Ebs={VolumeSize=40,VolumeType=gp3,DeleteOnTermination=true}' \
      --tag-specifications 'ResourceType=instance,Tags=[{Key=Project,Value=wine-diary-build}]' \
                           'ResourceType=volume,Tags=[{Key=Project,Value=wine-diary-build}]' \
      --query 'Instances[0].InstanceId' --output text 2>"$rierr")
    [ -n "$iid" ] && [ "$iid" != None ] || { echo "box-image: could not launch the build machine: $(head -c 400 "$rierr")" >&2; rm -f "$rierr"; exit 1; }
    rm -f "$rierr"
    # the build machine is terminated on ANY exit of this script. NEGATIVE PROOF: aws-wine-diary-image.bats
    # "box-image TERMINATES the build machine when a step fails".
    trap 'aws ec2 terminate-instances --instance-ids "$iid" >/dev/null 2>&1 || echo "box-image: WARNING could not terminate $iid" >&2' EXIT
    trap 'exit 1' INT TERM   # a signal exits, and EXIT terminates the machine once
    note "build machine $iid; wait for it and its SSM agent"
    aws ec2 wait instance-running --instance-ids "$iid" 2>/dev/null || true
    online=""
    for _ in $(seq 1 60); do
      [ "$(aws ssm describe-instance-information --filters "Key=InstanceIds,Values=$iid" --query 'InstanceInformationList[0].PingStatus' --output text 2>/dev/null)" = Online ] && { online=1; break; }
      sleep 5
    done
    [ -n "$online" ] || { echo "box-image: SSM agent never came Online on $iid" >&2; exit 1; }

    # shellcheck source=lib/aws-wine-diary-ssm.sh
    source "$HERE/lib/aws-wine-diary-ssm.sh"
    ssm_run "ensure build toolchain" 'command -v cargo >/dev/null || (sudo dnf -y install gcc gcc-c++ clang cmake make >/dev/null 2>&1; curl -sSf https://sh.rustup.rs | sh -s -- -y >/dev/null 2>&1); ~/.cargo/bin/cargo --version' || exit 1
    ssm_run "fetch source" "set -e; aws s3 cp s3://$BUCKET/${WD_SRC_KEY:-src/wine-diary-src.tgz} /tmp/src.tgz --region $AWS_REGION; sudo mkdir -p /opt/wine-diary; sudo chown \$(id -u) /opt/wine-diary; tar xzf /tmp/src.tgz -C /opt/wine-diary; sed -i 's#\.\./\.\./\.\./chorus/platform/services/chorus-oidc#/opt/wine-diary/_vendor/chorus/platform/services/chorus-oidc#' /opt/wine-diary/api/Cargo.toml; ls /opt/wine-diary/api/Cargo.lock" || exit 1
    # compiled dependencies, keyed by Cargo.lock AND the compiler (a fresh machine installs the latest
    # stable Rust): a hit skips rebuilding oxigraph/RocksDB; a miss is fine. Then every source file is
    # touched, so cargo always rebuilds the diary and vendored crates over the cache (the archive's old
    # times could make it judge them fresh), and the cached binary is removed so only this build counts.
    ssm_run "restore compiled dependencies" "cd /opt/wine-diary/api; k=cache/target-\$( { cat Cargo.lock; ~/.cargo/bin/rustc -V; } | sha256sum | cut -c1-64).tgz; echo \$k > /tmp/depkey; if aws s3 cp s3://$BUCKET/\$k /tmp/target.tgz --region $AWS_REGION >/dev/null 2>&1; then tar xzf /tmp/target.tgz && echo deps-hit; else echo deps-miss; fi; find /opt/wine-diary -path '*/target' -prune -o -type f -exec touch {} +; rm -f target/release/wine-diary-api" || exit 1
    ssm_run "cargo build --release" 'set -o pipefail; cd /opt/wine-diary/api && ~/.cargo/bin/cargo build --release -j"$(nproc)" 2>&1 | tail -8 && test -f target/release/wine-diary-api' 480 || exit 1
    # the S3 binary IS the artifact: a failed write means nothing was built, so FAIL LOUD.
    ssm_run "cache binary to S3" "aws s3 cp /opt/wine-diary/api/target/release/wine-diary-api s3://$BUCKET/$binkey --region $AWS_REGION" \
      || { echo "box-image: FAILED to cache the built binary to S3 — the artifact did not persist" >&2; exit 1; }
    ssm_run "save compiled dependencies" "cd /opt/wine-diary/api; k=\$(cat /tmp/depkey); aws s3api head-object --bucket $BUCKET --key \$k >/dev/null 2>&1 && echo deps-kept || { tar czf /tmp/target.tgz target && aws s3 cp /tmp/target.tgz s3://$BUCKET/\$k --region $AWS_REGION >/dev/null && echo deps-saved; }" \
      || note "WARNING: could not save compiled dependencies (the next build is slower, not wrong)"
    note "built $binkey in $(( $(date +%s) - t0 )) s on $TYPE; the build machine is terminated on exit"
    ;;
  *)
    echo "usage: $(basename "$0") provision-and-bake"
    exit 2
    ;;
esac
