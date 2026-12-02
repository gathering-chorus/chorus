// @domain: tests — shared by the #5034 Athena domain-page suites
/**
 * #5034 — how the Athena domain-page suites open the page.
 *
 * The pipeline's test step runs before the card is deployed anywhere, and the only server
 * with Athena's data is the live one, which serves main's copy of the page (Kade, 11-24).
 * So the page's own files (platform/api/public/athena/*) are served from THIS tree with
 * page.route, and only the data calls (/owl, /api, /sparql-read, /domains…) go to the live
 * server. A card that changes the page is graded on its own page.
 * Named limit: a change to an endpoint is not tested here before it lands.
 */
const fs = require('fs');
const path = require('path');

const ROOT = path.resolve(__dirname, '..', '..', '..');
const ATHENA_DIR = path.join(ROOT, 'platform', 'api', 'public', 'athena');
const BASE = (process.env.ATHENA_URL || 'http://localhost:3340').replace(/\/+$/, '');
const DOMAIN = process.env.ATHENA_DOMAIN || 'principles';
const PHONE = { width: 390, height: 844 };
const TYPES = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.css': 'text/css; charset=utf-8' };

/**
 * The file in this tree's athena directory a request URL names, or null. Null for a name that
 * leaves the directory (an encoded `..`, an absolute path) and for a file the tree does not have.
 */
function ownAthenaFile(url) {
  const name = decodeURIComponent(new URL(url).pathname.split('/athena/')[1] || '');
  const file = path.join(ATHENA_DIR, name);
  return file.startsWith(ATHENA_DIR + path.sep) && fs.existsSync(file) ? file : null;
}

/** Serve /athena/<file> from this tree. A file this tree does not have is a 404, never the live copy. */
async function serveOwnAthenaFiles(page) {
  await page.route(/\/athena\/[^?#]+\.(html|js|css)(\?.*)?$/, async (route) => {
    const file = ownAthenaFile(route.request().url());
    if (!file) {
      const name = new URL(route.request().url()).pathname.split('/athena/')[1] || '';
      return route.fulfill({ status: 404, contentType: 'text/plain', body: `not in this tree: athena/${name}` });
    }
    return route.fulfill({ status: 200, contentType: TYPES[path.extname(file)] || 'application/octet-stream', body: fs.readFileSync(file) });
  });
}

/**
 * #5041 — the Conformance fold's read (GET /api/chorus/policies/counts) runs the whole domain lint
 * on the server: about 12 s alone. Every open of the ops view starts one, and these suites open it
 * some thirty times, several at once. Lints then queue past the 30 s the sign-in door gives its
 * upstream and a fold reads "Cannot reach": run 4 of #5041 went red on exactly that (13:06), in a
 * test that has nothing to do with the lint's speed, and the links suite twice before it.
 * So the lint is run ONCE per test process, asked of chorus-api directly with time to finish, and
 * that real answer is what a page's policies read is given. The tests that are ABOUT this read
 * (that the door serves it, that the fold then says something true) pass `lint: 'live'` and read
 * it the way a phone does. A test that plants its own policies answer registers its route later,
 * and the later route wins.
 * Named limit: a phone still waits on the live lint, and under load it can still pass 30 s.
 */
const lintAnswers = new Map();
// Asked with the test process's own fetch, never a test's `page.context().request`: the answer is
// cached for the whole process, and a context's request dies with its test (nightly 11-28: 13 later
// tests read the first test's "Test ended" rejection). A read that fails is not kept.
function lintAnswer(search, base = BASE) {
  const key = base + search;
  if (!lintAnswers.has(key)) lintAnswers.set(key, (async () => {
    // #5044 — a server with this card answers a domain's read at once, and says `checking` while
    // its check runs: ask again until it has a measured result (five minutes at most). A server
    // without the card answers once, when its lint is done.
    for (let asked = 0; ; asked++) {
      const r = await fetch(`${base}/api/chorus/policies/counts${search}`, { signal: AbortSignal.timeout(300_000) });
      const body = await r.text();
      let b = null;
      try { b = JSON.parse(body); } catch (e) { b = null; }   // not JSON: handed on as it is, for the page to report
      if (!(b && b.checking && asked < 100)) return { status: r.status, body };
      await new Promise((done) => setTimeout(done, 3000));
    }
  })().catch((e) => { lintAnswers.delete(key); throw e; }));
  return lintAnswers.get(key);
}
// `base` is the server asked: chorus-api, or a stand-in in the helper's own test
async function serveLintOnce(page, base = BASE) {
  await page.route((url) => /\/api\/chorus\/policies\/counts$/.test(url.pathname), async (route) => {
    const a = await lintAnswer(new URL(route.request().url()).search, base);
    return route.fulfill({ status: a.status, contentType: 'application/json', body: a.body });
  });
}

