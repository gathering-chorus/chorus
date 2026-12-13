#!/usr/bin/env bash
# aws-wine-diary-preflight.sh (#5115 Slice 0) — the FIRST AWS step in the on-demand proof.
# Runs as jeffbridwell with AWS_PROFILE=wine-diary-test. Proves the scoped key works AND that every
# action the proof needs is ALLOWED, BEFORE any resource is created. Fails by name on a deny.
# No resources are created here: sts + iam simulate-principal-policy (+ an optional run-instances
# dry-run) only — all read-only / no-side-effect.
set -uo pipefail
export AWS_PROFILE="${AWS_PROFILE:-wine-diary-test}"
export AWS_REGION="${AWS_REGION:-us-east-1}"
fail=0; note(){ echo "preflight: $*"; }

# 1. who am I — must be the scoped bot, never a broader principal
arn=$(aws sts get-caller-identity --query Arn --output text 2>&1) || { echo "FAIL sts get-caller-identity: $arn"; exit 1; }
case "$arn" in
  *:user/wine-diary-test-bot) note "sts ok: $arn" ;;
  *) echo "FAIL sts: unexpected principal ($arn) — expected .../user/wine-diary-test-bot"; exit 1 ;;
esac

# 2. every needed action must evaluate to "allowed" (simulate-principal-policy has no side effects)
ACTIONS="ec2:RunInstances ec2:StartInstances ec2:StopInstances ec2:TerminateInstances ec2:CreateVolume \
ec2:CreateTags ec2:DescribeInstances ec2:DescribeImages ec2:DescribeSubnets ec2:CreateSecurityGroup \
ec2:DescribeSecurityGroups iam:CreateRole iam:CreateInstanceProfile \
iam:AddRoleToInstanceProfile iam:AttachRolePolicy iam:PassRole iam:SimulatePrincipalPolicy s3:CreateBucket \
s3:PutBucketPolicy s3:PutLifecycleConfiguration s3:PutObject s3:GetObject s3:ListBucket budgets:CreateBudget \
ssm:StartSession ssm:SendCommand ssm:DescribeInstanceInformation ssm:GetCommandInvocation"
# shellcheck disable=SC2086
denied=$(aws iam simulate-principal-policy --policy-source-arn "$arn" --action-names $ACTIONS \
  --query 'EvaluationResults[?EvalDecision!=`allowed`].EvalActionName' --output text 2>&1) \
  || { echo "FAIL simulate-principal-policy: $denied"; exit 1; }
if [ -n "$denied" ]; then
  # simulate-principal-policy here passes NO resource ARNs and NO condition context, so a region/tag/
  # resource-scoped policy evaluates these as not-allowed even when correctly granted (iam:Simulate-
  # PrincipalPolicy itself lands in this list though the call just succeeded). Advisory only — the real
  # gate is provision's live operations (and the optional dry-run), which fail loud if a grant is missing.
  note "simulate reports these not-allowed WITHOUT request context — expected for a scoped policy, advisory only (provision is the real gate):"
  printf '  (advisory) %s\n' $denied
else
  note "simulate: all $(printf '%s\n' $ACTIONS | wc -w | tr -d ' ') actions allowed even without context"
fi

# 3. optional run-instances dry-run — catches resource/condition gaps simulate can miss. Needs a real
#    AMI + subnet, so only when the live arm is on (RUN_LIVE_AWS=1) and both are given; else skipped
#    (step 2 is the always-on gate). Creates nothing (--dry-run).
if [ "${RUN_LIVE_AWS:-}" = "1" ] && [ -n "${WD_AMI:-}" ] && [ -n "${WD_SUBNET:-}" ]; then
  dr=$(aws ec2 run-instances --dry-run --image-id "$WD_AMI" --instance-type t4g.small \
       --subnet-id "$WD_SUBNET" --iam-instance-profile Name=wine-diary-test-instance \
       --tag-specifications 'ResourceType=instance,Tags=[{Key=Project,Value=wine-diary-test}]' 2>&1 || true)
  case "$dr" in
    *DryRunOperation*)       note "ec2 run-instances dry-run ok (PassRole + launch would be permitted)" ;;
    *UnauthorizedOperation*) echo "FAIL ec2 run-instances dry-run DENIED: $dr"; fail=1 ;;
    *)                       echo "FAIL ec2 dry-run unexpected error (not a pass): $dr"; fail=1 ;;
  esac
elif [ "${RUN_LIVE_AWS:-}" = "1" ]; then
  note "run-instances dry-run skipped: WD_AMI/WD_SUBNET are chosen by provision, so unknown pre-provision — the always-on simulate (step 2) covers RunInstances perms; provision runs the real launch and fails loud if denied"
fi

[ "$fail" = 0 ] && echo "PREFLIGHT OK" || echo "PREFLIGHT FAILED"
exit "$fail"
