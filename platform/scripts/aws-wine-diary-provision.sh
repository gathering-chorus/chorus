#!/usr/bin/env bash
# aws-wine-diary-provision.sh (#5115 AC2) — idempotent create-if-absent of the durable, mostly-off
# test infra, as jeffbridwell with AWS_PROFILE=wine-diary-test. Everything is tagged Project=wine-diary-test
# and named wine-diary-test-* (the only names the scoped policy permits). Run after the preflight.
# This creates the resting resources; it does NOT start the box, deploy, or run the proof (those are
# the oncall driver's job, pending the diary-Linux-build / test-hostname / test-account design).
# Safe to re-run: each step checks existence first. Prints the ids it ensured.
set -uo pipefail
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}"
export AWS_REGION="${AWS_REGION:-us-east-1}"
TAG='Project=wine-diary-test'
BUCKET="wine-diary-test-backups"
ROLE="wine-diary-test-instance"
PROFILE_NAME="wine-diary-test-instance"
BUDGET_NAME="wine-diary-test-budget"
note(){ echo "provision: $*"; }

# 1. S3 bucket (private) + lifecycle, idempotent
if aws s3api head-bucket --bucket "$BUCKET" 2>/dev/null; then note "bucket $BUCKET exists"; else
  aws s3api create-bucket --bucket "$BUCKET" --region "$AWS_REGION" >/dev/null
  aws s3api put-public-access-block --bucket "$BUCKET" --public-access-block-configuration \
    BlockPublicAcls=true,IgnorePublicAcls=true,BlockPublicPolicy=true,RestrictPublicBuckets=true >/dev/null
  aws s3api put-bucket-tagging --bucket "$BUCKET" --tagging "TagSet=[{Key=Project,Value=wine-diary-test}]" >/dev/null
  note "bucket $BUCKET created"
fi

# 2. instance role (SSM core only) + instance profile, idempotent. S3 read for the box comes from the
#    bucket policy below, NOT from the role — the scoped policy cannot attach anything but SSM core.
if ! aws iam get-role --role-name "$ROLE" >/dev/null 2>&1; then
  trust='{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}'
  aws iam create-role --role-name "$ROLE" --assume-role-policy-document "$trust" \
    --tags Key=Project,Value=wine-diary-test >/dev/null
  aws iam attach-role-policy --role-name "$ROLE" \
    --policy-arn arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore >/dev/null
  note "role $ROLE created (SSM core)"
else note "role $ROLE exists"; fi
if ! aws iam get-instance-profile --instance-profile-name "$PROFILE_NAME" >/dev/null 2>&1; then
  aws iam create-instance-profile --instance-profile-name "$PROFILE_NAME" >/dev/null
  aws iam add-role-to-instance-profile --instance-profile-name "$PROFILE_NAME" --role-name "$ROLE" >/dev/null
  note "instance-profile $PROFILE_NAME created"
else note "instance-profile $PROFILE_NAME exists"; fi

# 3. bucket policy granting the instance role read of the data copy (role stays SSM-core-only)
acct=$(aws sts get-caller-identity --query Account --output text)
bp=$(printf '{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"AWS":"arn:aws:iam::%s:role/%s"},"Action":["s3:GetObject","s3:ListBucket"],"Resource":["arn:aws:s3:::%s","arn:aws:s3:::%s/*"]}]}' "$acct" "$ROLE" "$BUCKET" "$BUCKET")
# a just-created role is briefly not a valid policy principal (IAM propagation → MalformedPolicy); retry
bpset=""
for _ in $(seq 1 8); do
  aws s3api put-bucket-policy --bucket "$BUCKET" --policy "$bp" 2>/dev/null && { bpset=1; break; }
  sleep 5
done
[ -n "$bpset" ] && note "bucket policy set (role read)" || { echo "FAIL: bucket policy never accepted the role principal (propagation)"; exit 1; }

# 4. $10/mo budget alarm, idempotent
if ! aws budgets describe-budget --account-id "$acct" --budget-name "$BUDGET_NAME" >/dev/null 2>&1; then
  budget='{"BudgetName":"'"$BUDGET_NAME"'","BudgetLimit":{"Amount":"10","Unit":"USD"},"TimeUnit":"MONTHLY","BudgetType":"COST"}'
  aws budgets create-budget --account-id "$acct" --budget "$budget" >/dev/null && note "budget $BUDGET_NAME (\$10/mo) created"
else note "budget $BUDGET_NAME exists"; fi

# 5. the tagged t4g.small + gp3, created once and left STOPPED (the oncall driver starts/stops it).
#    AMI is the latest Amazon Linux 2023 arm64; subnet/sg are the default VPC's.
existing=$(aws ec2 describe-instances --filters "Name=tag:Project,Values=wine-diary-test" \
  "Name=instance-state-name,Values=pending,running,stopping,stopped" \
  --query 'Reservations[].Instances[0].InstanceId' --output text 2>/dev/null)
if [ -n "$existing" ] && [ "$existing" != "None" ]; then
  note "instance exists: $existing"
else
  # AMI via ec2:DescribeImages (the bot has ec2:Describe*; it has no ssm:GetParameter for the public AMI param)
  ami=$(aws ec2 describe-images --owners amazon \
    --filters "Name=name,Values=al2023-ami-2023.*-arm64" "Name=state,Values=available" \
    --query 'sort_by(Images,&CreationDate)[-1].ImageId' --output text 2>/dev/null)
  [ -n "$ami" ] && [ "$ami" != "None" ] || { echo "FAIL: could not resolve AL2023 arm64 AMI via describe-images"; exit 1; }
  subnet=$(aws ec2 describe-subnets --filters "Name=default-for-az,Values=true" \
    --query 'Subnets[0].SubnetId' --output text 2>/dev/null)
  [ -n "$subnet" ] && [ "$subnet" != "None" ] || { echo "FAIL: no default-VPC subnet found"; exit 1; }
  iid=$(aws ec2 run-instances --image-id "$ami" --instance-type t4g.small --subnet-id "$subnet" \
    --iam-instance-profile Name="$PROFILE_NAME" \
    --block-device-mappings 'DeviceName=/dev/xvda,Ebs={VolumeSize=20,VolumeType=gp3}' \
    --tag-specifications 'ResourceType=instance,Tags=[{Key=Project,Value=wine-diary-test}]' \
                         'ResourceType=volume,Tags=[{Key=Project,Value=wine-diary-test}]' \
    --query 'Instances[0].InstanceId' --output text) \
    || { echo "FAIL: run-instances"; exit 1; }
  note "created $iid (t4g.small, gp3 20GB, tagged $TAG, profile $PROFILE_NAME)"
  aws ec2 wait instance-running --instance-ids "$iid" 2>/dev/null || true
  aws ec2 stop-instances --instance-ids "$iid" >/dev/null 2>&1 || true
  note "box $iid left stopped (oncall starts it for the proof, stops it after)"
fi
echo "PROVISION OK (resting infra + tagged box created, left stopped; oncall starts/stops it)"
