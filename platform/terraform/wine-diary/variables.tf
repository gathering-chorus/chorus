# #5125 — the account-specific values #5115's scripts use, named once here so the config reads
# the same as the live resources (so `terraform plan` imports to no-change).
variable "region" {
  description = "AWS region the test environment lives in"
  type        = string
  default     = "us-east-1"
}

variable "project_tag" {
  description = "Value of the Project tag that scopes every wine-diary-test resource"
  type        = string
  default     = "wine-diary-test"
}

variable "account_id" {
  description = "AWS account id (for the budget resource id and role ARNs); supplied by the caller, never hard-coded"
  type        = string
}

variable "backup_bucket" {
  description = "S3 bucket holding the diary's nightly backups (#5115 AC3)"
  type        = string
  default     = "wine-diary-test-backups"
}

variable "instance_role_name" {
  description = "IAM role + instance profile the box runs under (SSM core only, S3 write)"
  type        = string
  default     = "wine-diary-test-instance"
}

variable "instance_id" {
  description = "The existing EC2 box to import (mostly-off t4g.small)"
  type        = string
  default     = "i-0bda1b28730bbfa47"
}

variable "ssm_secret_name" {
  description = "SSM parameter holding the probe/bot sign-in secret"
  type        = string
  default     = "/wine-diary-test-bot"
}

variable "budget_name" {
  description = "Monthly cost budget/alarm (~$10/mo)"
  type        = string
  default     = "wine-diary-test-budget"
}

variable "box_ami" {
  description = "AMI the box runs (the live id, discovered from the instance at plan time; AC3 bakes the prebuilt image). Required — supplied by the caller/cicd, never guessed."
  type        = string
}

variable "vpc_id" {
  description = "VPC whose default security group the box uses (#5115 launches on the default SG; AC1 adopts it to no-change). Supplied live from the instance's VpcId."
  type        = string
}

# #5150 AC4 — diary-test's shared sign-in (moved here from its own file: every file must belong to a unit)
variable "diary_test_hash_param" {
  type    = string
  default = "/wine-diary/diary-test/password-hash"
}
variable "ses_sender_param" {
  type        = string
  default     = "/wine-diary/ses/smtp-sender"
  description = "#5200: the SES SMTP sign-in the box's sign-in server sends the reset email with (SecureString, put by jeff-ses-sender.sh)."
}

variable "bot_role_name" {
  type        = string
  default     = "wine-diary-test-bot-role" # the ASSUMED ROLE Jeff's AWS_PROFILE uses (the denial principal)
  description = "IAM role Jeff's set-password profile assumes. Managed OUTSIDE this module; aws_iam_role_policy attaches to it by name."
}
