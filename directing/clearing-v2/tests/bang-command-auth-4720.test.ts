// @test-type: unit — AC2 (#4720): only Jeff's signed-in identity can run ! commands; negative proofs for roles, abby-normal, unsigned, replay, readOnly, relay replay; no live services.
// @domain: messages
// @card: #4720
// @owner: abby-normal
import { authorizeBang } from '../src/bang-command';
import { MessageRouter } from '../src/router';
import { makeInboundHandler } from '../src/server';
import {
  ABBY,
  JEFF,
  NOW_SEC,
  SILAS,
  WREN,
  mintCookie,
  postSend,
  signEvent,
  startTestClearing,
} from './helpers/bang-4720-harness';

describe('#4720 AC2: Jeff-only authorization and negative proofs', () => {
  test('authorizeBang allows only matching jeff session + jeff Nostr sig on a fresh event', () => {
    expect(authorizeBang({
      sessionRole: 'jeff',
      eventRole: 'jeff',
      eventId: 'evt-1',
      createdAt: NOW_SEC,
      nowSec: NOW_SEC,
      seenIds: new Set(),
    })).toEqual({ ok: true });
  });

  test('NEGATIVE PROOF: authorizeBang refuses non-jeff session, non-jeff event, missing session, replay, and stale event', () => {
    expect(authorizeBang({ sessionRole: 'wren', eventRole: 'wren', eventId: 'e1', createdAt: NOW_SEC, nowSec: NOW_SEC, seenIds: new Set() }))
      .toEqual(expect.objectContaining({ ok: false, status: 403, error: 'bang-forbidden' }));
    expect(authorizeBang({ sessionRole: 'abby-normal', eventRole: 'abby-normal', eventId: 'e2', createdAt: NOW_SEC, nowSec: NOW_SEC, seenIds: new Set() }))
      .toEqual(expect.objectContaining({ ok: false, status: 403, error: 'bang-forbidden' }));
    expect(authorizeBang({ sessionRole: 'jeff', eventRole: 'abby-normal', eventId: 'e3', createdAt: NOW_SEC, nowSec: NOW_SEC, seenIds: new Set() }))
      .toEqual(expect.objectContaining({ ok: false, status: 403, error: 'bang-forbidden' }));
    expect(authorizeBang({ sessionRole: 'wren', eventRole: 'jeff', eventId: 'e4', createdAt: NOW_SEC, nowSec: NOW_SEC, seenIds: new Set() }))
      .toEqual(expect.objectContaining({ ok: false, status: 403, error: 'bang-forbidden' }));
    expect(authorizeBang({ sessionRole: null, eventRole: 'jeff', eventId: 'e5', createdAt: NOW_SEC, nowSec: NOW_SEC, seenIds: new Set() }))
      .toEqual(expect.objectContaining({ ok: false, status: 401 }));
    expect(authorizeBang({ sessionRole: 'jeff', eventRole: 'jeff', eventId: 'dup', createdAt: NOW_SEC, nowSec: NOW_SEC, seenIds: new Set(['dup']) }))
      .toEqual(expect.objectContaining({ ok: false, status: 409, error: 'bang-replay' }));
    expect(authorizeBang({ sessionRole: 'jeff', eventRole: 'jeff', eventId: 'old', createdAt: NOW_SEC - 600, nowSec: NOW_SEC, seenIds: new Set() }))
      .toEqual(expect.objectContaining({ ok: false, status: 403, error: 'bang-stale' }));
  });

  test('NEGATIVE PROOF: same ! line from wren, silas, abby-normal, mismatched cookie, or unsigned is refused and runs nothing', async () => {
    const h = await startTestClearing();
    try {
      const rWren = await postSend(h.baseUrl, { event: signEvent(WREN, '@wren ! whoami') }, mintCookie('wren'));
      expect(rWren.status).toBe(403);
      expect(rWren.json.error).toBe('bang-forbidden');

      const rSilas = await postSend(h.baseUrl, { event: signEvent(SILAS, '! whoami') }, mintCookie('silas'));
      expect(rSilas.status).toBe(403);

      const rAbby = await postSend(h.baseUrl, { event: signEvent(ABBY, '@wren ! whoami') }, mintCookie('abby-normal'));
      expect(rAbby.status).toBe(403);
      expect(rAbby.json.error).toBe('bang-forbidden');

      const rMismatch1 = await postSend(h.baseUrl, { event: signEvent(ABBY, '! whoami') }, mintCookie('jeff'));
      expect(rMismatch1.status).toBe(403);

      const rMismatch2 = await postSend(h.baseUrl, { event: signEvent(JEFF, '! whoami') }, mintCookie('wren'));
      expect(rMismatch2.status).toBe(403);

      const rUnsigned = await postSend(h.baseUrl, { event: signEvent(JEFF, '! whoami') });
      expect(rUnsigned.status).toBe(401);

      const rNoEvent = await postSend(h.baseUrl, { text: '! whoami', from: 'jeff' }, mintCookie('jeff'));
      expect(rNoEvent.status).toBe(401);

      expect(h.executed).toEqual([]);
      expect(h.spineEvents).toEqual([]);
    } finally {
      await h.close();
    }
  });

  test('NEGATIVE PROOF: replaying the same Jeff-signed ! event never runs it twice', async () => {
    const h = await startTestClearing();
    try {
      const ev = signEvent(JEFF, '! echo once');
      const first = await postSend(h.baseUrl, { event: ev }, mintCookie('jeff'));
      expect(first.status).toBe(200);
      const replay = await postSend(h.baseUrl, { event: ev }, mintCookie('jeff'));
      expect(replay.status).toBe(409);
      expect(replay.json.error).toBe('bang-replay');
      expect(h.executed).toHaveLength(1);
    } finally {
      await h.close();
    }
  });

  test('NEGATIVE PROOF: readOnly demo mode and Buzz relay replay never execute ! commands', async () => {
    const h = await startTestClearing({ readOnly: true });
    try {
      const res = await postSend(h.baseUrl, { event: signEvent(JEFF, '! echo demo') }, mintCookie('jeff'));
      expect(res.status).toBe(403);
      expect(h.executed).toEqual([]);

      const relayEv = signEvent(JEFF, '! echo from-relay');
      const router = new MessageRouter(100);
      const seen: unknown[] = [];
      const onInbound = makeInboundHandler({
        router,
        keys: new Map([[JEFF.pk, 'jeff']]),
        pulseUrl: h.pulse.url,
        broadcastSSE: (_t, d) => seen.push(d),
        isRelayConnected: () => true,
        readOnly: false,
      });
      onInbound(relayEv);
      await new Promise((r) => setTimeout(r, 40));
      expect(seen).toHaveLength(1);
      expect(h.executed).toEqual([]);
      expect(h.pulse.received).toEqual([]);
    } finally {
      await h.close();
    }
  });
});