// ---------------------------------------------------------------------------------------------
// #5044 — the two routes that card changes (a domain's Pipeline, a domain's Conformance read),
// answered by THIS tree's handlers before the land. platform/api/tests/lib/own-routes-5044.ts is
// a small server that runs those handlers (its header says how); it is started once per test
// process and a page's reads of the two routes are handed its answers. Nothing is written by hand.
// Off in the nightly and the after-the-land check (LIVE_DISCOVERY): those read the server as served.
//   conformance 'measured' (default)  the answer once this tree's check has a result
//               'raw'                 the handler's answer as it stands (the tests about waiting,
//                                     staleness and failure, which steer it with ownControl)
//               'none'                the Conformance read is left alone (a test planted its own)
//   always      serve them in the nightly too: a test that steers the handlers needs them anywhere
const OWN_SCRIPT = path.join(ROOT, 'platform', 'api', 'tests', 'lib', 'own-routes-5044.ts');
let ownStarted = null;
function ownRoutes() {
  if (!ownStarted) ownStarted = new Promise((resolve, reject) => {
    const { spawn: start } = require('child_process');
    const child = start(path.join(ROOT, 'platform', 'api', 'node_modules', '.bin', 'tsx'), [OWN_SCRIPT], { env: { ...process.env, ATHENA_URL: BASE }, stdio: ['ignore', 'pipe', 'pipe'] });
    let out = '';
    let err = '';
    child.stderr.on('data', (d) => { err += d; });
    child.stdout.on('data', (d) => { out += d; const m = /READY (\d+)/.exec(out); if (m) resolve({ origin: `http://127.0.0.1:${m[1]}` }); });
    child.once('error', (e) => reject(new Error(`own-routes-5044 could not start: ${e.message}`)));
    child.once('exit', (code) => reject(new Error(`own-routes-5044 ended (exit ${code}) before it was ready:\n${err}`)));
    process.once('exit', () => { try { child.kill(); } catch (e) { process.stderr.write(`own-routes-5044: could not stop: ${e.message}\n`); } });
  });
  return ownStarted;
}
async function own(pathAndQuery) {
  const o = await ownRoutes();
  // ten minutes: with every suite's workers running at once the real lint has taken over five (pass 1, 11-25 19:05)
  const r = await fetch(o.origin + pathAndQuery, { signal: AbortSignal.timeout(600_000) });
  return { status: r.status, body: await r.text() };
}
/** Steer this tree's handlers (clock, lint: see own-routes-5044.ts). Answers the state. */
async function ownControl(query) { return JSON.parse((await own(`/control?${query}`)).body); }
/** Wait until the check running for a domain, if any, has ended (asked again each 45 s, for fifteen minutes at most). */
async function ownSettled(domain = DOMAIN) {
  for (let i = 0; i < 20; i++) if (JSON.parse((await own(`/settled?domain=${encodeURIComponent(domain)}`)).body).settled) return;
  throw new Error(`own-routes-5044: the check for ${domain} had not ended after fifteen minutes`);
}
/** This tree's Pipeline answer for a domain; `fail` names a sibling read to fail (see own-routes-5044.ts). */
async function ownPipeline(domain = DOMAIN, fail = '') {
  return own(`/pipeline?domain=${encodeURIComponent(domain)}${fail ? '&fail=' + encodeURIComponent(fail) : ''}`);
}
async function ownMeasured(domain) {
  const ask = () => own(`/counts?domain=${encodeURIComponent(domain)}`);
  let a = await ask();
  for (let i = 0; i < 3 && a.status === 200 && JSON.parse(a.body).checking; i++) { await ownSettled(domain); a = await ask(); }
  return a;
}
/**
 * #5056 run 15 — the page tests waited on a FRESH principles check inside their 180 s page wait.
 * That check takes 104 s alone (12-02 07:50; 12 s on 11-24, 95 s on 11-30) and passed 180 s beside
 * the other suites, so two page tests went red with the page itself fine. Run the check once before
 * a group of page tests, under this hook's own limit, so the page reads its kept result
 * (realLint keeps it ten minutes) and a page wait never includes a check.
 */
