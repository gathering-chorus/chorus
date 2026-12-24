// @test-type: unit — the pure readiness reply; no server, no store.
// @domain: policies
/**
 * #5132 — GET /api/chorus/ready gates on the boot warm: 503 "warming" until the policy-counts
 * caches are hot, then 200 "ready". env_up smokes THIS route (never /api/chorus/health, which
 * stays pure 200 liveness), so a fresh env blocks until the ops-view / policy-link lint is warm
 * and never serves tests the cold ~49s compute. readinessReply is pure so the gate is tested
 * without booting the server — it only READS the warm flag.
 */
import { readinessReply } from '../src/readiness';

test('a fresh (unwarmed) server answers 503 "warming"', () => {
  const r = readinessReply(false, 2, '2026-12-24T10:00:00-05:00');
  expect(r.status).toBe(503);
  expect(r.body.status).toBe('warming');
  expect(r.body.uptime).toBe(2);
});

test('once the warm has finished, it answers 200 "ready"', () => {
  const r = readinessReply(true, 51, '2026-12-24T10:00:51-05:00');
  expect(r.status).toBe(200);
  expect(r.body.status).toBe('ready');
});

// NEGATIVE PROOF (#3734): the two states must be distinguishable. If readiness ignored the flag
// (always 200), env_up's smoke would pass on a cold server — the whole failure #5132 fixes.
test('the warm flag decides the status — 503 and 200 are not the same answer', () => {
  expect(readinessReply(false, 1, 't').status).not.toBe(readinessReply(true, 1, 't').status);
});
