// @test-type: unit — fetch stubbed; no athena-make
// @domain: roles
// @card: #5055
// @owner: kade
/**
 * #5055 AC4 — the message router given HTTP 200 without a data list of Presence rows
 * resolves "unread" (delivery retried), not "unregistered". On 2026-11-29 the model door
 * answered its Discovery index with 200 and Jeff's messages were stored as
 * undelivered-unregistered. A real empty Presence list still resolves "unregistered".
 *
 * NEGATIVE PROOF (#3734): with `body.data ?? []` restored the Discovery body resolves
 * "unregistered" and the first case goes red.
 */
import { fetchPresenceResolution } from './presence-target';

const DISCOVERY = { apiVersion: 'v1', service: 'athena-make', kind: 'Discovery', count: 1, primitives: [{ kind: 'Presence', collection: '/v1/identity/presences' }] };

describe('#5055 a wrong-shaped 200 from the model door is unread', () => {
  const realFetch = global.fetch;
  afterEach(() => { global.fetch = realFetch; });

  function door(body: unknown): void {
    global.fetch = (() => Promise.resolve({ ok: true, status: 200, json: () => Promise.resolve(body) })) as unknown as typeof fetch;
  }

  it('the Discovery index is "unread", never "unregistered"', async () => {
    door(DISCOVERY);
    const res = await fetchPresenceResolution('wren', 'http://door');
    expect(res.kind).toBe('unread');
    expect((res as { why: string }).why).toMatch(/without a data list/);
  });

  it('a 200 whose data is not a list is "unread"', async () => {
    door({ kind: 'Presence', data: { name: 'wren-presence-1' } });
    expect((await fetchPresenceResolution('wren', 'http://door')).kind).toBe('unread');
  });

  it('a real empty Presence list still resolves "unregistered"', async () => {
    door({ kind: 'Presence', data: [] });
    expect(await fetchPresenceResolution('wren', 'http://door')).toEqual({ kind: 'unregistered' });
  });
});