async function warmConformance(domain = DOMAIN) {
  if (LIVE_DISCOVERY) { await lintAnswer(`?domain=${encodeURIComponent(domain)}`); return; }
  await ownMeasured(domain);
}
const WARM_LIMIT_MS = 600_000;
/**
 * #5045 — a domain's Gaps read (GET /api/chorus/domain/<d>/gaps), answered by this tree's handler.
 * `gaps` states what a Domain row holds, by domain: { principles: '5047,99999' } (card numbers),
 * '' (none), or 'down' (the store does not answer). The rows that carry chorus:gapCard are written
 * after the model deploy, so before the land the store holds none: a domain not named here reads
 * the live store and answers as it stands. The board the numbers are joined to is always the live one.
 */
async function serveOwnGaps(page, gaps = {}) {
  await page.route((url) => /\/api\/chorus\/domain\/[^/]+\/gaps$/.test(url.pathname), async (route) => {
    const d = decodeURIComponent(new URL(route.request().url()).pathname.split('/').slice(-2)[0]);
    const stated = Object.prototype.hasOwnProperty.call(gaps, d) ? gaps[d] : null;
    const a = await own(`/gaps?domain=${encodeURIComponent(d)}${stated === 'down' ? '&store=down' : stated === null ? '' : '&cards=' + encodeURIComponent(stated)}`);
    return route.fulfill({ status: a.status, contentType: 'application/json', body: a.body });
  });
}

// #5042 AC5 — the API page (/athena/api-docs/<domain>/<collection>/ and its viewer files), answered
// by this tree's handler before the land (own-routes-5044.ts); off in the nightly and after the land.
async function ownApiDocs(url) {
  const u = new URL(url);
  const o = await ownRoutes();
  const r = await fetch(o.origin + u.pathname.slice(u.pathname.indexOf('/athena/api-docs/')) + u.search, { redirect: 'manual', signal: AbortSignal.timeout(60_000) });
  const headers = {};
  for (const k of ['content-type', 'location']) { const v = r.headers.get(k); if (v) headers[k] = v; }
  return { status: r.status, headers, body: Buffer.from(await r.arrayBuffer()) };
}
async function serveOwnApiDocs(page) {
  if (LIVE_DISCOVERY) return;
  await page.route((url) => url.pathname.includes('/athena/api-docs/'), async (route) => route.fulfill(await ownApiDocs(route.request().url())));
}

async function serveOwnRoutes(page, { conformance = 'measured', always = false, gaps = {} } = {}) {
  // a test that states a row's gaps is steering the handler: it is served from this tree anywhere,
  // the nightly included. With nothing stated, the nightly and the after-the-land check read the live route.
  if (Object.keys(gaps).length || !LIVE_DISCOVERY || always) await serveOwnGaps(page, gaps);
  if (LIVE_DISCOVERY && !always) return;
  const hand = (route, a) => route.fulfill({ status: a.status, contentType: 'application/json', body: a.body });
  await page.route((url) => /\/api\/chorus\/domain\/[^/]+\/pipeline$/.test(url.pathname), async (route) =>
    hand(route, await own(`/pipeline?domain=${new URL(route.request().url()).pathname.split('/').slice(-2)[0]}`)));
  if (conformance === 'none') return;
  await page.route((url) => /\/api\/chorus\/policies\/counts$/.test(url.pathname) && url.searchParams.has('domain'), async (route) => {
    const d = new URL(route.request().url()).searchParams.get('domain');
    return hand(route, conformance === 'raw' ? await own(`/counts?domain=${encodeURIComponent(d)}`) : await ownMeasured(d));
  });
}

/** Open the domain page at the given width and wait until its folds have drawn. */
async function openDomainPage(page, { width = PHONE.width, height = PHONE.height, domain = DOMAIN, lint = 'once', gaps = {} } = {}) {
  await page.setViewportSize({ width, height });
  if (lint !== 'live') { await serveLintOnce(page); await serveOwnRoutes(page, { gaps }); }
  await serveOwnAthenaFiles(page);
  await serveDiscoveryAsLanded(page);
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e)));
  await page.goto(`${BASE}/athena/domain.html?d=${encodeURIComponent(domain)}`, { waitUntil: 'domcontentloaded' });
  // the facets and the Code fold draw after their own fetches; the placeholder text goes when they have
  // (#5041: the files are in the Code fold, #code-slot; the separate Files fold is gone)
  await page.waitForFunction(() => {
    const f = document.getElementById('facets');
    const code = document.querySelector('#code-slot details');
    return f && code && f.querySelector('details.fold') && !/loading the materialized view/.test(f.textContent);
  }, null, { timeout: 45_000 });
  // a closed fold still holds its table: open every one, as a reader would
  await page.evaluate(() => document.querySelectorAll('details').forEach((d) => { d.open = true; }));
  return { errors };
}

