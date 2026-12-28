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

const envelope = (name: string, data: unknown, _ms: number, extra: Record<string, unknown> = {}) => ({ _meta: { name, ...extra }, data });
const emptyResult = (): SparqlResult => ({ results: { bindings: [] } });
const deps = (overrides: Partial<DomainFacetDeps> = {}): DomainFacetDeps => ({ sparql: async () => emptyResult(), envelope, now: () => 1000, ...overrides });

describe('#5056 AC4 Infrastructure fold says where the domain\'s services run', () => {
  // the model door's answers, by path: the Domain row, the services door's instances, the machines
  const unit = { name: 'library-com-chorus-principles-api', launchdLabel: 'com.chorus.principles-api', onMachine: 'library', runState: 'running', runsService: 'service-principles-api' };
  const answers = (over: Record<string, unknown> = {}): Record<string, unknown> => ({
    '/v1/domains/domains/principles': { data: { label: 'principles' }, links: { hosts: 'chorus:service-principles-api' } },
    '/v1/infrastructure/machines?limit=500': { data: [{ name: 'library', label: 'Library' }, { name: 'bedroom', label: '' }] },
    '/v1/services/instances?runsService=service-principles-api&limit=500': { data: [unit, unit] },   // a repeated row is one row
    ...over,
  });
  const door = (a: Record<string, unknown>, seen: string[] = []) => async (path: string) => {
    seen.push(path);
    if (!(path in a)) throw new Error(`athena-make 404 on ${path}`);
    return a[path];
  };
  const legacy: SparqlResult = { results: { bindings: [{ env: { value: 'e1' }, name: { value: 'fuseki' } }] } };
  const names = (r: { body: unknown }) => (r.body as { data: { environments: Array<{ name: string }> } }).data.environments.map((e) => e.name);
  const envs = (r: { body: unknown }) => (r.body as { data: { environments: Array<Record<string, unknown>> } }).data.environments;

  test('the unit the crawl found running the hosted service is a row, with its machine', async () => {
    const seen: string[] = [];
    const r = await fetchDomainInfra(deps({ owl: door(answers(), seen) }), 'principles');
    expect(envs(r)).toEqual([{ name: 'com.chorus.principles-api', port: null, health: 'running', host: 'Library', engine: 'launchd', dependsOn: [] }]);
    expect(seen).toContain('/v1/services/instances?runsService=service-principles-api&limit=500');
  });

  test('NEGATIVE (side door, gate-code run 16): the fold names no other domain\'s graph — every read goes through a door', async () => {
    const asked: string[] = [];
    await fetchDomainInfra(deps({ owl: door(answers()), sparql: async (q) => { asked.push(q); return emptyResult(); } }), 'principles');
    expect(asked).toEqual([]);
  });

  test('a machine with no label is shown by its own name, and a stopped unit says stopped', async () => {
    const r = await fetchDomainInfra(deps({ owl: door(answers({ '/v1/services/instances?runsService=service-principles-api&limit=500': { data: [{ ...unit, onMachine: 'bedroom', runState: 'stopped' }] } })) }), 'principles');
    expect(envs(r)[0]).toMatchObject({ host: 'bedroom', health: 'stopped' });
  });

  test('NEGATIVE: a unit of another service, from a door that ignored the filter, is not shown', async () => {
    const r = await fetchDomainInfra(deps({ owl: door(answers({ '/v1/services/instances?runsService=service-principles-api&limit=500': { data: [{ ...unit, launchdLabel: 'com.apache.nifi', runsService: 'service-integration' }] } })) }), 'principles');
    expect(envs(r)).toEqual([]);
  });

  test('NEGATIVE: the units read failing does not hide the legacy environments', async () => {
    const r = await fetchDomainInfra(deps({ owl: async () => { throw new Error('door down'); }, sparql: async () => legacy }), 'principles');
    expect(names(r)).toEqual(['fuseki']);
  });

  test('NEGATIVE: a domain with rows in both sources shows the units only, and never reads the old rows', async () => {
    const asked: string[] = [];
    const r = await fetchDomainInfra(deps({ owl: door(answers()), sparql: async (q) => { asked.push(q); return legacy; } }), 'principles');
    expect(names(r)).toEqual(['com.chorus.principles-api']);
    expect(asked.some((q) => q.includes('urn:borg:instances'))).toBe(false);
  });

  test('a domain that hosts no service shows the old borg:instances rows', async () => {
    const r = await fetchDomainInfra(deps({ owl: door(answers({ '/v1/domains/domains/principles': { data: {}, links: {} } })), sparql: async () => legacy }), 'principles');
    expect(names(r)).toEqual(['fuseki']);
  });

  test('NEGATIVE: a name that is not a domain name is a 400 and no read runs', async () => {
    const seen: string[] = [];
    let asked = false;
    const r = await fetchDomainInfra(deps({ owl: door(answers(), seen), sparql: async () => { asked = true; return emptyResult(); } }), 'x> } DROP ALL #');
    expect(r.status).toBe(400);
    expect(asked).toBe(false);
    expect(seen).toEqual([]);
  });

  test('NEGATIVE: a hosted service with no running unit shows no row — nothing is listed from a name', async () => {
    const r = await fetchDomainInfra(deps({ owl: door(answers({ '/v1/services/instances?runsService=service-principles-api&limit=500': { data: [] } })) }), 'principles');
    expect(envs(r)).toEqual([]);
  });

  test('NEGATIVE: a unit the crawl placed on no machine keeps host null, never a guessed machine', async () => {
    const r = await fetchDomainInfra(deps({ owl: door(answers({ '/v1/services/instances?runsService=service-principles-api&limit=500': { data: [{ ...unit, onMachine: '', runState: '' }] } })) }), 'principles');
    expect(envs(r)[0]).toMatchObject({ host: null, health: null });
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

  // #5175 (Jeff 10:20: timeouts are a smell) — the stall and the read bound are parameters, scaled
  // so the same abort-vs-complete logic the 2026-12 incident exercised proves at the default jest
  // timeout: rows inside the bound open the page, rows past it are the 502. No raised test timeout.
  test('rows that arrive inside the read bound (100 ms < 300 ms) → 200, not 502', async () => {
    setReadTimeoutMs(300);
    const r = await domainsViewStatus('policies', undefined, 'http://owl.test', lateRows(100), 1);
    expect(r).toEqual({ status: 200 });
  });

  test('NEGATIVE: rows that arrive past the bound (200 ms > 100 ms) are the 502 the run saw', async () => {
    setReadTimeoutMs(100);
    const r = await domainsViewStatus('policies', undefined, 'http://owl.test', lateRows(200), 1);
    expect(r.status).toBe(502);
    expect(r.reason).toMatch(/aborted due to timeout/);
  });
});
