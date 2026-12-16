// @domain: toolchain
// #5123 — edge Worker for the PUBLIC path chorusconsulting.ai/wine-diary-aws/*.
//
// Why a Worker: a hostname routes to exactly ONE Cloudflare tunnel, and the main
// tunnel owns chorusconsulting.ai — so a second tunnel cannot claim a PATH on that
// host. A Worker route runs at the CF edge BEFORE the origin tunnel, so it claims
// /wine-diary-aws/* and Library's /wine-diary/ is never touched.
//
// Two services sit behind the hidden host, and they want DIFFERENT paths:
//   - the diary (:3510) serves at ROOT, so /wine-diary-aws/... is STRIPPED to /...
//   - the sign-in CSS (:13611) advertises the PUBLIC issuer as its baseUrl and, because CSS couples
//     baseUrl to the served path, it must RECEIVE /wine-diary-aws/id/... unchanged. cloudflared
//     ingress cannot rewrite a path, so the worker must NOT strip /id — it passes it through.
// The box emits every public URL against the /wine-diary-aws/ base, so responses pass through
// untouched; no body rewrite.
const HIDDEN_HOST = "wine-diary-aws.chorusconsulting.ai";
const PREFIX = "/wine-diary-aws";
const ID = PREFIX + "/id";

export default {
  async fetch(request) {
    const url = new URL(request.url);
    let path = url.pathname;
    let isId = false;
    if (path === ID || path.startsWith(ID + "/")) {
      isId = true; // sign-in (CSS): keep the full public path so its issuer baseUrl matches
    } else if (path === PREFIX || path === PREFIX + "/") {
      path = "/";
    } else if (path.startsWith(PREFIX + "/")) {
      path = path.slice(PREFIX.length); // diary at root
    } else {
      return new Response("not found", { status: 404 });
    }
    const target = new URL(request.url);
    target.hostname = HIDDEN_HOST; // Host header → the hidden tunnel's ingress matches on it
    target.pathname = path;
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
