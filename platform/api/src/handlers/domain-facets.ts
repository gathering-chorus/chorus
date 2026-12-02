/**
 * Domain facet handlers (#2173 AC4).
 *
 * Four facet endpoints that share shape: /api/chorus/domain/:name/{tests,
 * logs, services, decisions}. Each resolves the domain → queries SPARQL
 * or an upstream service → shapes the result → returns an Athena envelope.
 * On error, returns an empty-result envelope rather than a 500 — these
 * endpoints back domain-detail pages where a partial render is better than
 * a failure screen. That contract stays; this extraction just makes it
 * testable.
 */

import type { FetchResult } from './sessions';
import type { SparqlResult } from './athena-health';
import { resolveDomainIdentity } from './domain-identity';
import { isDomainName } from './util';
import { getQualityByDomain } from '../quality-summary';

export interface DomainFacetDeps {
  sparql: (query: string) => Promise<SparqlResult>;
  envelope: (name: string, data: unknown, durationMs: number, extra?: Record<string, unknown>) => unknown;
  qualityByDomain?: (domain: string) => Promise<{
    layers?: Array<{ key: string; files?: Array<{ name: string }> }>;
    total?: number;
  }>;
  now?: () => number;
  /** #5056 — a read through the model door (`/v1/<domain>/<collection>...`), for rows another domain owns */
  owl?: (path: string) => Promise<unknown>;
}

// --- tests: tests-domain projection (quality-summary.ts) ---
// #3657: quality-summary.ts projects the athena-make /tests collection; per-file
// `type` here is the model's pyramid layer (api/ui kind was a scanner
// heuristic the model doesn't declare).

export async function fetchDomainTests(
  deps: DomainFacetDeps,
  domainName: string,
): Promise<FetchResult> {
  const now = deps.now ?? Date.now;
  const qualityByDomain = deps.qualityByDomain ?? getQualityByDomain;
  const start = now();
  try {
    // #2430: shared resolver. The projection is domain-name-keyed (model
    // `covers`), not URI-keyed — use resolver.primary for the lookup.
    const identity = resolveDomainIdentity(domainName);
    const domain = identity.primary;
    // #4093 — the REGISTRY first (Jeff, 2026-09-03: "the domains ultimately will show true
    // state"). The tests domain graph holds one row per registered test with the domain
    // it covers; the scanner below is a heuristic projection that answered "1 test" for
    // the tests domain itself while the registry held hundreds. Files are listed once
    // with their layer; total is the number of registered CASES.
    let tests: Array<{ path: string; type: string }> = [];
    let total = 0;
    try {
      const covers = `https://jeffbridwell.com/chorus#${domain}`;
      const rq = `PREFIX chorus: <https://jeffbridwell.com/chorus#> SELECT ?f ?l (COUNT(?t) AS ?n) WHERE { GRAPH <urn:chorus:domains:tests> { ?t a chorus:Test ; chorus:covers <${covers}> ; chorus:filePath ?f . OPTIONAL { ?t chorus:testType ?tt } OPTIONAL { ?t chorus:pyramidLayer ?pl } BIND(COALESCE(?tt, ?pl) AS ?l) } } GROUP BY ?f ?l ORDER BY ?f`; // #4162 — testType, the retired pyramidLayer only until the crawler rewrites the row
      const rr = await deps.sparql(rq);
      // only rows shaped like the registry answer count (a binding with no ?f is not a test)
      const rows = ((rr as { results?: { bindings?: Array<{ f?: { value?: string }; l?: { value?: string }; n?: { value?: string } }> } }).results?.bindings ?? [])
        .filter((b) => !!b.f?.value);
      if (rows.length > 0) {
        tests = rows.map((b) => ({ path: b.f?.value || '', type: b.l?.value || 'unknown' }));
        total = rows.reduce((acc, b) => acc + (parseInt(b.n?.value || '0', 10) || 0), 0);
      }
    } catch {
      // registry unreachable: fall through to the scanner, never a 500
    }
    if (tests.length === 0) {
      const scanData = await qualityByDomain(domain);
      tests = (scanData.layers || []).flatMap((l) =>
        (l.files || []).map((f) => ({ path: f.name, type: l.key })),
      );
      total = scanData.total || 0;
    }
    // #2485 — fall back to chorus:TestCoverage instances graph when upstream
    // has nothing (loom-* and other chorus-side domains the gathering-app
    // quality scanner doesn't see). Closes the follow-on parked at the top of
    // this function.
    if (tests.length === 0) {
      try {
        const sdId = domainName.toLowerCase();
        const sdUri = `https://jeffbridwell.com/chorus#${sdId}`;
        // #3442: testType is a declared hasProperty→Property, not a bare literal.
        const query = `PREFIX chorus: <https://jeffbridwell.com/chorus#> SELECT ?testFile ?testType WHERE { GRAPH <urn:chorus:instances> { ?tc a chorus:TestCoverage ; chorus:covers <${sdUri}> ; chorus:testFile ?testFile ; chorus:hasProperty [ chorus:propertyKey "testType" ; chorus:propertyValue ?testType ] } }`;
        const result = await deps.sparql(query);
        const sparqlTests = ((result as { results?: { bindings?: Array<{ testFile?: { value?: string }; testType?: { value?: string } }> } }).results?.bindings ?? []).map((b) => ({
          path: b.testFile?.value || '',
          type: b.testType?.value || 'unknown',
        }));
        if (sparqlTests.length > 0) {
          tests = sparqlTests;
          total = sparqlTests.length;
        }
      } catch {
        // SPARQL failure is non-fatal — fall through with empty tests
      }
    }
    const byType: Record<string, number> = {};
    for (const t of tests) byType[t.type] = (byType[t.type] || 0) + 1;
    return {
      status: 200,
      body: deps.envelope(
        'domain-tests',
        { domain: domainName, tests, byType, total },
        now() - start,
        { count: tests.length },
      ),
    };
  } catch {
    return {
      status: 200,
      body: deps.envelope('domain-tests', { domain: domainName, tests: [], byType: {} }, now() - start, { count: 0 }),
    };
  }
}

