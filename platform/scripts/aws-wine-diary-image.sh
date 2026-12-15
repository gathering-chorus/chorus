#!/usr/bin/env bash
# aws-wine-diary-image.sh (#5125 AC3) — the box boots from a PREBUILT image, never compiles on-box.
#
# #5115 builds the diary on the box: a ~40-min `cargo build --release` (oxigraph RocksDB) after a
# rustup+clang toolchain install. AC3 removes that from the boot path: `bake` snapshots the
# fully-provisioned box (binary + CSS + systemd units already baked in) into an AMI, and `resolve`
# hands the newest prebuilt AMI to the launch. If no prebuilt image exists, `resolve` REFUSES — it
# never falls back to compiling (the AC3 NEGATIVE PROOF). No wine-diary repo change: the image is
# snapshotted from what #5115 already produced.
set -euo pipefail

AMI_NAME="${WD_AMI_NAME:-wine-diary-test-prebuilt}"
IID="${WD_INSTANCE_ID:-i-0bda1b28730bbfa47}"
PROJECT="wine-diary-test"

cmd="${1:-}"
case "$cmd" in
  bake)
    # one-time (or on a dependency bump): snapshot the provisioned box into a prebuilt AMI.
    ami=$(aws ec2 create-image --instance-id "$IID" \
      --name "$AMI_NAME-$(date +%Y%m%d%H%M%S)" --no-reboot \
      --tag-specifications "ResourceType=image,Tags=[{Key=Project,Value=$PROJECT}]" \
      --query ImageId --output text) || { echo "bake failed"; exit 1; }
    echo "baked $ami"
    ;;
  resolve)
    # print the newest prebuilt AMI id, or REFUSE (never compile) when none exists.
    ami=$(aws ec2 describe-images --owners self \
      --filters "Name=tag:Project,Values=$PROJECT" "Name=name,Values=$AMI_NAME-*" \
      --query 'reverse(sort_by(Images,&CreationDate))[0].ImageId' --output text 2>/dev/null || echo "None")
    if [ -z "$ami" ] || [ "$ami" = "None" ]; then
      echo "REFUSED: no prebuilt image ($AMI_NAME-*) — the box boots from a baked AMI and never compiles. Run 'bake' first."
      exit 1
    fi
    echo "$ami"
    ;;
  *)
    echo "usage: $(basename "$0") bake | resolve"
    exit 2
    ;;
esac
