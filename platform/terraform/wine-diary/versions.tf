# #5125 AC1 — the Wine Diary AWS test environment, specified as code.
# Jeff reads `terraform plan` and approves before anything changes (AC2). This block pins the
# tool + provider so the box and its resources come up the same way every time (the drift #5115's
# bash runs produced — ports, sign-in server, restarts — is what this removes).
terraform {
  required_version = ">= 1.5.0" # import {} blocks (declarative import) need 1.5+

  required_providers {
    aws = {
      source  = "hashicorp/aws"
      version = "~> 5.0"
    }
  }

  # State is local in the werk/cicd checkout for now (single operator, single environment).
  # A remote S3 backend is a follow-on if more than one operator ever applies.
}

provider "aws" {
  region = var.region
  # Credentials come from the AWS_PROFILE the caller sets (wine-diary-test). AC4 moves that
  # profile onto a short-lived assume-role / SSO session — no long-lived key in ~/.aws/credentials.
  #
  # NOT default_tags: #5115 tags the bucket/role/instance/volume with Project=wine-diary-test but
  # leaves the SSM parameter and the budget untagged. A provider-wide default_tags would propose
  # adding Project to those two, so `terraform plan` would never be clean. Each resource that is
  # tagged live carries its tag explicitly in main.tf instead.
}