// --- logs: RETIRED by #4084. LogSource rows live in urn:chorus:domains:logs, harvested by
// log-harvest.sh and served at /owl/logsources; the domain page reads them there. ---

// --- services: SPARQL against urn:chorus:instances for chorus:hasEndpoint ---

export async function fetchDomainServices(
  deps: DomainFacetDeps,
  domainName: string,
): Promise<FetchResult> {
  const now = deps.now ?? Date.now;
  const start = now();
  try {
    const sdId = domainName.toLowerCase();
    const sdUri = `https://jeffbridwell.com/chorus#${sdId}`;
    const query = `PREFIX chorus: <https://jeffbridwell.com/chorus#> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> SELECT ?method ?routePath ?filePath WHERE { GRAPH <urn:chorus:instances> { <${sdUri}> chorus:hasEndpoint ?ep . ?ep a chorus:Endpoint ; chorus:httpMethod ?method ; chorus:routePath ?routePath ; chorus:filePath ?filePath . } } ORDER BY ?method ?routePath`;
    const result = await deps.sparql(query);
    const endpoints = result.results.bindings.map((b) => ({
      method: b.method?.value || '',
      path: b.routePath?.value || '',
      handler: b.filePath?.value || '',
    }));
    const byMethod: Record<string, number> = {};
    for (const e of endpoints) byMethod[e.method] = (byMethod[e.method] || 0) + 1;
    return {
      status: 200,
      body: deps.envelope('domain-services', { domain: sdId, endpoints, byMethod }, now() - start, { count: endpoints.length }),
    };
  } catch {
    return {
      status: 200,
      body: deps.envelope('domain-services', { domain: domainName, endpoints: [], byMethod: {} }, now() - start, { count: 0 }),
    };
  }
}

// --- alerts: filesystem scan of proving/domains/alerts/*.yml ---

/** #4285 — where Alert rows live */
export const ALERTS_GRAPH = 'urn:chorus:domains:alerts';

interface DomainAlertEntry { name: string; file: string; source: string; route: string }

