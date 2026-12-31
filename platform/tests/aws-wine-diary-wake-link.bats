#!/usr/bin/env bats
# @test-type: unit:ui — hermetic: node runs the worker and the wake page script against stand-ins, no browser
# @domain: cicd
# @card: #5150
# @owner: wren
# Covers: platform/terraform/wine-diary-cf/worker.js platform/terraform/wine-diary-cf/cloudflare.tf platform/services/chorus-go/src/wake.html
# #5150 — the Wine Diary AWS copy wakes from its own link. While the box sleeps its tunnel is gone and
# Cloudflare answers 530; the edge worker turns that into a wake page. The wake page on the go server
# starts nothing when opened; only its passkey-signed tap posts the start. Hermetic: node runs the
# worker and the page's script against stand-ins; no Cloudflare, no AWS.

CF="${BATS_TEST_DIRNAME}/../terraform/wine-diary-cf"
WAKE_HTML="${BATS_TEST_DIRNAME}/../services/chorus-go/src/wake.html"

setup() { T="$(mktemp -d)"; }
teardown() { rm -rf "$T" || true; }

# Run a worker.js against one origin status. Prints: <status> <fetch count> <first fetch host> then the body.
worker_answer() { # worker_dir origin_status method accept
  cp "$1/worker.js" "$T/worker.mjs"
  cat > "$T/run.mjs" <<JS
import w from "./worker.mjs";
const seen = [];
globalThis.fetch = async (req) => { seen.push(new URL(req.url).hostname); return new Response("origin", { status: $2 }); };
const res = await w.fetch(new Request("https://chorusconsulting.ai/wine-diary-aws/bottles", { method: "$3", headers: { Accept: "$4" } }));
console.log(res.status, seen.length, seen[0]);
console.log(await res.text());
JS
  node "$T/run.mjs"
}

# Load the wake page's script with a stand-in page; print every fetch path, before and after the tap.
wake_page_calls() {
  python3 -c 'import re,sys; print(re.search(r"<script>(.*)</script>", open(sys.argv[1]).read(), re.S).group(1))' "$WAKE_HTML" > "$T/page.js"
  cat > "$T/run.cjs" <<'JS'
const fs = require("fs"); const vm = require("vm");
const els = {}; const el = (id) => (els[id] ||= { textContent: "", className: "", disabled: false, onclick: null });
const calls = [];
const ctx = { document: { getElementById: el }, location: { search: "?back=https%3A%2F%2Fevil.example%2F", href: "" },
  URLSearchParams, btoa, atob, Uint8Array, String, JSON, setTimeout: () => 0,
  navigator: { credentials: { get: async () => ({ response: { authenticatorData: new Uint8Array([1]), clientDataJSON: new Uint8Array([2]), signature: new Uint8Array([3]) } }) } },
  fetch: async (path, opts) => { calls.push(path); return { json: async () => path.endsWith("challenge") ? { ok: true, nonce: "n", rpId: "r", credId: "AA", challenge: "AA" } : { ok: true } }; } };
vm.createContext(ctx); vm.runInContext(fs.readFileSync(process.argv[2], "utf8") + ";globalThis.__back = back;", ctx);
(async () => {
  console.log("load:" + calls.join(","));
  console.log("back:" + ctx.__back);
  await el("wake").onclick(); await new Promise((r) => setImmediate(r));
  console.log("tap:" + calls.join(","));
})();
JS
  node "$T/run.cjs" "$T/page.js"
}

# The terraform names the worker file and binds it to the diary path, and that worker wakes on 530.
tf_routes_wake() { # cf_dir
  grep -q 'content *= *file("${path.module}/worker.js")' "$1/cloudflare.tf" || { echo "the worker script is not the file"; return 1; }
  grep -q 'pattern *= *"chorusconsulting.ai/wine-diary-aws/\*"' "$1/cloudflare.tf" || { echo "no route on the diary path"; return 1; }
  out="$(worker_answer "$1" 530 GET text/html)"
  echo "$out" | grep -q 'href="https://lightlifeurbangardens.com/go/wake/wine-diary?back=' || { echo "asleep link gets no wake page: $out"; return 1; }
}

@test "asleep link shows the wake page and only a confirmed wake starts the box" {
  # the asleep diary link answers with the wake page, and the worker calls nothing but the diary's own host
  run worker_answer "$CF" 530 GET "text/html,application/xhtml+xml"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "${lines[0]}" = "503 1 wine-diary-aws.chorusconsulting.ai" ] || { echo "$output"; return 1; }
  echo "$output" | grep -q 'Wake it up' || { echo "$output"; return 1; }
  echo "$output" | grep -q 'back=https%3A%2F%2Fchorusconsulting.ai%2Fwine-diary-aws%2Fbottles' || { echo "$output"; return 1; }
  # an awake box, an API call and a sign-in step keep their own answers
  run worker_answer "$CF" 200 GET text/html;  [ "${lines[0]}" = "200 1 wine-diary-aws.chorusconsulting.ai" ] || { echo "$output"; return 1; }
  run worker_answer "$CF" 530 POST text/html; [ "${lines[0]}" = "530 1 wine-diary-aws.chorusconsulting.ai" ] || { echo "$output"; return 1; }
  run worker_answer "$CF" 530 GET application/json; [ "${lines[0]}" = "530 1 wine-diary-aws.chorusconsulting.ai" ] || { echo "$output"; return 1; }
  # NEGATIVE PROOF: opening the wake page starts nothing; only the tap posts the signed start
  run wake_page_calls
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  [ "${lines[0]}" = "load:" ] || { echo "opening the page called: $output"; return 1; }
  [ "${lines[1]}" = "back:https://chorusconsulting.ai/wine-diary-aws/" ] || { echo "a foreign back link was kept: $output"; return 1; }
  [ "${lines[2]}" = "tap:/go/api/box/challenge,/go/api/box/decide" ] || { echo "$output"; return 1; }
}

