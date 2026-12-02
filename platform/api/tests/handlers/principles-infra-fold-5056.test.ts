// @test-type: unit — handlers with a stubbed store read; no store, no network
// @domain: principles
/**
 * #5056 — the principles page's Infrastructure fold, read from the model (AC4).
 * What Jeff sees: the decisions about principles are listed with their DEC numbers and the day
 * each was made, and Infrastructure says where the principles API runs instead of 0.
 */
import { fetchDomainInfra, type DomainFacetDeps } from '../../src/handlers/domain-facets';
import { domainsViewStatus, setReadTimeoutMs, type FetchLike } from '../../src/handlers/owl-generated-apis';
import type { SparqlResult } from '../../src/handlers/athena-health';

const C = 'https://jeffbridwell.com/chorus#';
const envelope = (name: string, data: unknown, _ms: number, extra: Record<string, unknown> = {}) => ({ _meta: { name, ...extra }, data });
const emptyResult = (): SparqlResult => ({ results: { bindings: [] } });
const deps = (overrides: Partial<DomainFacetDeps> = {}): DomainFacetDeps => ({ sparql: async () => emptyResult(), envelope, now: () => 1000, ...overrides });

describe('#5056 AC4 Infrastructure fold says where the domain\'s services run', () => {
  const units: SparqlResult = { results: { bindings: [
    { name: { value: 'com.chorus.principles-api' }, host: { value: 'Library' }, state: { value: 'running' } },
    { name: { value: 'com.chorus.principles-api' }, host: { value: 'Library' }, state: { value: 'running' } },   // a repeated binding is one row
  ] } };
  const byQuery = (q: string): SparqlResult => (q.includes('urn:borg:instances') ? emptyResult() : units);

  test('the unit the crawl found running the hosted service is a row, with its machine', async () => {
    const seen: string[] = [];
    const r = await fetchDomainInfra(deps({ sparql: async (q) => { seen.push(q); return byQuery(q); } }), 'principles');
    const envs = (r.body as { data: { environments: Array<Record<string, unknown>> } }).data.environments;
    expect(envs).toEqual([{ name: 'com.chorus.principles-api', port: null, health: 'running', host: 'Library', engine: 'launchd', dependsOn: [] }]);
    const q = seen.find((x) => !x.includes('urn:borg:instances')) as string;
    expect(q).toContain(`<${C}principles> chorus:hosts ?svc`);
    expect(q).toContain('?u chorus:runsService ?svc');
    expect(q).toContain('chorus:onMachine');
    // the machine's label is asked inside the OPTIONAL that binds the machine, never beside it
    expect(q.replace(/\s+/g, ' ')).toMatch(/OPTIONAL \{ GRAPH <urn:chorus:domains:services> \{ \?u chorus:onMachine \?machine \} OPTIONAL \{ GRAPH <urn:chorus:domains:infrastructure> \{ \?machine rdfs:label \?host \} \} \}/);
  });

  test('a machine with no label is shown by its own name, and a stopped unit says stopped', async () => {
    const rows: SparqlResult = { results: { bindings: [{ name: { value: 'com.chorus.principles-api' }, machine: { value: `${C}bedroom` }, state: { value: 'stopped' } }] } };
    const r = await fetchDomainInfra(deps({ sparql: async (q) => (q.includes('urn:borg:instances') ? emptyResult() : rows) }), 'principles');
    expect((r.body as { data: { environments: Array<Record<string, unknown>> } }).data.environments[0]).toMatchObject({ host: 'bedroom', health: 'stopped' });
  });

  test('NEGATIVE: the units read failing does not hide the legacy environments', async () => {
    const legacy: SparqlResult = { results: { bindings: [{ env: { value: 'e1' }, name: { value: 'fuseki' } }] } };
    const r = await fetchDomainInfra(deps({ sparql: async (q) => { if (q.includes('urn:borg:instances')) return legacy; throw new Error('units down'); } }), 'principles');
    expect((r.body as { data: { environments: Array<{ name: string }> } }).data.environments.map((e) => e.name)).toEqual(['fuseki']);
  });

  test('NEGATIVE: a domain with rows in both sources shows the units only, each service once', async () => {
    const legacy: SparqlResult = { results: { bindings: [{ env: { value: 'e1' }, name: { value: 'principles-api-library' } }] } };
    const r = await fetchDomainInfra(deps({ sparql: async (q) => (q.includes('urn:borg:instances') ? legacy : units) }), 'principles');
    expect((r.body as { data: { environments: Array<{ name: string }> } }).data.environments.map((e) => e.name)).toEqual(['com.chorus.principles-api']);
  });

  test('NEGATIVE: a domain the units answer for never reads the old borg:instances rows', async () => {
    const seen: string[] = [];
    await fetchDomainInfra(deps({ sparql: async (q) => { seen.push(q); return byQuery(q); } }), 'principles');
    expect(seen.some((q) => q.includes('urn:borg:instances'))).toBe(false);
    expect(seen).toHaveLength(1);
  });

  test('a domain the units read answers with no unit shows the old borg:instances rows', async () => {
    const legacy: SparqlResult = { results: { bindings: [{ env: { value: 'e1' }, name: { value: 'fuseki' } }] } };
    const r = await fetchDomainInfra(deps({ sparql: async (q) => (q.includes('urn:borg:instances') ? legacy : emptyResult()) }), 'principles');
    expect((r.body as { data: { environments: Array<{ name: string }> } }).data.environments.map((e) => e.name)).toEqual(['fuseki']);
  });

  test('NEGATIVE: a name that is not a domain name is a 400 and no query runs', async () => {
    let asked = false;
    const r = await fetchDomainInfra(deps({ sparql: async () => { asked = true; return emptyResult(); } }), 'x> } DROP ALL #');
    expect(r.status).toBe(400);
    expect(asked).toBe(false);
  });

  test('NEGATIVE: a domain that hosts no running service shows no row — nothing is listed from a name', async () => {
    const r = await fetchDomainInfra(deps(), 'principles');
    expect((r.body as { data: { environments: unknown[] } }).data.environments).toEqual([]);
  });

  test('NEGATIVE: a unit the crawl placed on no machine keeps host null, never a guessed machine', async () => {
    const noHost: SparqlResult = { results: { bindings: [{ name: { value: 'com.chorus.principles-api' } }] } };
    const r = await fetchDomainInfra(deps({ sparql: async (q) => (q.includes('urn:borg:instances') ? emptyResult() : noHost) }), 'principles');
    expect((r.body as { data: { environments: Array<{ host: unknown; health: unknown }> } }).data.environments[0]).toMatchObject({ host: null, health: null });
  });
});