// #4285 — the Alerts fold reads Alert rows from the graph by hasDomain. Before
// this it scanned proving/domains/alerts/*.yml for the domain's name and
// answered 0 for tests while the store held 6 rows (harvested from the alert
// scripts and YAML). A zero here now means the graph has zero.
export async function fetchDomainAlerts(
  deps: DomainFacetDeps,
  domainName: string,
): Promise<FetchResult> {
  const now = deps.now ?? Date.now;
  const start = now();
  const identity = resolveDomainIdentity(domainName);
  const sdUri = `https://jeffbridwell.com/chorus#${identity.primary}`;
  try {
    const sdId = domainName.toLowerCase();
    const query = `PREFIX chorus: <https://jeffbridwell.com/chorus#> SELECT ?name ?alertFile ?alertSource ?alertRoute WHERE { GRAPH <${ALERTS_GRAPH}> { ?a a chorus:Alert ; chorus:hasDomain <${sdUri}> ; chorus:label ?name . OPTIONAL { ?a chorus:alertFile ?alertFile } OPTIONAL { ?a chorus:alertSource ?alertSource } OPTIONAL { ?a chorus:alertRoute ?alertRoute } } } ORDER BY ?name`;
    const result = await deps.sparql(query);
    const rows = (result as { results?: { bindings?: Array<Record<string, { value?: string } | undefined>> } }).results?.bindings ?? [];
    const alerts: DomainAlertEntry[] = rows.map((b) => ({
      name: b.name?.value ?? '',
      file: b.alertFile?.value ?? '',
      source: b.alertSource?.value ?? '',
      route: b.alertRoute?.value ?? '',
    }));
    return {
      status: 200,
      body: deps.envelope('domain-alerts', { domain: sdId, domainLabel: identity.primary, alerts }, now() - start, { count: alerts.length, graph: ALERTS_GRAPH }),
    };
  } catch (err) {
    const message = err instanceof Error ? err.message : String(err);
    return {
      status: 200,
      body: deps.envelope('domain-alerts', { domain: domainName, alerts: [], error: message }, now() - start, { count: 0, graph: ALERTS_GRAPH, error: true }),
    };
  }
}


export async function fetchDomainRadius(
  deps: DomainFacetDeps,
  domainName: string,
): Promise<FetchResult> {
  const now = deps.now ?? Date.now;
  const start = now();
  try {
    const sdId = domainName.toLowerCase();
    const sdUri = `https://jeffbridwell.com/chorus#${sdId}`;
    const query = `PREFIX chorus: <https://jeffbridwell.com/chorus#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
PREFIX borg: <urn:borg:ontology/>
SELECT ?target ?label ?relationship ?direction WHERE {
  {
    GRAPH <urn:chorus:ontology> {
      { ?parent chorus:hasDomain <${sdUri}> . ?parent rdfs:label ?label . BIND("hasDomain" AS ?relationship) BIND("parent" AS ?direction) BIND(?parent AS ?target) }
      UNION { ?parent chorus:contains <${sdUri}> . ?parent rdfs:label ?label . BIND("containedBy" AS ?relationship) BIND("parent" AS ?direction) BIND(?parent AS ?target) }
    }
  } UNION {
    # #4338 — consumes is a Domain-row edge: it lives in the domains graph
    GRAPH <urn:chorus:domains:domains> {
      { <${sdUri}> chorus:consumes ?target . OPTIONAL { ?target rdfs:label ?label } BIND("consumes" AS ?relationship) BIND("outbound" AS ?direction) }
      UNION { ?target chorus:consumes <${sdUri}> . OPTIONAL { ?target rdfs:label ?label } BIND("consumedBy" AS ?relationship) BIND("inbound" AS ?direction) }
    }
  } UNION {
    GRAPH <urn:borg:instances> {
      { <${sdUri}> borg:usesEnvironment ?env . ?env borg:environmentName ?label . BIND("usesEnvironment" AS ?relationship) BIND("outbound" AS ?direction) BIND(?env AS ?target) }
    }
  }
}`;
    const result = await deps.sparql(query);
    const edges = result.results.bindings.map((b) => ({
      target: b.label?.value || (b.target?.value || '').split('#').pop() || '',
      targetUri: b.target?.value || '',
      relationship: b.relationship?.value || '',
      direction: b.direction?.value || '',
    }));
    return {
      status: 200,
      body: deps.envelope('domain-radius', { domain: sdId, edges }, now() - start, { count: edges.length }),
    };
  } catch {
    return {
      status: 200,
      body: deps.envelope('domain-radius', { domain: domainName, edges: [] }, now() - start, { count: 0 }),
    };
  }
}

// --- blast-radius: inward impact walk (#2028) ---
// #4738: dependents are the whole closure over consumes|dependsOn, not one hop.
// A mixed chain counts (spine consumes security, security dependsOn
// infrastructure), so the path alternates predicates. Rings are hop distance,
// weighted by Fibonacci and capped at ring 6.

const BLAST_RING_WEIGHTS = [1, 1, 2, 3, 5, 8];

