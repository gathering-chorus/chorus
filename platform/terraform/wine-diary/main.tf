# #5125 AC1 — the resources #5115 creates by bash, declared as code and imported so
# `terraform plan` shows no changes (state imported, nothing recreated).
#
# Terraform 1.5 constraint: an import {} block's `id` must be a LITERAL (no variables, no
# data-source refs). So the import ids below are literal strings (non-secret, stable). The
# resource bodies still read var.* so there is one place to change a name. The budget's import
# id needs the runtime account number, which is only known live — it is imported imperatively in
# the live flow (see the AC1 test / AC2 apply), not with a static import block.
#
# Secrets never enter this file: the SSM parameter's value is import-only with
# ignore_changes=[value]; the real value stays in Parameter Store.

data "aws_caller_identity" "current" {}

# ---------------------------------------------------------------------------
# S3 — the diary's nightly backup bucket (#5115 AC3)
# ---------------------------------------------------------------------------
import {
  to = aws_s3_bucket.backups
  id = "wine-diary-test-backups"
}
resource "aws_s3_bucket" "backups" {
  bucket = var.backup_bucket
  tags   = { Project = var.project_tag }
}

import {
  to = aws_s3_bucket_public_access_block.backups
  id = "wine-diary-test-backups"
}
resource "aws_s3_bucket_public_access_block" "backups" {
  bucket                  = aws_s3_bucket.backups.id
  block_public_acls       = true
  block_public_policy     = true
  ignore_public_acls      = true
  restrict_public_buckets = true
}

# ---------------------------------------------------------------------------
# IAM — the instance role + profile the box runs under (SSM core + S3 write only)
# ---------------------------------------------------------------------------
import {
  to = aws_iam_role.instance
  id = "wine-diary-test-instance"
}
resource "aws_iam_role" "instance" {
  name = var.instance_role_name
  assume_role_policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect    = "Allow"
      Principal = { Service = "ec2.amazonaws.com" }
      Action    = "sts:AssumeRole"
    }]
  })
  tags = { Project = var.project_tag }
}

import {
  to = aws_iam_role_policy_attachment.ssm_core
  id = "wine-diary-test-instance/arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore"
}
resource "aws_iam_role_policy_attachment" "ssm_core" {
  role       = aws_iam_role.instance.name
  policy_arn = "arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore"
}

import {
  to = aws_iam_instance_profile.instance
  id = "wine-diary-test-instance"
}
resource "aws_iam_instance_profile" "instance" {
  name = var.instance_role_name
  role = aws_iam_role.instance.name
}

# ---------------------------------------------------------------------------
# SSM — the probe/bot sign-in secret. Value is import-only; it never enters code.
# ---------------------------------------------------------------------------
import {
  to = aws_ssm_parameter.bot_secret
  id = "/wine-diary-test-bot"
}
resource "aws_ssm_parameter" "bot_secret" {
  name  = var.ssm_secret_name
  type  = "SecureString"
  value = "managed-outside-terraform" # placeholder; ignored on import (secret stays in Parameter Store)

  lifecycle {
    ignore_changes = [value]
  }
  # untagged live — no tags block
}

# ---------------------------------------------------------------------------
# #5123 — let the box read ONLY the share tunnel parameter from SSM. The box role otherwise has just
# AmazonSSMManagedInstanceCore (no app-parameter read). This resource is NEW (not imported), so
# `terraform plan` shows exactly this one create; it is applied through AC2's plan -> Jeff approves
# -> apply gate. Scoped to the single parameter ARN — nothing wider.
# ---------------------------------------------------------------------------
resource "aws_iam_role_policy" "instance_tunnel_read" {
  name = "wine-diary-test-tunnel-read"
  role = aws_iam_role.instance.name
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [{
      Effect   = "Allow"
      Action   = "ssm:GetParameter"
      Resource = "arn:aws:ssm:${var.region}:${var.account_id}:parameter/wine-diary-test-tunnel-token"
    }]
  })
}

# ---------------------------------------------------------------------------
# Budget — the ~$10/mo cost alarm. Imported imperatively (id = "<account>:<name>") because the
# account number is only known live; see the AC1 live test. Untagged live.
# ---------------------------------------------------------------------------
resource "aws_budgets_budget" "monthly" {
  name         = var.budget_name
  budget_type  = "COST"
  limit_amount = "10" # #5115 provision creates it at $10/mo; matches live
  limit_unit   = "USD"
  time_unit    = "MONTHLY"
}

# ---------------------------------------------------------------------------
# Security group — #5115 creates no custom SG; the box launches on the VPC default SG.
# aws_default_security_group ADOPTS (never creates) that SG. These are the stock default rules
# (all traffic from itself in, all out); if #5115 never touched them this imports to no-change.
# A dedicated egress-only SG, if we want one, goes through AC2 (plan → Jeff approves → apply).
# Imported imperatively in the live flow (id = the live sg-… ), since the id is only known live.
# ---------------------------------------------------------------------------
resource "aws_default_security_group" "default" {
  vpc_id = var.vpc_id

  ingress {
    protocol  = "-1"
    self      = true
    from_port = 0
    to_port   = 0
  }
  egress {
    protocol    = "-1"
    from_port   = 0
    to_port     = 0
    cidr_blocks = ["0.0.0.0/0"]
  }
}