const isModelViewPath = (p) => p === '/domains' || p.startsWith('/domains/');

/**
 * Discovery as it will read once this card's server change is live.
 * The directory of what is served (GET /owl/) is built by chorus-api, and the pipeline's test
 * step runs before any server from this tree exists (Kade, 11-24). So before the land the live
 * directory still lacks every domain served by its own generated API, and the page would be
 * graded on the old server. This adds the entries that are MISSING, in the merged form the
 * server change produces (the API's own route with /v1 in front); an entry the live directory
 * already has is left alone. ATHENA_DISCOVERY=live turns this off, and so does the nightly
 * (werk-test sets WERK_TEST_NIGHTLY=1, #5034 AC5): the nightly and the after-the-land check
 * read the directory exactly as served.
 * `omit` removes kinds instead: a negative proof draws the page as it was before the fix.
 */
// Nothing is stood in any more. The server change landed 11-24 20:22 and the live directory lists
// Principle itself, so the suites read it as served. The stand-in that was here wrote its entry
// with "kind" before "collection"; the real answer has them the other way round, and rows.js
// matched on that order, so the rows page passed here and was wrong in production (found by the
// after-the-land run, 20:29). A stand-in for a server change must be the server's real answer,
// byte for byte, or not exist.
const LANDED_ENTRIES = [];
const LIVE_DISCOVERY = process.env.ATHENA_DISCOVERY === 'live' || process.env.WERK_TEST_NIGHTLY === '1';
// #5042 — the generated door's OpenAPI route, as the merge lists it once the door that serves it is
// live, and the document itself: the file the generator wrote, which the door embeds. Both stand in
// only until the land (platform/api/tests/lib/own-routes-5044.ts reads it through asLanded and landedDocument).
const LANDED_OPENAPI = LIVE_DISCOVERY ? [] : [
  { kind: 'Principle', openapi: '/v1/principles/principles/openapi.json', file: 'shaping/domains/principles/api/surfaces/Principle.openapi.json' },
];
/** #5042 — the stood-in document for a request path, or null: the generator's own file, as the door embeds it. */
function landedDocument(pathname) {
  const l = LANDED_OPENAPI.find((x) => pathname.endsWith('/owl' + x.openapi));
  return l ? fs.readFileSync(path.join(ROOT, l.file), 'utf8') : null;
}
function asLanded(body) {
  if (LIVE_DISCOVERY) return body;
  for (const p of LANDED_ENTRIES) if (!(body.primitives || []).some((x) => x.kind === p.kind)) (body.primitives ||= []).push(p);
  for (const p of body.primitives || []) { const l = LANDED_OPENAPI.find((x) => x.kind === p.kind); if (l && p.openapi === undefined) p.openapi = l.openapi; }
  return body;
}
async function serveOpenapiAsLanded(page) {
  if (!LANDED_OPENAPI.length) return;
  await page.route((url) => landedDocument(url.pathname) !== null, (route) =>
    route.fulfill({ status: 200, contentType: 'application/json', body: landedDocument(new URL(route.request().url()).pathname) }));
}
/**
 * A route that answers with the live door's JSON, changed by `change(body)` (which edits it in place).
 * The body is read at once, as text: a page.reload or the test's end while it is read disposes the
 * live response (run 13's "Response has been disposed"), and that request is let go, since the
 * reloaded page asks again. Any other failure is thrown. The answer is JSON with no copied headers:
 * the old content-length and content-encoding would not fit the changed body.
 */
function rewriteLive(change) {
  return async (route) => {
    let live, text;
    try { live = await route.fetch(); text = await live.text(); } catch (e) {
      if (/disposed|closed|Test ended/.test(String(e && e.message))) return route.abort().catch(() => {});
      throw e;
    }
    const body = JSON.parse(text);
    await change(body);
    return route.fulfill({ status: live.status(), contentType: 'application/json', body: JSON.stringify(body) });
  };
}
// `under` is where the page is opened: BASE, or a door's origin + mount (#5042: one stand-in for both)
async function serveDiscoveryAsLanded(page, omit = [], under = BASE) {
  if (LIVE_DISCOVERY && !omit.length) return;
  await serveOpenapiAsLanded(page);
  const at = new URL(under);
  await page.route((url) => url.origin === at.origin && url.pathname === at.pathname.replace(/\/$/, '') + '/owl/', rewriteLive((body) => {
    Object.assign(body, asLanded(body));
    body.primitives = (body.primitives || []).filter((p) => !omit.includes(p.kind));
  }));
}