export interface BlastRing { ring: number; weight: number; domains: string[] }

type BlastEdge = { from: string; rel: string; to: string };

function reverseAdjacency(edges: BlastEdge[]): Map<string, Array<{ from: string; rel: string }>> {
  const dependents = new Map<string, Array<{ from: string; rel: string }>>();
  for (const e of edges) {
    const list = dependents.get(e.to) ?? [];
    list.push({ from: e.from, rel: e.rel });
    dependents.set(e.to, list);
  }
  for (const list of dependents.values()) list.sort((a, b) => a.from.localeCompare(b.from) || a.rel.localeCompare(b.rel));
  return dependents;
}

function pathToRoot(d: string, root: string, parent: Map<string, string>): string[] {
  const path = [d];
  while (path[path.length - 1] !== root) path.push(parent.get(path[path.length - 1]) as string);
  return path;
}

function ringsOf(hops: Map<string, number>): { rings: BlastRing[]; score: number } {
  const byRing = new Map<number, string[]>();
  for (const [d, n] of hops) {
    const ring = Math.min(n, BLAST_RING_WEIGHTS.length);
    byRing.set(ring, [...(byRing.get(ring) ?? []), d]);
  }
  const rings = [...byRing.keys()].sort((a, b) => a - b).map((ring) => ({
    ring, weight: BLAST_RING_WEIGHTS[ring - 1], domains: (byRing.get(ring) as string[]).sort(),
  }));
  return { rings, score: rings.reduce((sum, r) => sum + r.weight * r.domains.length, 0) };
}

/** Breadth-first from the root over reversed edges (x dependsOn y → y hits x):
 *  nearest hop, the edge that reached it, and the full path back to the root. */
export function blastClosure(
  root: string,
  edges: BlastEdge[],
): { hops: Map<string, number>; via: Map<string, string>; paths: Record<string, string[]>; rings: BlastRing[]; score: number } {
  const dependents = reverseAdjacency(edges);
  const hops = new Map<string, number>([[root, 0]]);
  const parent = new Map<string, string>();
  const via = new Map<string, string>();
  const queue = [root];
  while (queue.length) {
    const y = queue.shift() as string;
    for (const { from, rel } of dependents.get(y) ?? []) {
      if (hops.has(from)) continue;
      hops.set(from, (hops.get(y) as number) + 1);
      parent.set(from, y);
      via.set(from, rel);
      queue.push(from);
    }
  }
  hops.delete(root);
  const paths = Object.fromEntries([...hops.keys()].map((d) => [d, pathToRoot(d, root, parent)]));
  return { hops, via, paths, ...ringsOf(hops) };
}

type BlastOut = { target: string; targetUri: string; relationship: string; direction: string; hops?: number };

function parentEdges(result: SparqlResult): BlastOut[] {
  const seen = new Set<string>();
  const out: BlastOut[] = [];
  for (const b of result.results.bindings) {
    const targetUri = b.target?.value ?? '';
    const relationship = b.relationship?.value ?? '';
    const key = `${targetUri}|${relationship}`;
    if (seen.has(key)) continue;
    seen.add(key);
    out.push({
      target: b.label?.value || targetUri.split('#').pop() || '',
      targetUri,
      relationship,
      direction: b.direction?.value ?? '',
    });
  }
  return out;
}

function closureEdgesOf(result: SparqlResult, local: (uri: string) => string): { edges: BlastEdge[]; labels: Map<string, string> } {
  const labels = new Map<string, string>();
  const edges: BlastEdge[] = [];
  for (const b of result.results.bindings) {
    if (!b.x?.value || !b.y?.value || !b.rel?.value) continue;
    const from = local(b.x.value);
    if (b.label?.value) labels.set(from, b.label.value);
    edges.push({ from, rel: local(b.rel.value), to: local(b.y.value) });
  }
  return { edges, labels };
}