# ---------------------------------------------------------------------------
# EC2 — the mostly-off t4g.small box. Imported; the AMI/image is #5125 AC3's work. Volatile
# runtime attributes are reconciled by plan in cicd (AC1's "import to no-change" loop).
# ---------------------------------------------------------------------------
import {
  to = aws_instance.box
  id = "i-0bda1b28730bbfa47"
}
resource "aws_instance" "box" {
  ami           = var.box_ami # required by validate; live id supplied at plan time
  instance_type = "t4g.small"
  # #5123 R3 — the idle stop is a `shutdown` from inside the box: it must STOP (box + disk survive),
  # never terminate. "stop" is AWS's default, so the plan shows no change; named so a change is reviewed.
  instance_initiated_shutdown_behavior = "stop"
  iam_instance_profile                 = aws_iam_instance_profile.instance.name
  tags                                 = { Project = var.project_tag }
  volume_tags                          = { Project = var.project_tag }

  lifecycle {
    # the box is started/stopped out-of-band (#5115 walk); its power state is not drift
    ignore_changes = [ami]
  }
}

# ---------------------------------------------------------------------------
# #5150 AC4 — diary-test's ONE stable sign-in. Its bcrypt HASH is the single source in SSM
# (SecureString). Jeff's Library script (as the bot user) PUTS it; the AWS box role GETS + decrypts
# it. Scoped to this ONE parameter ARN + the SSM KMS key — nothing wider. Mirrors the #5123
# tunnel-token grant (aws_iam_role_policy.instance_tunnel_read). The value is managed outside
# terraform (the script's put-parameter); terraform only grants the two narrow permissions.
# Applied through the AC2 plan -> Jeff approves -> apply gate.
# ---------------------------------------------------------------------------

# the AWS-managed SSM key (what a SecureString uses by default); scopes kms:* to SSM only
data "aws_kms_alias" "ssm" {
  name = "alias/aws/ssm"
}

# the BOX role reads + decrypts ONLY this one parameter
resource "aws_iam_role_policy" "instance_diary_test_hash_read" {
  name = "wine-diary-test-diary-test-hash-read"
  role = aws_iam_role.instance.name
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [
      {
        Effect   = "Allow"
        Action   = "ssm:GetParameter"
        Resource = "arn:aws:ssm:${var.region}:${var.account_id}:parameter${var.diary_test_hash_param}"
      },
      {
        Effect    = "Allow"
        Action    = "kms:Decrypt"
        Resource  = data.aws_kms_alias.ssm.target_key_arn
        Condition = { StringEquals = { "kms:ViaService" = "ssm.${var.region}.amazonaws.com" } }
      }
    ]
  })
}

# the BOT ROLE (Jeff's script's assumed role) writes ONLY this one parameter. The role itself is managed
# OUTSIDE this module; aws_iam_role_policy attaches this inline policy to it by NAME, so applying it here
# needs no definition of the role in this terraform.
resource "aws_iam_role_policy" "bot_diary_test_hash_put" {
  name = "wine-diary-test-diary-test-hash-put"
  role = var.bot_role_name
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [
      {
        Effect   = "Allow"
        Action   = "ssm:PutParameter"
        Resource = "arn:aws:ssm:${var.region}:${var.account_id}:parameter${var.diary_test_hash_param}"
      },
      {
        Effect    = "Allow"
        Action    = ["kms:Encrypt", "kms:GenerateDataKey"]
        Resource  = data.aws_kms_alias.ssm.target_key_arn
        Condition = { StringEquals = { "kms:ViaService" = "ssm.${var.region}.amazonaws.com" } }
      }
    ]
  })
}

# ---------------------------------------------------------------------------
# #5200 — the box's sign-in server sends the Wine Diary's reset email through Amazon SES. The SES SMTP
# sign-in is one SecureString in SSM: Jeff's Library script (as the bot role) PUTS it; the box role GETS +
# decrypts it at start (aws-wine-diary-share.sh). Scoped to this ONE parameter ARN + the SSM KMS key,
# exactly as the diary-test hash above. Jeff applies it.
# ---------------------------------------------------------------------------
resource "aws_iam_role_policy" "instance_ses_sender_read" {
  name = "wine-diary-test-ses-sender-read"
  role = aws_iam_role.instance.name
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [
      {
        Effect   = "Allow"
        Action   = "ssm:GetParameter"
        Resource = "arn:aws:ssm:${var.region}:${var.account_id}:parameter${var.ses_sender_param}"
      },
      {
        Effect    = "Allow"
        Action    = "kms:Decrypt"
        Resource  = data.aws_kms_alias.ssm.target_key_arn
        Condition = { StringEquals = { "kms:ViaService" = "ssm.${var.region}.amazonaws.com" } }
      }
    ]
  })
}

resource "aws_iam_role_policy" "bot_ses_sender_put" {
  name = "wine-diary-test-ses-sender-put"
  role = var.bot_role_name
  policy = jsonencode({
    Version = "2012-10-17"
    Statement = [
      {
        Effect   = "Allow"
        Action   = "ssm:PutParameter"
        Resource = "arn:aws:ssm:${var.region}:${var.account_id}:parameter${var.ses_sender_param}"
      },
      {
        Effect    = "Allow"
        Action    = ["kms:Encrypt", "kms:GenerateDataKey"]
        Resource  = data.aws_kms_alias.ssm.target_key_arn
        Condition = { StringEquals = { "kms:ViaService" = "ssm.${var.region}.amazonaws.com" } }
      }
    ]
  })
}
