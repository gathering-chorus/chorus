// @domain: toolchain
// #5123 — edge Worker for the PUBLIC path chorusconsulting.ai/wine-diary-aws/*.
//
// Why a Worker: a hostname routes to exactly ONE Cloudflare tunnel, and the main
// tunnel owns chorusconsulting.ai — so a second tunnel cannot claim a PATH on that
// host. A Worker route runs at the CF edge BEFORE the origin tunnel, so it claims
// /wine-diary-aws/* and Library's /wine-diary/ is never touched.
//
// Two services sit behind the hidden host, both serving UNDER the /wine-diary-aws/ path:
//   - the diary (:3510) is base-path aware (#5133): started with WINE_DIARY_SERVER_PUBLIC_BASE=
//     https://chorusconsulting.ai/wine-diary-aws/, it ROUTES and serves its page under
//     /wine-diary-aws/ — so the worker passes the full path through UNCHANGED (no strip).
//   - the sign-in CSS (:13611) advertises the PUBLIC issuer as its baseUrl and, because CSS couples
//     baseUrl to the served path, it must RECEIVE /wine-diary-aws/id/... unchanged too.
// So the worker never strips: every /wine-diary-aws/* path is forwarded verbatim to the hidden
// host, and the box's cloudflared ingress routes it by path (/id -> CSS, else -> diary). The box
// emits every public URL against the /wine-diary-aws/ base, so responses pass through untouched.
const HIDDEN_HOST = "wine-diary-aws.chorusconsulting.ai";
const PREFIX = "/wine-diary-aws";
const ID = PREFIX + "/id";
// #5150 — when the box is asleep its tunnel is gone and Cloudflare answers 530 (or 521-523).
// A person opening the diary then gets the wake page instead of an error. The page only LINKS to the
// wake page on the go server, where a signed-in Jeff confirms with his passkey; this worker never
// starts the box itself, so an unconfirmed visit never wakes it.
const WAKE = "https://lightlifeurbangardens.com/go/wake/wine-diary";
// #5150 (review): only the tunnel-gone answers mean asleep. 502-504 can come from an AWAKE box mid-restart,
// and must keep their own answer.
const ASLEEP = new Set([521, 522, 523, 530]);

export function wakePage(back) {
  const href = WAKE + "?back=" + encodeURIComponent(back);
  return `<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1"><title>Wine Diary is asleep</title>
<style>body{margin:0;font:17px/1.5 -apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif;background:#f6f5f1;color:#1d1c1a;padding:48px 16px}
main{max-width:28rem;margin:0 auto;text-align:center}a{display:block;margin-top:24px;padding:16px;border-radius:12px;background:#1f7a4d;color:#fff;font-weight:700;text-decoration:none}
@media (prefers-color-scheme: dark){body{background:#151513;color:#ecebe6}}</style></head>
<body><main><h1>The Wine Diary is asleep</h1><p>Waking it takes about 2 minutes. Then this link opens your diary.</p>
<a id="wake" href="${href}">Wake it up</a></main></body></html>`;
}

export default {
  async fetch(request) {
    const url = new URL(request.url);
    const path = url.pathname;
    // claim only the public prefix; the path is forwarded UNCHANGED (the box serves under it)
    if (path !== PREFIX && !path.startsWith(PREFIX + "/")) {
      return new Response("not found", { status: 404 });
    }
    const isId = path === ID || path.startsWith(ID + "/"); // sign-in (CSS) keeps its XFH rewrite
    const target = new URL(request.url);
    target.hostname = HIDDEN_HOST; // Host header → the hidden tunnel's ingress matches on it
    let req = new Request(target.toString(), request);
    if (isId) {
      // The box CSS (stock preset) rebuilds the request identifier from X-Forwarded-*; without this it
      // sees the hidden host and 500s ("outside the configured identifier space"). Present the PUBLIC
      // host + proto so CSS reconstructs exactly its baseUrl (https://chorusconsulting.ai/wine-diary-aws/id/).
      const headers = new Headers(req.headers);
      headers.set("X-Forwarded-Host", "chorusconsulting.ai");
      headers.set("X-Forwarded-Proto", "https");
      req = new Request(req, { headers });
    }
    const res = await fetch(req);
    // only a page navigation gets the wake page; API calls and the sign-in keep the real status
    const wantsPage = request.method === "GET" && !isId && (request.headers.get("Accept") || "").includes("text/html");
    if (wantsPage && ASLEEP.has(res.status)) {
      return new Response(wakePage(request.url), { status: 503, headers: { "Content-Type": "text/html; charset=utf-8", "Cache-Control": "no-store", "Retry-After": "120" } });
    }
    return res;
  },
};
