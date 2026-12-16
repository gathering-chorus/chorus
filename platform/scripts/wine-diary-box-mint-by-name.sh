#!/usr/bin/env bash
# wine-diary-box-mint-by-name.sh <name> — runs ON the AWS box. Mints a short-lived CSS token for the
# seeded member <name> (e.g. aws-probe) by NAME, so no secret ever leaves the box (Kade 16:01).
# #5123: the box CSS is RE-BASED to the public issuer https://chorusconsulting.ai/wine-diary-aws/id/
# and serves its endpoints UNDER that path, behind the on-box shim on :13611 (which sets
# X-Forwarded-Host=chorusconsulting.ai so CSS reconstructs its public baseUrl). So this helper talks to
# the shim under /wine-diary-aws/id, and the member's WebID is the PUBLIC one — else the login lands
# outside the re-based space (MINT-FAIL) and/or the token's webid never matches the diary's Principal.
# CSS v7 flow (BQ 23:07): POST /.account/login/password/ returns JSON {"authorization":"<tok>"} — NOT a
# cookie; the controls GET and the client-credentials POST must carry `authorization: CSS-Account-Token
# <tok>`, else /.account/ gives unauthenticated controls (no clientCredentials) and the create 404s.
# Prints ONLY the access token on stdout; diagnostics to stderr, never the account token or the password.
set -euo pipefail
name="${1:?usage: mint-by-name.sh <member-name>}"
# the CSS endpoint base: the on-box shim :13611 UNDER the re-based path /wine-diary-aws/id
CSS="${WD_CSS_URL:-http://127.0.0.1:13611/wine-diary-aws/id}"
# the member's PUBLIC WebID, as the re-based CSS issues it (matches the diary's loaded Principal)
WEBID_BASE="${WD_WEBID_BASE:-https://chorusconsulting.ai/wine-diary-aws/id}"
email="${name}@wine-diary.test"
CSS_DIR="${WD_CSS_DIR:-/opt/wine-diary/css}"
pwf="$CSS_DIR/${name}.pw"
# Fail loudly on a missing member password file (Wren #5115). The old silent fallback to 678a.pw would
# mint a token as a DIFFERENT member — a wrong-identity credential, not a smaller bug. No fallback.
[ -f "$pwf" ] || { echo "mint: no password file for member '$name' at $pwf — refusing (no fallback)" >&2; exit 1; }
pw="$(cat "$pwf")"
webid="$WEBID_BASE/${name}/profile/card#me"
jkv(){ python3 -c 'import json,sys;print(json.dumps({sys.argv[i]:sys.argv[i+1] for i in range(1,len(sys.argv),2)}))' "$@"; }

# 1. login -> CSS v7 returns {"authorization":"<tok>"} (NOT a cookie). Carry it as CSS-Account-Token.
login="$(curl -s -m 20 -X POST "$CSS/.account/login/password/" -H 'content-type: application/json' \
  --data "$(jkv email "$email" password "$pw")")"
atok="$(printf '%s' "$login" | python3 -c 'import json,sys;print(json.load(sys.stdin).get("authorization",""))' 2>/dev/null || true)"
[ -n "$atok" ] || { echo "mint: login failed (no authorization token): $(printf '%s' "$login" | head -c 200)" >&2; exit 1; }
echo "mint: login ok (CSS-Account-Token acquired)" >&2
AH="authorization: CSS-Account-Token $atok"

# 2. authenticated controls -> client-credentials endpoint (version-specific URL, named in the controls)
ctl="$(curl -s -m 20 -H "$AH" "$CSS/.account/")"
echo "mint: controls=$(printf '%s' "$ctl" | tr -d '\n' | head -c 700)" >&2
cc_ep="$(printf '%s' "$ctl" | python3 -c '
import json,sys
try:
    c=json.load(sys.stdin).get("controls",{})
    print(c.get("account",{}).get("clientCredentials") or c.get("clientCredentials",{}).get("create") or "")
except Exception: print("")')"
[ -n "$cc_ep" ] || cc_ep="$CSS/.account/client-credentials/"
# the re-based CSS advertises cc_ep as a PUBLIC absolute URL; rewrite its public base back to the
# local shim so the box reaches CSS directly (not out through Cloudflare and back in)
cc_ep="$(printf '%s' "$cc_ep" | sed "s#${WEBID_BASE}#${CSS}#")"
echo "mint: cc_ep=$cc_ep" >&2
resp="$(curl -s -m 20 -H "$AH" -X POST "$cc_ep" -H 'content-type: application/json' \
  --data "$(jkv name "mint-$name" webId "$webid")")"
id="$(printf '%s' "$resp" | python3 -c 'import json,sys;print(json.load(sys.stdin).get("id",""))')"
secret="$(printf '%s' "$resp" | python3 -c 'import json,sys;print(json.load(sys.stdin).get("secret",""))')"
[ -n "$id" ] && [ -n "$secret" ] || { echo "mint-by-name: no client-credentials ($(printf '%s' "$resp" | head -c 200))" >&2; exit 1; }

# 3. client_credentials grant -> access token (printed, nothing else)
auth="$(printf '%s:%s' "$id" "$secret" | base64 | tr -d '\n')"
curl -s -m 20 -X POST "$CSS/.oidc/token" -H "authorization: Basic $auth" \
  -H 'content-type: application/x-www-form-urlencoded' -d 'grant_type=client_credentials' \
  | python3 -c 'import json,sys;print(json.load(sys.stdin)["access_token"])'
