// @test-type: unit — handlers with a stubbed store read; no store, no network
// @domain: principles
/**
 * #5056 — the principles page's Infrastructure fold, read from the model (AC4).
 * What Jeff sees: the decisions about principles are listed with their DEC numbers and the day
 * each was made, and Infrastructure says where the principles API runs instead of 0.
 */
import { fetchDomainInfra, type DomainFacetDeps } from '../../src/handlers/domain-facets';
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
