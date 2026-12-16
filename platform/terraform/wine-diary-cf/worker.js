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
    return fetch(req);
  },
};
