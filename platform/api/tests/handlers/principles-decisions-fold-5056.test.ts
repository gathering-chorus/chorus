// @test-type: unit — handlers with a stubbed store read; no store, no network
// @domain: principles
/**
 * #5056 — the principles page's Decisions fold, read from the model (AC3).
 * What Jeff sees: the decisions about principles are listed with their DEC numbers and the day
 * each was made, and Infrastructure says where the principles API runs instead of 0.
 */
import { fetchDomainDecisions, type DomainFacetDeps } from '../../src/handlers/domain-facets';
import type { SparqlResult } from '../../src/handlers/athena-health';

const C = 'https://jeffbridwell.com/chorus#';
const envelope = (name: string, data: unknown, _ms: number, extra: Record<string, unknown> = {}) => ({ _meta: { name, ...extra }, data });
const emptyResult = (): SparqlResult => ({ results: { bindings: [] } });
const deps = (overrides: Partial<DomainFacetDeps> = {}): DomainFacetDeps => ({ sparql: async () => emptyResult(), envelope, now: () => 1000, ...overrides });

describe('#5056 AC3 Decisions fold reads Decision rows', () => {
  test('a business decision is listed with its number and the day it was made', async () => {
    const result: SparqlResult = { results: { bindings: [
      { s: { value: `${C}business-decision-dec-3749` }, t: { value: `${C}BusinessDecision` }, title: { value: 'Only the 14 permaculture principles remain' },
        date: { value: '2026-08-04' }, status: { value: 'accepted' }, number: { value: 'DEC-3749' } },
    ] } };
    let seen = '';
    const r = await fetchDomainDecisions(deps({ sparql: async (q) => { seen = q; return result; } }), 'principles');
    expect(r.status).toBe(200);
    const d = (r.body as { data: { decisions: Array<Record<string, string>> } }).data.decisions;
    expect(d).toEqual([{ id: 'business-decision-dec-3749', title: 'Only the 14 permaculture principles remain', date: '2026-08-04', status: 'accepted', type: 'BusinessDecision', number: 'DEC-3749' }]);
    // the query asks for both kinds, joined to the domain, and dates a decision by decidedOn
    expect(seen).toContain('chorus:BusinessDecision');
    expect(seen).toContain('chorus:ArchitectureDecision');
    expect(seen).toContain('chorus:hasDomain ?dom');
    expect(seen).toContain('chorus:decidedOn');
    expect(seen).toContain(`<${C}principles>`);
  });

  test('NEGATIVE: a decision is listed only through its hasDomain link — the query has no other way in', async () => {
    let seen = '';
    await fetchDomainDecisions(deps({ sparql: async (q) => { seen = q; return emptyResult(); } }), 'principles');
    // every row must match `?s a ?t ; chorus:hasDomain ?dom` with ?dom filtered to this domain:
    // the link is required (not OPTIONAL), so a decision without it cannot be returned
    expect(seen).toMatch(/\?s a \?t ; chorus:hasDomain \?dom \. FILTER\(\?dom IN \(/);
    expect(seen).not.toMatch(/OPTIONAL \{[^}]*chorus:hasDomain/);
    // and a store that answers none shows none
    const r = await fetchDomainDecisions(deps(), 'principles');
    expect((r.body as { data: { decisions: unknown[] } }).data.decisions).toEqual([]);
  });

  test('an ADR or Approval row, which carries no number, is still listed, with an empty number', async () => {
    const result: SparqlResult = { results: { bindings: [{ s: { value: `${C}adr-051` }, t: { value: `${C}ADR` }, title: { value: 'ADR-051' } }] } };
    const r = await fetchDomainDecisions(deps({ sparql: async () => result }), 'principles');
    expect((r.body as { data: { decisions: Array<{ number: string; type: string }> } }).data.decisions[0]).toMatchObject({ type: 'ADR', number: '' });
  });
});
