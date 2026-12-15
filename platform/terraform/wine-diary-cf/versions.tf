# #5123 — the wine-diary-aws Cloudflare tunnel config lives in its OWN terraform dir (one provider
# per dir, per Jeff's cloud-provider framework), so the AWS dir's AC1 plan-clean stays AWS-only and
# nothing couples the AWS plan to the Cloudflare provider.
terraform {
  required_version = ">= 1.5.0"

  required_providers {
    cloudflare = {
      source  = "cloudflare/cloudflare"
      version = "~> 4.40"
    }
  }
}

provider "cloudflare" {
  # The API token comes from CLOUDFLARE_API_TOKEN, exported from SSM by the plan/apply wrapper
  # (aws-wine-diary-terraform.sh), never written here and never via a data source (no tfstate leak).
}