@test "terraform routes the asleep diary link to the wake page" {
  run tf_routes_wake "$CF"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  # NEGATIVE PROOF: the same terraform with a worker that has no wake route fails the check
  mkdir -p "$T/old"; cp "$CF/cloudflare.tf" "$T/old/"
  sed -e '/ASLEEP.has(res.status)/,+2d' "$CF/worker.js" > "$T/old/worker.js"
  ! grep -q 'ASLEEP.has(res.status)' "$T/old/worker.js" || return 1
  run tf_routes_wake "$T/old"
  [ "$status" -ne 0 ] || { echo "a worker without the wake route passed: $output"; return 1; }
  [[ "$output" == *"asleep link gets no wake page"* ]] || { echo "$output"; return 1; }
}
# #5150 AC4 (Silas): diary-test's box-only sign-in must stay the SAME across a box stop/start — a start
# sets it only when none is kept. boxpw keeps the password in a pwfile on the persistent data volume and
# reuses it; a deploy/restart reseeds the store, so the kept password is re-hashed into the fresh account.
@test "diary-test's sign-in survives a box restart" {
  # the AC check must never pass by skipping: no bcryptjs is a red, not a skip (#3734)
  BC="${WD_BCRYPTJS:-$HOME/CascadeProjects/shared-security/node_modules/bcryptjs}"
  [ -d "$BC" ] || { echo "bcryptjs not found at $BC (set WD_BCRYPTJS)"; return 1; }
  ACC="${WD_ACCOUNTS:-${BATS_TEST_DIRNAME}/../scripts/aws-wine-diary-accounts.sh}"
  ISS="https://wine-diary-id.chorusconsulting.ai/"
  seed() {  # a freshly reseeded account with a placeholder hash — what a deploy/restart's wipe+reseed leaves
    mkdir -p "$T/box/.internal/accounts/data"
    printf '{"id":"a9","password":{"l1":{"email":"dt@x","password":"$2a$10$OLDHASHOLDHASHOLDHASHOLDHASHOLDHASHOLDHASHOLDHASHOLDH","verified":true}},"webIdLink":{"w":{"webId":"%sdiary-test/profile/card#me"}}}' "$ISS" > "$T/box/.internal/accounts/data/a9\$.json"
  }
  # first start: no kept pw -> mint and persist
  seed
  run env WD_BCRYPTJS="$BC" bash "$ACC" boxpw "$T/box" diary-test "$T/dt.pw"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  pw1="$(cat "$T/dt.pw")"; [ -n "$pw1" ] || return 1
  # a stop/start reseeds the store (fresh account, placeholder hash) but keeps dt.pw on the data volume
  seed
  run env WD_BCRYPTJS="$BC" bash "$ACC" boxpw "$T/box" diary-test "$T/dt.pw"
  [ "$status" -eq 0 ] || { echo "$output"; return 1; }
  # unchanged across the restart, and the reseeded account authenticates the SAME password
  [ "$(cat "$T/dt.pw")" = "$pw1" ] || { echo "sign-in changed across restart: $(cat "$T/dt.pw") != $pw1"; return 1; }
  node -e "const b=require(process.argv[1]);const d=require(process.argv[2]);process.exit(b.compareSync(process.argv[3], d.password.l1.password)?0:1)" \
    "$BC" "$T/box/.internal/accounts/data/a9\$.json" "$pw1" || { echo "the kept password does not sign in after the restart"; return 1; }
  # NEGATIVE PROOF: a boxpw that MINTS a fresh password every start is caught (its sign-in changes across a restart)
  mintly="$T/accounts-mint.sh"
  sed -E 's/if \[ -s "\$pwfile" \]; then/if false; then/' "$ACC" > "$mintly"
  grep -q 'if false; then' "$mintly" || { echo "could not build the mint-each-start variant"; return 1; }
  seed; env WD_BCRYPTJS="$BC" bash "$mintly" boxpw "$T/box" diary-test "$T/m.pw" >/dev/null; a="$(cat "$T/m.pw")"
  seed; env WD_BCRYPTJS="$BC" bash "$mintly" boxpw "$T/box" diary-test "$T/m.pw" >/dev/null; b="$(cat "$T/m.pw")"
  [ "$a" != "$b" ] || { echo "the mint-each-start variant kept the sign-in — the case cannot catch AC4's violation"; return 1; }
}