/**
 * #5056 run 13 — a policy page answered 502 when chorus-api stalled 3.1 s at 18:26 (log: "the Domain
 * rows could not be read: The operation was aborted due to timeout"); four such 502s that day.
 * The page's check of the Domain rows must outlast a stall that long. Real time: the rows come in 4 s.
 */
describe('#5056 a /domains page whose rows come late, inside a stall, still opens', () => {
  const lateRows = (ms: number): FetchLike => (_url, init) => new Promise((resolve, reject) => {
    const t = setTimeout(() => resolve(new Response(JSON.stringify({ data: [{ name: 'policies' }] }), { status: 200 })), ms);
    init?.signal?.addEventListener('abort', () => { clearTimeout(t); reject(new Error('The operation was aborted due to timeout')); });
  });
  afterEach(() => setReadTimeoutMs());

  test('rows that come in 4 s (longer than the day\'s 3.7 s stall) → 200, not 502', async () => {
    setReadTimeoutMs();   // the module's own bound
    const r = await domainsViewStatus('policies', undefined, 'http://owl.test', lateRows(4000), 1);
    expect(r).toEqual({ status: 200 });
  }, 15_000);

  test('NEGATIVE: under the old 3 s bound the same late rows are the 502 the run saw', async () => {
    setReadTimeoutMs(3000);
    const r = await domainsViewStatus('policies', undefined, 'http://owl.test', lateRows(4000), 1);
    expect(r.status).toBe(502);
    expect(r.reason).toMatch(/aborted due to timeout/);
  }, 15_000);
});
