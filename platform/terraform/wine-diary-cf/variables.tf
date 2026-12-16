# #5123 — the Cloudflare account + the wine-diary-aws tunnel Jeff created. Neither is a secret. The
# API token is NOT a variable: it comes from CLOUDFLARE_API_TOKEN (exported from SSM by plan/apply).
variable "cloudflare_account_id" {
  description = "Cloudflare account id that owns the wine-diary-aws tunnel (not a secret)"
  type        = string
  default     = "362a2e1b76f4df0c777413305dd5664b"
}

variable "cloudflare_tunnel_id" {
  description = "The wine-diary-aws tunnel id whose ingress this manages as code (not a secret)"
  type        = string
  default     = "c1c0bdac-46bf-450f-acac-bdf9d740c9d4"
}