/**
 * What the doors themselves hold for each class the domain declares, asked directly and never
 * through the page's own lookup (Kade, 11-24: a test that reuses the page's logic shares its bug).
 * Returns [{ kind, held, collection, rows }]:
 *   held        how many rows of the class the GRAPH holds, counted by a read of the store. This
 *               is the truth the page is held to. It does not pass through any directory of what
 *               is served, so a directory that leaves a class out cannot make the page look right
 *               (first draft, 11-24 14:57: truth came from the directory, and the test agreed
 *               with "Not served" over 14 rows).
 *   collection  where the directory says the class is served; null when it lists none.
 *   rows        the row names that collection answers with; null when it did not answer.
 */
async function graphCount(page, kind) {
  const r = await page.request.post(`${BASE}/sparql-read`, { timeout: 30_000, headers: { Accept: 'application/sparql-results+json' },
    data: { query: `PREFIX chorus: <https://jeffbridwell.com/chorus#> SELECT (COUNT(DISTINCT ?s) AS ?n) WHERE { GRAPH ?g { ?s a chorus:${kind.replace(/[^\w-]/g, '')} } }` } });
  if (!r.ok()) throw new Error(`the store did not answer for ${kind}: HTTP ${r.status()}`);
  return Number((await r.json()).results.bindings[0].n.value);
}
async function doorTruth(page, domain = DOMAIN) {
  const get = async (p) => { const r = await page.request.get(BASE + p, { timeout: 20_000 }); return r.ok() ? r.json() : null; };
  const row = ((await get('/owl/domains'))?.data || []).find((r) => r.name === domain);
  const vocab = [].concat(row?.definesVocabulary || []).filter(Boolean);
  const listed = asLanded((await get('/owl/')) || {}).primitives || [];
  const out = [];
  for (const kind of vocab) {
    const collection = listed.find((p) => p.kind === kind)?.collection || null;
    const body = collection ? await get('/owl' + collection) : null;
    out.push({ kind, held: await graphCount(page, kind), collection, rows: body && Array.isArray(body.data) ? body.data.map((r) => String(r.name)).sort() : null });
  }
  return out;
}

/** Serve the model view (/domains, /domains/<d>, /domains/<d>/<i>) from this tree's one template. */
async function serveOwnModelView(page) {
  await page.route((url) => url.origin === new URL(BASE).origin && isModelViewPath(url.pathname), (route) =>
    route.fulfill({ status: 200, contentType: TYPES['.html'], body: fs.readFileSync(path.join(ATHENA_DIR, 'domains-view.html')) }));
}

/** Open the model view of the domain and wait until its shared fold has drawn schema and instances. */
async function openModelView(page, { width = PHONE.width, height = PHONE.height, domain = DOMAIN, omit = [] } = {}) {
  await page.setViewportSize({ width, height });
  await serveOwnAthenaFiles(page);
  await serveOwnModelView(page);
  await serveDiscoveryAsLanded(page, omit);
  const errors = [];
  page.on('pageerror', (e) => errors.push(String(e)));
  await page.goto(`${BASE}/domains/${encodeURIComponent(domain)}`, { waitUntil: 'domcontentloaded' });
  await page.waitForSelector('#mfold-slot[data-mfold-ready="1"]', { timeout: 45_000 });
  return { errors };
}

/** Every same-origin link the page shows, once each. */
async function sameOriginLinks(page) {
  return page.evaluate(() => [...new Set([...document.querySelectorAll('a[href]')].map((a) => a.href))]
    .filter((h) => h.startsWith(location.origin + '/')));
}

/**
 * Why a link is dead, or null when it leads somewhere.
 *   - a page of the Athena family must exist in this tree;
 *   - anything else must answer under 400;
 *   - a model-view path is one template that answers 200 for ANY name, so its status proves
 *     nothing: it is opened, and a page that drew its "no such…/not found/could not read"
 *     note is dead.
 */