export async function fetchDomainBlastRadius(
  deps: DomainFacetDeps,
  domainName: string,
): Promise<FetchResult> {
  const now = deps.now ?? Date.now;
  const start = now();
  try {
    const sdId = domainName.toLowerCase();
    const ns = 'https://jeffbridwell.com/chorus#';
    const sdUri = `${ns}${sdId}`;
    const parentQuery = `PREFIX chorus: <https://jeffbridwell.com/chorus#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
PREFIX borg: <urn:borg:ontology/>
SELECT ?target ?label ?relationship ?direction WHERE {
  {
    GRAPH <urn:chorus:ontology> {
      { ?target chorus:hasDomain <${sdUri}> . OPTIONAL { ?target rdfs:label ?label } BIND("ownerProduct" AS ?relationship) BIND("parent" AS ?direction) }
      UNION { ?target chorus:contains <${sdUri}> . OPTIONAL { ?target rdfs:label ?label } BIND("containedBy" AS ?relationship) BIND("parent" AS ?direction) }
    }
  } UNION {
    GRAPH <urn:borg:instances> {
      { ?otherDomain borg:usesEnvironment ?env . <${sdUri}> borg:usesEnvironment ?env . ?env borg:environmentName ?envName . FILTER(?otherDomain != <${sdUri}>) OPTIONAL { GRAPH <urn:chorus:ontology> { ?otherDomain rdfs:label ?label } } BIND("sharedInfra" AS ?relationship) BIND("co-dependent" AS ?direction) BIND(?otherDomain AS ?target) }
    }
  }
}`;
    // Every edge inside the closure: x reaches the root, x → y is one step, y reaches the root.
    const closureQuery = `PREFIX chorus: <https://jeffbridwell.com/chorus#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
SELECT DISTINCT ?x ?label ?rel ?y WHERE {
  GRAPH <urn:chorus:domains:domains> {
    ?x (chorus:consumes|chorus:dependsOn)+ <${sdUri}> .
    ?x ?rel ?y .
    FILTER(?rel IN (chorus:consumes, chorus:dependsOn) && ?x != <${sdUri}>)
    ?y (chorus:consumes|chorus:dependsOn)* <${sdUri}> .
    OPTIONAL { ?x rdfs:label ?label }
  }
}`;
    const [parentResult, closureResult] = await Promise.all([deps.sparql(parentQuery), deps.sparql(closureQuery)]);
    const edges = parentEdges(parentResult);
    const local = (uri: string) => (uri.startsWith(ns) ? uri.slice(ns.length) : uri);
    const { edges: closureEdges, labels } = closureEdgesOf(closureResult, local);
    const closure = blastClosure(sdId, closureEdges);
    for (const [d, n] of [...closure.hops].sort((x, y) => x[1] - y[1] || x[0].localeCompare(y[0]))) {
      edges.push({ target: labels.get(d) ?? d, targetUri: `${ns}${d}`, relationship: closure.via.get(d) as string, direction: 'dependent', hops: n });
    }
    return {
      status: 200,
      body: deps.envelope('domain-blast-radius', { domain: sdId, edges, rings: closure.rings, score: closure.score, paths: closure.paths }, now() - start, { count: edges.length, score: closure.score }),
    };
  } catch {
    return {
      status: 200,
      body: deps.envelope('domain-blast-radius', { domain: domainName, edges: [], rings: [], score: 0, paths: {} }, now() - start, { count: 0 }),
    };
  }
}

// --- infra: borg environments via urn:borg:instances usesEnvironment edges ---

interface InfraEnv { name: string; port: string | null; health: string | null; host: string | null; engine: string | null; dependsOn: string[]; }

type InfraBinding = {
  name?: { value: string };
  port?: { value: string };
  health?: { value: string };
  host?: { value: string };
  engine?: { value: string };
  dep?: { value: string };
};

function buildInfraQuery(sdId: string): string {
  return `PREFIX borg: <urn:borg:ontology/>
PREFIX chorus: <https://jeffbridwell.com/chorus#>
SELECT ?env ?name ?port ?health ?host ?engine ?dep WHERE {
  GRAPH <urn:borg:instances> {
    <https://jeffbridwell.com/chorus#${sdId}> borg:usesEnvironment ?env .
    ?env borg:environmentName ?name .
    OPTIONAL { ?env borg:port ?port }
    OPTIONAL { ?env borg:healthEndpoint ?health }
    OPTIONAL { ?env borg:runsOn/borg:hostName ?host }
    OPTIONAL { ?env borg:instanceOf/borg:engineName ?engine }
    OPTIONAL { ?env borg:dependsOn/borg:environmentName ?dep }
  }
} ORDER BY ?host ?name`;
}

function makeInfraEnv(envName: string, b: InfraBinding): InfraEnv {
  return {
    name: envName,
    port: b.port?.value || null,
    health: b.health?.value || null,
    host: b.host?.value || null,
    engine: b.engine?.value || null,
    dependsOn: [],
  };
}

