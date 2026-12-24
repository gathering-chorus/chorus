/* eslint-disable security/detect-non-literal-fs-filename, security/detect-object-injection --
 * fs paths in this server file are all server-controlled:
 *   - Constants: DB_PATH, CHORUS_LOG, CHORUS_ROOT, REPO_ROOT, /tmp/pulse-latest.json
 *   - Joins from os.homedir(), __dirname, path.resolve under app root
 *   - Filenames discovered via fs.readdirSync of trusted view/doc directories
 * Object/array indexing is on internally-derived keys (aliasToId map keyed
 * by regex-extracted view filenames). User input from req.params is forwarded
 * to handlers, which validate before reaching their own fs/index sinks.
 */
import express, { Request, Response, NextFunction } from 'express';
import { verifyAgentIdentity } from './handlers/agent-identity';
import { corsAllowOrigin } from './cors-origin'; // #2436
import Database from 'better-sqlite3';
// #3885 — the board's own store, read-only. Same file the cards CLI writes.
const VIKUNJA_DB_PATH = process.env.VIKUNJA_DB_PATH
  ?? `${process.env.HOME ?? ''}/.chorus/vikunja/db/vikunja.db`;
import { execFile, exec, spawn, fork as forkChild } from 'child_process';
import { promisify } from 'util';
import path from 'path';
import os from 'os';
import fs from 'fs';
// #3089: hoisted from the later import block so makeRequestOpMiddleware is
// initialized before the `app.use(makeRequestOpMiddleware())` call below
// (CJS compile evaluates imports in source order → TDZ if used before).
import { startEventloopAlert, setCurrentOp, makeRequestOpMiddleware, firstAppFrame } from './eventloop-alert';
import { RequestLedger, describeOverlap } from './request-ledger';
// #3742 — cross-process episode gate; the probe worker opens the same file.
import { FileEpisodeGate } from './eventloop-episode';
const EVENTLOOP_EPISODE_GATE = new FileEpisodeGate(
  process.env.CHORUS_EVENTLOOP_EPISODE_STATE ??
    `${process.env.HOME ?? ''}/.chorus/eventloop-episode.json`,
);

const execAsync = promisify(exec);
// #3197 — single root source. Replaces a wrong inline default
// ('/CascadeProjects', missing the /chorus segment) that had grown three pairs
// of compensating dual-path lookups below; with the root always correct, the
// `${ROOT}/chorus/...` and `${ROOT}/shared-observability` branches are dead and
// have been removed.
import { CHORUS_ROOT } from './lib/chorus-paths';
import { modelRelationshipsHandler, SparqlSelectResponse } from './handlers/athena-model-relationships';
import { classAtlasHandler } from './handlers/class-atlas';
import { vocabularyHandler } from './handlers/vocabulary';
import { renderNightlyPage, suiteType, fetchFailingCases, type FetchLike } from './handlers/nightly-report';
import { fusekiCsv } from './handlers/nightly-graph';
import { loadRunsFromLog } from './handlers/nightly-log';
import { readRecords, renderCrawlerValidatePage, validateDir } from './handlers/crawler-validate';
import { loadSensors, renderSensorsSection } from './handlers/sensors-panel';
import { findRun, buildReadout, renderReadoutText, previousFinished, type NightlyRunRecord } from './handlers/nightly-readout';
import { fetchLoomAnalytics, LoomCardRow } from './handlers/loom-analytics';
import { domainsViewStatus, generatedApis, mergeDiscovery, routeOwl } from './handlers/owl-generated-apis'; // #5034
import { API_DOCS_MOUNT, apiDocsViewer } from './handlers/api-docs-viewer'; // #5042

