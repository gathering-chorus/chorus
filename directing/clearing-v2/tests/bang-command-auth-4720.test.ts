// @test-type: unit — AC2 (#4720): only Jeff's exact signed-in identity can run ! commands; negative proofs for roles, abby-normal, spoofed /jeff/ WebID, unsigned, replay across restart, readOnly, relay replay; no live services.
// @domain: messages
// @card: #4720
// @owner: abby-normal
import fs from 'fs';
import os from 'os';
import path from 'path';
import { authorizeBang, BangReplayGuard, DEFAULT_JEFF_WEBID } from '../src/bang-command';
import {
  ABBY,
  JEFF,
  NOW_SEC,
  SILAS,
  WREN,
  mintCookie,
  mintWebIdCookie,
  postSend,
  signEvent,
  startTestClearing,
} from './helpers/bang-4720-harness';

describe('#4720 AC2: Jeff-only authorization and negative proofs', () => {
  test('authorizeBang allows only exact Jeff WebID + verified jeff Nostr sig on a fresh event', () => {
    const guard = new BangReplayGuard();
    expect(authorizeBang({
      sessionWebId: DEFAULT_JEFF_WEBID,
      eventRole: 'jeff',
      eventId: 'evt-1',
      createdAt: NOW_SEC,
      nowSec: NOW_SEC,
      replayGuard: guard,
    })).toEqual({ ok: true });
  });

  test('NEGATIVE PROOF: authorizeBang refuses spoofed /jeff/ WebIDs, roles, missing session, replay, and stale event', () => {
    const guard = new BangReplayGuard();
    guard.record('dup', NOW_SEC);

    expect(authorizeBang({ sessionWebId: 'https://evil.example/jeff/profile/card#me', eventRole: 'jeff', eventId: 'e0', createdAt: NOW_SEC, nowSec: NOW_SEC, replayGuard: guard }))
      .toEqual(expect.objectContaining({ ok: false, status: 403, error: 'bang-forbidden' }));
    expect(authorizeBang({ sessionWebId: 'https://id.lightlifeurbangardens.com/attacker/jeff/profile/card#me', eventRole: 'jeff', eventId: 'e0b', createdAt: NOW_SEC, nowSec: NOW_SEC, replayGuard: guard }))
      .toEqual(expect.objectContaining({ ok: false, status: 403, error: 'bang-forbidden' }));
    expect(authorizeBang({ sessionWebId: 'https://id.lightlifeurbangardens.com/wren/profile/card#me', eventRole: 'wren', eventId: 'e1', createdAt: NOW_SEC, nowSec: NOW_SEC, replayGuard: guard }))
      .toEqual(expect.objectContaining({ ok: false, status: 403, error: 'bang-forbidden' }));
    expect(authorizeBang({ sessionWebId: DEFAULT_JEFF_WEBID, eventRole: 'abby-normal', eventId: 'e3', createdAt: NOW_SEC, nowSec: NOW_SEC, replayGuard: guard }))
      .toEqual(expect.objectContaining({ ok: false, status: 403, error: 'bang-forbidden' }));
    expect(authorizeBang({ sessionWebId: null, eventRole: 'jeff', eventId: 'e5', createdAt: NOW_SEC, nowSec: NOW_SEC, replayGuard: guard }))
      .toEqual(expect.objectContaining({ ok: false, status: 401 }));
    expect(authorizeBang({ sessionWebId: DEFAULT_JEFF_WEBID, eventRole: 'jeff', eventId: 'dup', createdAt: NOW_SEC, nowSec: NOW_SEC, replayGuard: guard }))
      .toEqual(expect.objectContaining({ ok: false, status: 409, error: 'bang-replay' }));
    expect(authorizeBang({ sessionWebId: DEFAULT_JEFF_WEBID, eventRole: 'jeff', eventId: 'old', createdAt: NOW_SEC - 600, nowSec: NOW_SEC, replayGuard: guard }))
      .toEqual(expect.objectContaining({ ok: false, status: 403, error: 'bang-stale' }));
  });

  test('NEGATIVE PROOF: same ! line from wren, silas, abby-normal, spoofed /jeff/ WebID, mismatched cookie, or unsigned is refused and runs nothing', async () => {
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

      const rSpoofWebId = await postSend(
        h.baseUrl,
        { event: signEvent(JEFF, '! whoami') },
        mintWebIdCookie('https://evil.example/jeff/profile/card#me'),
      );
      expect(rSpoofWebId.status).toBe(403);
      expect(rSpoofWebId.json.error).toBe('bang-forbidden');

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

  test('NEGATIVE PROOF: persistent replay guard refuses the same Jeff-signed ! event even after a server restart', async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'bang-replay-4720-'));
    const seenFile = path.join(dir, 'seen.json');
    const ev = signEvent(JEFF, '! echo once');
    try {
      const h1 = await startTestClearing({ bangSeenFile: seenFile });
      try {
        const first = await postSend(h1.baseUrl, { event: ev }, mintCookie('jeff'));
        expect(first.status).toBe(200);
        expect(h1.executed).toHaveLength(1);
      } finally {
        await h1.close();
      }

      // Fresh server instance pointing at the same persisted replay file (simulating restart)
      const h2 = await startTestClearing({ bangSeenFile: seenFile });
      try {
        const replay = await postSend(h2.baseUrl, { event: ev }, mintCookie('jeff'));
        expect(replay.status).toBe(409);
        expect(replay.json.error).toBe('bang-replay');
        expect(h2.executed).toEqual([]);
      } finally {
        await h2.close();
      }
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  test('NEGATIVE PROOF: readOnly demo mode and direct real-app Buzz relay replay never execute ! commands', async () => {
    const hDemo = await startTestClearing({ readOnly: true });
    try {
      const res = await postSend(hDemo.baseUrl, { event: signEvent(JEFF, '! echo demo') }, mintCookie('jeff'));
      expect(res.status).toBe(403);
      expect(hDemo.executed).toEqual([]);
    } finally {
      await hDemo.close();
    }

    // Invoke the REAL createApp instance's own inbound handler (wired to h.executed and h.pulse)
    const hLive = await startTestClearing({ readOnly: false });
    try {
      const relayEv = signEvent(JEFF, '! echo from-relay');
      hLive.appHandle.onInboundEvent(relayEv);
      await new Promise((r) => setTimeout(r, 40));
      expect(hLive.appHandle.router.getRecent(10, 'team')).toHaveLength(1);
      expect(hLive.executed).toEqual([]);
      expect(hLive.pulse.received).toEqual([]);
    } finally {
      await hLive.close();
    }
  });
});
