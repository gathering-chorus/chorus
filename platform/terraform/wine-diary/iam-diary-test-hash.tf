# ---------------------------------------------------------------------------
# #5150 AC4 — diary-test's ONE stable sign-in. Its bcrypt HASH is the single source in SSM
# (SecureString). Jeff's Library script (as the bot user) PUTS it; the AWS box role GETS + decrypts
# it. Scoped to this ONE parameter ARN + the SSM KMS key — nothing wider. Mirrors the #5123
# tunnel-token grant (aws_iam_role_policy.instance_tunnel_read). The value is managed outside
# terraform (the script's put-parameter); terraform only grants the two narrow permissions.
# Applied through the AC2 plan -> Jeff approves -> apply gate.
# ---------------------------------------------------------------------------
variable "diary_test_hash_param" {
  type    = string
  default = "/wine-diary/diary-test/password-hash"
}
variable "bot_role_name" {
  type        = string
  default     = "wine-diary-test-bot-role" # the ASSUMED ROLE Jeff's AWS_PROFILE uses (the denial principal)
  description = "IAM role Jeff's set-password profile assumes. Managed OUTSIDE this module; aws_iam_role_policy attaches to it by name."
}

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