/** Extract a string message from an unknown error. #2463 wave 1: replaces `catch (err: any)` + `err.message`. */
function errMsg(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** SPARQL binding row — each variable maps to a { value, type } cell. */
type SparqlBinding = Record<string, { value: string; type?: string; datatype?: string }>;

// #4353 — athena-make, where the generated model API lives (Domain, Principle, ADR rows)
const ATHENA_MAKE_BASE = process.env.ATHENA_MAKE_URL || 'http://localhost:3360';
const app = express();
app.use(express.json());
// #4004/#4016 — the SPARQL read proxy receives `Content-Type:
// application/sparql-query`, which express.json() does not parse, so req.body
// was {} and every real page call answered 400 "a SPARQL query is required".
// Unit tests passed because they call the pure guards; the DEMO ENV caught it.
// Scoped to that one content type so nothing else changes shape.
app.use(express.text({ type: ['application/sparql-query', 'text/plain'], limit: '256kb' }));

// #3089: name every request so eventloop.blocked alerts attribute to a route
// (`op=GET /api/chorus/search`) instead of `op=unknown`. Must come BEFORE any
// route handlers so it fires on entry; clearing on `finish` + `close` so the op
// doesn't leak past the response.
app.use(makeRequestOpMiddleware());

// Request logging — every request writes to stdout so the log stays fresh.
// The line carries the request START timestamp (#3058) so an event-loop-block
// alert at time T can be matched to the request whose [start, start+ms]
// window contains T. Format is the pure formatAccessLine() (unit-tested).
// #4508 — mounted before express.static, so served files are logged too (with
// their size), and every request enters the ledger the stall alerts read.
const REQUEST_LEDGER = new RequestLedger();
app.use((req, res, next) => {
  const start = Date.now();
  const id = REQUEST_LEDGER.start(req.method, req.path, start);
  let done = false;
  const end = () => {
    if (done) return;
    done = true;
    const ms = Date.now() - start;
    const len = Number(res.getHeader('content-length'));
    const bytes = Number.isFinite(len) ? len : null;
    REQUEST_LEDGER.finish(id, res.statusCode, bytes, start + ms);
    console.log(formatAccessLine(start, req.method, req.path, res.statusCode, ms, bytes));
  };
  res.on('finish', end);
  res.on('close', end);
  next();
});

// #3618 — the security envelope: gates model-declared mutation surfaces.
// Mounted here (before route handlers) but DEPLOY-SAFE: enabled only when
// CHORUS_SECURITY_ENVELOPE_ENABLE=1 (the flip step, after a surface's consumers
// carry credentials). Off = pure pass-through. The surface table is loaded
// async from the model below (after the SPARQL client exists) and swapped into
// this mutable ref without re-mounting; empty until loaded = gates nothing.
import { securityEnvelope, type SecuredSurface } from './security-envelope';
import { projectSecuredSurfaces } from './security-surfaces-emit';
import { createIdentityVerifier, scopeQueryFor } from './es256-identity';
let SECURED_SURFACES: SecuredSurface[] = [];
// #3719 — ES256 identity + model-resolved scope (chorus:hasScope) replaces the
// HS256 shared secret. sparql is lazy-bound to athenaSparqlQuery (declared
// below; calls only happen post-boot).
// JWKS default derives from the ISSUER (a bare fetch to localhost:3001 500s —
// CSS requires the trusted-proxy hairpin headers; the logical origin serves
// /.oidc/jwks plainly, verified 2026-07-31). CHORUS_JWKS_URL overrides.
const CSS_ISSUER = process.env.CSS_ISSUER ?? 'https://id.lightlifeurbangardens.com/';
// #3728 — the scope query comes from ONE source: src/sparql/principal-scope.rq,
// the same canonical text the Rust door binds via include_str!. Read once at
// boot (the build copies src/sparql → dist/sparql, so __dirname resolves it in
// both dev and prod). A missing file fails LOUD here at startup rather than
// silently degrading every scoped write to fail-closed at runtime.
const PRINCIPAL_SCOPE_QUERY = fs
  .readFileSync(path.resolve(__dirname, 'sparql', 'principal-scope.rq'), 'utf-8')
  .trim();
// #4224 — WHERE PRINCIPALS LIVE IS A MODEL FACT, AND THIS DOOR MUST READ THE
// SAME ONE THE RUST DOOR READS. The query names two graphs: Permissions in the
// security graph, Principals in a marker graph that exists nowhere until it is
// substituted here. Left alone the marker resolves no grants and every scoped
// write fails closed — which is the safe direction, and why the marker is not
// spelled as a real graph.
//
// Resolved once, lazily, on the first allow-set refresh (the shape query needs
// athenaSparqlQuery, which is not callable at module load). An unreadable model
// leaves the default standing rather than widening to any graph.
const DEFAULT_PRINCIPAL_HOME =
  process.env.CHORUS_ALLOW_SET_GRAPH ?? 'urn:chorus:domains:security';
const PRINCIPAL_HOME_QUERY =
  'PREFIX chorus: <https://jeffbridwell.com/chorus#> PREFIX sh: <http://www.w3.org/ns/shacl#> ' +
  'SELECT ?g WHERE { GRAPH <urn:chorus:ontology> { ?shape sh:targetClass chorus:Principal ; chorus:instancesGraph ?g } } LIMIT 1';
let principalHome: Promise<string> | null = null;
function resolvePrincipalHome(): Promise<string> {
  principalHome ??= athenaSparqlQuery(PRINCIPAL_HOME_QUERY)
    .then((res) => {
      // #3721 — SPARQL omits an unbound variable from the row entirely, so the
      // cell really can be absent; typing it non-optional is what makes the
      // guard below look redundant to the linter. The guard is right.
      const rows = ((res as {
        results?: { bindings?: Array<Record<string, { value?: string } | undefined>> };
      })
        .results?.bindings ?? [])
        .map((b) => b.g?.value ?? '')
        .filter((g) => g.startsWith('urn:chorus:'));
      const home = rows[0] ?? DEFAULT_PRINCIPAL_HOME;
      console.log(`chorus-api: principals resolve from <${home}> (model-declared)`);
      return home;
    })
    .catch(() => DEFAULT_PRINCIPAL_HOME);
  return principalHome;
}
const verifyIdentity = createIdentityVerifier({
  issuer: CSS_ISSUER,
  jwksUrl: process.env.CHORUS_JWKS_URL ?? `${CSS_ISSUER.replace(/\/+$/, '')}/.oidc/jwks`,
  scopeQuery: async () =>
    scopeQueryFor(PRINCIPAL_SCOPE_QUERY, await resolvePrincipalHome()),
  sparql: (q: string) => athenaSparqlQuery(q),
  nowSecs: () => Math.floor(Date.now() / 1000),
});
app.use(securityEnvelope({
  getSurfaces: () => SECURED_SURFACES,
  verify: verifyIdentity,
  enabled: process.env.CHORUS_SECURITY_ENVELOPE_ENABLE === '1',
  emit: (event: string, fields: Record<string, string>) => {
    recordEnvelopeEvent(event, fields); // #3628 — refusals become a scrapeable counter
    const args = [event, 'silas'];
    for (const [k, v] of Object.entries(fields)) args.push(`${k}=${v}`);
    execFile(CHORUS_LOG, args, () => { /* fire-and-forget */ });
  },
}));

// #2998 — MCP transport REMOVED from chorus-api, so chorus-api redeploys no
// longer kill role-session MCP transports. #4515 — the only MCP server is the
// Rust tool runner (chorus-runner, :3342); the old TypeScript one is retired.

import { getHooksSummary } from './hooks-summary';
import { getCostSummary } from './cost-summary';
import { startMetrics, getMetrics, recordEnvelopeEvent } from './metrics';
import { formatAccessLine } from './access-log';
import { getFitnessSummary } from './fitness-summary';
import { getQualityScan, getQualityByDomain } from './quality-summary';
import { getPatternsSummary } from './patterns-summary';
import { getPostureStrip, getWerkActivity } from './jeff-summary';
import { listSessions, getSession, getSessionLog, isValidSessionId } from './session-replay';

// Serve Chorus landing at root — #2099 (promoted from /docs per product feedback)
//
// #3768 RETIRED the #3724 redirect that lived here. #3724 read /athena/domain.html
// as "the old query-param model page" and 301'd it to /domains/<d> — but that URL
// is the #3635 OPS instance page (17 materialized folds), a different ALTITUDE
// (Jeff's 2026-08-05 reframe), not a competing model surface. The redirect made
// the ops page unreachable by URL for three days, bounced the model page's own
// "ops view →" cross-link straight back, and quietly turned the #3757 drift
// test's equality vacuous (it compared the model page with itself through the
// 301 — the test now asserts the URL survives, so this exact regression fails
// loudly instead). Static serves the real file; the two altitudes cross-link.

app.use('/', express.static(path.join(__dirname, '..', 'public')));

// Legacy alias — /docs predates the landing's promotion to / (#2108). Remove once clients migrated.
app.use('/docs', express.static(path.join(__dirname, '..', 'public')));

// Serve Borg shaping surface — #2099
app.use('/borg', express.static(path.join(__dirname, '..', 'public', 'borg')));
// #4885 — the one Boston renderer, for the browser runtime too
app.use('/vendor/chorus-time', express.static(path.join(__dirname, '..', '..', 'chorus-sdk', 'time'), { extensions: ['js'] }));

// #3656 — Quality Service reparented borg→werk (Jeff: quality is part of werk —
// the gates fire in the werk pipeline). Old borg path redirects so links survive.
app.get(['/borg/quality', '/borg/quality/', '/borg/quality/index.html'], (_req: Request, res: Response) =>
  res.redirect(301, '/werk/quality/'));

// #2458 — serve migrated chorus artifacts at their new canonical locations
// (cross-repo moves from jeff-bridwell-personal-site completed in #2458)
const chorusRepoRoot = path.resolve(__dirname, '..', '..', '..');
app.use('/designing/docs', express.static(path.join(chorusRepoRoot, 'designing', 'docs'), { extensions: ['html'] }));
// #2704 — doc-catalog announces hrefs under all designing/* subdirs but only
// /designing/docs was mounted. Decisions/claudemd/domain-context/schemas
// 404'd, polluting the doc-coherence broken-hrefs ratchet with non-bugs.
app.use('/designing/decisions', express.static(path.join(chorusRepoRoot, 'designing', 'decisions'), { extensions: ['html', 'md'] }));
app.use('/designing/claudemd', express.static(path.join(chorusRepoRoot, 'designing', 'claudemd'), { extensions: ['html', 'md'] }));
app.use('/designing/domain-context', express.static(path.join(chorusRepoRoot, 'designing', 'domain-context'), { extensions: ['html', 'md'] }));
app.use('/designing/schemas', express.static(path.join(chorusRepoRoot, 'designing', 'schemas'), { extensions: ['html', 'md', 'json'] }));
app.use('/roles/silas/adr', express.static(path.join(chorusRepoRoot, 'roles', 'silas', 'adr'), { extensions: ['html', 'md'] }));
app.use('/roles/silas/artifacts', express.static(path.join(chorusRepoRoot, 'roles', 'silas', 'artifacts'), { extensions: ['html'] }));
app.use('/roles/kade/artifacts', express.static(path.join(chorusRepoRoot, 'roles', 'kade', 'artifacts'), { extensions: ['html'] }));
// #3361 — value-stream tree mount: chorus UI pages moved home from gathering
// land under building/ (e.g. building/products/werk/werk-process,
// building/products/convergence/nifi-chorus-integration-design). Served here so
// the page lives in its ADR-041 home, not in gathering.
app.use('/building', express.static(path.join(chorusRepoRoot, 'building'), { extensions: ['html'] }));

// #3361 — chorus pages moved home from gathering. Served as PRE-RENDERED STATIC
// HTML (rendered from the relocated EJS views by render-chorus-pages.cjs, output
// to public/chorus-pages/). No runtime template engine: a new runtime npm dep
// (ejs) does not survive the chorus-api deploy's node_modules lifecycle, so the
// pages serve as committed static files — nothing for the pipeline to drop, and
// the html lands in canon via git merge + the existing public/ static serving.
// Live/dynamic data wiring is the prioritized follow-on (#3361); these are shells
// or empty-data snapshots until then (Jeff: move home now, fix data later).
const chorusPageDir = path.join(__dirname, '..', 'public', 'chorus-pages');
const sendChorusPage = (file: string) =>
  (_req: Request, res: Response) => res.sendFile(path.join(chorusPageDir, file));
// ── #3724: path-routed domain navigation ─────────────────────────
// THREE ROUTES, ONE FILE. /domains, /domains/<domain>, /domains/<domain>/<instance>
// all serve the same template; it reads its own path and asks the model what
// that domain defines. Adding a domain to the model adds its pages with no code
// change here — that is the AC, and it is why there is no per-domain route.
//
// Path form, not ?d=<name>: Jeff pastes these URLs to his phone. A query param
// survives neither a paste nor a bookmark as legibly, and the path matches the
// graph IRI scheme so "where does this live" and "where do I click" have one
// answer.
// #3724 — THE MODEL AS A TABLE SCHEMA, per domain. Jeff, 2026-08-03: "the owl
// fold is literally the owl can we show that like a table schema?"
//
// Turtle is the ground truth and stays available below; this is the readable
// form. Per class: one row per property, with its type, whether it is required,
// and — the column that earns its place — WHERE THE FACT COMES FROM.
//
// A property can be declared by the ontology (rdfs:domain/range), required by
// the SHACL shape, or both. When those two disagree, the model is telling you
// something: DomainShape and the ontology were found declaring 8 attributes
// each with only 4 in common. A table that merged them silently would hide the
// exact incoherence we keep coming back to, so `source` is a column, not a
// footnote.
interface DomainSchemaPropRow { property: string; type: string; required: boolean; source: string[] }
type DomainSchemaBinding = NonNullable<SparqlSelectResponse['results']>['bindings'] extends (infer B)[] | undefined ? B : never;

const localName = (v: string | undefined): string => String(v || '').split(/[#/]/).pop() || '';

/** Merge one binding into a property row (type first-wins, required any-wins, sources deduped). */
function mergeDomainSchemaRow(cur: DomainSchemaPropRow, row: DomainSchemaBinding): DomainSchemaPropRow {
  const next = { ...cur, source: [...cur.source] };
  if (row.range?.value && !next.type) next.type = localName(row.range.value);
  if (row.req?.value && Number(row.req.value) >= 1) next.required = true;
  const src = row.src?.value;
  if (src && !next.source.includes(src)) next.source.push(src);
  return next;
}

/** Fold SPARQL bindings (class, prop, range, req, src) into class → property rows. Pure. */
function foldDomainSchemaRows(bindings: DomainSchemaBinding[] | undefined): Map<string, Map<string, DomainSchemaPropRow>> {
  const classes = new Map<string, Map<string, DomainSchemaPropRow>>();
  for (const row of bindings ?? []) {
    const cls = localName(row.class?.value);
    // A blank-node path is an inverse-path constraint (^hasDomain). It is a
    // real requirement and unsatisfiable by authoring, so it is SHOWN and
    // labelled rather than dropped — dropping it is how a floor nobody can
    // meet stays invisible.
    const prop = row.prop?.type === 'bnode' ? '(inverse path)' : localName(row.prop?.value);
    if (!cls || !prop) continue;
    const props = classes.get(cls) ?? new Map<string, DomainSchemaPropRow>();
    const cur = props.get(prop) ?? { property: prop, type: '', required: false, source: [] };
    props.set(prop, mergeDomainSchemaRow(cur, row));
    classes.set(cls, props);
  }
  return classes;
}

app.get('/api/athena/domain-schema/:domain', async (req: Request, res: Response) => {
  const d = String(req.params.domain || '');
  if (!/^[A-Za-z][A-Za-z0-9_-]*$/.test(d)) {
    return res.status(400).json({ error: 'bad-name', message: 'domain must be a local name' });
  }
  const query = `PREFIX chorus: <https://jeffbridwell.com/chorus#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
PREFIX sh: <http://www.w3.org/ns/shacl#>
SELECT ?class ?prop ?range ?req ?src WHERE { GRAPH <urn:chorus:domains:domains> { chorus:${d} chorus:definesVocabulary ?class } GRAPH <urn:chorus:ontology> {
  { ?prop rdfs:domain ?class . OPTIONAL { ?prop rdfs:range ?range } BIND("ontology" AS ?src) }
  UNION
  { ?sh sh:targetClass ?class ; sh:property ?b . ?b sh:path ?prop .
    OPTIONAL { ?b sh:minCount ?req } OPTIONAL { ?b sh:datatype ?range } BIND("shape" AS ?src) }
} } ORDER BY ?class ?prop`;
  const endpoint = (process.env.CHORUS_FUSEKI || 'http://localhost:3030/pods') + '/query';
  try {
    const r = await fetch(endpoint, {
      method: 'POST',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded', Accept: 'application/sparql-results+json' },
      body: 'query=' + encodeURIComponent(query),
    });
    if (!r.ok) {
      // storeReachable is explicit so a caller can never read an empty table as
      // "this class has no properties" when the truth is "we could not ask".
      return res.status(502).json({ error: 'store-unreachable', storeReachable: false, http: r.status });
    }
    // #3606 — typed bindings + Map accumulators (was `any` + Record-with-
    // dynamic-keys; same treatment as athena-model-relationships).
    // #4028 — folding lives in foldDomainSchemaRows so this handler stays
    // under the complexity bar (lint-ratchet).
    const body = (await r.json()) as SparqlSelectResponse;
    const classes = foldDomainSchemaRows(body.results?.bindings || []);
    res.json({
      domain: d,
      storeReachable: true,
      classes: [...classes.entries()].map(([name, props]) => ({
        name,
        properties: [...props.values()].sort((a, b) =>
          Number(b.required) - Number(a.required) || a.property.localeCompare(b.property)),
      })).sort((a, b) => a.name.localeCompare(b.name)),
    });
  } catch {
    res.status(502).json({ error: 'store-unreachable', storeReachable: false });
  }
});

// #3739 — the model's relationships: class-level edges (rdfs:domain × rdfs:range,
// chorus ranges only) joined through definesVocabulary into domain-level edges.
// Isolated domains are served by name — an ERD that hides them hides the finding.
app.get('/api/athena/model-relationships', modelRelationshipsHandler());

// #3992 — the Class Atlas data: classes + attributes + SHACL multiplicities +
// object edges + subclass edges, grouped per domain, one SPARQL round trip.
app.get('/api/athena/class-atlas', classAtlasHandler());
app.get('/api/athena/vocabulary', vocabularyHandler());

// #3724 — THE OWL ITSELF, per domain. Jeff, 2026-08-03: "i want to be able to
// see the owl for each domain."
//
// Everything else we serve is a PROJECTION of the model — JSON shaped by the
// generator. This is the model, in its own notation: the domain subject, the
// classes it declares as its vocabulary, the properties typed over those
// classes, and the SHACL shapes that constrain them. Four UNIONs, one CONSTRUCT,
// scoped to the schema graph.
//
// Why turtle and not more JSON: a projection can be faithful and still hide the
// thing you are checking. Reading the triples is how you verify the projection
// rather than trust it — which is the whole reason this was asked for.
// #3749 — ALSO reads the domain's own instance graph (urn:chorus:domains:<d>):
// post-ADR-051 the instances live there, not in the schema graph, and an OWL
// view scoped to the schema graph alone showed a stocked domain as empty —
// the fourth read-path split of the week, caught by Jeff live.
app.get('/api/athena/domain-owl/:domain', async (req: Request, res: Response) => {
  const d = String(req.params.domain || '');
  // Local names only. A caller-supplied IRI is how injection gets in, and the
  // model's own rule is that callers pass local names and the system forms IRIs.
  if (!/^[A-Za-z][A-Za-z0-9_-]*$/.test(d)) {
    return res.status(400).type('text/plain')
      .send('domain must be a local name (letters, digits, _ and - only)');
  }
  const query = `PREFIX chorus: <https://jeffbridwell.com/chorus#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
PREFIX sh: <http://www.w3.org/ns/shacl#>
CONSTRUCT { ?s ?p ?o } WHERE {
  # #4338 — the Domain row lives in the domains graph; the classes it claims in the ontology
  { GRAPH <urn:chorus:domains:domains> { VALUES ?s { chorus:${d} } ?s ?p ?o } }
  UNION { GRAPH <urn:chorus:ontology> { VALUES ?s { chorus:${d} } ?s ?p ?o } }
  UNION { GRAPH <urn:chorus:domains:domains> { chorus:${d} chorus:definesVocabulary ?s } GRAPH <urn:chorus:ontology> { ?s ?p ?o } }
  UNION { GRAPH <urn:chorus:domains:domains> { chorus:${d} chorus:definesVocabulary ?c } GRAPH <urn:chorus:ontology> { ?s rdfs:domain ?c ; ?p ?o } }
  UNION { GRAPH <urn:chorus:domains:domains> { chorus:${d} chorus:definesVocabulary ?c } GRAPH <urn:chorus:ontology> { ?s sh:targetClass ?c ; ?p ?o } }
  UNION
  { GRAPH <urn:chorus:domains:${d}> { ?s ?p ?o } }
}`;
  const endpoint = (process.env.CHORUS_FUSEKI || 'http://localhost:3030/pods') + '/query';
  try {
    const r = await fetch(endpoint, {
      method: 'POST',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded', Accept: 'text/turtle' },
      body: 'query=' + encodeURIComponent(query),
    });
    if (!r.ok) {
      // A store error must never render as an empty ontology — an empty result
      // and an unreachable store are different answers and this endpoint says so.
      return res.status(502).type('text/plain')
        .send(`# the store answered ${r.status}. This is NOT an empty domain —\n` +
              '# it means the model could not be read.');
    }
    res.type('text/turtle').send(await r.text());
  } catch {
    res.status(502).type('text/plain')
      .send('# the store is unreachable. This is NOT an empty domain.');
  }
});

// #5034 — the template is one file for every path, so the STATUS says whether the
// address is real: 200 the model has it, 404 it does not, 502 the model could not be
// read to say. The body is the template every time; the page draws its own note.
const domainsView = async (req: Request, res: Response) => {
  const { status, reason } = await domainsViewStatus(
    req.params.domain, req.params.instance, process.env.OWL_UPSTREAM || 'http://127.0.0.1:3360', fetch,
    req.socket.localPort ?? PORT, // the port that took this request: a bind on it would be a loop
  );
  // a 502 here is an upstream that could not be read: one line naming the path and the reason
  if (status === 502) {
    console.error(`[chorus-api] domains-view upstream unreadable ${JSON.stringify({ path: req.path, status, reason })}`);
  }
  res.status(status).sendFile(path.join(__dirname, '..', 'public', 'athena', 'domains-view.html'));
};
app.get('/domains', domainsView);
app.get('/domains/:domain', domainsView);
app.get('/domains/:domain/:instance', domainsView);
app.get('/chorus', sendChorusPage('chorus.html'));
app.get('/chorus/system', (_req: Request, res: Response) => res.redirect(301, '/chorus'));
app.get('/chorus-model-data', sendChorusPage('chorus-model-data.html'));
app.get('/borg-assessment', sendChorusPage('borg-assessment.html'));
app.get('/harvesting/icd', sendChorusPage('icd.html'));
app.get('/harvesting/convergence', sendChorusPage('icd.html'));
app.get('/harvesting/mapper', (_req: Request, res: Response) => res.redirect(301, '/harvesting/icd'));
app.get('/werk', sendChorusPage('werk.html'));
// #4031 — The Clearing's door on the hub is the path /clearing (#3886: a path
// link, never a port link — :3470 is dead off the LAN). On the public
// hostname the ingress routes /clearing to the room before chorus-api sees it
// (#3878); on localhost and the LAN nothing did, so the one link on the tile
// answered 404 ("Cannot GET /clearing"). Same host, the room's port: a redirect
// that works wherever chorus-api itself is reachable.
// #4075 — a demo variant runs its own Clearing; CLEARING_PORT (set by env-up)
// sends the door there, so the variant never leaks a viewer to prod's room.
const CLEARING_PORT = /^\d+$/.test(process.env.CLEARING_PORT ?? '') ? process.env.CLEARING_PORT : '3470';
app.get('/clearing', (req: Request, res: Response) =>
  res.redirect(302, `${req.protocol}://${req.hostname}:${CLEARING_PORT}/`));
// #3920 — /nightly: the rendered nightly report. One page, verdict first,
// reds on top; renders the run record the nightly writes, no re-derived verdicts.
// #4579 — /test-run and /api/chorus/test-run/latest (#4015) are retired: they
// read the nightly-suites log the plist wrote (retired by #4562) and TestResult
// rows (no longer written since #4536). /nightly is the nightly answer (Jeff).

// #4060 — the READOUT. One function (buildReadout) computes a run's numbers in
// Jeff's units; this route serves it as JSON or text, the page below renders
// the same object, and nightly-suites.sh delivers the text form to Jeff by
// nudge when a run finishes. A role asked "was last night green" reads this
// route (`nightly-suites.sh --readout`), so two roles give the same numbers.
// #4579 reopen — the runs come from the run log (nightly-suites.log), the one
// place the runner writes the whole run; the graph no longer carries them
// (Jeff 10-18 19:10). A log that cannot be read is a 503, never an empty green.
const WERK_TEST_UNREAD = 'the nightly run log could not be read; refusing to report numbers from anywhere else';
const nightlyFuseki = (): string => process.env.FUSEKI_QUERY || 'http://localhost:3030/pods/query';
const nightlyRuns = (): Promise<NightlyRunRecord[] | null> => loadRunsFromLog();

function readoutFor(runs: NightlyRunRecord[], runId: string) {
  const run = findRun(runs, runId);
  if (!run) return null;
  return { runs, run, readout: buildReadout(run, previousFinished(runs, run), runs) };
}

app.get('/api/chorus/nightly/runs', async (_req: Request, res: Response) => {
  const runs = await nightlyRuns();
  if (!runs) { res.status(503).json({ error: WERK_TEST_UNREAD }); return; }
  res.json({
    source: 'log',
    runs: [...runs].reverse().map((r) => ({
      runId: r.runId, startedAt: r.startedAt, completedAt: r.completedAt ?? null, completed: r.completed,
      suites: r.rows.length, failed: r.rows.filter((x) => x.status === 'fail').length,
    })),
  });
});

app.get('/api/chorus/nightly/runs/:id', async (req: Request, res: Response) => {
  const runs = await nightlyRuns();
  if (!runs) { res.status(503).json({ error: WERK_TEST_UNREAD }); return; }
  const found = readoutFor(runs, String(req.params.id));
  if (!found) { res.status(404).json({ error: `no nightly run ${req.params.id} in the graph` }); return; }
  if (req.query.format === 'text') {
    // the link points at THIS host — a werk variant links its own page, not prod's
    const base = process.env.CHORUS_API_PUBLIC_URL || `${req.protocol}://${req.get('host')}`;
    res.type('text/plain').send(renderReadoutText(found.readout, base) + '\n');
    return;
  }
  res.json(found.readout);
});

// #4277 — the declared type of a file-backed suite is read from the tree the
// run ran against (canonical). Missing file → null → "undeclared (<tool>)".
const nightlySuiteType = (r: { kind: string; path: string }): string =>
  suiteType(r, (p) => {
    const root = process.env.CHORUS_ROOT || path.resolve(__dirname, '../../..');
    try { return fs.readFileSync(path.isAbsolute(p) ? p : path.join(root, p), 'utf8').slice(0, 4096); } catch { return null; }
  });
app.get('/nightly', async (req: Request, res: Response) => {
  const runs = await nightlyRuns();
  if (!runs) { res.status(503).type('text').send(WERK_TEST_UNREAD + '\n'); return; }
  const wanted = typeof req.query.run === 'string' && req.query.run ? req.query.run : 'latest';
  const found = readoutFor(runs, wanted);
  if (!found) {
    // an unknown run is a 404; no run at all is the honest empty state
    res.status(wanted !== 'latest' ? 404 : 200).type('html').send(renderNightlyPage(null, { missingRun: wanted }));
    return;
  }
  // #4277 — the failing cases are the run's own. #4536: read from Loki by the
  // run's trace (TestResult rows are no longer written); one bounded read per
  // page, and a Loki that does not answer yields none.
  const cases = await fetchFailingCases(found.run, process.env.LOKI_URL || 'http://127.0.0.1:3102', fetch as unknown as FetchLike);
  res.type('html').send(renderNightlyPage(found.run, {
    readout: found.readout, history: found.runs, cases, typeOf: nightlySuiteType,
  }));
});
// #4290 — crawler-validate: the control report of git vs graph, both
// directions, every crawler-generated domain. Records are kept by the
// crawler's own reconcile; this page and its JSON read them.
// #4405 reopen 4 — and the sensors: each one's latest run, stale when overdue.
const doorBase = (): string => process.env.OWL_API_URL || 'http://localhost:3360';
app.get('/crawler-validate', async (_req: Request, res: Response) => {
  const history = readRecords(validateDir());
  const latest = history.length ? history[history.length - 1] : null;
  const sensors = await loadSensors(doorBase(), Date.now());
  res.type('html').send(renderCrawlerValidatePage(latest, history, renderSensorsSection(sensors)));
});
app.get('/api/crawler/validate', async (_req: Request, res: Response) => {
  const history = readRecords(validateDir());
  const latest = history.length ? history[history.length - 1] : null;
  const sensors = await loadSensors(doorBase(), Date.now());
  res.json({
    data: {
      latest,
      sensors,
      history: history.map((h) => ({ ts: h.ts, head: h.head, clean: h.clean, gaps: h.gaps })),
    },
    _meta: { timestamp: bostonNow(), dir: validateDir(), records: history.length },
  });
});
app.get('/harvest-manifests', sendChorusPage('harvest-manifests.html'));
app.get('/loom', sendChorusPage('loom.html'));
// #4036 — the per-role pages are real again. This route used to serve the hub
// back for every role URL, so all four "Read more" links led nowhere new.
// Static per-role renders (render-chorus-pages.cjs) keep it one mechanism.
app.get('/loom/:role', (req: Request, res: Response, next: NextFunction) => {
  const role = String(req.params.role).toLowerCase();
  if (!['jeff', 'wren', 'silas', 'kade'].includes(role)) return next();
  return sendChorusPage(`loom-${role}.html`)(req, res);
});
app.get('/flow', sendChorusPage('flow.html'));
app.get('/model-data', sendChorusPage('model-data.html'));
app.get('/ontology-views/:domain', sendChorusPage('model-data.html'));
// #3408 — re-live the /werk cockpit. Its client JS fetches these; they 404'd
// after the #3361 page move. Schema = the spine-events vocab, already in the
// chorus tree at designing/schemas (served straight from disk, no new data dep).
app.get('/api/werk/schema', (_req: Request, res: Response) => {
  const p = path.join(chorusRepoRoot, 'designing', 'schemas', 'spine-events.json');
  fs.readFile(p, 'utf-8', (err, raw) => {
    if (err) { res.status(404).json({ error: 'spine-events.json not found' }); return; }
    res.type('json').send(raw);
  });
});
// #3429 — safe stringify for spine-log fields (parsed as Record<string,unknown>):
// primitives render directly, objects as JSON (not "[object Object]"), null/undefined as "".
function str(v: unknown): string {
  if (v == null) return '';
  if (typeof v === 'string') return v;
  if (typeof v === 'number' || typeof v === 'boolean') return String(v);
  return JSON.stringify(v); // objects/arrays as JSON, not "[object Object]"
}
// #3429 — one spine line → an activity entry (or null to skip). Extracted so the
// /api/werk/activity handler stays under the complexity threshold.
function activityEntry(line: string, cutoffMs: number, roleF: string | null, eventF: string[] | null): Record<string, string> | null {
  if (!line.trim()) return null;
  let p: Record<string, unknown>;
  try { p = JSON.parse(line); } catch { return null; }
  const ts = Date.parse(str(p.timestamp));
  if (!Number.isNaN(ts) && ts < cutoffMs) return null;
  if (roleF && p.role !== roleF) return null;
  if (eventF && !eventF.includes(str(p.event))) return null;
  return {
    timestamp: str(p.timestamp),
    event: str(p.event),
    role: str(p.role),
    card_id: str(p.card_id ?? p.cardId),
    workflow_id: str(p.workflow_id ?? p.workflowId),
    gate: str(p.gate),
    stage: str(p.stage),
    board: str(p.board),
    title: str(p.title),
  };
}
// #3429 — loom-metrics accumulator + one-line tally, extracted so the
// /api/loom-metrics handler stays under the complexity threshold.
interface LoomAcc { done: Set<string>; pulled: Set<string>; weekly: Record<string, number>; deploys: number; demoTotal: number; }
function loomTally(acc: LoomAcc, line: string): void {
  if (!line.trim()) return;
  let p: Record<string, unknown>;
  try { p = JSON.parse(line); } catch { return; }
  const ev = str(p.event);
  const cid = str(p.card_id ?? p.cardId);
  if (ev === 'card.accepted' || ev === 'card_done' || ev === 'card.done') {
    if (cid) acc.done.add(cid);
    const d = new Date(str(p.timestamp));
    if (!Number.isNaN(d.getTime())) {
      const wk = `${String(d.getMonth() + 1).padStart(2, '0')}/${String(d.getDate()).padStart(2, '0')}`;
      acc.weekly[wk] = (acc.weekly[wk] ?? 0) + 1;
    }
  }
  if (ev === 'card.pulled' && cid) acc.pulled.add(cid);
  if (ev.includes('deploy') || ev === 'binary.deployed') acc.deploys++;
  // #3410 — demo.verdict synthesis retired; demoTotal counts REAL demos presented.
  if (ev === 'demo.presented') acc.demoTotal++;
}
// #3408 — /werk activity feed: the live spine event stream (the cockpit's heart).
// Reads the chorus.log tail (same bounded source as /context/spine — #3406) and
// returns {entries:[...]} filtered by role/event/hours, the shape werk.html's JS
// consumes. No new data dependency; the spine IS chorus-api's own event log.
app.get('/api/werk/activity', (req: Request, res: Response) => {
  const hours = Math.max(1, parseInt(str(req.query.hours) || '168', 10) || 168);
  const roleF = typeof req.query.role === 'string' && req.query.role ? req.query.role : null;
  const eventF = typeof req.query.event === 'string' && req.query.event ? String(req.query.event).split('|') : null;
  const cutoffMs = Date.now() - hours * 3600 * 1000;
  const raw = readFileTail(`${process.env.HOME}/.chorus/chorus.log`, SPINE_TAIL_BYTES);
  if (raw == null) { res.json({ entries: [], error: 'spine log unavailable' }); return; }
  const entries: Array<Record<string, string>> = [];
  for (const line of raw.split('\n')) {
    const e = activityEntry(line, cutoffMs, roleF, eventF);
    if (e) entries.push(e);
  }
  // #3408 — bound the RESPONSE too (Silas's #3406-forward flag): a polling cockpit
  // doesn't need the whole 4MB-tail's worth; return the most-recent N (default 500)
  // so the payload stays small as the spine grows. ?limit overrides (cap 2000).
  const limit = Math.min(2000, Math.max(1, parseInt(str(req.query.limit) || '500', 10) || 500));
  res.json({ entries: entries.slice(-limit) });
});
// #3408 — /werk fitness panel metrics, computed live from the spine tail (no new
// data store): weekly throughput (cards accepted per ISO-week), reject rate
// (no-go demos / total demos), deploys, and done/pulled completion. Shapes match
// werk.html renderFitnessPanel (board / weekly_throughput / reject_stats / operations).
app.get('/api/loom-metrics', (_req: Request, res: Response) => {
  const raw = readFileTail(`${process.env.HOME}/.chorus/chorus.log`, SPINE_TAIL_BYTES);
  const acc: LoomAcc = { done: new Set<string>(), pulled: new Set<string>(), weekly: {}, deploys: 0, demoTotal: 0 };
  if (raw != null) {
    for (const line of raw.split('\n')) loomTally(acc, line);
  }
  const demoNoGo = 0; // #3410 — no-go isn't carried on demo.presented; stays 0 until a real no-go signal exists
  const total = new Set([...acc.done, ...acc.pulled]).size;
  res.json({
    board: { done: acc.done.size, total },
    weekly_throughput: acc.weekly,
    reject_stats: { rate: acc.demoTotal > 0 ? Math.round((demoNoGo / acc.demoTotal) * 1000) / 10 : 0, deploys: acc.deploys },
    operations: { deploys: acc.deploys },
  });
});
// #4036 — /api/loom-analytics: the stranded #2116 instrument migrated. Board
// analytics computed on read from the Vikunja DB (read-only), no new store:
// cumulative flow, throughput + daily series, per-role lead time, bottleneck.
app.get('/api/loom-analytics', (req: Request, res: Response) => {
  const range = typeof req.query.range === 'string' ? req.query.range : 'all';
  const r = fetchLoomAnalytics({
    readCards: () => {
      const db = new Database(VIKUNJA_DB_PATH, { readonly: true, fileMustExist: true });
      try {
        return db.prepare(
          `SELECT t."index" AS id,
                  COALESCE(b.title, '') AS status,
                  COALESCE((SELECT REPLACE(l.title, 'owner:', '') FROM labels l
                              JOIN label_tasks lt ON lt.label_id = l.id
                             WHERE lt.task_id = t.id AND l.title LIKE 'owner:%' LIMIT 1), '') AS owner,
                  t.created AS created,
                  t.done AS done,
                  COALESCE(t.done_at, '') AS doneAt
             FROM tasks t
             LEFT JOIN task_buckets tb ON tb.task_id = t.id
             LEFT JOIN buckets b ON tb.bucket_id = b.id`,
        ).all().map((row) => {
          const c = row as { id: number; status: string; owner: string; created: string; done: number; doneAt: string };
          // Vikunja stores '0001-01-01…' as the not-done sentinel for done_at.
          const doneAt = c.doneAt.startsWith('0001') ? '' : c.doneAt;
          return { ...c, doneAt, done: !!c.done && doneAt !== '' } as LoomCardRow;
        });
      } finally {
        db.close();
      }
    },
  }, range);
  res.status(r.status).json(r.body);
});
// #2994 — additional role mounts. doc-catalog registered these paths but
// chorus-api had no static mounts; files exist on disk, hrefs 404'd.
app.use('/roles/silas/docs', express.static(path.join(chorusRepoRoot, 'roles', 'silas', 'docs'), { extensions: ['html', 'md'] }));
app.use('/roles/wren/artifacts', express.static(path.join(chorusRepoRoot, 'roles', 'wren', 'artifacts'), { extensions: ['html', 'md'] }));
app.use('/roles/wren/docs', express.static(path.join(chorusRepoRoot, 'roles', 'wren', 'docs'), { extensions: ['html', 'md'] }));
app.use('/roles/wren/decisions', express.static(path.join(chorusRepoRoot, 'roles', 'wren', 'decisions'), { extensions: ['html', 'md'] }));
// #2994 — /skills/<name>/SKILL.md routing. #2969 doc-catalog-add registered
// 40+ skill SKILL.md hrefs as /skills/<name>/SKILL.md, but chorus-api had no
// static mount serving them; they 404'd and inflated broken-hrefs to 68.
// Same pattern as the /designing/{decisions,claudemd,domain-context,schemas}
// fix in #2704: routes are the gap, not the catalog. Canonical skills tree
// is at chorus/skills (matches doc-catalog.ts scan dir at line 105).
app.use('/skills', express.static(path.join(chorusRepoRoot, 'skills'), { extensions: ['md', 'html'] }));
// #2994 — /diagrams/* mount. doc-catalog.ts line 105 registers urlPrefix
// '/diagrams/' for files in docs/diagrams; the mount was missing. Catches
// chorus-c4.html, skills-hooks-mapping.html, etc.
app.use('/diagrams', express.static(path.join(chorusRepoRoot, 'docs', 'diagrams'), { extensions: ['html', 'md'] }));

// #2445 wave 2 — chorus-api serves catalog HTML. Static routes try chorus
// designing/docs first (where 43 misfiled docs were relocated post-#2510),
// then fall back to gathering filesystem for content that legitimately
// lives there (gathering-domain pages, akasha consulting site).
// Express runs middleware in registration order; first hit wins.
const gatheringRepoRoot = process.env.GATHERING_REPO || '/Users/jeffbridwell/CascadeProjects/jeff-bridwell-personal-site';
app.use('/system/docs', express.static(path.join(chorusRepoRoot, 'designing', 'docs'), { extensions: ['html', 'md'] }));
app.use('/system/docs', express.static(path.join(gatheringRepoRoot, 'data', 'about'), { extensions: ['html', 'md'] }));
app.use('/chorus-docs', express.static(path.join(chorusRepoRoot, 'designing', 'docs'), { extensions: ['html'] }));
app.use('/chorus-docs', express.static(path.join(gatheringRepoRoot, 'public', 'chorus-docs'), { extensions: ['html'] }));
app.use('/gathering-docs', express.static(path.join(chorusRepoRoot, 'designing', 'docs'), { extensions: ['html'] }));
app.use('/gathering-docs', express.static(path.join(gatheringRepoRoot, 'public', 'gathering-docs'), { extensions: ['html'] }));
app.use('/akasha', express.static(path.join(gatheringRepoRoot, 'public', 'akasha'), { extensions: ['html'] }));

// Borg — Hooks summary endpoint — #2099
// Borg summary delegates — #2173 AC4: uniform run() wrapper replaces
// per-handler try/catch boilerplate. Each adapter is one line.
import { run, asStr } from './handlers/util';
import { resolveProperty } from './handlers/properties-resolve';

app.get('/api/chorus/hooks/summary', async (_req, res) => {
  const r = await run(() => getHooksSummary());
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/cost/summary', async (_req, res) => {
  const r = await run(() => getCostSummary());
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/fitness/summary', async (_req, res) => {
  const r = await run(() => getFitnessSummary());
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/quality/summary', async (_req, res) => {
  const r = await run(() => getQualityScan());
  res.status(r.status).json(r.body);
});

// #3863 — the effective-config door. Both word-cap consumers have called this
// route since #3838 and it has never existed; they fail open to a compiled
// constant on any non-ok response, so its absence was invisible from the call
// site. Proxies athena-make's generated /effective — one resolver, no second
// cascade to drift against it.
app.get('/api/chorus/properties/resolve', async (req, res) => {
  const r = await resolveProperty(
    {
      // asStr already falls back to ''. The `?? ''` I wrote here read as
      // defensive and was dead code — which is what the ratchet caught.
      key: asStr(req.query.key),
      scope: asStr(req.query.scope),
      name: asStr(req.query.name),
    },
    {
      fetchImpl: (url) => fetch(url),
      owlBase: process.env.OWL_API_URL ?? 'http://localhost:3360',
    },
  );
  res.status(r.status).json(r.body);
});

// #3029 — pain board endpoints. Same queryPainRollup the MCP tool + regression
// test use (one source, can't drift). Validated contract: {job} selector +
// event-field anchor. The HTML pages under public/borg/ consume these.
import { queryPainRollup, type RollupWindow, type TimeWindow, logsForCard, logsForTrace, recentErrors } from './handlers/logs-query';
const painLokiDeps = {
  fetchImpl: fetch,
  lokiUrl: process.env.LOKI_URL ?? 'http://localhost:3102',
  now: () => Date.now(),
  // #3149-fix — read-time domain derivation: resolve a card_id to its domain from
  // the LIVE board-cache (getBoardCards refreshes on an interval). No stale index,
  // no emit-time stamping — the rollup joins card_id -> current domain at query time.
  domainOf: (id: string): string | undefined => getBoardCards().find((c) => c.id === id)?.domain || undefined,
};
app.get('/api/chorus/pain/rollup', async (req, res) => {
  // Pass the raw window through; queryPainRollup is the single validator (don't
  // silently coerce a bad window to 7d — that returns mislabeled data). Invalid
  // window → typed time-range-invalid → 400; Loki down → 502.
  const window = (typeof req.query.window === 'string' ? req.query.window : '7d') as RollupWindow;
  const result = await queryPainRollup({ window }, painLokiDeps);
  const status = result.ok ? 200 : result.reason === 'time-range-invalid' ? 400 : 502;
  res.status(status).json(result);
});
app.get('/api/chorus/pain/card/:id', async (req, res) => {
  const id = Number(req.params.id);
  if (!Number.isFinite(id)) { res.status(400).json({ ok: false, reason: 'bad-card-id' }); return; }
  const result = await logsForCard({ card_id: id, time_window: '1d' }, painLokiDeps);
  res.status(result.ok ? 200 : 502).json(result);
});

// #3122 — trace-reader data source. Same single-source query the MCP tools use
// (logsForCard / logsForTrace); the /borg/trace.html page renders this verbatim
// so a human view and an agent view can never diverge. Purpose-named routes
// (vs /pain/card which is failure-triage-flavored) — same function underneath.
// #4515 — ?window= picks the window (the runner's logs tools pass it); a bad
// window is refused by name, never widened to a default.
const LOG_WINDOWS: TimeWindow[] = ['5m', '15m', '1h', '6h', '1d', '7d'];
function logWindow(q: unknown, dflt: TimeWindow): TimeWindow | null {
  if (q === undefined || q === '') return dflt;
  return LOG_WINDOWS.includes(q as TimeWindow) ? (q as TimeWindow) : null;
}
app.get('/api/chorus/logs/card/:id', async (req, res) => {
  const id = Number(req.params.id);
  if (!Number.isFinite(id)) { res.status(400).json({ ok: false, reason: 'bad-card-id' }); return; }
  const w = logWindow(req.query.window, '1d');
  if (!w) { res.status(400).json({ ok: false, reason: 'bad-window', allowed: LOG_WINDOWS }); return; }
  const result = await logsForCard({ card_id: id, time_window: w }, painLokiDeps);
  res.status(result.ok ? 200 : 502).json(result);
});
app.get('/api/chorus/logs/trace/:traceId', async (req, res) => {
  const traceId = req.params.traceId;
  if (!traceId) { res.status(400).json({ ok: false, reason: 'bad-trace-id' }); return; }
  const w = logWindow(req.query.window, '1d');
  if (!w) { res.status(400).json({ ok: false, reason: 'bad-window', allowed: LOG_WINDOWS }); return; }
  const result = await logsForTrace({ trace_id: traceId, time_window: w }, painLokiDeps);
  res.status(result.ok ? 200 : 502).json(result);
});
// #4515 — borg-read-flow's route (the old MCP server ran this CLI itself).
// The report is computed off the serving loop, in its own node process, and
// also refreshes ~/.chorus/reports/card-cycle-report.html. hours: 1..720.
app.get('/api/chorus/flow-report', (req, res) => {
  const raw = req.query.hours;
  const hours = raw === undefined || raw === '' ? 120 : Number(raw);
  if (!Number.isInteger(hours) || hours < 1 || hours > 720) {
    res.status(400).json({ ok: false, reason: 'bad-hours', allowed: '1..720' });
    return;
  }
  const cli = path.join(__dirname, 'flow-report-cli.js');
  const htmlOut = path.join(process.env.HOME || '', '.chorus/reports/card-cycle-report.html');
  execFile(process.execPath, [cli, '--hours', String(hours), '--html', htmlOut], { timeout: 120_000, maxBuffer: 16 * 1024 * 1024 }, (err, stdout, stderr) => {
    if (err) {
      res.status(502).json({ ok: false, reason: 'flow-report-failed', detail: String(stderr || err.message).slice(0, 500) });
      return;
    }
    res.type('application/json').send(stdout);
  });
});
// #4515 — borg-read-logs-errors' route (the old MCP server built this LogQL itself)
app.get('/api/chorus/logs/errors', async (req, res) => {
  const w = logWindow(req.query.window, '1h');
  if (!w) { res.status(400).json({ ok: false, reason: 'bad-window', allowed: LOG_WINDOWS }); return; }
  const role = typeof req.query.role === 'string' && req.query.role ? req.query.role : undefined;
  const result = await recentErrors({ role, time_window: w }, painLokiDeps);
  res.status(result.ok ? 200 : 502).json(result);
});

// New canonical path under /api/chorus/context/* (#2252 migration).
app.get('/api/chorus/context/quality/summary', async (req, res) => {
  const r = await fetchContextQualitySummary(
    { sparql: _athena, runQuality: () => run(() => getQualityScan()) },
    req.originalUrl,
  );
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/quality/domain/:domain', async (req, res) => {
  const domain = String(req.params.domain || '').toLowerCase();
  const r = await run(() => getQualityByDomain(domain));
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/patterns/summary', async (req, res) => {
  const days = parseInt(asStr(req.query.days, '30'), 10) || 30;
  const r = await run(() => getPatternsSummary(days));
  res.status(r.status).json(r.body);
});

// Borg — codebase topology proxy (Gathering owns the RDF source) — #2099
// Extracted to handlers/codebase-topology.ts (#2173 AC4). The adapter is the
// uniform shape for all extracted handlers: call the pure fn, map its
// {status, body} to res.status().json(). No try/catch — the pure fn already
// maps throws to {status: 502, body: {error}}.
import { fetchTopology } from './handlers/codebase-topology';
app.get('/api/chorus/codebase/topology', async (_req, res) => {
  const r = await fetchTopology();
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/jeff/posture/strip', async (req, res) => {
  const days = parseInt(asStr(req.query.days, '7'), 10) || 7;
  const posture = asStr(req.query.posture, 'all');
  const mood = asStr(req.query.mood, 'all');
  const r = await run(() => getPostureStrip(days, posture, mood));
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/werk/activity', async (req, res) => {
  const hours = parseInt(asStr(req.query.hours, '24'), 10) || 24;
  const role = asStr(req.query.role, '');
  const event = asStr(req.query.event, '');
  const r = await run(() => getWerkActivity(hours, role, event));
  res.status(r.status).json(r.body);
});

// Borg — Session replay: list — #2099
// Extracted to handlers/sessions.ts (#2173 AC4). Three handlers share a deps
// object bound to session-replay.ts. The log endpoint uses the contentType
// field on FetchResult — default json applies everywhere else.
import {
  fetchSessionList,
  fetchSessionById,
  fetchSessionLog,
} from './handlers/sessions';

const sessionDeps = { listSessions, getSession, getSessionLog, isValidSessionId };

app.get('/api/chorus/sessions', async (_req, res) => {
  const r = await fetchSessionList(sessionDeps);
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/sessions/:id', async (req, res) => {
  const r = await fetchSessionById(sessionDeps, req.params.id);
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/sessions/:id/log', async (req, res) => {
  const r = await fetchSessionLog(sessionDeps, req.params.id);
  if (r.contentType === 'text/plain') {
    res.status(r.status).type('text/plain').send(r.body);
    return;
  }
  res.status(r.status).json(r.body);
});

const PORT = parseInt(process.env.CHORUS_API_PORT || '3340', 10);
// #3379 — env-overridable: demo VARIANTS must not open production's stores
// (three api processes sharing index.db+lance was the day's wedge root; the
// env-up isolation follow-on passes per-werk paths through these seams).
const DB_PATH = process.env.CHORUS_DB_PATH || path.join(os.homedir(), '.chorus', 'index.db');
// #3382 — CHORUS_LANCE_DIR is now read by the search worker (off-process), not here.
const OLLAMA_URL = process.env.OLLAMA_URL || 'http://127.0.0.1:11434';
// #3217 — split the embed host: SEARCH query-embed stays on OLLAMA_URL (localhost,
// latency-critical, same box as chorus-api); BULK embed-delta uses OLLAMA_BULK_URL
// (Bedroom GPU offload, DEC-054). One shared var routed search cross-machine and a
// dead Bedroom host took search down for hours (2026-06-04). Defaults to OLLAMA_URL
// when unset (no behavior change without the env). Both set in the TRACKED
// chorus-env-setup.sh so a plist regen can't revert them.
// #3382 — EMBED_MODEL moved to the search worker (it owns query-embed now).
// Prefer repo scripts (always present), fall back to ~/.chorus/scripts
const REPO_ROOT = path.resolve(__dirname, '../../..');
const REPO_SCRIPTS = path.resolve(__dirname, '../../scripts');
const HOME_SCRIPTS = path.join(os.homedir(), '.chorus', 'scripts');
const SCRIPTS_DIR = fs.existsSync(REPO_SCRIPTS) ? REPO_SCRIPTS : HOME_SCRIPTS;

// --- Board card cache (#2096, extracted to src/board-cache.ts in #2205) ---
// Logic + types + hermetic tests live in src/board-cache.ts. Server.ts
// retains only the runner wiring (which binary, which env, refresh cadence).

import { createBoardCache, CachedCard } from './board-cache';

const boardCache = createBoardCache({
  run: async () => {
    // #4405 — CHORUS_CARDS_BIN, the same seam as the card-ac route (#4417):
    // under jest it names a stub, never the live board
    const boardTs = process.env.CHORUS_CARDS_BIN || path.join(REPO_SCRIPTS, 'cards');
    const envOpts = {
      encoding: 'utf-8' as const, timeout: 15000,
      env: { ...process.env, PATH: '/Users/jeffbridwell/.nvm/versions/node/v20.11.1/bin:/opt/homebrew/bin:/usr/local/bin:/usr/sbin:/usr/bin:/bin:/sbin', HOME: '/Users/jeffbridwell' }
    };
    const { stdout } = await execAsync(`bash ${boardTs} list 2>/dev/null`, envOpts);
    return stdout;
  },
  // #3610 — op attribution scoped INSIDE refresh to the sync parse slice only.
  // The old wrap here set currentOp before the async refresh and cleared it in
  // .finally(), so the label spanned the whole cards-list shell-out await and
  // ANY block by ANY code during an in-flight refresh was reported as
  // op=boardCache — the mislabel that tainted the nightly trace evidence.
  setOp: setCurrentOp,
});

const getBoardCards = (): CachedCard[] => boardCache.getCards();

// #4405 — the eager refresh and its 60s timer start only when this file IS the
// server (the require.main block below). Every jest file imports server.ts;
// starting them on import launched `cards list` from every test file, and in a
// werk with no built cards CLI each one compiled TypeScript: 63 at once, load
// 144, the Clearing unreachable (2026-10-12 12:40).
function startBoardRefresh(): void {
  void boardCache.refresh();
  // .unref() so the timer never keeps the process alive on its own.
  setInterval(() => {
    void boardCache.refresh();
  }, 60_000).unref();
}

// --- LanceDB semantic search — OFF-PROCESS (#3382) ---
// The lance handle + searchInTable moved out of chorus-api entirely. lance's
// native CPU pool (lance-cpu) is process-global and does continuous background
// work on the open handle; in-process it starved the event loop (the
// 2026-06-12/13 wedge storm: 7,327 eventloop.blocked events, 24 kickstarts each
// good for ~30min). The handle now lives in dist/search-worker.js — a forked
// CHILD PROCESS, not a worker_thread (a thread shares the process, so it would
// NOT isolate the native pool). chorus-api dispatches via the shared worker pool
// and never opens or scans lance again. The worker inherits CHORUS_LANCE_DIR, so
// a variant chorus-api (#3381) forks its own worker at its own dir.
// (fork imported as `forkChild` in the consolidated child_process import at top — #3429)
import { createWorkerPool, type WorkerLike } from './worker-pool';
import type { SearchRequest } from './search-worker-core';

const SEARCH_WORKER_SCRIPT = process.env.CHORUS_SEARCH_WORKER_SCRIPT
  || path.join(__dirname, 'search-worker.js');

function spawnSearchWorker(): WorkerLike {
  const cp = forkChild(SEARCH_WORKER_SCRIPT, [], { env: process.env });
  cp.on('error', (err) => console.error(`[chorus-api] search worker spawn error: ${err.message}`));
  return {
    postMessage: (m) => { cp.send(m as object); },
    on: (event, cb) => { cp.on(event, cb as (...a: unknown[]) => void); },
    terminate: () => cp.kill(),
  };
}

const searchPool = createWorkerPool<{ query: string; limit: number; role?: string; op?: 'search' | 'count' }, SearchRequest>({
  spawn: spawnSearchWorker,
  label: 'search',
  buildRequest: (id, q) => ({ id, query: q.query, limit: q.limit, role: q.role, op: q.op }),
});

// --- Embed-at-ingest: embed new messages after indexing ---

// #3379 — embed-delta NO LONGER RUNS IN-PROCESS. The pass interleaves
// synchronous better-sqlite3 page reads with lance writes; on this event loop
// it wedged the whole API (2026-06-12: 5 outages, convicted by isolation —
// 2.6% CPU calm with the pass off, 65-100% wedges with it on). The wiring
// moved whole to embed-delta-deps.ts (the #3085 index-all-sources-deps
// pattern) and runs in dist/embed-delta-worker.js via chorus-embed-worker.sh.
// On-demand triggers below SPAWN the worker detached; they never run the pass.
// (#3214's single-flight concern moved with it: the launcher's lockfile is the
// cross-process single-flight; in-process coalescing lives on in the deps.)
const EMBED_WORKER_SCRIPT = process.env.CHORUS_EMBED_WORKER_SCRIPT
  || path.join(CHORUS_ROOT, 'platform/scripts/chorus-embed-worker.sh');
const REINDEX_WORKER_SCRIPT = process.env.CHORUS_REINDEX_WORKER_SCRIPT
  || path.join(CHORUS_ROOT, 'platform/scripts/chorus-reindex-worker.sh');
function spawnDetachedWorker(script: string): void {
  const child = spawn('/bin/bash', [script], { detached: true, stdio: 'ignore' });
  // Kade's #3379 gather catch: a 202 that spawns nothing is a false-green
  // sibling. Without this listener an ENOENT 'error' event is also an
  // UNHANDLED EventEmitter error — it would crash the API. Log loud instead.
  child.on('error', (err) => {
    console.error(`[spawn-worker] FAILED to spawn ${script}: ${err.message}`);
  });
  child.unref();
}

// Embed query helper (extracted to src/embed-query.ts in #2205 wave 2).
// Retry + LRU cache + TTL live there; server.ts wires the Ollama URL + model.

// #3382 — query-embed moved into the off-process search worker (it owns the
// full embed→vector-search path now); chorus-api no longer embeds for search.
// #3217's bulk embedder (Bedroom GPU) moved to embed-delta-deps.ts with the
// pass itself (#3379) — OLLAMA_BULK_URL is read there from the same env.

interface SemanticResult {
  msg_id: number;
  source: string;
  channel: string;
  role: string;
  content: string;
  timestamp: string;
  score: number;
}

async function semanticSearch(query: string, limit: number, role?: string): Promise<SemanticResult[]> {
  // #3382 — dispatched to the off-process search worker; returns [] when lance
  // is absent (the worker's null-table path), so callers no longer gate on it.
  return (await searchPool.run({ query, limit, role })) as SemanticResult[];
}
// STALE_THRESHOLD_MS moved to src/search-meta.ts (#2205 wave 5).
const FUSEKI_URL = process.env.FUSEKI_URL || 'http://localhost:3030/pods/query';

// --- SPARQL text search ---
// Extracted to src/sparql-search.ts (#2205 wave 4).
import { createSparqlSearch } from './sparql-search';

const sparqlSearch = createSparqlSearch({ fusekiUrl: FUSEKI_URL });

// --- Unified search: merge all sources via RRF ---
// RRF fusion + types moved to src/search-fusion.ts (#2205 wave 3).
import { mergeUnified, enrichHit, resolveSearchLimit } from './search-fusion';

// --- Spine event emitter (fire-and-forget to chorus-log.sh) ---
const CHORUS_LOG = path.join(CHORUS_ROOT, 'platform/scripts/chorus-log');
const OPS_NUDGE = path.join(CHORUS_ROOT, 'platform/scripts/ops-nudge');

// emitSearchEvent + getDb + DbNotFoundError moved to src/server-helpers.ts (#2205 wave 12).
import {
  createDbOpener,
  createSearchEventEmitter,
  crashAlert,
} from './server-helpers';
const getDb = createDbOpener<Database.Database>({
  dbPath: DB_PATH,
  exists: (p) => fs.existsSync(p),
  DatabaseCtor: Database,
});
const emitSearchEvent = createSearchEventEmitter({
  chorusLogPath: CHORUS_LOG,
  execFileFn: execFile as unknown as Parameters<typeof createSearchEventEmitter>[0]['execFileFn'],
});

// Staleness middleware + search meta extracted to src/search-meta.ts (#2205 wave 5).
import { addStaleHeader, buildSearchMeta } from './search-meta';

// enrichHit + resolveSearchLimit + SEARCH_* constants moved to search-fusion.ts.
// (enrichHit + resolveSearchLimit imported at line 241.)

// --- GET /api/chorus/search ---
// Supports mode=fts (default), mode=semantic, mode=hybrid

import { fetchSearch } from './handlers/chorus-search';
import { createWithDb } from './with-db';
import { Worker } from 'node:worker_threads';
import { createFtsPool } from './fts-worker-pool';
const withDb = createWithDb<Database.Database>(() => getDb());

// #3086 — FTS runs OFF the serving event loop in a worker_threads pool. Active only
// when the built worker exists (dist/fts-worker.js): prod uses the pool; ts-run tests
// without a build fall back to the in-process sync query. worker_threads inherits
// chorus-api's node, so the better-sqlite3 ABI mismatch that bit #3085 can't recur.
const ftsWorkerPath = path.join(__dirname, 'fts-worker.js');
const ftsPool = fs.existsSync(ftsWorkerPath)
  ? createFtsPool({ spawn: () => new Worker(ftsWorkerPath) })
  : null;

app.get('/api/chorus/search', async (req: Request, res: Response) => {
  await withDb(res, async (db) => {
    addStaleHeader(res, db);
    const r = await fetchSearch(
      {
        db,
        semanticSearch: semanticSearch as unknown as import('./handlers/chorus-search').SemanticSearchFn, // #3382: always available; worker returns [] if lance absent
        sparqlSearch: sparqlSearch as unknown as import('./handlers/chorus-search').SparqlSearchFn,
        mergeUnified: mergeUnified as unknown as import('./handlers/chorus-search').MergeUnifiedFn,
        mergeRRF: mergeRRF as unknown as import('./handlers/chorus-search').MergeRRFFn,
        emitSearchEvent,
        buildSearchMeta,
        enrichHit,
        resolveSearchLimit,
        ...(ftsPool
          ? {
              ftsSearch: (
                q: string,
                fetchLimit: number,
                role: string | undefined,
                mode: string,
                channel?: string,
                opts?: import('./lib/fts-query').FtsFilterOptions,
              ) => ftsPool.runFtsAsync({ q, fetchLimit, role, mode, channel, ...opts }),
            }
          : {}),
      },
      {
        q: req.query.q as string | undefined,
        limit: req.query.limit as string | undefined,
        role: req.query.role as string | undefined,
        mode: req.query.mode as string | undefined,
        channel: req.query.channel as string | undefined,
        order: req.query.order as string | undefined,
        before: req.query.before as string | undefined,
        until: req.query.until as string | undefined,
        to: req.query.to as string | undefined,
        after: req.query.after as string | undefined,
        since: req.query.since as string | undefined,
        from: req.query.from as string | undefined,
        offset: req.query.offset as string | undefined,
      },
    );
    res.status(r.status).json(r.body);
  });
});

// --- GET /api/chorus/conversation ---
// Returns a readable conversation thread between participants in a time range.
// Memory domain — team recall, not search. #1946

import { fetchChorusConversation } from './handlers/chorus-conversation';
app.get('/api/chorus/conversation', async (req: Request, res: Response) => {
  await withDb(res, (db) => {
    const r = fetchChorusConversation(
      { db, isEDT, convertToLocal },
      {
        roles: req.query.roles as string | undefined,
        date: req.query.date as string | undefined,
        tz: req.query.tz as string | undefined,
        after: req.query.after as string | undefined,
        before: req.query.before as string | undefined,
        limit: req.query.limit as string | undefined,
      },
    );
    res.status(r.status).json(r.body);
  });
});

// --- GET /api/chorus/card-story/:id ---
// Memory domain — join six data sources into a card timeline. #1947

import { fetchChorusCardStory, type CardMeta, type NudgeMessage } from './handlers/chorus-card-story';
import { recentNudges } from './nudge-fold';
import { safeReadFile, readFileTail } from './lib/log-reader';
import { SpineEventsReader, parseSpineEventsQuery } from './lib/spine-events';

// #3406 — tail budget for the /context/spine log read. 4MB holds ~8x MAX_LIMIT(500)
// recent JSONL spine events; reading only this (vs the full ~535MB log) keeps the
// synchronous read off the multi-second freeze path.
const SPINE_TAIL_BYTES = 4 * 1024 * 1024;
app.get('/api/chorus/card-story/:id', async (req: Request, res: Response) => {
  const cardsScript = process.env.CHORUS_CARDS_BIN || path.resolve(__dirname, '../../scripts/cards'); // #4417 — a test points this at a stub, never the live board
  // #3819 — the SPINE, which moved to ~/.chorus/chorus.log on 2026-05-04 when
  // branch checkouts were clobbering the in-repo copy. These handlers were
  // never repointed, so they read a 57KB leftover and returned no events —
  // silently, for months. The candidates list at the /api/chorus/spine route
  // has had the right path all along.
  const logPath = process.env.CHORUS_SPINE_FILE || `${process.env.HOME}/.chorus/chorus.log`; // #4417 — overridable for tests

  let db: Database.Database | null = null;
  try { db = getDb(); } catch { /* db optional */ }

  try {
    const r = await fetchChorusCardStory(
      {
        loadCard: async (cardId) => {
          const { stdout } = await execAsync(
            `bash ${cardsScript} view ${cardId} --json 2>/dev/null`,
            { encoding: 'utf-8', timeout: 10000, env: { ...process.env, PATH: `/Users/jeffbridwell/.nvm/versions/node/v20.11.1/bin:/opt/homebrew/bin:/usr/local/bin:${process.env.PATH}` } },
          );
          return JSON.parse(stdout) as CardMeta;
        },
        db,
        scanSpine: () => scanTail(logPath),
        // #2725 AC5 — repointed from :3475 messages.db to the spine itself:
        // chorus-api has the log on disk; messages.db loses this reader.
        loadNudges: () =>
          Promise.resolve(recentNudges(logPath, 100).map((n): NudgeMessage => ({
            from: n.from,
            to: n.to,
            text: n.content,
            timestamp: n.ts,
          }))),
      },
      req.params.id,
    );
    res.status(r.status).json(r.body);
  } finally {
    if (db) db.close();
  }
});

// --- GET /api/nudge/:role/pending --- #2725 AC1
// Read projection of the spine (nudge.emitted minus nudge.surfaced). Declared
// as an APISurface (requiresScope nudge-read) AND enforced in-route: role-lane
// scoped per Silas's 2026-08-23 ruling — a role reads only its own pending,
// jeff (role param 'all') reads every lane. Enforcement lives here so it holds
// even while the #3618 envelope flag is off. Refusals name their state.
import { decideNudgePending } from './nudge-pending-route';
const WEBID_ROLE_QUERY = fs
  .readFileSync(path.resolve(__dirname, 'sparql', 'webid-role.rq'), 'utf-8')
  .trim();
// Silas review 2026-08-23: don't hit Fuseki per request — 300s TTL, same
// pattern as the es256 door's scope cache.
interface WebidRoleRows { results?: { bindings?: Array<{ v?: { value?: string } }> } }
let webidRoleCache: { at: number; rows: WebidRoleRows } | null = null;
const WEBID_ROLE_TTL_MS = 300_000;
async function roleForWebId(webId: string): Promise<string | null> {
  if (!webidRoleCache || Date.now() - webidRoleCache.at > WEBID_ROLE_TTL_MS) {
    webidRoleCache = { at: Date.now(), rows: await athenaSparqlQuery(WEBID_ROLE_QUERY) };
  }
  const rows = webidRoleCache.rows;
  for (const b of rows.results?.bindings ?? []) {
    const v = b.v?.value ?? '';
    const sp = v.indexOf(' ');
    if (sp <= 0) continue;
    if (v.slice(0, sp) === webId) {
      const roleIri = v.slice(sp + 1);
      const slug = roleIri.split('#').pop() ?? '';
      return slug.startsWith('role-') ? slug.slice('role-'.length) : slug || null;
    }
  }
  return null;
}
// #4424 — authentication only, for the session runner (chorus-agent): CSS
// signature + the model's role for that WebID. Never trusts a role claim.
app.post('/api/chorus/identity/verify', async (req: Request, res: Response) => {
  const result = await verifyAgentIdentity(req.headers.authorization ?? '', {
    verify: verifyIdentity,
    roleForWebId,
  });
  res.setHeader('Cache-Control', 'no-store');
  res.status(result.status).json(result.body);
});

// #4779 — Verified session turn push across macOS accounts and model runtimes.
// Each role session pushes its own user + assistant turns authenticated by its
// CSS ES256 credential; channel is derived from roleForWebId(webId), never from
// folder names or cross-home file reads.
import { handleSessionTurnPush, type SessionTurnPushBody } from './handlers/chorus-session-turn';
app.post('/api/chorus/session/turns', async (req: Request, res: Response) => {
  let db: Database.Database | null = null;
  try {
    db = new Database(DB_PATH);
    db.pragma('journal_mode = WAL');
    db.pragma('busy_timeout = 5000');
    const d = await handleSessionTurnPush(
      {
        authorization: req.headers.authorization ?? '',
        body: (req.body ?? {}) as SessionTurnPushBody,
      },
      {
        db,
        verify: verifyIdentity,
        roleForWebId,
      },
    );
    res.setHeader('Cache-Control', 'no-store');
    res.status(d.status).json(d.body);
  } catch (err) {
    res.status(500).json({ error: 'session-turn-write-failed', message: errMsg(err) });
  } finally {
    if (db) db.close();
  }
});

app.get('/api/nudge/:role/pending', async (req: Request, res: Response) => {
  const d = await decideNudgePending(
    { role: req.params.role, authorization: req.headers.authorization ?? '' },
    {
      verify: verifyIdentity,
      roleForWebId,
      logPath: `${process.env.HOME}/.chorus/chorus.log`,
    },
  );
  res.status(d.status).json(d.body);
});

// --- GET /api/chorus/domain-story/:domain ---
// Memory domain — institutional memory for a domain. Cards + conversation mentions + spine events. #1947

import { fetchChorusDomainStory } from './handlers/chorus-domain-story';
app.get('/api/chorus/domain-story/:domain', (req: Request, res: Response) => {
  // #3819 — the SPINE, which moved to ~/.chorus/chorus.log on 2026-05-04 when
  // branch checkouts were clobbering the in-repo copy. These handlers were
  // never repointed, so they read a 57KB leftover and returned no events —
  // silently, for months. The candidates list at the /api/chorus/spine route
  // has had the right path all along.
  const logPath = process.env.CHORUS_SPINE_FILE || `${process.env.HOME}/.chorus/chorus.log`; // #4417 — overridable for tests
  let db: Database.Database | null = null;
  try { db = getDb(); } catch { /* db optional */ }
  try {
    const r = fetchChorusDomainStory(
      {
        getCards: () => getBoardCards(),
        db,
        scanSpine: () => scanTail(logPath),
      },
      req.params.domain,
      req.query.limit as string | undefined,
    );
    res.status(r.status).json(r.body);
  } finally {
    if (db) db.close();
  }
});

// --- GET /api/chorus/crawl/:domain (#1956, extracted #2189) ---
import { fetchCrawl } from './handlers/chorus-crawl';
app.get('/api/chorus/crawl/:domain', async (req: Request, res: Response) => {
  let db: Database.Database | null = null;
  try { db = getDb(); } catch { /* db optional */ }
  try {
    const r = await fetchCrawl(req.params.domain, {
      db,
      getBoardCards,
      fetchFn: fetch as unknown as import('./handlers/chorus-crawl').FetchFn,
      athenaSparqlQuery,
      execAsync,
      readFile: (p, enc) => fs.readFileSync(p, enc),
      exists: (p) => fs.existsSync(p),
      readdir: (p) => fs.readdirSync(p),
      // #4278 — this path is ONLY the Loki `filename=` label the spine query
      // selects on. It pointed at platform/logs/chorus.log, a 183 KB rotated
      // copy (chorus.log.1.gz beside it); Loki labels the spine as
      // ~/.chorus/chorus.log, so every crawl answered spine=0 (bdd
      // domain-crawler.feature, 2026-09-23: cards 85, spine 0).
      chorusLogPath: process.env.CHORUS_SPINE_LOG || path.join(os.homedir(), '.chorus', 'chorus.log'),
      lokiBaseUrl: process.env.LOKI_URL || 'http://localhost:3102',
      fusekiUrl: process.env.FUSEKI_UPSTREAM || 'http://localhost:3030',
      memoryDir: path.join(os.homedir(), '.claude/projects/-Users-jeffbridwell-CascadeProjects/memory'),
      // shared-observability is a sibling of the chorus checkout (#3197 —
      // CHORUS_ROOT is now always the chorus dir, so the path is unambiguous).
      alertDir: path.join(CHORUS_ROOT, '..', 'shared-observability/config/grafana/provisioning/alerting'),
    });
    res.status(r.status).json(r.body);
  } finally { if (db) db.close(); }
});

// #3373: /api/chorus/domain/:domain/code-files RETIRED (deprecated by #2060,
// zero non-test consumers confirmed by grep). /code is the surviving facet.
// Retirement gate: platform/tests/3373-code-files-retired.bats.

// --- Consolidated domain facet API (#2060) ---
// One endpoint per facet under /api/chorus/domain/:name/.
// AX = UX: same shape whether rendering for Jeff or briefing a role on /pull.


// GET /api/chorus/domain/:name/code — source files for a domain (#2060 AC1)
import { fetchChorusDomainCode } from './handlers/chorus-domain-code';
app.get('/api/chorus/domain/:name/code', async (req: Request, res: Response) => {
  const r = await fetchChorusDomainCode(
    { sparql: athenaSparqlQuery, envelope: athenaEnvelope },
    req.params.name,
  );
  res.status(r.status).json(r.body);
});

// GET /api/chorus/domain/:name/tests — test files covering a domain (#2098: unified via quality scanner)
// Previously queried Fuseki for TestCoverage triples. Now proxies to the quality scanner
// so domain-detail and quality-service page show the same test data.
// Extracted to handlers/domain-facets.ts (#2173 AC4).
import {
  fetchDomainTests,
  fetchDomainServices,
  fetchDomainDecisions,
  fetchDomainRadius,
  fetchDomainBlastRadius,
  fetchDomainAlerts,
  fetchDomainInfra,
} from './handlers/domain-facets';

// #5056 — one read through the model door (athena-make), for every handler that needs another
// domain's rows; a non-2xx answer throws, so a caller never reads an error body as rows
const OWL_DOOR = process.env.OWL_API_URL || 'http://localhost:3360';
async function owlDoorRead(path: string): Promise<unknown> {
  const resp = await fetch(`${OWL_DOOR}${path}`, { signal: AbortSignal.timeout(10_000) });
  if (!resp.ok) throw new Error(`athena-make ${resp.status} on ${path}`);
  return resp.json();
}

const domainFacetDeps = () => ({
  sparql: athenaSparqlQuery,
  envelope: athenaEnvelope,
  owl: owlDoorRead,
});

// #5021 — the Cards fold: the board's cards labelled domain:<name>, for any domain
// #5117 — a product's domain also gets the product's cards that name none of its domains; the
// product comes from the door's Product rows (read once a minute); an unreadable door leaves the #5021 answer
import { fetchDomainCards, productOfDomain, productRows } from './handlers/domain-cards';
app.get('/api/chorus/domain/:name/cards', async (req: Request, res: Response) => {
  const products = await productRows(() => owlDoorRead('/v1/products/products?limit=200'));
  const r = fetchDomainCards(getBoardCards, req.params.name, productOfDomain(products, req.params.name));
  res.status(r.status).json(r.body);
});

// #5045 — the Gaps fold: the cards the Domain row names (chorus:gapCard), as the board holds them now
import { fetchDomainGaps, type GapsDeps } from './handlers/domain-gaps';
app.get('/api/chorus/domain/:name/gaps', async (req: Request, res: Response) => {
  const r = await fetchDomainGaps({ sparql: athenaSparqlQuery as GapsDeps['sparql'], getCards: getBoardCards }, req.params.name);
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/domain/:name/tests', async (req: Request, res: Response) => {
  const r = await fetchDomainTests(domainFacetDeps(), req.params.name);
  res.status(r.status).json(r.body);
});

// GET /api/chorus/domain/:name/alerts — alert rules for a domain (#2060 AC3)
app.get('/api/chorus/domain/:name/alerts', async (req: Request, res: Response) => {
  const r = await fetchDomainAlerts(domainFacetDeps(), req.params.name);
  res.status(r.status).json(r.body);
});

// #4084: /api/chorus/domain/:name/logs RETIRED — the Logs fold reads chorus:LogSource rows from the graph (/owl/logsources), harvested by log-harvest.sh.

// GET /api/chorus/domain/:name/services — API endpoints in a domain (#2060 AC5)
app.get('/api/chorus/domain/:name/services', async (req: Request, res: Response) => {
  const r = await fetchDomainServices(domainFacetDeps(), req.params.name);
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/domain/:name/decisions', async (req: Request, res: Response) => {
  const r = await fetchDomainDecisions(domainFacetDeps(), req.params.name);
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/domain/:name/radius', async (req: Request, res: Response) => {
  const r = await fetchDomainRadius(domainFacetDeps(), req.params.name);
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/domain/:name/blast-radius', async (req: Request, res: Response) => {
  const r = await fetchDomainBlastRadius(domainFacetDeps(), req.params.name);
  res.status(r.status).json(r.body);
});

// GET /api/chorus/domain/:name/releases — a domain's Deployment rows, newest first (#5102).
// #5102 — rewritten off git log: a release is a Deployment row (/v1/cicd/deployments) that belongs
// to the domain THROUGH its unit's UnitDomainMapping (unitdomain-<unit>, hasDomain), read through
// the model door (domainFacetDeps.owl), never git log or card tags.
import { fetchChorusDomainReleases } from './handlers/chorus-domain-releases';
app.get('/api/chorus/domain/:name/releases', async (req: Request, res: Response) => {
  const r = await fetchChorusDomainReleases(domainFacetDeps(), req.params.name);
  res.status(r.status).json(r.body);
});

// GET /api/chorus/domain/:name/dependencies — upstream/downstream + shared infra (#2082)
import { fetchChorusDomainDependencies } from './handlers/chorus-domain-dependencies';
app.get('/api/chorus/domain/:name/dependencies', async (req: Request, res: Response) => {
  const r = await fetchChorusDomainDependencies(
    { sparql: athenaSparqlQuery, envelope: athenaEnvelope },
    req.params.name,
  );
  res.status(r.status).json(r.body);
});

// GET /api/chorus/domain/:name/infra — borg environments for a domain (#2080)
// Queries urn:borg:instances graph for domain-scoped environments via usesEnvironment edges.
app.get('/api/chorus/domain/:name/infra', async (req: Request, res: Response) => {
  const r = await fetchDomainInfra(domainFacetDeps(), req.params.name);
  res.status(r.status).json(r.body);
});

// GET /api/chorus/domain/:name/pipeline — value stream lifecycle (#2069)
// Assembles from 5 existing sources: cards, completeness, code/tests/endpoints, alerts/gates, done cards.
import { fetchChorusDomainPipeline } from './handlers/chorus-domain-pipeline';
app.get('/api/chorus/domain/:name/pipeline', async (req: Request, res: Response) => {
  // Ask the server that took this request, not a fixed :3340 — a test app
  // must never read the live API.
  const self = `http://localhost:${req.socket.localPort}`;
  const r = await fetchChorusDomainPipeline(
    {
      fetcher: async (relUrl) => {
        try {
          const resp = await fetch(`${self}${relUrl}`);
          return resp.ok ? await resp.json() : null;
        } catch { return null; }
      },
      envelope: athenaEnvelope,
    },
    req.params.name,
  );
  res.status(r.status).json(r.body);
});

/** Check if a date falls in US Eastern Daylight Time */
// Time utilities moved to src/time-utils.ts (#2205 wave 6).
import { isEDT, bostonNow, bostonOffsetIso, convertToLocal } from './time-utils';

/** Reciprocal Rank Fusion — merge FTS + semantic results by message ID */
// #2168 AC-14: query-aware RRF weighting extracted to ./search-rrf.ts
// so it can be unit-tested without pulling the whole server module.
import { hasExactToken, mergeRRF } from './search-rrf';
export { hasExactToken, mergeRRF };

// --- GET /api/chorus/reconcile ---

import { fetchChorusReconcile } from './handlers/chorus-reconcile';
app.get('/api/chorus/reconcile', async (req: Request, res: Response) => {
  await withDb(res, (db) => {
    addStaleHeader(res, db);
    const r = fetchChorusReconcile({ db }, { role: req.query.role as string | undefined });
    res.status(r.status).json(r.body);
  });
});

// --- GET /api/chorus/refs ---

import { fetchChorusRefs } from './handlers/chorus-refs';
app.get('/api/chorus/refs', async (req: Request, res: Response) => {
  await withDb(res, (db) => {
    addStaleHeader(res, db);
    const r = fetchChorusRefs({ db }, {
      card: req.query.card as string | undefined,
      wf: req.query.wf as string | undefined,
      type: req.query.type as string | undefined,
      entityId: req.query.id as string | undefined,
    });
    res.status(r.status).json(r.body);
  });
});

// --- GET /api/chorus/stats ---

import { fetchChorusStats } from './handlers/chorus-stats';
app.get('/api/chorus/stats', async (_req: Request, res: Response) => {
  await withDb(res, (db) => {
    addStaleHeader(res, db);
    const r = fetchChorusStats({ db });
    res.status(r.status).json(r.body);
  });
});

// --- GET /api/chorus/freshness (#1879) ---
// SOURCE_CADENCE moved to src/search-meta.ts (#2205 wave 5) — imported at line 264.

import { fetchContextFreshness } from './handlers/context-freshness';
import { createFreshnessCache } from './freshness-cache';
import { computeFreshness } from './freshness-compute';
import { createFreshnessRunner } from './freshness-runner';

// #3060 (reopened 2026-10-07) - the freshness recompute COUNTs the index. By
// October it took 11-15s and, run on this thread every 30s, froze chorus-api and
// the Clearing behind it. It now runs in the freshness worker thread
// (dist/freshness-worker.js); this thread only awaits the reply. Tests run
// without a build, so they fall back to computing in-process.
const freshnessWorkerPath = path.join(__dirname, 'freshness-worker.js');
const freshnessRunner = fs.existsSync(freshnessWorkerPath)
  ? createFreshnessRunner(() => new Worker(freshnessWorkerPath))
  : null;
const freshnessCache = createFreshnessCache(
  freshnessRunner
    ? freshnessRunner.run
    : () => Promise.resolve(computeFreshness(DB_PATH, `${process.env.HOME}/.chorus/chorus.log`)),
  { ttlMs: 30_000 },
);
// pre-warm at boot so the first live request never waits. #4063 - a pre-warm is
// only a convenience: if it fails, the first request computes and reports the error.
freshnessCache.get().catch((e: Error) => {
  console.error(`freshness pre-warm failed at boot (first request computes cold): ${e.message}`);
});

// New canonical path under /api/chorus/context/* (#2252).
app.get('/api/chorus/context/freshness', async (req: Request, res: Response) => {
  try {
    const r = await fetchContextFreshness(
      { sparql: _athena, runFreshness: () => freshnessCache.get() },
      req.originalUrl,
    );
    res.status(r.status).json(r.body);
  } catch (e) {
    res.status(500).json({ error: (e as Error).message });
  }
});

// Legacy path stays live (returns same JSON) while callers migrate to
// /api/chorus/context/freshness. 301 redirect + telemetry wave follows
// once callers (test suites, bats) are carded — see #2252 follow-on.
app.get('/api/chorus/freshness', async (_req: Request, res: Response) => {
  try {
    const r = await freshnessCache.get();
    res.status(r.status).json(r.body);
  } catch (e) {
    res.status(500).json({ error: (e as Error).message });
  }
});

// --- GET /api/chorus/pulse/latest (#1881) ---
// Returns most recent Pulse team state snapshot

import { fetchChorusPulseLatest } from './handlers/chorus-pulse-latest';

// #3202 — read the durable pulse snapshot (~/.chorus, survives reboot) FIRST;
// fall back to the /tmp derived cache during transition. The durable file is the
// single source of truth; /tmp is a cache the Rust producer mirrors. After a
// reboot wipes /tmp, the durable last-good still serves — no blind boot.
const readPulseSnapshot = (): string | null => {
  const durable = process.env.CHORUS_PULSE_PATH
    || `${process.env.HOME || ''}/.chorus/pulse-latest.json`;
  if (durable && fs.existsSync(durable)) return fs.readFileSync(durable, 'utf-8');
  if (fs.existsSync('/tmp/pulse-latest.json')) return fs.readFileSync('/tmp/pulse-latest.json', 'utf-8');
  return null;
};

app.get('/api/chorus/pulse/latest', (_req: Request, res: Response) => {
  const r = fetchChorusPulseLatest({ readPulse: () => readPulseSnapshot() });
  res.status(r.status).json(r.body);
});

// --- Context API (#2234 Step 3) ---
// Pull-model endpoints with common envelope + Athena-graph-stamped headers.
// Three endpoints for the proof-of-shape: board/wip, roles, health.

import { fetchContextBoardWip, boardCardFromRow, type BoardCard } from './handlers/context-board-wip';
import { fetchContextPriorities, roleNames, statusesFromBucketRows } from './handlers/context-priorities';
import { fetchContextSpine } from './handlers/context-spine';
import { fetchContextAlerts } from './handlers/context-alerts';
import { fetchContextQualitySummary } from './handlers/context-quality-summary';
import { fetchContextBoardNext } from './handlers/context-board-next';
import { fetchContextCoverage } from './handlers/context-coverage';
import { fetchContextBoardSwat } from './handlers/context-board-swat';
import { agentSessionsQuery, fetchContextRoles, liveSessionsQuery, loggedInRoles, mergeSessionListings } from './handlers/context-roles';
import type { SpineLine, WipCardEntry } from './derive-role-state';
import { fetchContextHealth } from './handlers/context-health';

const readPulseFile = (): string | null => readPulseSnapshot();

// #4028 — role state is derived from the streams on every read. The declared
// file (/tmp/claude-team-scan/<role>-declared.json) and the #2193 inferred
// side-file are gone: nothing is stored, so nothing reverts to "unknown".
// #4431 — the events domain's one reader serves it. This used to read the last
// 4 MB of chorus.log synchronously, once per role, on every /context/roles call
// (~1700 calls an hour): 20 of 41 attributed freezes on 10-04/05. Now one read
// per refresh window, off the event loop, shared by every consumer.
// #4438 — the same file the POST door writes (CHORUS_LOG_FILE is the test membrane seam, #4417)
const spineEvents = new SpineEventsReader({ path: process.env.CHORUS_LOG_FILE || `${process.env.HOME}/.chorus/chorus.log`, tailBytes: SPINE_TAIL_BYTES });

const readSpineEventsForRole = async (role: string, sinceMs: number): Promise<SpineLine[]> => {
  // the role's own lines, plus demo events (a demo's go may come from jeff)
  try {
    return (await spineEvents.query({ sinceMs })).filter((r) => r.role === role || r.event.startsWith('demo.'));
  } catch {
    return []; // an unreadable spine derives as no activity, as before; GET /spine-events reports it as 503
  }
};

/** #4987 — the board's WIP, read from the board's own database at the moment of the
 *  question (read-only, well under a millisecond). Not pulse-latest.json's copy, which
 *  kept landed cards in WIP, and not the 60 s cards cache, which lags a land by up to a
 *  minute. Throws when the board cannot be read; callers say unreadable, never empty. */
const readWipFromBoard = (): { cards: BoardCard[]; readAt: number } => {
  const db = new Database(VIKUNJA_DB_PATH, { readonly: true, fileMustExist: true });
  try {
    const rows = db.prepare(
      `SELECT t."index" AS id, t.title AS title, b.title AS status,
              COALESCE((SELECT group_concat(l.title, '|') FROM labels l
                          JOIN label_tasks lt ON lt.label_id = l.id
                         WHERE lt.task_id = t.id), '') AS labels
         FROM tasks t
         JOIN task_buckets tb ON tb.task_id = t.id
         JOIN buckets b ON tb.bucket_id = b.id
        WHERE b.title = 'WIP' AND COALESCE(t.done, 0) = 0`,
    ).all() as Array<{ id: number; title: string; status: string; labels: string }>;
    return { cards: rows.map(boardCardFromRow), readAt: Date.now() };
  } finally {
    db.close();
  }
};

/** #4028 — the board's WIP by owner, from the same live read as /context/board/wip. */
const listWipCardsForRoles = (): WipCardEntry[] => {
  try {
    return readWipFromBoard().cards.map((c) => ({ id: Number(c.id), owner: c.owner })).filter((c) => Number.isFinite(c.id));
  } catch {
    return [];
  }
};

app.get('/api/chorus/context/alerts', async (req: Request, res: Response) => {
  const alertDir = [
    `${CHORUS_ROOT}/proving/domains/alerts`,
  ].find((p) => fs.existsSync(p));
  const r = await fetchContextAlerts(
    {
      sparql: _athena,
      readPulse: readPulseFile,
      listAlertFiles: () => {
        try { return alertDir ? fs.readdirSync(alertDir) : []; } catch { return []; }
      },
      readAlertFile: (name) => {
        if (!alertDir) return null;
        try { return fs.readFileSync(path.join(alertDir, name), 'utf-8'); } catch { return null; }
      },
    },
    req.originalUrl,
  );
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/context/spine', async (req: Request, res: Response) => {
  const limit = typeof req.query.limit === 'string' ? req.query.limit : undefined;
  // #3406 — bound the spine read to its tail. This endpoint used to fs.readFileSync
  // the WHOLE ~535MB chorus.log on every request, synchronously blocking the event
  // loop 5-8s — the chronic freeze root (profiler-proven). 4MB holds ~8x the
  // MAX_LIMIT(500) recent JSONL events; parseTailEvents scans from the end and
  // skips the partial leading line, so the recent slice is identical for ~0 cost.
  const readLog = () => readFileTail(`${process.env.HOME}/.chorus/chorus.log`, SPINE_TAIL_BYTES);
  const r = await fetchContextSpine({ sparql: _athena, readLog }, req.originalUrl, limit);
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/context/board/wip', async (req: Request, res: Response) => {
  const roleFilter = typeof req.query.role === 'string' ? req.query.role : undefined;
  // #4987 — the board itself, read at the moment of the question, never a copy
  const r = await fetchContextBoardWip(
    { sparql: _athena, readBoard: readWipFromBoard },
    req.originalUrl,
    roleFilter,
  );
  res.status(r.status).json(r.body);
});

// #3683 — the /sup data source: the role's priorities walk from the #3654
// board domain (chunks by roleSequence, cards by rank), unsequenced listed.
// #3686 — extended to the full walk (rolePriority → products → domains →
// chunks → cards); products/domains read the GENERATED athena-make routes.
app.get('/api/chorus/context/priorities', async (req: Request, res: Response) => {
  const role = typeof req.query.role === 'string' ? req.query.role : '';
  const r = await fetchContextPriorities(
    {
      sparql: _athena,
      readPulse: readPulseFile,
      // #4350 — the whole board, so /sup's unsequenced list covers every open column
      readOpenCards: () => getBoardCards().map((c) => ({ id: Number(c.id), title: c.title, owner: c.owner, status: c.status, priority: c.priority })),
      owl: owlDoorRead,
      listRoles: async () => {
        const resp = await fetch(`${OWL_DOOR}/v1/roles/roles?limit=500`, { signal: AbortSignal.timeout(3000) });
        if (!resp.ok) throw new Error(`roles door ${resp.status}`);
        return roleNames(await resp.json());
      },
      // #3885 — read each sequenced card's real status from the board, so a
      // landed card leaves the walk. Read-only, ids parameterised, and a failure
      // returns an EMPTY map: unknown status keeps a card visible, because
      // hiding work we cannot confirm is the worse error.
      // Synchronous inside (better-sqlite3), wrapped in a resolved promise to
      // satisfy the dep's async contract without an await that does nothing.
      readCardStatuses: (ids: number[]) => {
        const out = new Map<number, string>();
        if (ids.length === 0) return Promise.resolve(out);
        try {
          const db = new Database(VIKUNJA_DB_PATH, { readonly: true, fileMustExist: true });
          try {
            const rows = db.prepare(
              `SELECT t."index" AS id, b.title AS status
                 FROM tasks t
                 LEFT JOIN task_buckets tb ON tb.task_id = t.id
                 LEFT JOIN buckets b ON tb.bucket_id = b.id
                WHERE t."index" IN (${ids.map(() => '?').join(',')})`,
            ).all(...ids) as Array<{ id: number; status: string | null }>;
            for (const [id, status] of statusesFromBucketRows(rows)) out.set(id, status);
          } finally {
            db.close();
          }
        } catch {
          return Promise.resolve(new Map<number, string>());
        }
        return Promise.resolve(out);
      },
    },
    req.originalUrl,
    role,
  );
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/context/coverage', async (req: Request, res: Response) => {
  const domain = typeof req.query.domain === 'string' ? req.query.domain : undefined;
  const r = await fetchContextCoverage(
    {
      sparql: _athena,
      fetchDomainFiles: async (d: string) => {
        
        const query = `PREFIX chorus: <https://jeffbridwell.com/chorus#> SELECT ?filePath WHERE { GRAPH <urn:chorus:domains:code> { ?f a chorus:CodeFile ; chorus:hasDomain <https://jeffbridwell.com/chorus#${d.replace(/-domain$/, '')}> ; chorus:filePath ?filePath } }`; // #4187 — by hasDomain in the code graph, not the catch-all's inverse edge
        try {
          const result = await athenaSparqlQuery(query);
          return result.results.bindings.map((b: SparqlBinding) => b.filePath.value as string);
        } catch {
          return [];
        }
      },
      readCoverageSummary: () => {
        const candidates = [
          `${CHORUS_ROOT}/platform/api/coverage/coverage-summary.json`,
        ];
        const p = candidates.find((c) => fs.existsSync(c));
        if (!p) return null;
        try { return fs.readFileSync(p, 'utf-8'); } catch { return null; }
      },
    },
    req.originalUrl,
    domain,
  );
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/context/board/next', async (req: Request, res: Response) => {
  const roleFilter = typeof req.query.role === 'string' ? req.query.role : undefined;
  const r = await fetchContextBoardNext(
    { sparql: _athena, readPulse: readPulseFile },
    req.originalUrl,
    roleFilter,
  );
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/context/board/swat', async (req: Request, res: Response) => {
  const roleFilter = typeof req.query.role === 'string' ? req.query.role : undefined;
  const r = await fetchContextBoardSwat(
    { sparql: _athena, readPulse: readPulseFile },
    req.originalUrl,
    roleFilter,
  );
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/context/roles', async (req: Request, res: Response) => {
  const r = await fetchContextRoles(
    {
      sparql: _athena,
      readEvents: readSpineEventsForRole,
      listWipCards: listWipCardsForRoles,
      // #4432 — tiles are the logged-in principals' roles (Jeff included): open Sessions joined to
      // the roles door for order (Jeff 2026-10-05: "dynamically render logged
      // in principals"). Either door down → refused, never guessed.
      listAgentRoles: async () => {
        // #4948 — agent sessions (no expiry) and browser sign-ins (expiry window) are two queries
        const [roles, sessions, agentSessions] = await Promise.all([
          fetch(`${ATHENA_MAKE_BASE}/v1/roles/roles?limit=500`, { signal: AbortSignal.timeout(3000) }),
          fetch(`${ATHENA_MAKE_BASE}/v1/identity/sessions?${liveSessionsQuery()}`, { signal: AbortSignal.timeout(3000) }),
          fetch(`${ATHENA_MAKE_BASE}/v1/identity/sessions?${agentSessionsQuery()}`, { signal: AbortSignal.timeout(3000) }),
        ]);
        if (!roles.ok) throw new Error(`the roles door answered HTTP ${roles.status}`);
        if (!sessions.ok) throw new Error(`the sessions door answered HTTP ${sessions.status}`);
        if (!agentSessions.ok) throw new Error(`the sessions door answered HTTP ${agentSessions.status} for agent sessions`);
        return loggedInRoles(mergeSessionListings(await sessions.json(), await agentSessions.json()), await roles.json());
      },
    },
    req.originalUrl,
  );
  res.status(r.status).json(r.body);
});

// #4508 — what overlapped a stall, for the out-of-process probe to ask once
// the loop answers again. from/to are epoch ms.
app.get('/api/chorus/context/eventloop/in-flight', (req: Request, res: Response) => {
  const from = Number(req.query.from);
  const to = Number(req.query.to);
  if (!Number.isFinite(from) || !Number.isFinite(to) || to < from) {
    return res.status(400).json({ error: 'from and to are epoch milliseconds, from <= to' });
  }
  const entries = REQUEST_LEDGER.overlapping(from, to);
  return res.json({ text: describeOverlap(entries, Date.now()), entries });
});

app.get('/api/chorus/context/health', async (req: Request, res: Response) => {
  const r = await fetchContextHealth(
    { sparql: _athena, readPulse: readPulseFile },
    req.originalUrl,
  );
  res.status(r.status).json(r.body);
});

/**
 * The security readout, served instead of narrated.
 *
 * Jeff, 2026-08-09: "so any time i want to know i gotta ask u and hope you give
 * me the same readout and dont improvise or confabulate or hallucinate." The
 * rows were real all along; the only way to read them was to ask a role to run
 * them and retype the answer, which makes the measurement only as reliable as
 * the narrator. This serves the recorded snapshot verbatim.
 *
 * ageMinutes travels with it and is never hidden: a readout whose age you cannot
 * see cannot be told apart from a readout taken last Tuesday. If no snapshot
 * exists, say so — never synthesise one.
 */
// #3813 — the UI inventory: every page on disk, grouped by the product whose
// folder it lives in, everything else in one honest misc pile. Discovered per
// request, never a hand-written list — the landing page's old `pageLinks` map
// named 8 links while 77 pages sat on disk, so a page was invisible until
// someone remembered it.
//
// Jeff's framing: piles in an attic. The misc pile is not a failure state and
// this endpoint does not try to empty it; it makes the pile countable so its
// size is a choice rather than a surprise.
app.get('/api/chorus/ui-pages', (_req: Request, res: Response) => {
  const root = path.join(__dirname, '..', 'public');
  const products = String(_req.query.products ?? '')
    .split(',')
    .map((p) => p.trim())
    .filter(Boolean);
  const inventory = buildInventory(discoverPages(root), products);
  res.json(inventory);
});

app.get('/api/chorus/security-fitness', (_req: Request, res: Response) => {
  const file = process.env.FITNESS_SNAPSHOT
    || path.join(os.homedir(), '.chorus', 'security-fitness.json');
  try {
    const stat = fs.statSync(file);
    const snapshot = JSON.parse(fs.readFileSync(file, 'utf8'));
    res.json({
      ...snapshot,
      ageMinutes: Math.floor((Date.now() - stat.mtimeMs) / 60000),
      source: file,
    });
  } catch {
    res.status(503).json({
      error: 'no snapshot has been taken',
      detail: `expected ${file} — run proving/fitness/write-snapshot.sh`,
      rows: [],
    });
  }
});

// #4417 — the POST /api/cards/<verb> routes (#2652 AC9) are removed. They had
// no caller (the MCP tools and the CLI write the board directly; 0 allowed calls
// on surface-cards-writes in 7 days), and they took the filing role from a
// self-asserted X-Role header, so any credential holder could file as Jeff past
// the card bouncer. Removed rather than fixed (Jeff 10-01: remove, not fix).
const cardsExecFileAsync = promisify(execFile); // still used by the open-in-editor route below

// --- POST /api/chorus/reindex (#1879) ---
// Trigger full re-index + re-embed without app restart

app.post('/api/chorus/reindex', (_req: Request, res: Response) => {
  // #3379 — never run index/embed on this loop; hand both to their workers.
  spawnDetachedWorker(REINDEX_WORKER_SCRIPT);
  spawnDetachedWorker(EMBED_WORKER_SCRIPT);
  res.status(202).json({ status: 'spawned', workers: ['reindex', 'embed'], timestamp: bostonNow() });
});

// --- POST /api/chorus/index ---
// Inline indexing — replaces deleted bash scripts (#1879)

app.post('/api/chorus/index', (_req: Request, res: Response) => {
  // #3379 — off-loop; the embed cadence (com.chorus.embed-worker) follows up.
  spawnDetachedWorker(REINDEX_WORKER_SCRIPT);
  res.status(202).json({ status: 'spawned', workers: ['reindex'], timestamp: bostonNow() });
});

// indexAllSources left server.ts entirely in #3379 — the worker
// (index-worker.ts via index-all-sources-deps.ts) is the only runner; the
// on-demand routes above spawn it detached instead of importing it.


// --- GET /api/chorus/self — Read-only filtered endpoint for Self (DEC-068) ---
// Source whitelist: memory, story, decision, brief, adr
// Blocks: claude (raw sessions), spine (ops events), slack, clearing, activity, state

const SELF_SOURCE_WHITELIST = new Set(['memory', 'story', 'decision', 'brief', 'adr']);

import { fetchSelf } from './handlers/chorus-self';
app.get('/api/chorus/self', async (req: Request, res: Response) => {
  await withDb(res, async (db) => {
    const r = await fetchSelf(
      {
        db,
        semanticSearch: semanticSearch as unknown as import('./handlers/chorus-self').SemanticSearchFn, // #3382: always available; worker returns [] if lance absent
        sparqlSearch: sparqlSearch as unknown as import('./handlers/chorus-self').SparqlSearchFn,
        mergeUnified: mergeUnified as unknown as import('./handlers/chorus-self').MergeUnifiedFn,
        emitSearchEvent,
        whitelist: SELF_SOURCE_WHITELIST,
      },
      { q: req.query.q as string | undefined, limit: req.query.limit as string | undefined },
    );
    res.status(r.status).json(r.body);
  });
});

// --- POST /api/chorus/embed (trigger embed-delta on demand) ---

app.post('/api/chorus/embed', (_req: Request, res: Response) => {
  // #3379 — the pass runs in dist/embed-delta-worker.js, never here.
  spawnDetachedWorker(EMBED_WORKER_SCRIPT);
  res.status(202).json({ status: 'spawned', workers: ['embed'], timestamp: bostonNow() });
});

// --- POST /api/chorus/pulse (spine event emission — replaces chorus-log.sh) ---

// Lifecycle-write handlers (pulse / role-state / alert) moved to
// src/lifecycle-writes.ts (#2205 wave 19).
import { handlePulse, handleRoleState, handleAlert } from './lifecycle-writes';
const LIFECYCLE_LOG = `${process.env.HOME}/.chorus/chorus.log`;
app.post('/api/chorus/pulse', (req: Request, res: Response) => {
  handlePulse(req, res, {
    appendFileSync: fs.appendFileSync,
    chorusLogPath: LIFECYCLE_LOG,
    now: bostonNow,
  });
});

// --- POST /api/chorus/role-state (replaces role-state.sh) ---

app.post('/api/chorus/role-state', (req: Request, res: Response) => {
  handleRoleState(req, res, {
    appendFileSync: fs.appendFileSync,
    writeFileSync: fs.writeFileSync,
    chorusLogPath: LIFECYCLE_LOG,
  });
});

// --- POST /api/chorus/alert (Grafana webhook receiver) ---

app.post('/api/chorus/alert', (req: Request, res: Response) => {
  handleAlert(req, res, {
    appendFileSync: fs.appendFileSync,
    notify: (title, message) => {
      execFile(
        'osascript',
        ['-e', `display notification "${message.replace(/"/g, '\\"')}" with title "${title.replace(/"/g, '\\"')}" sound name "Basso"`],
        (err) => { if (err) console.error('Notification failed:', err.message); },
      );
    },
    chorusLogPath: LIFECYCLE_LOG,
  });
});

// --- POST /api/alerts/grafana — Grafana's webhook contact point (#4666) ---
// Until 10-20 Grafana sent every alert to receiver `empty`. A firing alert
// whose rule names a `role` label becomes one ops nudge to that role (trigger
// and values only); an unlabeled one is written to the spine as unrouted.
import { routeGrafanaAlerts } from './handlers/grafana-alerts';
app.post('/api/alerts/grafana', (req: Request, res: Response) => {
  const scripts = path.join(CHORUS_ROOT, 'platform/scripts');
  // ops-nudge refuses a caller with a role (#4532): the API is an ops caller
  const env = { ...process.env };
  delete env.CHORUS_ROLE;
  const r = routeGrafanaAlerts(req.body || {}, {
    // #4970 — OPS_ALERT names the rule's Alert row: notify off there tells no one
    nudge: (to, text, rule) => {
      execFile('bash', [path.join(scripts, 'ops-nudge'), to, text], { env: { ...env, OPS_ALERT: rule } }, (err) => {
        if (err) console.error(`grafana alert to ${to} not delivered: ${err.message}`);
      });
    },
    spine: (event, fields) => {
      execFile('bash', [path.join(scripts, 'chorus-log'), event, 'system', ...Object.entries(fields).map(([k, v]) => `${k}=${v}`)], { env }, () => {});
    },
  });
  res.status(200).json(r);
});

// --- GET /api/chorus/voice-analytics ---

import { fetchChorusVoiceAnalytics } from './handlers/chorus-voice-analytics';
app.get('/api/chorus/voice-analytics', async (req: Request, res: Response) => {
  await withDb(res, (db) => {
    addStaleHeader(res, db);
    const r = fetchChorusVoiceAnalytics({ db, isEDT }, { days: req.query.days as string | undefined });
    res.status(r.status).json(r.body);
  });
});

// --- GET /api/chorus/reprompt-analytics ---

import { fetchChorusRepromptAnalytics } from './handlers/chorus-reprompt-analytics';
app.get('/api/chorus/reprompt-analytics', async (req: Request, res: Response) => {
  await withDb(res, (db) => {
    addStaleHeader(res, db);
    const r = fetchChorusRepromptAnalytics({ db }, { days: req.query.days as string | undefined });
    res.status(r.status).json(r.body);
  });
});

// --- GET /api/chorus/attention-analytics (extracted #2189) ---
import { fetchAttentionAnalytics } from './handlers/chorus-attention-analytics';
app.get('/api/chorus/attention-analytics', (_req: Request, res: Response) => {
  const r = fetchAttentionAnalytics({
    isEDT,
    tsvPath: '/tmp/claude-team-scan/jeff-intensity-history.tsv',
    statePath: '/tmp/claude-team-scan/jeff-state.json',
    promptDir: '/tmp/claude-team-scan',
  });
  res.status(r.status).json(r.body);
});

// --- POST /api/chorus/voice — Receive audio, transcribe, inject into role session (#1099) ---

const VOICE_DIR = '/tmp/chorus-listen';

app.post('/api/chorus/voice/:role', express.raw({ type: 'audio/*', limit: '10mb' }), (req: Request, res: Response) => {
  const role = req.params.role;
  if (!['wren', 'silas', 'kade'].includes(role)) {
    res.status(400).json({ error: 'Invalid role. Must be wren, silas, or kade.' });
    return;
  }

  if (!req.body || req.body.length === 0) {
    res.status(400).json({ error: 'No audio data received' });
    return;
  }

  // Save audio to temp file
  fs.mkdirSync(VOICE_DIR, { recursive: true });
  const audioPath = path.join(VOICE_DIR, `voice-${role}-${Date.now()}.wav`);
  fs.writeFileSync(audioPath, req.body);

  // Run voice-to-session.sh asynchronously
  const scriptPath = path.join(SCRIPTS_DIR, 'voice-to-session.sh');
  const start = Date.now();

  execFile('bash', [scriptPath, role, audioPath], { timeout: 30000 }, (err, _stdout, stderr) => {
    const elapsed = Date.now() - start;
    // Clean up audio file
    try { fs.unlinkSync(audioPath); } catch { /* ignore */ }

    if (err) {
      console.error(`[chorus-api] voice-to-session error: ${err.message}`);
      res.status(500).json({ error: 'Transcription or injection failed', detail: stderr.trim() });
      return;
    }

    const transcript = stderr.replace(/^.*Transcript \(\d+ms\): /, '').trim();
    res.json({
      status: 'injected',
      role,
      transcript,
      latency_ms: elapsed,
    });
  });
});

// --- GET /api/chorus/perf — Latest perf baseline results (#1485) ---

const PERF_SCRIPT = path.join(os.homedir(), 'CascadeProjects/jeff-bridwell-personal-site/scripts/perf-baseline.sh');

import { fetchPerf } from './handlers/chorus-perf';
import { fetchContextPerf } from './handlers/context-perf';
app.get('/api/chorus/perf', async (_req: Request, res: Response) => {
  const r = await fetchPerf({ scriptPath: PERF_SCRIPT });
  res.status(r.status).json(r.body);
});

// New canonical path under /api/chorus/context/* (#2252 migration).
app.get('/api/chorus/context/perf', async (req: Request, res: Response) => {
  const r = await fetchContextPerf(
    { sparql: _athena, runPerf: () => fetchPerf({ scriptPath: PERF_SCRIPT }) },
    req.originalUrl,
  );
  res.status(r.status).json(r.body);
});

// --- GET /api/chorus/services — LaunchAgent service status (#1485) ---

import { fetchServices } from './handlers/chorus-services';
app.get('/api/chorus/services', async (_req: Request, res: Response) => {
  const r = await fetchServices();
  res.status(r.status).json(r.body);
});

// --- GET /api/chorus/disk — Disk usage summary (#1485, extracted #2189) ---
import { fetchDisk } from './handlers/chorus-disk';
app.get('/api/chorus/disk', async (_req: Request, res: Response) => {
  const r = await fetchDisk();
  res.status(r.status).json(r.body);
});

// --- GET /api/chorus/harvest — Harvest pipeline status (#1485, extracted #2189) ---
import { fetchHarvest } from './handlers/chorus-harvest';
app.get('/api/chorus/harvest', async (_req: Request, res: Response) => {
  const r = await fetchHarvest({ fusekiUrl: FUSEKI_URL });
  res.status(r.status).json(r.body);
});

// --- GET /api/chorus/cost — Cost summary (#1485) ---

const COST_SCRIPT = path.join(CHORUS_ROOT, 'platform/scripts/cost-report.sh');

import { fetchCost } from './handlers/chorus-cost';
app.get('/api/chorus/cost', async (req: Request, res: Response) => {
  const period = (req.query.period as string) || 'summary';
  const r = await fetchCost(period, { scriptPath: COST_SCRIPT });
  res.status(r.status).json(r.body);
});

// --- Seeds endpoint (#1869, extracted #2189) ---
import { fetchSeeds } from './handlers/chorus-seeds';
app.get('/api/chorus/seeds', async (_req: Request, res: Response) => {
  const r = await fetchSeeds();
  res.status(r.status).json(r.body);
});

// --- Seed media serving (#2007, extracted #2189) ---

const SEED_MEDIA_DIR = path.resolve(__dirname, '../../../../jeff-bridwell-personal-site/data/pods/jeff/capture/media');

import { resolveSeedMedia } from './handlers/chorus-seed-media';
app.get('/api/chorus/seed-media/:filename', (req: Request, res: Response) => {
  const r = resolveSeedMedia(req.params.filename, {
    baseDir: SEED_MEDIA_DIR,
    exists: (p) => fs.existsSync(p),
  });
  if (r.status === 200) { res.sendFile(r.filePath); return; }
  res.status(r.status).json(r.body);
});

// --- Health check ---

app.get('/health', (_req: Request, res: Response) => {
  // Liveness only — no queries, no counts (#1978)
  res.json({ status: 'ok' });
});

// #3039 — Prometheus scrape target. Was 404; the most load-bearing process had
// zero latency visibility. Exposes nodejs_eventloop_lag_seconds so a blocked
// loop is measured, not inferred. #2482's tool-call counters share this registry.
app.get('/metrics', async (_req: Request, res: Response) => {
  const { contentType, body } = await getMetrics();
  res.set('Content-Type', contentType);
  res.send(body);
});

// --- ICD Write API (#1549) — mirrors app write endpoints, no auth ---

const FUSEKI_UPDATE_URL = process.env.FUSEKI_UPDATE_URL || 'http://localhost:3030/pods/update';
const FUSEKI_QUERY_URL = process.env.FUSEKI_QUERY_URL || 'http://localhost:3030/pods/sparql';
const ICD_GRAPH = 'https://jeffbridwell.com/icd/current';
const ICD_PFX = 'PREFIX icd: <https://jeffbridwell.com/icd#>';

// escSparql + icdSlug moved to src/sparql-helpers.ts (#2205 wave 7).
import { escSparql, icdSlug } from './sparql-helpers';

// ICD SPARQL client + domain resolver moved to src/icd-sparql.ts (#2205 wave 9).
import { createIcdSparqlClient, createIcdDomainResolver, fusekiWriteAuthFromEnv } from './icd-sparql';
const _icd = createIcdSparqlClient({ queryUrl: FUSEKI_QUERY_URL, updateUrl: FUSEKI_UPDATE_URL, auth: fusekiWriteAuthFromEnv() });
const icdSparqlQuery = _icd.query;
const icdSparqlUpdate = _icd.update;
const resolveIcdDomain = createIcdDomainResolver({ client: _icd, pfx: ICD_PFX, graph: ICD_GRAPH });

// POST /api/icd/domains/:id/fields
// ICD field upsert handler moved to src/icd-writes.ts (#2205 wave 22).
import { handleIcdFieldUpsert, handleIcdMappingUpsert, handleIcdSectionPut } from './icd-writes';
app.post('/api/icd/domains/:id/fields', async (req: Request, res: Response) => {
  await handleIcdFieldUpsert(req, res, {
    resolveDomain: resolveIcdDomain,
    client: { query: icdSparqlQuery, update: icdSparqlUpdate },
    pfx: ICD_PFX, graph: ICD_GRAPH,
    icdSlug, escSparql,
  });
});

// POST /api/icd/domains/:id/mappings
// (handleIcdMappingUpsert + handleIcdSectionPut imported at line 1041.)
const icdDeps = () => ({
  resolveDomain: resolveIcdDomain,
  client: { query: icdSparqlQuery, update: icdSparqlUpdate },
  pfx: ICD_PFX, graph: ICD_GRAPH,
  icdSlug, escSparql,
});
app.post('/api/icd/domains/:id/mappings', async (req: Request, res: Response) => {
  await handleIcdMappingUpsert(req, res, icdDeps());
});

// PUT /api/icd/domains/:id/providers/:pid/sections
app.put('/api/icd/domains/:id/providers/:pid/sections', async (req: Request, res: Response) => {
  await handleIcdSectionPut(req, res, icdDeps());
});

// --- Error handler ---

app.use((err: Error, _req: Request, res: Response, _next: NextFunction) => {
  console.error(`[chorus-api] Error: ${err.message}`);
  res.status(500).json({ error: 'Internal server error' });
});

// --- Start ---

// --- GET /api/chorus/domain/:name — Full domain view (#1908) ---

const DOMAIN_REGISTRY: Record<string, { product: string; step: string; description: string }> = {
  photos:    { product: 'gathering', step: 'harvesting', description: 'Three eras, 63K canonical from 83K source. Apple + Google + Takeout.' },
  music:     { product: 'gathering', step: 'harvesting', description: '40+ years, 100K tracks. Apple Music harvest. Shuffle algorithms.' },
  people:    { product: 'gathering', step: 'harvesting', description: '3,942 contacts, 48 face clusters. LinkedIn, Facebook, Apple, Google exports.' },
  stories:   { product: 'gathering', step: 'reflecting', description: 'Narrative capture. Manual + voice memo + seed pipeline.' },
  documents: { product: 'gathering', step: 'practicing', description: 'Reading list. Done/reading/to-read status tracking.' },
  social:    { product: 'gathering', step: 'harvesting', description: 'Archive from Facebook/LinkedIn GDPR exports. Static, one-time.' },
  notes:     { product: 'gathering', step: 'practicing', description: 'Quick capture. Downstream from seeds, upstream to stories.' },
  webmethods:{ product: 'chorus',    step: 'building', description: 'Reference data. OAGIS verb mapping for ICD integration patterns.' },
  seeds:     { product: 'gathering', step: 'sowing', description: 'SMS intake from phone. Two-message pattern (content + #hashtag).' },
  glimmers:  { product: 'gathering', step: 'sowing', description: 'Sparks noticed but not committed. Ignite or fade.' },
  ideas:     { product: 'gathering', step: 'growing', description: 'Ideas promote to Projects. Native CRUD. Sharing model.' },
  property:  { product: 'gathering', step: 'practicing', description: 'Houses, rooms, gardens, beds. Nested hierarchy.' },
  cooking:   { product: 'gathering', step: 'practicing', description: 'Recipes and food. Tag filtering. #cooking seed routing.' },
  reading:   { product: 'gathering', step: 'practicing', description: 'Reading list. Status tracking. #read routing.' },
  watching:  { product: 'gathering', step: 'practicing', description: 'Movies, shows, videos. Star ratings, category + status filters.' },
  books:     { product: 'gathering', step: 'harvesting', description: '141+ items. Photo upload with Claude Vision classification.' },
  gallery:   { product: 'gathering', step: 'harvesting', description: 'Tag filtering. Lightbox viewer. OG link previews.' },
  blog:      { product: 'gathering', step: 'reflecting', description: 'WordPress at 192.168.86.36:8081. Harvested via REST API.' },
  self:      { product: 'gathering', step: 'reflecting', description: 'Jeff\'s self domain. Ontology from spring 2024 sketch.' },
  search:    { product: 'gathering', step: 'practicing', description: 'Full-text search across all domains. Semantic embeddings.' },
  chorus:    { product: 'chorus',    step: 'building', description: 'Team coordination product. Hooks, gates, pulse, Clearing.' },
  infrastructure: { product: 'chorus', step: 'building', description: 'Servers, LaunchAgents, deploy, disk, network. Two machines.' },
  'knowledge-graph': { product: 'gathering', step: 'practicing', description: 'RDF/SPARQL semantic layer. Fuseki, ontologies, SHACL validation.' },
  observability: { product: 'chorus', step: 'building', description: 'Grafana, Loki, Promtail, alerts. Operational visibility.' },
  loom:      { product: 'chorus',    step: 'directing', description: 'Team coordination surface. Roles, cards, briefs, decisions.' },
};

// #2175: domain endpoint is on the envelope hot path (chorus-hooks Rust helper
// calls it every prompt with a 500ms timeout). Section queries + completeness
// + board filter spike to >1s cold. Cache full response for 60s — same shape
// as the existing boardCache / healthCache patterns in this file.
const domainResponseCache = new Map<string, { body: unknown; ts: number }>();
const DOMAIN_CACHE_TTL_MS = 60 * 1000;

import { fetchChorusDomain, Completeness } from './handlers/chorus-domain';
app.get('/api/chorus/domain/:name', async (_req: Request, res: Response) => {
  const name = _req.params.name.toLowerCase();
  const cached = domainResponseCache.get(name);
  if (cached && Date.now() - cached.ts < DOMAIN_CACHE_TTL_MS) {
    res.json(cached.body);
    return;
  }
  try {
    const r = await fetchChorusDomain(
      {
        domainRegistry: DOMAIN_REGISTRY,
        getCards: getBoardCards,
        readDomainHtml: (d: string) => {
          const p = `${CHORUS_ROOT}/platform/roles/product-manager/artifacts/domain-${d}.html`;
          return safeReadFile(p);
        },
        fetchCompleteness: async (sdId: string) => {
          try {
            // #4353 — athena-make scores the Domain row against its shape
            const name = encodeURIComponent(sdId.replace(/-domain$/, ''));
            const resp = await fetch(`${ATHENA_MAKE_BASE}/v1/domains/domains/${name}/completeness`);
            if (!resp.ok) return null;
            const body = await resp.json() as Completeness;
            return typeof body.percentage === 'number' ? body : null;
          } catch { return null; }
        },
        sparql: athenaSparqlQuery,
      },
      _req.params.name,
    );
    if (r.status === 200) domainResponseCache.set(name, { body: r.body, ts: Date.now() });
    res.status(r.status).json(r.body);
  } catch (error) {
    res.status(500).json({ error: 'Failed to build domain view', detail: error instanceof Error ? error.message : String(error) });
  }
});

// --- GET /api/chorus/domains — List all domains (#1908) ---
app.get('/api/chorus/domains', (_req: Request, res: Response) => {
  const domains = Object.entries(DOMAIN_REGISTRY).map(([name, meta]) => ({
    name,
    ...meta,
    hasIcd: ['photos', 'stories', 'people', 'music', 'documents', 'social', 'notes', 'webmethods'].includes(name),
  }));
  res.json({ domains, total: domains.length });
});

// --- GET /api/chorus/health (#2011, #1978 cache) ---

const startTime = Date.now();

// Health cache moved to src/health-cache.ts (#2205 wave 13).
import { createHealthCache } from './health-cache';
import { countMessagesInWorker } from './message-counts';
const _healthCache = createHealthCache({
  countMessages: () => countMessagesInWorker(DB_PATH),
  // #3382 moved the lance handle off-process; the stub here made /health/detail
  // report vectors:0 forever (test-api-health red + lancedb-stale false alert
  // while 13GB of vectors sat on disk). #3606: a facade whose countRows rides
  // the worker protocol (op:'count'), so the health cache code is unchanged.
  getLanceTable: () => ({
    countRows: async () => {
      const rows = (await searchPool.run({ query: '', limit: 0, op: 'count' })) as Array<{ count?: number }>;
      return rows[0]?.count ?? 0;
    },
  }),
  fs: { existsSync: (p) => fs.existsSync(p), statSync: (p) => fs.statSync(p) },
  // #4555: the installed binary (~/.chorus/bin, #2734), not a build folder that moved
  hookBinaryPath: path.join(os.homedir(), '.chorus', 'bin', 'chorus-hooks'),
});
const refreshHealthCache = () => _healthCache.refresh();
// Legacy export for existing handler deps — returns the live snapshot object.
const healthCache = _healthCache.snapshot();

// Scheduled reindex moved to a standalone worker (chorus-reindex-worker.sh) — #3085.
// indexAllSources() uses synchronous better-sqlite3, so running it on the API event
// loop (the old in-process 15-min setInterval) blocked every request during a pass —
// the eventloop.blocked alerts. The #1605 "SQLite-only, safe in-process" assumption
// was falsified by #3079's live capture. The worker runs the same indexAllSources in
// its own process on the same 15-min cadence. POST /api/chorus/reindex still works for
// on-demand manual runs. (#3080 Track A / ADR-034: decouple compute via the store.)

// SHACL validation — check ontology integrity (#2014).
// Extracted to handlers/athena-validate.ts (#2180).
app.get('/api/athena/validate', async (_req: Request, res: Response) => {
  const r = await fetchAthenaValidate({ sparql: athenaSparqlQuery, timestamp: bostonNow });
  res.status(r.status).json(r.body);
});

// #5132 — a readiness flag, flipped ONLY when the boot warm below actually resolves (never a
// timer: a ready-while-cold gate would re-expose the cold ~49s lint it exists to hide).
// /api/chorus/health stays PURE 200 liveness — deep-health, perf-baseline and test-api-health all
// assert 200, and a monitor must never see a warming window here. The new /api/chorus/ready
// (below) is what env_up smokes, and it carries the readiness state.
let policyCountsWarmReady = false;
app.get('/api/chorus/health', (_req: Request, res: Response) => {
  // Liveness + uptime — no expensive queries (#1978)
  const uptime = Math.floor((Date.now() - startTime) / 1000);
  res.json({ status: 'healthy', uptime, timestamp: bostonNow() });
});

// #5132 — readiness, gated on the boot warm. env_up smokes THIS route for chorus-api (demo_env.rs
// smoke_path), never /health: 503 "warming" until policyCountsWarmReady, then 200 "ready". It only
// READS the flag — no compute, never the 49s lint. If the warm overruns env_up's smoke window this
// stays 503 and the env reds honestly, rather than reporting a false-ready cold server.
app.get('/api/chorus/ready', (_req: Request, res: Response) => {
  const r = readinessReply(policyCountsWarmReady, Math.floor((Date.now() - startTime) / 1000), bostonNow());
  res.status(r.status).json(r.body);
});

// Health cache exposed via /api/chorus/health/detail for deep-health (#1978)
import { fetchHealthDetail } from './handlers/chorus-health-detail';
app.get('/api/chorus/health/detail', async (_req: Request, res: Response) => {
  const r = await fetchHealthDetail({ healthCache, ollamaUrl: OLLAMA_URL, timestamp: bostonNow });
  res.status(r.status).json(r.body);
});

// --- GET /api/chorus/hooks/friction (#3280) ---
// Ranked friction view: which hook blocks whom, how often, per role, inside a
// sliding window (?hours=N, default 12). Reads hooks.log directly — no store.

import { fetchHookFriction } from './handlers/hook-friction';
app.get('/api/chorus/hooks/friction', (req: Request, res: Response) => {
  const HOOKS_LOG = path.join(os.homedir(), 'Library/Logs/Gathering/hooks.log');
  // #3282 — judgment-as-code: committed classification rules, joined at read.
  const CLASSES = path.join(CHORUS_ROOT, 'config/hook-friction-classes.json');
  const hours = Number(req.query.hours);
  const r = fetchHookFriction({
    readLog: () => safeReadFile(HOOKS_LOG),
    readClasses: () => safeReadFile(CLASSES),
    windowHours: Number.isFinite(hours) && hours > 0 && hours <= 24 * 14 ? hours : undefined,
  });
  res.status(r.status).json(r.body);
});

// --- GET /api/chorus/hooks/metrics (#2277) ---

let hooksMetricsCache: { data: unknown; ts: number } | null = null;
const HOOKS_CACHE_TTL = 60_000; // 60s

import { fetchChorusHooksMetrics } from './handlers/chorus-hooks-metrics';
app.get('/api/chorus/hooks/metrics', (_req: Request, res: Response) => {
  if (hooksMetricsCache && (Date.now() - hooksMetricsCache.ts) < HOOKS_CACHE_TTL) {
    res.json(hooksMetricsCache.data);
    return;
  }
  const HOOKS_LOG = path.join(os.homedir(), 'Library/Logs/Gathering/hooks.log');
  const r = fetchChorusHooksMetrics({
    readLog: () => safeReadFile(HOOKS_LOG),
  });
  if (r.status === 200) hooksMetricsCache = { data: r.body, ts: Date.now() };
  res.status(r.status).json(r.body);
});

// --- Crash handlers: log + alert before dying ---

// crashAlert moved to src/server-helpers.ts (#2205 wave 12); imported above.

// ── athena-make same-origin proxy (#3644) ────────────────────────────
// The Athena page family fetches the generated model API. Fetching
// `hostname:3360` directly couples every page to LAN topology and breaks the
// moment a page is served through any other origin (the share tunnel exposed
// this: browsers asked share-host:3360, which nothing serves). GET-only proxy;
// upstream overridable for tests.
/** #5055 — true when a JSON answer is the model door's Discovery index. */
export function isDiscoveryIndex(contentType: string | null, body: Buffer): boolean {
  if (!/json/i.test(contentType || '')) return false;
  try { return (JSON.parse(body.toString('utf-8')) as { kind?: unknown } | null)?.kind === 'Discovery'; } catch { return false; }
}

app.use('/owl', async (req: Request, res: Response) => {
  if (req.method !== 'GET' && req.method !== 'HEAD') {
    return res.status(405).json({ error: 'owl proxy is read-only (GET/HEAD)' });
  }
  // read at request time so tests can stub the upstream after import
  const owlUpstream = process.env.OWL_UPSTREAM || 'http://127.0.0.1:3360';
  // #5017 — a domain with its own generated API (athena-gen) is served there, at
  // /<domain>/...; athena-make no longer mounts it. The public path stays /owl/v1/<domain>/.
  // #5034 — which domains those are is read from the graph (Domain → server.bind
  // Property), and the discovery document at /owl/ lists what they serve.
  const path = req.originalUrl.replace(/^\/owl/, '');
  // the port that took this request is this server's own: a bind on it is never used (a loop)
  const apis = await generatedApis(owlUpstream, fetch, req.socket.localPort ?? PORT);
  const route = routeOwl(path, apis, owlUpstream);
  try {
    if (route.discovery && req.method === 'GET' && apis.size > 0) {
      const d = await mergeDiscovery(path, apis, owlUpstream, fetch);
      return res.status(d.status).type(d.contentType).send(d.body);
    }
    const r = await fetch(route.target, {
      headers: { Accept: String(req.headers.accept || 'application/json') },
    });
    const ct = r.headers.get('content-type');
    const buf = Buffer.from(await r.arrayBuffer());
    // #5055 — the door answered its Discovery index for a path that is not discovery (it
    // did so for every unread request on 2026-11-29): that is not the rows asked for.
    if (!route.discovery && !/^\/v1\/?(\?|$)/.test(path) && r.ok && isDiscoveryIndex(ct, buf)) {
      return res.status(502).json({ error: 'unread', message: `the model door (${route.upstream}) answered its Discovery index for ${path}; nothing was read` });
    }
    res.status(r.status);
    if (ct) res.type(ct);
    res.send(buf);
  } catch {
    res.status(502).json({ error: `${route.upstream} unreachable through the proxy` });
  }
});

// #5042 — the API Contract link opens a page drawn from the generated API's OpenAPI document
// (swagger-ui-express, Gathering's viewer), read through the same routing as /owl; read-only.
app.use(`${API_DOCS_MOUNT}/:domain/:collection`, ...apiDocsViewer(async (owlPath) => {
  const owlUpstream = process.env.OWL_UPSTREAM || 'http://127.0.0.1:3360';
  const apis = await generatedApis(owlUpstream, fetch, PORT);
  const r = await fetch(routeOwl(owlPath, apis, owlUpstream).target, { headers: { Accept: 'application/json' } });
  return { status: r.status, text: await r.text() };
}));

// ── same-origin SPARQL read proxy (#4004) ────────────────────────────
// Jeff's 2026-08-25 phone photo: the ontology ER page renders its frame and then
// "Failed to load". The cause was not bind scope — the page hardcodes
// `http://localhost:3030/pods/sparql`, and on a phone `localhost` IS the phone.
// It works on the Mac and nowhere else, publicly included, since the page is on
// the share allowlist. Same coupling the #3644 /owl proxy was built to end.
//
// READ ONLY, and it proves it rather than trusting the caller: an update verb in
// the body is refused, so this cannot become a write door. Deliberately NOT added
// to the share allowlist — LAN and laptop are fixed; publishing raw query to the
// tunnel is a reachability decision for Jeff, not a side effect of fixing a page.
export function isReadOnlySparql(q: string): boolean {
  return !/\b(INSERT|DELETE|DROP|CLEAR|LOAD|CREATE|COPY|MOVE|ADD)\b/i.test(q);
}

export function sparqlDataset(raw: unknown): string {
  // #4004 — narrow before coercing. `String(unknown)` trips no-base-to-string and,
  // worse, would happily stringify an object into a nonsense dataset name.
  const name = typeof raw === 'string' ? raw : '';
  return name.replace(/[^a-zA-Z0-9_-]/g, '') || 'pods';
}

app.post('/sparql-read', async (req: Request, res: Response) => {
  // narrow rather than coerce: a non-string query is absent, not "[object Object]"
  // narrow rather than coerce: a non-string query is absent, not "[object Object]"
  const body: unknown = req.body;
  let q = '';
  if (typeof body === 'string') {
    q = body;
  } else if (body !== null && typeof body === 'object' && 'query' in body) {
    const raw = (body as Record<string, unknown>).query;
    if (typeof raw === 'string') q = raw;
  }
  if (!q.trim()) return res.status(400).json({ error: 'a SPARQL query is required' });
  if (!isReadOnlySparql(q)) {
    return res.status(405).json({ error: 'sparql-read is read-only (SELECT/ASK/CONSTRUCT/DESCRIBE)' });
  }
  const upstream = process.env.FUSEKI_UPSTREAM || 'http://127.0.0.1:3030';
  const dataset = sparqlDataset(req.query.dataset);
  try {
    const r = await fetch(`${upstream}/${dataset}/sparql`, {
      method: 'POST',
      headers: {
        'Content-Type': 'application/sparql-query',
        Accept: String(req.headers.accept || 'application/sparql-results+json'),
      },
      body: q,
    });
    res.status(r.status);
    const ct = r.headers.get('content-type');
    if (ct) res.type(ct);
    res.send(Buffer.from(await r.arrayBuffer()));
  } catch {
    res.status(502).json({ error: 'fuseki unreachable through the proxy' });
  }
});

// ── Athena CMDB API ──────────────────────────────────────────────
// Named SPARQL queries against the Chorus ontology in Fuseki.
// Access layer for agents — no raw SPARQL, no port guessing.

// CORS for Athena — #2436. This was `*` with GET/POST/PUT/DELETE while the
// comment above it claimed "allows pages on localhost:3000": the comment
// described a narrow intent the code never expressed. chorus-api binds
// 0.0.0.0:3340, so that pairing let any page in any browser on the network write
// to the CMDB.
//
// Now: echo the Origin only for this machine (loopback or the private LAN, on
// any port — the werk variants and Jeff's phone both need that), and reads only.
// Nothing writes here cross-origin from a browser; the land posts server-side and
// sends no Origin at all, so it is unaffected. #2041 removes this whole block.
app.use('/api/athena', (req: Request, res: Response, next: NextFunction) => {
  const allowed = corsAllowOrigin(req.headers.origin);
  if (allowed) {
    res.header('Access-Control-Allow-Origin', allowed);
    res.header('Vary', 'Origin');
    res.header('Access-Control-Allow-Methods', 'GET, OPTIONS');
    res.header('Access-Control-Allow-Headers', 'Content-Type');
  }
  if (req.method === 'OPTIONS') return res.sendStatus(204);
  next();
});

// #2431 stopgap: domain-detail.html (served by gathering on :3000) fetches
// /api/loom/* and /api/chorus/domain/:id/decisions from :3340 for
// instance-body enrichment. Need CORS until Athena relocates per #2041 —
// remove this block once Athena is hosted alongside its consumers.
// Origin narrowed to localhost:3000 + reads only (per silas gate:arch hold
// #2431): chorus-api binds 0.0.0.0, '*' + write methods would open blanket
// CSRF surface. The legitimate consumer is gathering reads; nothing
// cross-origin writes here.
// #2041: remove once Athena relocates
// #2436 — same rule as the two blocks above, from the one helper, rather than a
// third hand-written variant of the same decision. The hardcoded
// `http://localhost:3000` kept the right method set and the wrong reach: a demo
// page on a werk port, or Jeff reading over the LAN from his phone, was refused
// by a rule written for a browser sitting on this desk. Method set unchanged.
// Routes under this prefix that legitimately take a cross-origin WRITE and
// therefore need their own preflight answered rather than this one's.
// Found by probing the variant, not by reading the diff.
const CHORUS_CORS_WRITE_ROUTES = new Set(['/open']);

app.use(['/api/loom', '/api/chorus'], (req: Request, res: Response, next: NextFunction) => {
  // #2436 — this middleware short-circuits every OPTIONS under the prefix, which
  // means it was also answering the preflight for `/api/chorus/open` and saying
  // "GET, OPTIONS" — so that route's own OPTIONS handler, twenty lines further
  // down, has been dead code and a browser POST to it has been failing preflight.
  // Pre-existing (the hardcoded block did the same), surfaced by probing the
  // variant rather than by reading the diff. Let the specific route answer.
  if (req.method === 'OPTIONS' && CHORUS_CORS_WRITE_ROUTES.has(req.path)) return next();

  const allowed = corsAllowOrigin(req.headers.origin);
  if (allowed) {
    res.header('Access-Control-Allow-Origin', allowed);
    res.header('Vary', 'Origin');
    res.header('Access-Control-Allow-Methods', 'GET, OPTIONS');
    res.header('Access-Control-Allow-Headers', 'Content-Type');
  }
  if (req.method === 'OPTIONS') return res.sendStatus(204);
  next();
});

const ATHENA_GRAPH = 'urn:chorus:ontology';
// #4058 — the athena read/write endpoints follow CHORUS_FUSEKI like the two
// query sites above do, so a werk variant (env-up sets CHORUS_FUSEKI to the
// werk's own dataset, #4047) resolves the security envelope's surface table and
// Principal scope grants from ITS store, not prod's. Hardcoded pods here meant
// a demo of a scope grant could never show it: the variant read prod's grants.
const ATHENA_FUSEKI_BASE = process.env.CHORUS_FUSEKI || 'http://localhost:3030/pods';
const ATHENA_SPARQL = ATHENA_FUSEKI_BASE + '/sparql';
const SPARQL_DIR = path.resolve(__dirname, 'sparql');

const ATHENA_QUERIES = [
  { name: 'health', path: '/api/athena/health', description: 'Ontology health — triple count, endpoint status' },
  // #3603: products/subproducts retired from the hand-coded surface — athena-make
  // :3360/products (generated from chorus:ProductShape) is the product API.
  { name: 'owners', path: '/api/athena/owners', description: 'Owners with domain counts' },
  { name: 'machines', path: '/api/athena/machines', description: 'Machines with running services' },
];

// Athena SPARQL client + envelope + loader extracted to
// src/athena-sparql.ts (#2205 wave 8).
const ATHENA_UPDATE = ATHENA_FUSEKI_BASE + '/update';
import { createAthenaSparqlClient, createEnvelopeBuilder, createSparqlLoader } from './athena-sparql';
const _athena = createAthenaSparqlClient({ sparqlUrl: ATHENA_SPARQL, updateUrl: ATHENA_UPDATE, auth: fusekiWriteAuthFromEnv() });
const athenaSparqlQuery = _athena.query;
const athenaSparqlUpdate = _athena.update;
const athenaEnvelope = createEnvelopeBuilder({ graph: ATHENA_GRAPH, now: bostonNow });

// #3618 — load the secured-surface table from the model at boot. Populates the
// mutable ref the envelope middleware (mounted above) reads per-request. Fail
// LOUD on error (spine event + stderr) but do NOT crash the hub: an empty table
// gates nothing, so a transient Fuseki blip at boot degrades to open-and-flagged,
// never to a dead chorus-api. A health probe can catch the flagged state.
projectSecuredSurfaces({ sparql: (q: string) => athenaSparqlQuery(q) })
  .then((table) => {
    SECURED_SURFACES = table;
    execFile(CHORUS_LOG, ['security.envelope.loaded', 'silas', `surfaces=${table.length}`], () => {});
    // #4273 — AN EMPTY TABLE IS THE OPEN STATE, AND IT USED TO COME UP QUIET.
    // The gate ran enabled-and-empty all day on 2026-09-22 (four boots logging
    // surfaces=0 at info) because the loader read the wrong graph. Zero rows
    // while the envelope is enabled is never a legitimate state: it says every
    // write route is ungated. Say so where a human and an alert can both see it.
    if (table.length === 0 && process.env.CHORUS_SECURITY_ENVELOPE_ENABLE === '1') {
      process.stderr.write(
        '[security-envelope] ENABLED WITH ZERO SURFACES — every write route is ungated. ' +
        'Surfaces are read from <urn:chorus:domains:security>; check that the APISurface rows are there.\n',
      );
      execFile(CHORUS_LOG, ['security.envelope.empty', 'silas', 'surfaces=0', 'enabled=1'], () => {});
    }
  })
  .catch((err: unknown) => {
    const msg = err instanceof Error ? err.message : String(err);
    process.stderr.write(`[security-envelope] surface-table load FAILED (gating nothing until reload): ${msg}\n`);
    execFile(CHORUS_LOG, ['security.envelope.load_failed', 'silas', `error=${msg.slice(0, 120)}`], () => {});
  });
const loadSparql = createSparqlLoader({ fs, sparqlDir: SPARQL_DIR });

// GET /api/athena/health — discovery endpoint, lists available queries
// Extracted to handlers/athena-health.ts (#2173 AC4). SPARQL client + query
// loader are injected so unit tests run without Fuseki.
import { fetchAthenaHealth } from './handlers/athena-health';
import { fetchAthenaValidate } from './handlers/athena-validate';
import { fetchAthenaOwners } from './handlers/athena-owners';
import { fetchAthenaMachines } from './handlers/athena-machines';
import { fetchLoomPolicies } from './handlers/loom-policies';
import { fetchPolicyCounts, fetchDomainConformance, warmPolicyCounts, type PolicyRow, type PolicyCountsDeps } from './handlers/policy-counts';
import { readinessReply } from './readiness';
import { fetchAthenaCardDetail } from './handlers/athena-card-detail';
app.get('/api/athena/health', async (_req: Request, res: Response) => {
  const r = await fetchAthenaHealth({
    sparql: athenaSparqlQuery,
    loadQuery: loadSparql,
    envelope: athenaEnvelope,
  });
  res.status(r.status).json(r.body);
});

// #3603: GET /api/athena/products RETIRED — athena-make :3360/products serves products.

// #4235 — the tree answers from the live graph (the proto-graph file is gone).
// #4508 — ownership is the model door's links.ownedBy; its copy here is gone. A store that does not answer is a 503, never a file.
import { loadTreeFromGraph } from './handlers/athena-tree-graph';
const STORE_UNREACHABLE = 'store-unreachable';
const athenaTree = () => loadTreeFromGraph(fusekiCsv(nightlyFuseki()));
app.get('/api/athena/tree', async (_req: Request, res: Response) => {
  const tree = await athenaTree();
  if (!tree) { res.status(503).json({ ok: false, reason: STORE_UNREACHABLE }); return; }
  res.status(200).json(tree);
});
// #4419 AC1 — blast radius reads the live graph's edges (hasDomain, partOf,
// consumes, hosts).
import { blastRadiusFromEdges, blastRadiusEdgesQuery, edgesFromCsv, fileTagsQuery, fileTagsFromCsv } from './handlers/athena-blast-radius-graph';
const blastRadiusRead = (query: string): Promise<globalThis.Response> => fetch(nightlyFuseki(), {
  method: 'POST',
  headers: { 'Content-Type': 'application/x-www-form-urlencoded', Accept: 'text/csv' },
  body: new URLSearchParams({ query }).toString(),
  signal: AbortSignal.timeout(10_000),
});
app.get('/api/athena/blast-radius/:iri', async (req: Request, res: Response) => {
  try {
    // #4235 — the edges and the crawl's file tags, both from the store
    const [r0, r1] = await Promise.all([blastRadiusRead(blastRadiusEdgesQuery()), blastRadiusRead(fileTagsQuery())]);
    if (!r0.ok || !r1.ok) return res.status(503).json({ ok: false, reason: STORE_UNREACHABLE, status: r0.ok ? r1.status : r0.status });
    const r = blastRadiusFromEdges(edgesFromCsv(await r0.text()), req.params.iri, fileTagsFromCsv(await r1.text()));
    if (!r) return res.status(404).json({ ok: false, reason: 'not-found', iri: req.params.iri });
    res.status(200).json({ ...r, source: 'graph' });
  } catch (err) {
    res.status(503).json({ ok: false, reason: STORE_UNREACHABLE, error: (err as Error).message });
  }
});

// #4499 — "what breaks if I change X": a file, a unit or a service, answered
// from the crawler's code units in services, domains, tests and pages.
import { codeBlast, unitsQuery, builtFromQuery, filesQuery, pagesQuery, repositoriesQuery, servicesQuery, runsQuery, exercisesQuery, unitsFromCsv, builtFromFromCsv, filesFromCsv, pagesFromCsv, repoEdgesFromCsv, runningFromCsv, withPages, DEFAULT_REPO } from './handlers/athena-code-blast';
app.get('/api/athena/code-blast', async (req: Request, res: Response) => {
  const target = typeof req.query.target === 'string' ? req.query.target.trim() : '';
  if (!target) return res.status(400).json({ ok: false, reason: 'target-missing', hint: '?target=<repo path or service-name>' });
  try {
    const [u, b, f, p, rp, sv, rn, ex] = await Promise.all([unitsQuery(), builtFromQuery(), filesQuery(), pagesQuery(), repositoriesQuery(), servicesQuery(), runsQuery(), exercisesQuery()].map(blastRadiusRead));
    if (![u, b, f, p, rp, sv, rn, ex].every((x) => x.ok)) return res.status(503).json({ ok: false, reason: STORE_UNREACHABLE });
    const repo = typeof req.query.repo === 'string' && req.query.repo.trim() ? req.query.repo.trim() : DEFAULT_REPO;
    const files = withPages(filesFromCsv(await f.text(), repo), pagesFromCsv(await p.text(), repo));
    const r = codeBlast(target, unitsFromCsv(await u.text(), repo), builtFromFromCsv(await b.text()), files, { repo, edges: repoEdgesFromCsv(await rp.text()) }, runningFromCsv(await sv.text(), await rn.text(), await ex.text()));
    res.status(200).json({ ...r, source: 'graph' });
  } catch (err) {
    res.status(503).json({ ok: false, reason: STORE_UNREACHABLE, error: (err as Error).message });
  }
});

// #3603: GET /api/chorus/products + GET /api/athena/subproducts RETIRED —
// SubProduct is gone from the model; athena-make :3360/products (generated from
// chorus:ProductShape) is the only product serving surface.



// #3702 — v1 value-stream surface retired. The Vertebra spine model is
// gone; athena-make :3360/valuestreams (proxied at /owl/valuestreams) is the only path.
app.get('/api/athena/steps', (_req: Request, res: Response) => {
  res.status(410).json({ error: 'gone', message: 'v1 retired by #3702 — use /owl/valuestreams (athena-make :3360)' });
});

// GET /api/athena/owners — owners with domain counts
app.get('/api/athena/owners', async (_req: Request, res: Response) => {
  const r = await fetchAthenaOwners({ sparql: athenaSparqlQuery, loadQuery: loadSparql, envelope: athenaEnvelope });
  res.status(r.status).json(r.body);
});

// GET /api/athena/machines — machines with running services
app.get('/api/athena/machines', async (_req: Request, res: Response) => {
  const r = await fetchAthenaMachines({ sparql: athenaSparqlQuery, loadQuery: loadSparql, envelope: athenaEnvelope });
  res.status(r.status).json(r.body);
});

// GET /api/loom/principles and /api/loom/decisions — 308 to the generated rows on
// athena-make, through the same-origin /owl proxy.
app.get('/api/loom/principles', (_req: Request, res: Response) => {
  res.redirect(308, '/owl/v1/principles/principles');
});
app.get('/api/loom/decisions', (_req: Request, res: Response) => {
  res.redirect(308, '/owl/v1/decisions/adrs');
});

// GET /api/loom/policies — all chorus:Policy instances + enforces edges (#2339)
app.get('/api/loom/policies', async (_req: Request, res: Response) => {
  const r = await fetchLoomPolicies({ sparql: athenaSparqlQuery, loadQuery: loadSparql });
  res.status(r.status).json(r.body);
});

// #4963 AC4 — GET /api/chorus/policies/counts?gate=arch (or quality,data,…: one table, #4964): the gates' policies with today's count,
// worst first, measured by this tree's policy-validate (page: /loom/policy-counts.html).
const policyTreeRoot = path.resolve(__dirname, '..', '..', '..');
app.get('/api/chorus/policies/counts', async (req: Request, res: Response) => {
  const deps = policyCountsDeps();
  // #5021 — ?domain=<name>: that domain's lint, for the Conformance fold on /athena/domain.html
  const r = typeof req.query.domain === 'string'
    ? await fetchDomainConformance(req.query.domain, deps)
    : await fetchPolicyCounts(typeof req.query.gate === 'string' ? req.query.gate : 'arch', deps);
  res.status(r.status).json(r.body);
});

function policyCountsDeps(): PolicyCountsDeps {
  return {
    fetchPolicies: async () => {
      const resp = await fetch(`${doorBase()}/v1/policies/policies?limit=1000`, { signal: AbortSignal.timeout(15_000) });
      if (!resp.ok) throw new Error(`HTTP ${resp.status}`);
      return ((await resp.json()) as { data?: PolicyRow[] }).data ?? [];
    },
    loadPlans: () => {
      // a pending land's plan; none (or an unreadable one) just means no overlay
      const dir = path.join(policyTreeRoot, 'designing', 'domains', 'policies');
      try {
        return fs.readdirSync(dir).filter((f) => /^policy-checks-\d+\.json$/.test(f))
          .flatMap((f) => JSON.parse(fs.readFileSync(path.join(dir, f), 'utf8')) as PolicyRow[]);
      } catch { return []; }
    },
    // a check naming a platform/scripts/<name> this tree no longer has cannot run here (#4964)
    runnable: (row) => {
      const m = /platform\/scripts\/([\w.-]+)/.exec(row.checkSpec ?? '');
      return !m || fs.existsSync(path.join(policyTreeRoot, 'platform', 'scripts', m[1]));
    },
    runValidate: (gate, rows, args = []) => new Promise((resolve) => {
      const tmp = path.join(os.tmpdir(), `policy-counts-${process.pid}-${gate}-${Date.now()}.json`);
      fs.writeFileSync(tmp, JSON.stringify({ data: rows }));
      // the rows handed over are the asked gates' only, so no --gate (several gates make one table, #4964);
      // a domain's lint passes --domain <name> (#5021)
      execFile(path.join(policyTreeRoot, 'platform', 'scripts', 'policy-validate'), args, {
        cwd: policyTreeRoot, timeout: 300_000, maxBuffer: 4 * 1024 * 1024,
        // launchd's PATH has no node; the board CLI a counter runs needs the one running us (#4964)
        // a counter that reads the page's API reads THIS server (a werk's or prod's), never a fixed port (#5021)
        env: { ...process.env, PATH: `${path.dirname(process.execPath)}:${process.env.PATH ?? ''}`, POLICIES_JSON: tmp, CHORUS_HOME: policyTreeRoot, CHORUS_API: `http://127.0.0.1:${PORT}` },
      }, (_err, stdout) => { fs.rmSync(tmp, { force: true }); resolve(stdout); });
    }),
  };
}

// POST /api/athena/discover-code — RETIRED by #4154 (2026-09-12). It walked the
// filesystem and wrote chorus:CodeFile rows by raw SPARQL into urn:chorus:instances
// (frozen by ADR-051) with a free-string fileType. Code files are crawled by the one
// walker (crawler-hydrate-graph.sh) into urn:chorus:domains:code through the
// generated /codefiles door, with hasKind and hasLanguage (#4157).

// discover-tests moved to src/discover-tests.ts (#2205 wave 24).
import { createDiscoverTests } from './discover-tests';
const _discoverTests = createDiscoverTests({
  sparqlClient: { query: (q: string) => athenaSparqlQuery(q), update: (u: string) => athenaSparqlUpdate(u) },
  fs, path,
  gatheringRoot: path.resolve(__dirname, '../../../../jeff-bridwell-personal-site'),
  chorusRoot: path.resolve(__dirname, '../../..'),
});
app.post('/api/athena/discover-tests', async (_req: Request, res: Response) => {
  const start = Date.now();
  try {
    const data = await _discoverTests();
    res.json(athenaEnvelope('discover-tests', data, Date.now() - start, { count: data.total_tests }));
  } catch (err: unknown) {
    res.status(500).json(athenaEnvelope('discover-tests', { error: errMsg(err) }, Date.now() - start, { error: true }));
  }
});

// GET /api/chorus/tests/:domain + /api/chorus/tests — proxies to Gathering quality scanner (#2098, extracted #2189)
import { fetchTestsByDomain, fetchTestsAll } from './handlers/chorus-tests';
app.get('/api/chorus/tests/:domain', async (req: Request, res: Response) => {
  const r = await fetchTestsByDomain(req.params.domain, { envelope: athenaEnvelope });
  res.status(r.status).json(r.body);
});
app.get('/api/chorus/tests', async (_req: Request, res: Response) => {
  const r = await fetchTestsAll({ envelope: athenaEnvelope });
  res.status(r.status).json(r.body);
});

// POST /api/athena/discover-pages — auto-discover UI pages per domain from filesystem (#2065)

// #2627: domain IDs hoisted to consts (each was duplicated 5-33x; the
// chorus-domain literal hit 33 occurrences, which is the textbook
// agent-inlining pattern the no-duplicate-string rule catches).



// #4187 — RETIRED. discover-pages scanned views on disk and INSERTed Page rows
// into urn:chorus:instances, the catch-all this card empties; chorus-crawl
// writes Page rows into urn:chorus:domains:code (pages.rs) and the folds read
// them there by hasDomain (#4285). A caller is told where the rows live.
app.post('/api/athena/discover-pages', (_req: Request, res: Response) => {
  res.status(410).json(athenaEnvelope('discover-pages', {
    error: 'retired',
    message: 'POST /api/athena/discover-pages was retired by #4187: Page rows are written by chorus-crawl into urn:chorus:domains:code; read them at athena-make GET :3360/v1/code/pages',
  }, 0, { error: true, retired_by: 4187 }));
});








// #4187 — RETIRED with discover-pages (above): it INSERTed Endpoint rows into
// the catch-all with its own IRI scheme (448 rows, none of them the crawler's).
app.post('/api/athena/discover-endpoints', (_req: Request, res: Response) => {
  res.status(410).json(athenaEnvelope('discover-endpoints', {
    error: 'retired',
    message: 'POST /api/athena/discover-endpoints was retired by #4187: Endpoint rows are written by chorus-crawl into urn:chorus:domains:code; read them at athena-make GET :3360/v1/code/endpoints',
  }, 0, { error: true, retired_by: 4187 }));
});



// POST /api/chorus/open — open a file locally (#1907)
// #2436 — this one asks the machine to open a file, and it answered `*` with
// POST. The path guard below confines it to the repo, so the worst case was
// bounded, but any page in any browser could make this Mac open repo files.
// Narrowed to this machine's own origins; a stranger now gets no header and the
// browser refuses the response.
app.options('/api/chorus/open', (req: Request, res: Response) => {
  const allowed = corsAllowOrigin(req.headers.origin);
  if (allowed) {
    res.header('Access-Control-Allow-Origin', allowed);
    res.header('Vary', 'Origin');
    res.header('Access-Control-Allow-Methods', 'POST, OPTIONS');
    res.header('Access-Control-Allow-Headers', 'Content-Type');
  }
  res.sendStatus(204);
});
app.post('/api/chorus/open', async (req: Request, res: Response) => {
  const allowedOpenOrigin = corsAllowOrigin(req.headers.origin);
  if (allowedOpenOrigin) {
    res.header('Access-Control-Allow-Origin', allowedOpenOrigin);
    res.header('Vary', 'Origin');
  }
  const { path: filePath } = req.body || {};
  if (!filePath) return res.status(400).json({ error: 'Missing path' });
  const resolved = path.resolve(REPO_ROOT, filePath);
  if (!resolved.startsWith(REPO_ROOT)) return res.status(403).json({ error: 'Path outside repo' });
  try {
    // #3039 — was execSync('open "..."') on the event loop (a launch that can
    // block, and string-interpolated into a shell = injection risk). Now async
    // execFile with array args: off the loop AND no shell, so no injection.
    await cardsExecFileAsync('open', [resolved]);
    res.json({ ok: true, opened: resolved });
  } catch (err: unknown) {
    res.status(500).json({ error: errMsg(err) });
  }
});


// POST /api/athena/reload — redeploy the MODEL SET into this api's store.
//
// #4058 — this surface requires urn:chorus:domains:code, which no principal
// held for eight weeks, so nobody could reach what it did. What it did was
// DROP urn:chorus:ontology and PUT back chorus.ttl ALONE — one of 24 files in
// athena-deploy-model.sh's MODEL_SET. Reproduced on the werk store before this
// change: 5247 triples -> 3170, every APISurface/requiresScope row gone, i.e.
// the security envelope's own surface table erased by the first caller the
// grant lets in. Granting the scope without fixing this would have armed it
// against prod. So the handler no longer has its own loader: it runs the one
// governed deployer (per-subject additive merge, verified, spine-stamped —
// #3550/#3736), pointed at THIS api's store (CHORUS_FUSEKI, so a werk variant
// redeploys its own dataset, never prod's).
app.post('/api/athena/reload', async (_req: Request, res: Response) => {
  const start = Date.now();
  const script = path.join(REPO_ROOT, 'platform/scripts/athena-deploy-model.sh');
  if (!fs.existsSync(script)) {
    return res.status(404).json(athenaEnvelope('reload', { error: `deployer not found: ${script}` }, Date.now() - start, { error: true }));
  }
  execFile('bash', [script], {
    env: {
      ...process.env,
      // launchd hands the api /usr/bin:/bin only; the deployer fail-closes
      // without riot (#3731), which lives under homebrew. Append, never
      // prepend, so an operator's PATH still wins.
      PATH: [process.env.PATH || '/usr/bin:/bin', '/opt/homebrew/bin', '/usr/local/bin', path.join(os.homedir(), '.chorus/bin')].join(':'),
      CHORUS_ROOT: REPO_ROOT,
      FUSEKI_GSP: ATHENA_FUSEKI_BASE + '/data',
      FUSEKI_QUERY: ATHENA_FUSEKI_BASE + '/query',
      FUSEKI_UPDATE: ATHENA_FUSEKI_BASE + '/update',
    },
    timeout: 10 * 60 * 1000,
    maxBuffer: 16 * 1024 * 1024,
  }, async (err, stdout, stderr) => {
    const tail = (s: string) => s.trim().split('\n').slice(-12).join('\n');
    if (err) {
      res.status(500).json(athenaEnvelope('reload', {
        error: `athena-deploy-model.sh failed: ${errMsg(err)}`,
        stderr: tail(String(stderr)),
        stdout: tail(String(stdout)),
      }, Date.now() - start, { error: true }));
      return;
    }
    try {
      const countResult = await athenaSparqlQuery(loadSparql('health'));
      const tripleCount = parseInt(countResult.results.bindings[0]?.count?.value || '0', 10);
      res.json(athenaEnvelope('reload', { status: 'ok', source: script, store: ATHENA_FUSEKI_BASE, tripleCount, deployer: tail(String(stdout)) }, Date.now() - start));
    } catch (e: unknown) {
      res.status(500).json(athenaEnvelope('reload', { error: errMsg(e) }, Date.now() - start, { error: true }));
    }
  });
});

// #2627: helpers extracted from /api/athena/validate route.
//
// Source of truth: these CURIE→URI prefixes are the conventional Athena
// namespace bindings — `chorus:` maps to the chorus class/property URI base,
// `rdfs:`/`owl:`/`rdf:` are W3C standards. The first entry tracks our own
// ontology base; the rest are W3C-stable. Update if either: (a) the chorus
// URI base changes (rare — coordinated with #1772 namespace work), or (b)
// Athena consumers introduce a new convention prefix (e.g. `chorus-svc:`).
// Drift risk: low — these are stable conventions, but the map is a static
// shadow of Athena's binding, so a future namespace expansion in Athena
// won't auto-flow here. Per Silas arch-review on #2627.
const ATHENA_PREFIX_MAP: Record<string, string> = {
  'chorus:': 'https://jeffbridwell.com/chorus#',
  'rdfs:': 'http://www.w3.org/2000/01/rdf-schema#',
  'owl:': 'http://www.w3.org/2002/07/owl#',
  'rdf:': 'http://www.w3.org/1999/02/22-rdf-syntax-ns#',
};

function expandPredicate(pred: string): string {
  for (const [prefix, uri] of Object.entries(ATHENA_PREFIX_MAP)) {
    if (pred.startsWith(prefix)) return pred.replace(prefix, uri);
  }
  return pred;
}

async function predicateExists(pred: string): Promise<boolean> {
  const fullUri = expandPredicate(pred);
  const query = `ASK WHERE { GRAPH <${ATHENA_GRAPH}> { ?s <${fullUri}> ?o } }`;
  try {
    const result = await athenaSparqlQuery(query);
    return Boolean(result.boolean);
  } catch {
    return false;
  }
}

// POST /api/athena/validate — consumer declares predicate dependencies, API checks if they exist (#1356)
app.post('/api/athena/validate', async (req: Request, res: Response) => {
  const start = Date.now();
  try {
    const predicates: string[] = req.body?.predicates;
    if (!Array.isArray(predicates) || predicates.length === 0) {
      return res.status(400).json(athenaEnvelope('validate', { error: 'Body must include predicates: string[]' }, Date.now() - start, { error: true }));
    }
    const valid: string[] = [];
    const missing: string[] = [];
    for (const pred of predicates) {
      (await predicateExists(pred) ? valid : missing).push(pred);
    }
    res.json(athenaEnvelope('validate', { valid, missing, total: predicates.length, valid_count: valid.length, missing_count: missing.length }, Date.now() - start));
  } catch (err: unknown) {
    res.status(500).json(athenaEnvelope('validate', { error: errMsg(err) }, Date.now() - start, { error: true }));
  }
});

// GET /api/athena/card/:id — card detail for inline rendering (#1900)
app.get('/api/athena/card/:id', async (req: Request, res: Response) => {
  const cardsScript = process.env.CHORUS_CARDS_BIN || path.resolve(__dirname, '../../scripts/cards'); // #4417 — a test points this at a stub, never the live board
  const env = { ...process.env, PATH: `/Users/jeffbridwell/.nvm/versions/node/v20.11.1/bin:/opt/homebrew/bin:/usr/local/bin:${process.env.PATH}` };
  const r = await fetchAthenaCardDetail(
    {
      runCardsView: async (cardId: string) => {
        const { stdout } = await execAsync(`bash ${cardsScript} view ${cardId} --json 2>/dev/null`, { encoding: 'utf-8', timeout: 10000, env });
        return stdout;
      },
      envelope: athenaEnvelope,
    },
    req.params.id,
  );
  res.status(r.status).json(r.body);
});

// 404 handler for unknown /api/athena/* paths — agent-friendly suggestions
app.use('/api/athena', (_req: Request, res: Response) => {
  res.status(404).json(athenaEnvelope('unknown', {
    error: `Unknown Athena endpoint: ${_req.path}`,
    suggestion: 'Use GET /api/athena/health to discover available endpoints.',
    available: ATHENA_QUERIES.map(q => q.path),
  }, 0, { error: true }));
});

// --- RCA (Root Cause Analysis) domain — #1795 ---

const RCA_DB_PATH = DB_PATH; // Same SQLite as chorus index

// ensureRcaTable moved to src/db-schema.ts (#2205 wave 14).
import { createRcaTableEnsurer, createTraceTableEnsurer } from './db-schema';
const ensureRcaTable = createRcaTableEnsurer({ dbPath: RCA_DB_PATH, DatabaseCtor: Database });

// Lazy init on first use
let rcaTableReady = false;

// RCA + trace create handlers moved to src/diagnostic-writes.ts (#2205 wave 20).
import { handleRcaCreate, handleTraceCreate } from './diagnostic-writes';
app.post('/api/chorus/rca', (req: Request, res: Response) => {
  handleRcaCreate(req, res, {
    dbPath: RCA_DB_PATH, DatabaseCtor: Database,
    ensureTable: () => { if (!rcaTableReady) { ensureRcaTable(); rcaTableReady = true; } },
    appendFileSync: fs.appendFileSync,
    chorusLogPath: LIFECYCLE_LOG,
    now: bostonNow,
  });
});

import { fetchChorusRcas } from './handlers/chorus-rcas';
app.get('/api/chorus/rcas', (req: Request, res: Response) => {
  if (!rcaTableReady) { ensureRcaTable(); rcaTableReady = true; }
  const db = new Database(RCA_DB_PATH, { readonly: true });
  db.pragma('journal_mode = WAL');
  try {
    const r = fetchChorusRcas({ db }, { status: req.query.status as string | undefined });
    res.status(r.status).json(r.body);
  } finally { db.close(); }
});

// --- Spine Event Service — #2109 ---
// Decoupled spine endpoint: Gathering POSTs here instead of importing chorus-sdk.
// Events with hop fields auto-create trace entries.

// Spine event POST handler moved to src/spine-event-write.ts (#2205 wave 21).
import { handleSpineEvent, loadSpineSchema } from './spine-event-write';
// #4417 — CHORUS_LOG_FILE first (the membrane seam, #3615): the integration test
// that drives this route was appending to the live spine on every run.
const SPINE_EVENT_LOG = process.env.CHORUS_LOG_FILE || `${process.env.HOME}/.chorus/chorus.log`;
// #4431 — read side of the events domain: one endpoint, one reader. Every
// consumer asks here (role, type, since, limit) instead of opening chorus.log.
app.get('/api/chorus/spine-events', async (req: Request, res: Response) => {
  // #4438 — role/type/since/limit, plus by producer domain and by the class an event is about
  const q = parseSpineEventsQuery(req.query as Record<string, unknown>, loadSpineSchema().events ?? {});
  if (q === null) { res.json({ count: 0, reads: spineEvents.reads, events: [] }); return; }
  try {
    const rows = await spineEvents.query(q);
    // reads = file reads since start: shows the sharing (it grows once per window, not once per call)
    res.json({ count: rows.length, reads: spineEvents.reads, events: rows.map(({ ts: _ts, ...r }) => r) });
  } catch (e) {
    res.status(503).json({ error: 'spine unreadable', detail: e instanceof Error ? e.message : String(e) });
  }
});

app.post('/api/chorus/spine-event', (req: Request, res: Response) => {
  handleSpineEvent(req, res, {
    appendFileSync: fs.appendFileSync,
    chorusLogPath: SPINE_EVENT_LOG,
    // #4065 — the spine has one clock: offset-ISO Boston. bostonNow() is a
    // naive display label; writing it here made every spine-event line
    // (seed.received, test.nohop) fail spine-one-clock.
    now: bostonOffsetIso,
    traceDbPath: DB_PATH, DatabaseCtor: Database,
    ensureTraceTable: () => { if (!traceTableReady) { ensureTraceTable(); traceTableReady = true; } },
  });
});

// --- Trace Envelope — #2097 (ADR-024) ---
// Common message envelope with hop-level tracing across four call stacks.
// Traces auto-populate domain integration maps.

// ensureTraceTable moved to src/db-schema.ts (#2205 wave 14).
const ensureTraceTable = createTraceTableEnsurer({ dbPath: DB_PATH, DatabaseCtor: Database });

let traceTableReady = false;

// POST /api/chorus/trace — record a hop
app.post('/api/chorus/trace', (req: Request, res: Response) => {
  handleTraceCreate(req, res, {
    dbPath: DB_PATH, DatabaseCtor: Database,
    ensureTable: () => { if (!traceTableReady) { ensureTraceTable(); traceTableReady = true; } },
    now: bostonNow,
  });
});

// /api/chorus/trace/* — correlation-id hop chain + observed integrations (extracted #2189)
import { fetchTraceByCorrelation, fetchTraceIntegrations } from './handlers/chorus-trace';
app.get('/api/chorus/trace/:correlationId', async (req: Request, res: Response) => {
  if (!traceTableReady) { ensureTraceTable(); traceTableReady = true; }
  const db = new Database(DB_PATH, { readonly: true });
  db.pragma('journal_mode = WAL');
  try {
    // #3621 — fold spine events by trace_id (Loki via logsForTrace) so the
    // viewer shows the werk run, not just HTTP hops (the #3609 {hops:[]} gap).
    // Fold is OPT-IN (?events=1): the 7d Loki scan costs seconds, and the
    // legacy hop-consumers (#2100/#2102/#2103 integration suites, hop tooling)
    // need the instant hop-only path — their 5s budgets red-ed the first night
    // the fold was unconditional (07-07: npm:api 11/1923). trace.html asks for it.
    const wantFold = req.query.events === '1' || req.query.events === 'true';
    const r = await fetchTraceByCorrelation(req.params.correlationId, {
      db,
      ...(wantFold ? {
        // Tiered window (#3621 07-07): the flat 7d scan TIMED OUT on live prod
        // (loki-unreachable abort) — the viewer rendered 0 events for a trace
        // with 433. Fresh traces (the common case) resolve in the fast 1d tier;
        // only genuinely old traces pay the 7d scan.
        fetchSpineEvents: async (traceId: string) => {
          const fast = await logsForTrace({ trace_id: traceId, time_window: '1d' }, painLokiDeps);
          if (fast.ok && fast.events.length > 0) return fast.events as Array<Record<string, unknown>>;
          const wide = await logsForTrace({ trace_id: traceId, time_window: '7d' }, painLokiDeps);
          if (!wide.ok) throw new Error(`${wide.reason}: ${wide.detail ?? ''}`);
          return wide.events as Array<Record<string, unknown>>;
        },
      } : {}),
    });
    res.status(r.status).json(r.body);
  } finally { db.close(); }
});
app.get('/api/chorus/trace/integrations/:domain', (req: Request, res: Response) => {
  if (!traceTableReady) { ensureTraceTable(); traceTableReady = true; }
  const db = new Database(DB_PATH, { readonly: true });
  db.pragma('journal_mode = WAL');
  try {
    const r = fetchTraceIntegrations(req.params.domain, { db });
    res.status(r.status).json(r.body);
  } finally { db.close(); }
});

// Doc catalog (#2445) — relocated from gathering. Lift-and-shift; gathering's
// /api/doc-catalog endpoints stay live until callers migrate.
import { listCatalog as docCatalogList, addDoc as docCatalogAdd, domainArtifacts as docCatalogDomain, linkArtifact as docCatalogLink, buildDocCatalog } from './handlers/doc-catalog';
import { inferTags, SUBPRODUCT_DOMAINS, GATHERING_DOMAINS } from './handlers/doc-tagger';
import { detectDrift } from './handlers/doc-tag-drift';
import { scanTail } from './handlers/spine-scan';
import { discoverPages, buildInventory } from './handlers/ui-pages';
import { serviceLifecycle } from '../../chorus-sdk/lifecycle/service-lifecycle';
import { buildHierarchyTree, type AthenaShape } from './handlers/doc-catalog-tree';
app.get('/api/doc-catalog', docCatalogList);
app.post('/api/doc-catalog/add', docCatalogAdd);
app.get('/api/doc-catalog/domain/:domain', docCatalogDomain);
app.post('/api/doc-catalog/link', docCatalogLink);

// #2627: helpers extracted from /api/doc-catalog/tags route.
type TaggedDocSummary = { href: string; source: string; title: string; tags: ReturnType<typeof inferTags> };
type DocTagCoverage = { byProduct: Record<string, number>; bySubproduct: Record<string, number>; withProduct: number; withDomain: number };

function summarizeCoverage(tagged: TaggedDocSummary[]): DocTagCoverage {
  const out: DocTagCoverage = { byProduct: {}, bySubproduct: {}, withProduct: 0, withDomain: 0 };
  for (const t of tagged) {
    if (t.tags.product) {
      out.byProduct[t.tags.product] = (out.byProduct[t.tags.product] || 0) + 1;
      out.withProduct++;
    }
    if (t.tags.subproduct) {
      out.bySubproduct[t.tags.subproduct] = (out.bySubproduct[t.tags.subproduct] || 0) + 1;
    }
    if (t.tags.domain) out.withDomain++;
  }
  return out;
}

async function fetchDriftAgainstAthena(tagged: TaggedDocSummary[]): Promise<ReturnType<typeof detectDrift>> {
  try {
    // A doc's domain tag is checked against the Domain rows.
    const r = await fetch(`${ATHENA_MAKE_BASE}/v1/domains/domains`);
    const d = await r.json() as { data?: Array<{ name?: string }> };
    const valid = (d.data || []).map(x => x.name || '').filter(Boolean);
    return detectDrift(tagged, valid);
  } catch {
    return [];
  }
}

function readTagCoverageHistory(): Array<{ date: string; productPct: number; domainPct: number; drift: number }> {
  try {
    const historyPath = path.resolve(__dirname, '..', '..', '..', 'knowledge', 'doc-tag-coverage-history.tsv');
    if (!fs.existsSync(historyPath)) return [];
    const raw = fs.readFileSync(historyPath, 'utf-8');
    return raw.split('\n')
      .filter(line => line && !line.startsWith('#'))
      .map(line => {
        const [date, _total, _pt, productPct, _st, domainPct, driftCount] = line.split('\t');
        return {
          date,
          productPct: Number(productPct) || 0,
          domainPct: Number(domainPct) || 0,
          drift: Number(driftCount) || 0,
        };
      })
      .slice(-30);
  } catch {
    return [];
  }
}

function buildTaggedDocs(): TaggedDocSummary[] {
  const catalog = buildDocCatalog();
  const docs = catalog.groups.flatMap(g => g.docs);
  return docs.map(doc => {
    const basename = doc.href.split('/').pop() || '';
    const tags = inferTags({ sourcePath: `${doc.source}/${basename}`, basename });
    return { href: doc.href, source: doc.source, title: doc.title, tags };
  });
}

// Doc-tag coverage (#2520 AC4 + AC6) — applies inferTags + drift to live catalog
app.get('/api/doc-catalog/tags', async (_req: Request, res: Response) => {
  try {
    const tagged = buildTaggedDocs();
    const cov = summarizeCoverage(tagged);
    const drift = await fetchDriftAgainstAthena(tagged);
    const history = readTagCoverageHistory();
    res.json({
      total: tagged.length,
      coverage: {
        product: { tagged: cov.withProduct, percent: Math.round(100 * cov.withProduct / tagged.length) },
        domain: { tagged: cov.withDomain, percent: Math.round(100 * cov.withDomain / tagged.length) },
      },
      byProduct: cov.byProduct,
      bySubproduct: cov.bySubproduct,
      drift,
      tagged,
      history,
    });
  } catch (error) {
    res.status(500).json({ error: error instanceof Error ? error.message : String(error) });
  }
});

// Doc-catalog hierarchy tree (#2521) — Athena-driven navigation surface
app.get('/api/doc-catalog/tree', async (_req: Request, res: Response) => {
  try {
    const catalog = buildDocCatalog();
    const docs = catalog.groups.flatMap(g => g.docs);
    const tagged = docs.map(doc => {
      const basename = doc.href.split('/').pop() || '';
      const tags = inferTags({ sourcePath: `${doc.source}/${basename}`, basename });
      return { href: doc.href, source: doc.source, title: doc.title, tags };
    });

    // Compose Athena shape from athena-make (#3603: the hand-coded products/
    // subproducts endpoints are retired; athena-make :3360/products — generated from
    // chorus:ProductShape — is the product source). SubProduct is gone from the
    // model: the tree's middle level is the CHILD products (product-loom, …),
    // top level stays the hubs. SUBPRODUCT_DOMAINS remains the tagger bridge.
    const [pRes, sdRes] = await Promise.all([
      fetch('http://localhost:3360/products').then(r => r.json()),
      // Domain rows, name → id.
      fetch(`${ATHENA_MAKE_BASE}/v1/domains/domains`).then(r => r.json())
        .then((raw: unknown) => { const b = raw as { data?: Array<{ name?: string; label?: string }> }; return { data: (b.data || []).map(x => ({ id: x.name, label: x.label })) }; }),
    ]) as [{ data?: Array<{ name?: string; label?: string; ownedBy?: string }> }, { data?: Array<{ id?: string; label?: string }> }];

    const TOP_LEVEL = new Set(['chorusProduct', 'gathering', 'borgProduct']);
    const allProducts = (pRes.data || []).map(p => ({
      id: p.name || '',
      label: p.label || '',
      owner: (p.ownedBy || '').replace(/^role-/, ''),
    }));
    // Hubs first (chorusProduct/gathering may predate serving; keep them present).
    const products = [
      { id: 'chorusProduct', label: 'Chorus' },
      { id: 'gathering', label: 'Gathering' },
      ...allProducts.filter(p => TOP_LEVEL.has(p.id)).map(({ id, label }) => ({ id, label })),
    ].filter((p, i, a) => a.findIndex(x => x.id === p.id) === i);

    // Middle level: child products (former subproduct slot in the tree shape).
    const subproducts = allProducts
      .filter(p => !TOP_LEVEL.has(p.id))
      .map(sp => ({ id: sp.id, label: sp.label, product: 'chorusProduct' }));

    // Build domain → child-product from SUBPRODUCT_DOMAINS (tagger short
    // names 'loom'/'werk'/… map to the product-* IRI convention; retired
    // 'quality' matches nothing and drops out).
    const sdToSp: Record<string, string> = {};
    for (const [sp, doms] of Object.entries(SUBPRODUCT_DOMAINS)) {
      for (const d of doms) {
        const match = subproducts.find(s => s.id === `product-${sp}` || s.id === sp || s.id === `${sp}-product`);
        if (match) sdToSp[d] = match.id;
      }
    }

    const domains = (sdRes.data || []).map(sd => {
      const id = sd.id || '';
      const subproduct = sdToSp[id] || null;
      const isGathering = GATHERING_DOMAINS.has(id);
      return {
        id, label: sd.label || id,
        subproduct,
        product: !subproduct && isGathering ? 'gathering' : undefined,
      };
    });

    const shape: AthenaShape = { products, subproducts, domains };
    const tree = buildHierarchyTree(tagged, shape);
    res.json(tree);
  } catch (error) {
    res.status(500).json({ error: error instanceof Error ? error.message : String(error) });
  }
});

// Doc-catalog curation API (#2549) — five-field tag write + lineage edges.
// Tags persist in urn:chorus:instances; lineage edges use chorus:supersedes /
// chorus:derivedFrom / chorus:reshapedInto predicates. Spine events on every
// curation action.
import {
  writeCatalogTags,
  writeCatalogLineage,
  readCatalogDoc,
  readCatalogDrift,
  readCatalogCurated,
  readCatalogAudit,
} from './handlers/catalog-curation';

const catalogCurationDeps = () => ({
  sparqlQuery: athenaSparqlQuery,
  sparqlUpdate: athenaSparqlUpdate,
  envelope: athenaEnvelope,
  emitSpine: (event: string, fields: Record<string, string>) => {
    const args = [event, 'wren'];
    for (const [k, v] of Object.entries(fields)) args.push(`${k}=${v}`);
    execFile(CHORUS_LOG, args, () => { /* fire-and-forget */ });
  },
});

app.post('/api/chorus/catalog/tags', async (req: Request, res: Response) => {
  const r = await writeCatalogTags(catalogCurationDeps(), req.body);
  res.status(r.status).json(r.body);
});

app.post('/api/chorus/catalog/lineage', async (req: Request, res: Response) => {
  const r = await writeCatalogLineage(catalogCurationDeps(), req.body);
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/catalog/doc/:hrefb64', async (req: Request, res: Response) => {
  const r = await readCatalogDoc(catalogCurationDeps(), req.params.hrefb64);
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/catalog/drift', async (_req: Request, res: Response) => {
  const r = await readCatalogDrift(catalogCurationDeps());
  res.status(r.status).json(r.body);
});

app.get('/api/chorus/catalog/curated', async (_req: Request, res: Response) => {
  // All CatalogDoc instances with their persisted tags. Used by doc-catalog.html
  // to merge curated overlay over the runtime tagger output so saves are visible.
  const r = await readCatalogCurated(catalogCurationDeps());
  res.status(r.status).json(r.body);
});

// Audit feed for a single doc — reads chorus.log directly (Loki ingestion
// of catalog.* events is unreliable today; file is source-of-truth).
const CHORUS_LOG_FILE = path.join(os.homedir(), '.chorus', 'chorus.log');
// #3406 — bound the catalog-audit read of the 535MB chorus.log to a tail.
const CATALOG_AUDIT_TAIL_BYTES = 16 * 1024 * 1024;

// #2627: extracted from inline arrow function (was cog=21 inside route).
type CatalogAuditEvent = { timestamp: string; event: string; role: string; fields: Record<string, string> };
const META_KEYS = new Set(['timestamp', 'event', 'role', 'level', 'appName', 'component']);

function asStrField(v: unknown): string {
  return typeof v === 'string' ? v : '';
}

function isPrimitive(v: unknown): boolean {
  return typeof v === 'string' || typeof v === 'number' || typeof v === 'boolean';
}

function parseCatalogLine(line: string, wantedHref: string): CatalogAuditEvent | null {
  if (!line || !line.includes('"catalog.')) return null;
  try {
    const obj = JSON.parse(line) as Record<string, unknown>;
    const ev = asStrField(obj.event);
    if (!ev.startsWith('catalog.')) return null;
    if (obj.href !== wantedHref) return null;
    const fields: Record<string, string> = {};
    for (const [k, v] of Object.entries(obj)) {
      if (!META_KEYS.has(k) && isPrimitive(v)) fields[k] = String(v);
    }
    return { timestamp: asStrField(obj.timestamp), event: ev, role: asStrField(obj.role), fields };
  } catch {
    return null;
  }
}

function readCatalogAuditEvents(href: string, n: number): Promise<CatalogAuditEvent[]> {
  // #3429 — sync body, but keep the Promise<> contract (the readEvents callback type
  // in readCatalogAudit expects it); return Promise.resolve rather than `async` (no await).
  const events: CatalogAuditEvent[] = [];
  // #3406 — was `fs.promises.readFile` of the whole 535MB chorus.log (async stat→read =
  // the AfterStat/ReadFileUtf8 OOM-crash stack the demo cold-eyes caught). We only scan
  // from the end for n href-matching events, so a bounded tail read is equivalent + safe.
  const data = readFileTail(CHORUS_LOG_FILE, CATALOG_AUDIT_TAIL_BYTES);
  if (data === null) return Promise.resolve(events);
  const lines = data.split('\n');
  for (let i = lines.length - 1; i >= 0 && events.length < n; i--) {
    const ev = parseCatalogLine(lines[i], href);
    if (ev) events.push(ev);
  }
  return Promise.resolve(events);
}

app.get('/api/chorus/catalog/audit/:hrefb64', async (req: Request, res: Response) => {
  const limitParam = typeof req.query.limit === 'string' ? req.query.limit : '20';
  const limit = Math.min(Number.parseInt(limitParam, 10) || 20, 200);
  const r = await readCatalogAudit({ readEvents: readCatalogAuditEvents, envelope: athenaEnvelope }, req.params.hrefb64, limit);
  res.status(r.status).json(r.body);
});

// Doc inventory (#2457) — reads TSV produced by doc-inventory.sh
app.get('/api/doc-inventory', (_req: Request, res: Response) => {
  const tsvPath = path.resolve(__dirname, '..', '..', '..', 'knowledge', 'doc-inventory.tsv');
  try {
    if (!fs.existsSync(tsvPath)) {
      res.status(404).json({ error: 'doc-inventory.tsv not found — run platform/scripts/doc-inventory.sh' });
      return;
    }
    const stat = fs.statSync(tsvPath);
    const raw = fs.readFileSync(tsvPath, 'utf-8').trim();
    // Schema (#2510 wave 4):
    //   repo  path  state  classification  owner  in-catalog  topic
    //   hash12  mtime  sha256
    // Header line starts with '#'; skip it.
    const rows = raw.split('\n')
      .filter(line => line && !line.startsWith('#'))
      .map(line => {
        const [repo, pathCol, state, classification, owner, inCatalog, topic, _hash, mtime, sha256] = line.split('\t');
        return {
          repo, path: pathCol, state,
          // Backward-compat: keep `cabinet` populated with classification
          cabinet: classification,
          classification,
          owner: owner || '',
          inCatalog, topic: topic || '',
          mtime: mtime || '', sha256: sha256 || '',
        };
      });
    const counts: Record<string, number> = {};
    const classCounts: Record<string, number> = {};
    for (const r of rows) {
      counts[r.state] = (counts[r.state] || 0) + 1;
      if (r.classification) classCounts[r.classification] = (classCounts[r.classification] || 0) + 1;
    }
    res.json({
      generatedAt: stat.mtime.toISOString(),
      total: rows.length,
      counts,
      classCounts,
      rows,
    });
  } catch (e: unknown) {
    const msg = e instanceof Error ? e.message : String(e);
    res.status(500).json({ error: msg });
  }
});

// #4446 — chorus-api logs its own start, stop and failure on the spine.
const lifecycle = serviceLifecycle('com.chorus.api');

process.on('uncaughtException', (err) => {
  console.error(`[chorus-api] FATAL uncaughtException: ${err.message}`);
  console.error(err.stack);
  crashAlert(err.message);
  lifecycle.failed(`uncaughtException: ${err.message}`, 1);
  process.exit(1);
});

process.on('unhandledRejection', (reason) => {
  const msg = reason instanceof Error ? reason.message : String(reason);
  console.error(`[chorus-api] FATAL unhandledRejection: ${msg}`);
  if (reason instanceof Error) console.error(reason.stack);
  crashAlert(msg);
  lifecycle.failed(`unhandledRejection: ${msg}`, 1);
  process.exit(1);
});

process.on('SIGTERM', () => {
  console.log('[chorus-api] Received SIGTERM — shutting down');
  lifecycle.stopped('SIGTERM');
  process.exit(0);
});

// Only bind + start background timers when run as the main module. Under jest
// (require.main !== module) tests import `app` and exercise routes in-process
// (#2167 landed the listen guard; #2173 AC4 moved the timers in here too —
// setInterval/setTimeout at module-load kept jest alive forever, masking
// that the harness worked at all).
const BIND_HOST = process.env.CHORUS_BIND || '0.0.0.0';
if (require.main === module) {
  startBoardRefresh();
  // #3039 — start Node default-metric collection (event-loop lag, heap, GC) under
  // the live server. Idempotent; the /metrics route renders from the same registry.
  startMetrics();

  // #3050 — event-loop block alert via the `blocked` library (replaces the
  // hand-rolled shell alert). Real duration only, no fabricated story; the route is
  // correlated from the access log by timestamp. Cold-start excluded by the boot delay.
  // execFile (no shell) so the message can't shell-inject.
  // #3099: threshold 3000ms (was default 1000). chorus-api's real sync work —
  // search response marshaling, crawl parse slices post-#3091, board-poll
  // coincidences — regularly hits 1-2.5s; alerts on those are false positives,
  // not bugs. 3000ms surfaces real outliers (e.g., the 21s search tail-marshal
  // class) without firing on normal slow work. Drops ~80% of today's alert
  // volume. Revisit when CHORUS_API_PORT routing + worker-thread ALS land
  // (#3096 follow-on) — those eliminate the underlying overlap classes and
  // the threshold can come back down.
  // #3082: the in-process detector stays until the off-loop probe worker is verified
  // live (activate-before-retire); detector=in-process distinguishes its alerts from
  // the probe's (detector=probe) during the overlap, so the retirement is provable
  // from the data. This whole block is retired by the follow-on once the probe is proven.
  startEventloopAlert({
    describeInFlight: (from, to) => describeOverlap(REQUEST_LEDGER.overlapping(from, to), to),
    emit: (a) =>
      execFile('bash', [CHORUS_LOG, 'eventloop.blocked', 'silas',
        'domain=chorus',
        `duration_ms=${a.duration_ms}`, `ts=${a.ts}`, `op=${a.op}`, 'detector=in-process',
        // #3610 — in stack-capture mode the first app frame is the measured call site
        ...(a.stack ? [`blocked_at=${firstAppFrame(a.stack)}`] : [])], () => {}),
    // #3407 — route the event-loop-block ALERT to wren (chorus-api is her layer);
    // spine-emit role above stays the chorus-api emitter context.
    // #3742 — one freeze must read as ONE incident. Both detectors run in
    // SEPARATE processes and each throttled its nudges independently, so a
    // single ~20s freeze delivered two alarms (probe capped at 8000ms, then
    // this detector with the true length ~15s later). The gate is shared state
    // on disk: the first reading of an episode announces, the rest are absorbed
    // and counted. It fails OPEN — a broken claim file means announce, never
    // go quiet. The spine `emit` above is untouched: every block is still
    // recorded, only the human-facing alarm collapses.
    nudge: (a) => {
      const reading = {
        ts: a.ts,
        duration_ms: a.duration_ms,
        source: 'in-process' as const,
        op: a.op,
      };
      if (!EVENTLOOP_EPISODE_GATE.shouldAnnounce(reading)) return;
      execFile('bash', [OPS_NUDGE, 'wren', a.message], () => {});
    },
    threshold: 3000,
    // #3610 — bounded diagnostic window only (blocked-at async-hooks overhead is
    // NOT prod-default; #3050's decision stands). Set CHORUS_EVENTLOOP_STACKS=1
    // in the LaunchAgent env for a trace window, read the call sites, unset.
    captureStacks: process.env.CHORUS_EVENTLOOP_STACKS === '1',
  });

  // Health cache refresh — runs every 30s under the live server only.
  setTimeout(() => {
    setCurrentOp('healthCache');
    try { void refreshHealthCache(); } finally { setCurrentOp(null); }
  }, 2000);
  setInterval(() => {
    setCurrentOp('healthCache');
    try { void refreshHealthCache(); } finally { setCurrentOp(null); }
  }, 30_000);

  // Scheduled reindex runs in the standalone worker (chorus-reindex-worker.sh) — #3085.
  // No in-process timer here: reindex is synchronous SQLite and would block the loop.

  app.listen(PORT, BIND_HOST, () => {
    console.log(`[chorus-api] Listening on ${BIND_HOST}:${PORT}`);
    lifecycle.started();
    console.log(`[chorus-api] Database: ${DB_PATH}`);
    // #3382 — LanceDB no longer initialized in-process; the search worker opens
    // the handle in its own process, lazily, on the first semantic query.

    // Embed sync moved to standalone worker (chorus-embed-worker.sh) — #1978
    // The in-process timer was blocking the API with 100+ sequential Ollama calls per cycle.
    // POST /api/chorus/embed still works for on-demand batches.

    // #5132 — warm the policy-counts caches so the first ops-view / policy-link after a boot or
    // restart is hot. Runs HERE, after listen, because each counter re-enters this server's own
    // API (CHORUS_API=self) — the port must be open. /api/chorus/ready answers 503 until this flips
    // policyCountsWarmReady, so env_up's smoke blocks on it. NO timer: readiness flips only when the
    // warm actually ran (a ready-while-cold gate would re-expose the ~49s lint). If the warm
    // overruns env_up's smoke window, /ready stays 503 and the env reds honestly.
    void (async () => {
      const deps = policyCountsDeps();
      let gates: string[] = [];
      let domains: string[] = [];
      try {
        const pols = await deps.fetchPolicies();
        gates = [...new Set(pols.map((p) => p.gate).filter((g): g is string => !!g))];
      } catch (e) { console.error(`[chorus-api] warm: policies door unread (${errMsg(e)})`); }
      try {
        const resp = await fetch(`${doorBase()}/v1/domains/domains?limit=500`, { signal: AbortSignal.timeout(10_000) });
        if (resp.ok) domains = (((await resp.json()) as { data?: Array<{ name?: string }> }).data ?? []).map((d) => d.name ?? '').filter(Boolean);
      } catch (e) { console.error(`[chorus-api] warm: domains door unread (${errMsg(e)})`); }
      await warmPolicyCounts(deps, gates, domains, (m) => console.error(`[chorus-api] ${m}`));
      // ready ONLY when something was actually warmed; doors unreadable (nothing gathered) leaves
      // readiness false so env_up reds honestly rather than serving a cold server as ready.
      if (gates.length + domains.length > 0) {
        policyCountsWarmReady = true;
        console.log(`[chorus-api] policy-counts warm: ${gates.length} gates, ${domains.length} domains — ready`);
      } else {
        console.error('[chorus-api] policy-counts warm gathered no gates/domains (doors unread); NOT ready');
      }
    })().catch((e) => console.error(`[chorus-api] policy-counts warm failed, serving cold: ${errMsg(e)}`));
  });
}

export default app;
