# #5123 — the wine-diary-aws tunnel's ingress, as CODE (Jeff 16:08: no hand rules). Jeff's dashboard
# created the tunnel; this imports its config and manages the ordered ingress. Order matters — the
# first matching rule wins, so the 3 account 404 blocks (mirroring how Library's sign-in 404s them)
# sit ABOVE the issuer route, then the diary, then a required catch-all 404.
#
# Imported IMPERATIVELY in the apply flow (terraform import ... "<account_id>/<tunnel_id>"), not with
# a static import {} block: TF 1.5 forbids variables in an import id, and the 2 routes already exist
# in the dashboard — importing adopts them, then apply reconciles to this full ordered set.
resource "cloudflare_zero_trust_tunnel_cloudflared_config" "wine_diary_aws" {
  account_id = var.cloudflare_account_id
  tunnel_id  = var.cloudflare_tunnel_id

  config {
    # 1-3: block the account/register/reset endpoints (mirror Library)
    ingress_rule {
      hostname = "chorusconsulting.ai"
      path     = "^/wine-diary-aws/id/\\.account/account/"
      service  = "http_status:404"
    }
    ingress_rule {
      hostname = "chorusconsulting.ai"
      path     = "^/wine-diary-aws/id/\\.account/login/password/register/"
      service  = "http_status:404"
    }
    ingress_rule {
      hostname = "chorusconsulting.ai"
      path     = "^/wine-diary-aws/id/\\.account/login/password/(forgot|reset)/"
      service  = "http_status:404"
    }
    # 4: the box sign-in issuer
    ingress_rule {
      hostname = "chorusconsulting.ai"
      path     = "^/wine-diary-aws/id"
      service  = "http://localhost:13611"
    }
    # 5: the box diary
    ingress_rule {
      hostname = "chorusconsulting.ai"
      path     = "^/wine-diary-aws"
      service  = "http://localhost:3510"
    }
    # required last rule: everything else on this tunnel is refused
    ingress_rule {
      service = "http_status:404"
    }
  }
}
