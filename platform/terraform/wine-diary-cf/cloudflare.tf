# #5123 — Jeff's public URL is the PATH https://chorusconsulting.ai/wine-diary-aws/ .
#
# A hostname routes to exactly ONE Cloudflare tunnel, and the main tunnel owns chorusconsulting.ai,
# so a second tunnel cannot claim a PATH on that host (the path-via-second-tunnel approach failed
# live with CF 1016). A WORKER ROUTE runs at the CF edge BEFORE the origin tunnel, so it claims
# /wine-diary-aws/* and Library's /wine-diary/ is never touched. The worker strips the prefix and
# forwards to the HIDDEN box-tunnel host (wine-diary-aws.chorusconsulting.ai, a proxied CNAME to the
# box's cloudflared tunnel, left un-advertised). The box emits every public URL against the
# /wine-diary-aws/ base, so responses pass through untouched.
#
# Everything here is CODE: zone lookup, hidden CNAME, hidden-host tunnel ingress, worker script,
# worker route. No hand path routes. (The box's tunnel id is only known live, so the ingress is
# imported imperatively in the apply flow — TF 1.5 forbids variables in an import id.)

# The zone is looked up by name — no hand-entered zone id.
data "cloudflare_zone" "main" {
  name = "chorusconsulting.ai"
}

# Hidden DNS: the box host is a proxied CNAME to the box's tunnel. Reached only via the worker's
# subrequest (and, if guessed directly, still gated by the 404 blocks below — check 2).
resource "cloudflare_record" "wine_diary_aws" {
  zone_id = data.cloudflare_zone.main.id
  name    = "wine-diary-aws"
  type    = "CNAME"
  content = "${var.cloudflare_tunnel_id}.cfargotunnel.com"
  proxied = true
}

# The edge worker that serves the PUBLIC path by proxying to the hidden host (strips /wine-diary-aws).
resource "cloudflare_workers_script" "wine_diary_aws" {
  account_id = var.cloudflare_account_id
  name       = "wine-diary-aws-proxy"
  content    = file("${path.module}/worker.js")
  module     = true
}

# The route that binds the worker to the public path. Runs before the main tunnel → Library untouched.
resource "cloudflare_workers_route" "wine_diary_aws" {
  zone_id     = data.cloudflare_zone.main.id
  pattern     = "chorusconsulting.ai/wine-diary-aws/*"
  script_name = cloudflare_workers_script.wine_diary_aws.name
}

# Tunnel ingress for the HIDDEN host. Order matters — first match wins, so the 3 account 404 blocks
# (mirroring how Library's sign-in 404s them) sit ABOVE the issuer route, then the diary, then the
# required catch-all 404.
resource "cloudflare_zero_trust_tunnel_cloudflared_config" "wine_diary_aws" {
  account_id = var.cloudflare_account_id
  tunnel_id  = var.cloudflare_tunnel_id

  config {
    ingress_rule {
      hostname = "wine-diary-aws.chorusconsulting.ai"
      # #5153 AC3: only the CREATE path (exactly /.account/account/). The sign-in gate now in front of
      # CSS reads the signed-in account's own pages under it (webid, links) to finish a sign-in, as on
      # Library; a block on the whole prefix 404'd that step ("The connection dropped").
      path     = "^/wine-diary-aws/id/\\.account/account/?$"
      service  = "http_status:404"
    }
    ingress_rule {
      hostname = "wine-diary-aws.chorusconsulting.ai"
      path     = "^/wine-diary-aws/id/\\.account/login/password/register/"
      service  = "http_status:404"
    }
    ingress_rule {
      hostname = "wine-diary-aws.chorusconsulting.ai"
      path     = "^/wine-diary-aws/id/\\.account/login/password/(forgot|reset)/"
      service  = "http_status:404"
    }
    # the box sign-in issuer (CSS), under /id. CSS is strict-host (#3669): it checks the Host against
    # its baseUrl host, so cloudflared must present Host=chorusconsulting.ai to CSS (the incoming Host
    # is the hidden tunnel host, which CSS would reject with a 500). http_host_header does that rewrite.
    ingress_rule {
      hostname = "wine-diary-aws.chorusconsulting.ai"
      path     = "^/wine-diary-aws/id"
      service  = "http://localhost:13611"
      origin_request {
        http_host_header = "chorusconsulting.ai"
      }
    }
    # the box diary (everything else on this host)
    ingress_rule {
      hostname = "wine-diary-aws.chorusconsulting.ai"
      service  = "http://localhost:3510"
    }
    # required last rule: anything not matched is refused
    ingress_rule {
      service = "http_status:404"
    }
  }
}