async function deadLinkReason(page, href) {
  const u = new URL(href);
  if (/^\/athena\/[^/]+\.(html|js|css)$/.test(u.pathname)) {
    return fs.existsSync(path.join(ATHENA_DIR, decodeURIComponent(u.pathname.slice('/athena/'.length)))) ? null : 'no such Athena page in this tree';
  }
  if (isModelViewPath(u.pathname)) {
    const tab = await page.context().newPage();
    try {
      await serveOwnAthenaFiles(tab);
      await serveOwnModelView(tab);
      await serveDiscoveryAsLanded(tab);
      await tab.goto(href, { waitUntil: 'domcontentloaded' });
      await tab.waitForFunction(() => !/Loading the model/.test(document.getElementById('app')?.textContent || ''), null, { timeout: 30_000 });
      const note = await tab.evaluate(() => document.querySelector('#app > .note')?.textContent.trim().slice(0, 90) || null);
      return note ? `the page says: ${note}` : null;
    } catch (e) {
      return `did not draw: ${String(e.message || e).split('\n')[0]}`;
    } finally { await tab.close(); }
  }
  // #5042 AC5 — before the land the API page is this tree's (own-routes-5044.ts): its answer, not the live one
  if (!LIVE_DISCOVERY && u.pathname.includes('/athena/api-docs/')) {
    try { const a = await ownApiDocs(href); return a.status < 400 ? null : `HTTP ${a.status} (this tree's API page)`; }
    catch (e) { return `no answer from this tree's API page: ${String(e.message || e).split('\n')[0]}`; }
  }
  // #5042 — before the land a generated door's OpenAPI route is stood in (LANDED_OPENAPI): the link
  // answers what the stand-in serves, the generator's own file, which must exist and parse
  if (LANDED_OPENAPI.some((l) => u.pathname.endsWith('/owl' + l.openapi))) {
    try { return JSON.parse(landedDocument(u.pathname)).openapi ? null : 'the stood-in document is not OpenAPI'; }
    catch (e) { return `the stood-in document does not read: ${e.message}`; }
  }
  try {
    const r = await page.request.get(href, { timeout: 20_000 });
    return r.status() < 400 ? null : `HTTP ${r.status()}`;
  } catch (e) { return `no answer: ${String(e.message || e).split('\n')[0]}`; }
}

/** The dead links among `hrefs`, as "path — reason" lines. */
async function deadLinks(page, hrefs) {
  const dead = [];
  for (const h of hrefs) {
    const why = await deadLinkReason(page, h);
    if (why) dead.push(`${h.replace(BASE, '')} — ${why}`);
  }
  return dead;
}

// ---------------------------------------------------------------------------------------------
// #5040 — opening the pages the way Jeff's phone does: through the sign-in door.
//
// Jeff, 2026-11-25 08:06, with five phone screenshots: "the page is way too broken to do an
// interview". Every suite above was green at that moment, because everything above opens the
// pages at localhost:3340, at the root. His phone opens them at the public address, behind
// chorus-share-guard: an allow list, a session, GET and HEAD only, and on the apex a /chorus mount.
//
// startDoor runs the REAL door (platform/scripts/chorus-share-guard.py) on a scratch port:
//   - at the mount asked for: '/chorus' as on the public apex, '' as on the door's own host;
//   - the real allow list (config/share-allowlist.txt), read from THIS tree;
//   - its upstream is the live chorus-api, as in production;
//   - a scratch identity world (one test person, a scratch cookie key, offline: no identity
//     provider is contacted), and a session minted by the door's own --sign-session.
// Nothing of the door is re-implemented here. The pages' own files are served from this tree
// (the header of this file says why); every data call goes through the door.
// (These live in this file, not a second lib: the layout rule counts files under proving/flows.)
const os = require('os');
const net = require('net');
const { spawn, execFileSync } = require('child_process');

const GUARD = path.join(ROOT, 'platform', 'scripts', 'chorus-share-guard.py');
const DOOR_ALLOW = path.join(ROOT, 'config', 'share-allowlist.txt');
const DOOR_PERSON = 'https://example.test/tester-5040#me';

// A port the system says is free. Another process could take it before the door binds; the door
// then exits, and startDoor reports that with the door's own log, never a silent hang.
const freePort = () => new Promise((resolve, reject) => {
  const s = net.createServer();
  s.once('error', reject);
  s.listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => resolve(port)); });
});

/**
 * Start the door. Returns { origin, mount, cookie, stop, log }.
 * `allowFile` lets a negative proof run the door on another list.
 */
