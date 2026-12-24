// @test-type: unit — the warm with injected door, plan and validator; no server, no store.
// @domain: policies
/**
 * #5132 — warmPolicyCounts makes a FRESH server answer the gate (and the domain lint) warm,
 * instead of computing the cold ~49s policy-validate lint inside the first request. Prod stays
 * warm via the hourly sensor; a fresh demo env / a prod restart starts cold, and that cold lint
 * blew the 30s wait the ops-view / policy-link checks give (the links-5034 reds). The server
 * calls this once after it starts listening and gates /api/chorus/health on it, so env_up's
 * smoke blocks until the caches are hot.
 */
import {
  clearPolicyCountsCache, warmPolicyCounts, fetchPolicyCounts, fetchDomainConformance, type PolicyRow,
} from '../src/handlers/policy-counts';

const door: PolicyRow[] = [
  { name: 'arch-a', gate: 'arch', comment: 'Rule A.', checkKind: 'command', checkSpec: 'x', baseline: '5' },
  { name: 'arch-c', gate: 'arch', comment: 'Rule C.', checkKind: 'command', checkSpec: 'y', baseline: '0' },
  { name: 'data-d', gate: 'data', comment: 'Other gate.', checkKind: 'sparql', checkSpec: 'q', baseline: '0' },
];
const validate = 'PASS arch-a 5 <= 5\nFAIL arch-c 2 > 0 (arch)\npolicy-validate: 2 checks, 1 above baseline\n';

beforeEach(() => clearPolicyCountsCache());

function deps(over: Partial<Parameters<typeof fetchPolicyCounts>[1]> = {}) {
  const seen: Array<{ gate: string; rows: string[] }> = [];
  return {
    seen,
    d: {
      fetchPolicies: async () => door,
      loadPlans: () => [] as PolicyRow[],
      runValidate: async (g: string, rows: PolicyRow[]) => { seen.push({ gate: g, rows: rows.map((r) => r.name) }); return validate; },
      now: () => Date.UTC(2026, 11, 24, 15, 0),
      ...over,
    },
  };
}

test('a warmed gate answers from cache; an UNWARMED gate still computes cold (negative proof)', async () => {
  const { d, seen } = deps();
  await warmPolicyCounts(d, ['arch'], []);
  expect(seen).toHaveLength(1); // warm ran the lint for arch once

  // the fresh server's first request for the warmed gate does NOT recompute
  const r = await fetchPolicyCounts('arch', d);
  expect(r.status).toBe(200);
  expect(seen).toHaveLength(1);

  // NEGATIVE PROOF: a gate the warm did not cover is still cold — its first request computes.
  // If warm silently cached every gate (or nothing at all), this length would not move to 2.
  await fetchPolicyCounts('data', d);
  expect(seen).toHaveLength(2);
  expect(seen[1].gate).toBe('data');
});

test('warm settles a domain lint, so the conformance read is kept — not "not measured yet"', async () => {
  const { d } = deps();
  await warmPolicyCounts(d, [], ['principles']);
  const body = (await fetchDomainConformance('principles', d)).body as { measuredAt: string | null; stale: boolean; checking: boolean };
  expect(body.measuredAt).not.toBeNull();
  expect(body.stale).toBe(false);
  expect(body.checking).toBe(false);
});

test('negative proof: WITHOUT warm, the first domain read is "not measured yet" and kicks the lint behind it', async () => {
  const { d } = deps();
  const body = (await fetchDomainConformance('principles', d)).body as { measuredAt: string | null };
  // the cold read answers at once with nothing kept — the exact state warm exists to remove
  expect(body.measuredAt).toBeNull();
});

test('warm is best-effort: a gate whose lint throws is logged and skipped; the rest still warm', async () => {
  const log: string[] = [];
  const seen: string[] = [];
  const d = {
    fetchPolicies: async () => door,
    loadPlans: () => [] as PolicyRow[],
    runValidate: async (g: string) => { if (g === 'arch') throw new Error('boom'); seen.push(g); return validate; },
    now: () => Date.UTC(2026, 11, 24, 15, 0),
  };
  await expect(warmPolicyCounts(d, ['arch', 'data'], [], (m) => log.push(m))).resolves.toBeUndefined();
  expect(log.some((m) => m.includes('arch'))).toBe(true);
  // data warmed despite arch throwing: its read is served from cache (no new compute)
  await fetchPolicyCounts('data', d);
  expect(seen).toEqual(['data']);
});