function ensureInfraEnv(map: Map<string, InfraEnv>, b: InfraBinding): void {
  const envName = b.name?.value || '';
  if (!envName) return;
  let env = map.get(envName);
  if (!env) { env = makeInfraEnv(envName, b); map.set(envName, env); }
  const dep = b.dep?.value;
  if (dep && !env.dependsOn.includes(dep)) env.dependsOn.push(dep);
}

function foldInfraBindings(bindings: InfraBinding[]): InfraEnv[] {
  const map = new Map<string, InfraEnv>();
  for (const b of bindings) ensureInfraEnv(map, b);
  return Array.from(map.values());
}

// #5056 — where a domain's services run, from the model. The fold read only the legacy
// urn:borg:instances environments, which no domain made since holds, so principles showed 0
// while its API ran under launchd on Library (and a hand-written note on the row said so).
// The rows are the ones the Services fold shows: the services the Domain row hosts, the units
// the services crawl found running them, and the machine each unit is on. Nothing is listed here.
type DoorRow = Record<string, unknown> & { links?: Record<string, unknown> };
const doorRows = (body: unknown): DoorRow[] => {
  const data = (body as { data?: unknown } | null)?.data;
  return Array.isArray(data) ? (data as DoorRow[]) : [];
};
/** A door field as text: a string as is, anything else (absent, a list, an object) as ''. */
const text = (v: unknown): string => (typeof v === 'string' ? v : '');
/** A link or field as local names: `chorus:service-x`, a full IRI, or a bare name, one or many. */
const localNames = (v: unknown): string[] =>
  (Array.isArray(v) ? v : [v]).map((x) => text(x).split(/[:#/]/).pop() ?? '').filter(Boolean);

/** #5056, gate-code run 16 (domain-no-side-door, 128 → 133): the rows come through the owning
 *  domains' doors, never their graphs — the Domain row's `hosts`, the services door's instances
 *  of each hosted service, and the infrastructure door's machines for their labels. One row per
 *  unit, with the state the crawl last saw (a stopped unit reads "stopped", not as where the
 *  service runs). The machine is its label, or its own name when it carries none; a unit the
 *  crawl placed on no machine keeps host null (never a guess). */
async function readRunningUnits(owl: (path: string) => Promise<unknown>, sdId: string): Promise<InfraEnv[]> {
  const domain = (await owl(`/v1/domains/domains/${encodeURIComponent(sdId)}`)) as DoorRow | null;
  const services = localNames(domain?.links?.hosts);
  if (services.length === 0) return [];
  const [machines, ...instances] = await Promise.all([
    owl('/v1/infrastructure/machines?limit=500'),
    ...services.map(async (service) => ({ service, body: await owl(`/v1/services/instances?runsService=${encodeURIComponent(service)}&limit=500`) })),
  ]) as [unknown, ...Array<{ service: string; body: unknown }>];
  const labels = new Map(doorRows(machines).map((m) => [text(m.name), text(m.label)]));
  const seen = new Set<string>();
  const out: InfraEnv[] = [];
  for (const { service, body } of instances) {
    // the filter is checked here too, so a door that ignored it could not widen the fold
    for (const u of doorRows(body).filter((r) => localNames(r.runsService).includes(service))) {
      const name = text(u.launchdLabel);
      const machine = localNames(u.onMachine)[0] || '';
      const host = labels.get(machine) || machine || null;
      const key = `${name}|${host ?? ''}`;
      if (!name || seen.has(key)) continue;
      seen.add(key);
      out.push({ name, port: null, health: text(u.runState) || null, host, engine: 'launchd', dependsOn: [] });
    }
  }
  return out;
}

export async function fetchDomainInfra(
  deps: DomainFacetDeps,
  domainName: string,
): Promise<FetchResult> {
  const now = deps.now ?? Date.now;
  const start = now();
  try {
    // #5056 — a name that is not a domain name reaches no query (it is put inside an IRI)
    if (!isDomainName(domainName)) return { status: 400, body: { error: 'domain must be a domain name, e.g. principles' } };
    const sdId = domainName.toLowerCase();
    // gate-arch, runs 12 and 14: one source per domain, never both added together (a service in
    // both would show twice), and the old source is not even read when the model answers. The
    // model's units go first; the old borg:instances rows are read only for a domain the units
    // crawl has no unit for yet (11 domains today, none of them principles). A units read that
    // fails counts as no units, so it never hides the old environments.
    const fromUnits = deps.owl ? await readRunningUnits(deps.owl, sdId).catch((): InfraEnv[] => []) : [];
    const environments = fromUnits.length > 0
      ? fromUnits
      : foldInfraBindings((await deps.sparql(buildInfraQuery(sdId))).results.bindings as InfraBinding[]);
    return {
      status: 200,
      body: deps.envelope('domain-infra', { domain: domainName, environments }, now() - start, { count: environments.length }),
    };
  } catch {
    return {
      status: 200,
      body: deps.envelope('domain-infra', { domain: domainName, environments: [] }, now() - start, { count: 0 }),
    };
  }
}

// --- decisions: SPARQL against urn:chorus:decisions, via shared resolver (#2430) ---
// Pre-#2430 this handler had its own DECISION_ALIASES table in underscore-case
// (loom_principles) whose primary URI was always garbage — `loom_principles-domain`
// doesn't exist in Fuseki (which uses kebab). The alias fell through to the
// right URI (`loom-domain`) by accident. Resolver fixes this properly.

/**
 * #5021 — the Decisions fold reads where decisions live now: the decisions domain's ADR and
 * Approval rows in urn:chorus:domains:decisions, joined to a domain by chorus:hasDomain (the
 * Domain row's IRI, or the old <name>-domain alias). It read urn:chorus:decisions for
 * chorus:Decision rows, which are gone, so every domain showed 0; and it answered 0 on a failed
 * query too. A query that fails is now a 502, never an empty fold. A name that is not a domain
 * name is a 400 before any query; one row per decision (the OPTIONALs are sampled, never multiplied).
 */
export async function fetchDomainDecisions(
  deps: DomainFacetDeps,
  domainName: string,
): Promise<FetchResult> {
  const now = deps.now ?? Date.now;
  const start = now();
  if (!isDomainName(domainName)) return { status: 400, body: { error: 'domain must be a domain name, e.g. principles' } };
  const identity = resolveDomainIdentity(domainName);
  const names = [identity.primary, ...identity.aliases];
  const targets = names.flatMap((n) => [`<https://jeffbridwell.com/chorus#${n}>`, `<https://jeffbridwell.com/chorus#${n}-domain>`]).join(', ');
  // #5056 — and the Decision rows (BusinessDecision, ArchitectureDecision; decisions-5056.ttl):
  // a decision's date is the day it was made (decidedOn), which the row carries; ADR and
  // Approval rows carry none, so theirs stays the day the row was created. The number (DEC-N,
  // ADR-N) is what the team cites, so the fold shows it.
  const query = `PREFIX chorus: <https://jeffbridwell.com/chorus#> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> PREFIX dcterms: <http://purl.org/dc/terms/> SELECT ?s ?t (SAMPLE(?ti) AS ?title) (MIN(?d) AS ?date) (SAMPLE(?st) AS ?status) (SAMPLE(?nu) AS ?number) WHERE { GRAPH <urn:chorus:domains:decisions> { VALUES ?t { chorus:ADR chorus:Approval chorus:BusinessDecision chorus:ArchitectureDecision } ?s a ?t ; chorus:hasDomain ?dom . FILTER(?dom IN (${targets})) OPTIONAL { ?s rdfs:label ?ti } OPTIONAL { ?s chorus:status ?st } OPTIONAL { ?s chorus:decisionNumber ?nu } OPTIONAL { ?s chorus:decidedOn ?on } OPTIONAL { ?s dcterms:created ?cr } BIND(COALESCE(?on, ?cr) AS ?d) } } GROUP BY ?s ?t ORDER BY ?date ?s`;
  let result;
  try {
    result = await deps.sparql(query);
  } catch (e) {
    return { status: 502, body: deps.envelope('domain-decisions', { domain: domainName, error: `the decisions query failed: ${(e as Error).message}` }, now() - start, { error: true }) };
  }
  const tail = (v: string) => v.split('#').pop() || v;
  const decisions = result.results.bindings.map((b) => ({
    id: tail(b.s?.value || ''),
    title: b.title?.value || '',
    date: b.date?.value || '',
    status: b.status?.value || '',
    type: tail(b.t?.value || ''),
    number: b.number?.value || '',
  }));
  return {
    status: 200,
    body: deps.envelope('domain-decisions', { domain: domainName, decisions }, now() - start, { count: decisions.length }),
  };
}