async function startDoor({ allowFile = DOOR_ALLOW, mount = '/chorus' } = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'door-5040-'));
  const port = await freePort();
  fs.writeFileSync(path.join(dir, 'principals.txt'), DOOR_PERSON + '\n');
  fs.writeFileSync(path.join(dir, 'person-sessions.json'), JSON.stringify({ 'tester-5040-browser': { principal: 'tester-5040', row: { name: 'tester-5040-browser' } } }));
  const env = { ...process.env,
    SHARE_PRINCIPALS_FILE: path.join(dir, 'principals.txt'), SHARE_STATE_FILE: path.join(dir, 'oidc-state.json'),
    SHARE_PERSON_SESSIONS: path.join(dir, 'person-sessions.json'), SHARE_OIDC_OFFLINE: '1',
    ATHENA_MAKE_URL: 'http://127.0.0.1:9', // a renewal never writes a real Session row
    SHARE_ALLOW_FILE: allowFile, SHARE_UPSTREAM: BASE, SHARE_PATH_PREFIX: mount, SHARE_PORT: String(port),
    SHARE_PUBLIC_ORIGIN: `http://127.0.0.1:${port}`, SHARE_COOKIE_DOMAIN: '' };
  delete env.SHARE_ALLOW;
  const logFile = path.join(dir, 'door.log');
  const out = fs.openSync(logFile, 'a');
  const child = spawn('python3', [GUARD], { env, stdio: ['ignore', out, out] });
  const origin = `http://127.0.0.1:${port}`;
  const stop = () => {
    try { child.kill(); } catch (e) { process.stderr.write(`door-5040: could not stop the door: ${e.message}\n`); }
    fs.rmSync(dir, { recursive: true, force: true });
  };
  // the door's log, for a failure message; a log that cannot be read is said so, not hidden
  const log = () => { try { return fs.readFileSync(logFile, 'utf8'); } catch (e) { return `(door log unreadable: ${e.message})`; } };
  let up = false;
  for (let i = 0; i < 100 && !up; i++) {
    if (child.exitCode !== null) { const text = log(); stop(); throw new Error(`the door did not start (exit ${child.exitCode}):\n${text}`); }
    // not yet listening is the expected answer while it starts: wait and ask again, each ask bounded
    up = await fetch(`${origin}${mount}/_auth/whoami`, { redirect: 'manual', signal: AbortSignal.timeout(2_000) }).then(() => true, () => false);
    if (!up) await new Promise((r) => setTimeout(r, 100));
  }
  if (!up) { const text = log(); stop(); throw new Error(`the door never answered on ${origin}:\n${text}`); }
  // the session is signed by the door's own code, with the key the running door just wrote
  const cookie = execFileSync('python3', [GUARD, '--sign-session', DOOR_PERSON, 'tester-5040-browser'], { env, encoding: 'utf8' }).trim();
  return { origin, mount, cookie, stop, log };
}

/**
 * A browser page signed in at the door, at phone width, with this tree's own page files.
 * `timezoneId` (#5041) puts the reader in another time zone, so "shown in local time" can be told
 * apart from "shown as stored": this machine sits in the zone the stored times are written in.
 */
async function signedInPage(browser, door, { width = PHONE.width, height = PHONE.height, timezoneId, lint = 'once' } = {}) {
  const context = await browser.newContext({ viewport: { width, height }, ...(timezoneId ? { timezoneId } : {}) });
  await context.addCookies([{ name: 'chorus_share_session', value: door.cookie, url: door.origin }]);
  const page = await context.newPage();
  openedPages.add(page);   // let go by letRoutesGo after the test
  if (lint !== 'live') { await serveLintOnce(page); await serveOwnRoutes(page); }   // see serveLintOnce: one lint per test process, not one per open; #5044: the card's two routes from this tree
  const refused = [];
  const M = door.mount;
  const mountRe = M.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  // every request the page makes that the door (or anything else) answers 4xx/5xx, and every one that leaves the door
  page.on('response', (r) => { if (r.status() >= 400) refused.push(`${r.status()} ${r.request().method()} ${r.url().replace(door.origin, '')}`); });
  page.on('request', (r) => { const u = r.url(); if (/^https?:/.test(u) && !u.startsWith(door.origin + M + '/') && !/fonts\.(googleapis|gstatic)\.com/.test(u)) refused.push(`LEFT THE DOOR ${r.method()} ${u.replace(door.origin, '')}`); });
  page.on('requestfailed', (r) => refused.push(`FAILED ${r.method()} ${r.url().replace(door.origin, '')} (${r.failure()?.errorText || 'no reason'})`));
  // this tree's page files, under the mount, and the one model-view template
  await page.route((url) => url.origin === door.origin && new RegExp(`^${mountRe}/athena/[^?#]+\\.(html|js|css)$`).test(url.pathname), (route) => {
    const file = ownAthenaFile(route.request().url());
    if (!file) return route.fulfill({ status: 404, contentType: 'text/plain', body: 'not in this tree' });
    return route.fulfill({ status: 200, contentType: TYPES[path.extname(file)] || 'application/octet-stream', body: fs.readFileSync(file) });
  });
  await page.route((url) => url.origin === door.origin && (url.pathname === `${M}/domains` || url.pathname.startsWith(`${M}/domains/`)), (route) =>
    route.fulfill({ status: 200, contentType: TYPES['.html'], body: fs.readFileSync(path.join(ATHENA_DIR, 'domains-view.html')) }));
  return { page, context, refused };
}

