#!/usr/bin/env bash
# wine-diary-box-mint-by-name.sh <name> — runs ON the AWS box. Mints a short-lived CSS token for the
# seeded member <name> (e.g. crawler-678a) against the box's own CSS on :3011, by NAME, so no secret
# ever leaves the box (Kade 16:01). Flow mirrors the team's proven seed-css.sh / chorus-identity-token:
#   login (password) -> create client-credentials for the member's WebID -> client_credentials grant
#   at /.oidc/token. Prints ONLY the access token on stdout. The member password lives in a 0600 file
#   box-deploy wrote; this helper reads it, never prints it.
# NOTE(BQ confirm): the client-credentials account endpoint path is CSS-version-specific; the two
#   common shapes are handled (.account/account/<id>/client-credentials/ and .account/client-credentials/).
set -euo pipefail
name="${1:?usage: mint-by-name.sh <member-name>}"
CSS="${WD_CSS_URL:-http://127.0.0.1:3011}"
email="${name}@wine-diary.test"
pwf="/opt/wine-diary/css/${name}.pw"; [ -f "$pwf" ] || pwf=/opt/wine-diary/css/678a.pw
pw="$(cat "$pwf")"
webid="$CSS/${name}/profile/card#me"
ck="$(mktemp)"; trap 'rm -f "$ck"' EXIT
jkv(){ python3 -c 'import json,sys;print(json.dumps({sys.argv[i]:sys.argv[i+1] for i in range(1,len(sys.argv),2)}))' "$@"; }

# 1. login (sets the account cookie)
curl -s -m 20-c "$ck" -X POST "$CSS/.account/login/password/" -H 'content-type: application/json' \
  --data "$(jkv email "$email" password "$pw")" >/dev/null

# 2. find the client-credentials endpoint from the account controls, then create a cred for the WebID
cc_ep="$(curl -s -m 20-b "$ck" "$CSS/.account/" | python3 -c '
import json,sys
try:
    c=json.load(sys.stdin).get("controls",{})
    print(c.get("account",{}).get("clientCredentials") or c.get("clientCredentials",{}).get("create") or "")
except Exception: print("")')"
[ -n "$cc_ep" ] || cc_ep="$CSS/.account/client-credentials/"
resp="$(curl -s -m 20-b "$ck" -X POST "$cc_ep" -H 'content-type: application/json' \
  --data "$(jkv name "mint-$name" webId "$webid")")"
id="$(printf '%s' "$resp" | python3 -c 'import json,sys;print(json.load(sys.stdin).get("id",""))')"
secret="$(printf '%s' "$resp" | python3 -c 'import json,sys;print(json.load(sys.stdin).get("secret",""))')"
[ -n "$id" ] && [ -n "$secret" ] || { echo "mint-by-name: no client-credentials ($resp)" >&2; exit 1; }

# 3. client_credentials grant -> access token (printed, nothing else)
auth="$(printf '%s:%s' "$id" "$secret" | base64 | tr -d '\n')"
curl -s -m 20-X POST "$CSS/.oidc/token" -H "authorization: Basic $auth" \
  -H 'content-type: application/x-www-form-urlencoded' -d 'grant_type=client_credentials' \
  | python3 -c 'import json,sys;print(json.load(sys.stdin)["access_token"])'