// ---------------------------------------------------------------------------------------------
// #5041 — the page as Jeff walked it on his phone, 2026-11-25 10:22 to 10:34: main at #5040.
// Every #5041 negative proof draws THAT page (cut from git, never rebuilt by hand) and shows the
// new check red on it. `under` is where the page is opened: BASE, or a door's origin + mount.
const BEFORE_5041 = 'd15c881c5729f75b691a47b864749cb872389a01';
const OLD_PAGE_FILES = ['domain.html', 'facets.js', 'athena-flow.js', 'athena-flow.css', 'model-fold.js'];
const athenaFileAt = (sha, name) => execFileSync('git', ['-C', ROOT, 'show', `${sha}:platform/api/public/athena/${name}`], { encoding: 'utf8', maxBuffer: 16 * 1024 * 1024 });
async function serveAthenaFilesAsOf(page, under, sha = BEFORE_5041) {
  const at = new URL(under + '/athena/');
  await page.route((url) => url.origin === at.origin && url.pathname.startsWith(at.pathname) && OLD_PAGE_FILES.includes(url.pathname.slice(at.pathname.length)), (route) => {
    const name = new URL(route.request().url()).pathname.slice(at.pathname.length);
    return route.fulfill({ status: 200, contentType: TYPES[path.extname(name)], body: athenaFileAt(sha, name) });
  });
}
/** Open the ops view as it was before #5041 and wait until every fold it had has drawn its answer. */
async function openOldDomainPage(page, under, { domain = DOMAIN } = {}) {
  await serveAthenaFilesAsOf(page, under);
  await page.goto(`${under}/athena/domain.html?d=${encodeURIComponent(domain)}`, { waitUntil: 'domcontentloaded' });
  await page.waitForFunction(() => document.querySelector('#facets details.fold') && document.querySelector('#svc-slot details') && document.querySelector('#files-slot details')
    && document.querySelector('#mfold-slot[data-mfold-ready="1"]')
    && !/loading the materialized view|loading live from the model|running the domain lint/.test(document.body.innerText), null, { timeout: 180_000 });
}

/** After each test: the routes still answering are let go, so no route callback outlives its test
 * (nightly 11-28: "Test ended while running route callback"), the test's own page and every page
 * signedInPage opened. Every spec that serves through this file runs it as its afterEach. */
const openedPages = new Set();   // pages signedInPage opened in contexts of their own
async function letRoutesGo({ page }) {
  const pages = [page, ...openedPages];
  openedPages.clear();
  await Promise.all(pages.map((p) => (p.isClosed() ? null : p.unrouteAll({ behavior: 'ignoreErrors' }))));
}

module.exports = {
  letRoutesGo, rewriteLive, serveOwnApiDocs, ownApiDocs, LANDED_OPENAPI, asLanded, landedDocument, serveOwnGaps, serveOwnRoutes, ownControl, ownSettled, ownMeasured, warmConformance, WARM_LIMIT_MS, ownPipeline, serveLintOnce, BEFORE_5041, athenaFileAt, serveAthenaFilesAsOf, openOldDomainPage, LIVE_DISCOVERY, ROOT, ATHENA_DIR, BASE, DOMAIN, PHONE, ownAthenaFile, serveOwnAthenaFiles, serveOwnModelView, serveDiscoveryAsLanded, openDomainPage, openModelView, sameOriginLinks, deadLinks, doorTruth, startDoor, signedInPage };
