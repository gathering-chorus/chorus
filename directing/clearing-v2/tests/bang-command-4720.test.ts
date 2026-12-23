// @test-type: unit — tests ! command parsing, Jeff-only authz, shell execution, room output, and spine events against an in-process Clearing v2 server; no live services.
// @domain: messages
// @card: #4720
// @owner: abby-normal
import crypto from 'crypto';
import http from 'http';
import { AddressInfo } from 'net';
import { schnorr } from '@noble/curves/secp256k1';
import { bytesToHex, hexToBytes } from '@noble/hashes/utils';
import { createApp, makeInboundHandler } from '../src/server';
import { MessageRouter } from '../src/router';
import { buildEventId, serializeEvent } from '../src/identity';
import { SHARE_COOKIE_NAME } from '../src/share-session';
import { NostrEvent } from '../src/types';
import {
  parseBangCommand,
  authorizeBang,
  formatBangOutput,
  runShellCommand,
  buildSpineArgs,
  BangExecResult,
  BangSpineEvent,
} from '../src/bang-command';

const clearingApp = require('../public/app.js');

const COOKIE_KEY = crypto.randomBytes(32);
const NOW_SEC = 1_800_000_000;
const NOW_MS = NOW_SEC * 1000;

function b64url(b: Buffer): string {
  return b.toString('base64').replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

function mintCookie(role: string, exp = NOW_SEC + 3600): string {
  const webid = `https://id.lightlifeurbangardens.com/${role}/profile/card#me`;
  const payload = b64url(Buffer.from(JSON.stringify({ webid, exp, sid: `sid-${role}` })));
  const mac = b64url(crypto.createHmac('sha256', COOKIE_KEY).update(payload).digest());
  return `${SHARE_COOKIE_NAME}=${payload}.${mac}`;
}

function makeKeypair(seed: number) {
  const sk = new Uint8Array(32).fill(seed);
  const pk = bytesToHex(schnorr.getPublicKey(sk));
  return { sk, pk };
}

const JEFF = makeKeypair(11);
const WREN = makeKeypair(22);
const ABBY = makeKeypair(33);
const SILAS = makeKeypair(44);

function signEvent(kp: { sk: Uint8Array; pk: string }, content: string, room = 'team', createdAt = NOW_SEC): NostrEvent {
  const tags = [['room', room]];
  const id = buildEventId(serializeEvent(kp.pk, createdAt, 1, tags, content));
  const sig = bytesToHex(schnorr.sign(hexToBytes(id), kp.sk));
  return { id, pubkey: kp.pk, created_at: createdAt, kind: 1, tags, content, sig };
}

async function startStubPulse() {
  const received: Array<{ to: string; content: string }> = [];
  const srv = http.createServer((req, res) => {
    let body = '';
    req.on('data', (c) => { body += c; });
    req.on('end', () => {
      if (req.url === '/api/jeff-input' && req.method === 'POST') {
        try {
          const j = JSON.parse(body);
          received.push({ to: j.to, content: j.content });
        } catch {
          // ignore non-JSON test probe bodies
        }
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ ok: true }));
        return;
      }
      res.writeHead(200, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify({ ok: true }));
    });
  });
  await new Promise<void>((r) => srv.listen(0, '127.0.0.1', () => r()));
  const { port } = srv.address() as AddressInfo;
  return {
    url: `http://127.0.0.1:${port}`,
    received,
    close: () => new Promise<void>((r) => { srv.closeAllConnections?.(); srv.close(() => r()); }),
  };
}

async function postSend(
  baseUrl: string,
  body: unknown,
  cookie?: string,
): Promise<{ status: number; json: Record<string, unknown> }> {
  const headers: Record<string, string> = { 'Content-Type': 'application/json' };
  if (cookie) headers.Cookie = cookie;
  const res = await fetch(`${baseUrl}/api/send`, {
    method: 'POST',
    headers,
    body: JSON.stringify(body),
  });
  const json = await res.json().catch(() => ({})) as Record<string, unknown>;
  return { status: res.status, json };
}

describe('#4720 parseBangCommand (AC1 + AC3)', () => {
  const roles = ['jeff', 'wren', 'silas', 'kade', 'abby-normal', 'borg-queen'];

  test('parses leading ! command as jeff', () => {
    expect(parseBangCommand('! echo hello', roles)).toEqual({ role: 'jeff', command: 'echo hello' });
    expect(parseBangCommand('  !sh /tmp/jeff-next.sh', roles)).toEqual({ role: 'jeff', command: 'sh /tmp/jeff-next.sh' });
  });

  test('parses @<role> ! <command> targeting a known role', () => {
    expect(parseBangCommand('@wren ! git status', roles)).toEqual({ role: 'wren', command: 'git status' });
    expect(parseBangCommand('@Abby-Normal ! pwd', roles)).toEqual({ role: 'abby-normal', command: 'pwd' });
  });

  test('NEGATIVE PROOF (AC3): mid-line !, bare !, or unknown @role never parses as a command', () => {
    expect(parseBangCommand('hello ! echo nope', roles)).toBeNull();
    expect(parseBangCommand('@wren please check ! echo nope', roles)).toBeNull();
    expect(parseBangCommand('great! thanks', roles)).toBeNull();
    expect(parseBangCommand('!', roles)).toBeNull();
    expect(parseBangCommand('!   ', roles)).toBeNull();
    expect(parseBangCommand('@wren !   ', roles)).toBeNull();
    expect(parseBangCommand('@ghost ! echo nope', roles)).toBeNull();
    expect(parseBangCommand('@jeff ! echo nope', roles)).toBeNull();
  });
});

describe('#4720 authorizeBang & buildSpineArgs (AC2 + AC4)', () => {
  test('allows only when both session principal and verified Nostr identity are jeff and event is fresh', () => {
    expect(authorizeBang({
      sessionRole: 'jeff',
      eventRole: 'jeff',
      eventId: 'evt-1',
      createdAt: NOW_SEC,
      nowSec: NOW_SEC,
      seenIds: new Set(),
    })).toEqual({ ok: true });
  });

  test('NEGATIVE PROOF (AC2): refuses non-jeff session, non-jeff event, replay, and stale events', () => {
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

  test('buildSpineArgs formats clearing.command.ran with who, role, command, exit_code', () => {
    const args = buildSpineArgs({ who: 'jeff', role: 'wren', command: 'echo ok', exitCode: 0 });
    expect(args).toEqual([
      'clearing.command.ran',
      'jeff',
      'who=jeff',
      'role=wren',
      'command=echo ok',
      'exit_code=0',
    ]);
  });

  test('formatBangOutput includes command, exit code, and output block', () => {
    const out = formatBangOutput('echo hi', { stdout: 'hi\n', stderr: '', exitCode: 0, timedOut: false });
    expect(out).toContain('$ echo hi');
    expect(out).toContain('exit 0');
    expect(out).toContain('hi');
  });
});

describe('#4720 real shell execution (runShellCommand)', () => {
  test('executes a real shell command and captures stdout, stderr, and exit code', async () => {
    const ok = await runShellCommand('echo bang-ok-4720', { timeoutMs: 5000 });
    expect(ok.exitCode).toBe(0);
    expect(ok.timedOut).toBe(false);
    expect(ok.stdout.trim()).toBe('bang-ok-4720');

    const fail = await runShellCommand('echo err-4720 >&2; exit 7', { timeoutMs: 5000 });
    expect(fail.exitCode).toBe(7);
    expect(fail.stderr.trim()).toBe('err-4720');
  });

  test('bounds runaway command with timeout', async () => {
    const res = await runShellCommand('sleep 5', { timeoutMs: 150 });
    expect(res.timedOut).toBe(true);
    expect(res.exitCode).not.toBe(0);
  });

  test('truncates oversized command output cleanly', async () => {
    const res = await runShellCommand('printf "0123456789abcdef0123456789abcdef0123456789"', {
      timeoutMs: 5000,
      maxOutputBytes: 16,
    });
    expect(res.exitCode).toBe(0);
    expect(res.stdout).toContain('0123456789abcdef');
    expect(res.stdout).toContain('(output truncated)');
  });
});

describe('#4720 end-to-end /api/send integration (AC1, AC2, AC3, AC4)', () => {
  let pulse: Awaited<ReturnType<typeof startStubPulse>>;
  let server: http.Server;
  let baseUrl: string;
  let stopKeys: () => void;
  let executed: Array<{ command: string; role: string }>;
  let spineEvents: BangSpineEvent[];
  let execStub: (command: string, opts: { role: string }) => Promise<BangExecResult>;
  let appHandle: ReturnType<typeof createApp>;

  beforeEach(async () => {
    pulse = await startStubPulse();
    executed = [];
    spineEvents = [];
    execStub = async (command, opts) => {
      executed.push({ command, role: opts.role });
      return { stdout: `ran:${command}\n`, stderr: '', exitCode: 0, timedOut: false };
    };
    const knownKeys = new Map<string, string>([
      [JEFF.pk, 'jeff'],
      [WREN.pk, 'wren'],
      [ABBY.pk, 'abby-normal'],
      [SILAS.pk, 'silas'],
    ]);
    appHandle = createApp({
      pulseUrl: pulse.url,
      relayUrl: '',
      relaySigner: null,
      knownKeys,
      cookieKey: COOKIE_KEY,
      now: () => NOW_MS,
      readOnly: false,
      runBangCommand: (cmd, opts) => execStub(cmd, opts),
      emitBangSpine: (ev) => { spineEvents.push(ev); },
    });
    stopKeys = appHandle.stopKeys;
    server = await new Promise<http.Server>((resolve) => {
      const s = appHandle.app.listen(0, '127.0.0.1', () => resolve(s));
    });
    const { port } = server.address() as AddressInfo;
    baseUrl = `http://127.0.0.1:${port}`;
  });

  afterEach(async () => {
    stopKeys();
    await new Promise<void>((r) => { server.closeAllConnections?.(); server.close(() => r()); });
    await pulse.close();
  });

  test('AC1 + AC4: Jeff sends ! <command>, output shows in room under his line, spine event emitted, not sent to Pulse', async () => {
    const ev = signEvent(JEFF, '! echo hello-4720');
    const res = await postSend(baseUrl, { event: ev }, mintCookie('jeff'));
    expect(res.status).toBe(200);
    expect(res.json.ok).toBe(true);
    expect(executed).toEqual([{ command: 'echo hello-4720', role: 'jeff' }]);
    expect(spineEvents).toEqual([{ who: 'jeff', role: 'jeff', command: 'echo hello-4720', exitCode: 0 }]);

    // Output appears in room directly under Jeff's command line
    const msgs = appHandle.router.getRecent(10, 'team');
    expect(msgs.length).toBe(2);
    expect(msgs[0].from).toBe('jeff');
    expect(msgs[0].text).toBe('! echo hello-4720');
    expect(msgs[1].from).toBe('shell');
    expect(msgs[1].text).toContain('ran:echo hello-4720');
    expect(msgs[1].text).toContain('exit 0');

    // Shell commands are NOT sent to Pulse as LLM prompts
    await new Promise((r) => setTimeout(r, 30));
    expect(pulse.received).toEqual([]);
  });

  test('AC1 + AC4: Jeff sends @wren ! <command>, runs in Clearing v2 and records role=wren on spine', async () => {
    execStub = async (command, opts) => {
      executed.push({ command, role: opts.role });
      return { stdout: '', stderr: 'boom\n', exitCode: 2, timedOut: false };
    };
    const ev = signEvent(JEFF, '@wren ! sh /tmp/jeff-next.sh');
    const res = await postSend(baseUrl, { event: ev }, mintCookie('jeff'));
    expect(res.status).toBe(200);
    expect(executed).toEqual([{ command: 'sh /tmp/jeff-next.sh', role: 'wren' }]);
    expect(spineEvents).toEqual([{ who: 'jeff', role: 'wren', command: 'sh /tmp/jeff-next.sh', exitCode: 2 }]);

    const msgs = appHandle.router.getRecent(10, 'team');
    expect(msgs[1].from).toBe('shell');
    expect(msgs[1].text).toContain('boom');
    expect(msgs[1].text).toContain('exit 2');
  });

  test('AC2 NEGATIVE PROOF: same ! line from wren, silas, abby-normal, mismatched cookie, or unsigned is refused and runs nothing', async () => {
    // 1. From wren (valid wren cookie + valid wren signature)
    const rWren = await postSend(baseUrl, { event: signEvent(WREN, '@wren ! whoami') }, mintCookie('wren'));
    expect(rWren.status).toBe(403);
    expect(rWren.json.error).toBe('bang-forbidden');

    // 2. From silas
    const rSilas = await postSend(baseUrl, { event: signEvent(SILAS, '! whoami') }, mintCookie('silas'));
    expect(rSilas.status).toBe(403);

    // 3. From abby-normal
    const rAbby = await postSend(baseUrl, { event: signEvent(ABBY, '@wren ! whoami') }, mintCookie('abby-normal'));
    expect(rAbby.status).toBe(403);
    expect(rAbby.json.error).toBe('bang-forbidden');

    // 4. Jeff cookie + abby-normal signed event (identity mismatch)
    const rMismatch1 = await postSend(baseUrl, { event: signEvent(ABBY, '! whoami') }, mintCookie('jeff'));
    expect(rMismatch1.status).toBe(403);

    // 5. Wren cookie + Jeff signed event (stolen/replayed Jeff event under role session)
    const rMismatch2 = await postSend(baseUrl, { event: signEvent(JEFF, '! whoami') }, mintCookie('wren'));
    expect(rMismatch2.status).toBe(403);

    // 6. Unsigned (no cookie at all)
    const rUnsigned = await postSend(baseUrl, { event: signEvent(JEFF, '! whoami') });
    expect(rUnsigned.status).toBe(401);

    // 7. Signed cookie for Jeff, but unsigned / missing Nostr event
    const rNoEvent = await postSend(baseUrl, { text: '! whoami', from: 'jeff' }, mintCookie('jeff'));
    expect(rNoEvent.status).toBe(401);

    expect(executed).toEqual([]);
    expect(spineEvents).toEqual([]);
  });

  test('AC2 NEGATIVE PROOF: replaying the same Jeff-signed ! event never runs it twice', async () => {
    const ev = signEvent(JEFF, '! echo once');
    const first = await postSend(baseUrl, { event: ev }, mintCookie('jeff'));
    expect(first.status).toBe(200);
    const replay = await postSend(baseUrl, { event: ev }, mintCookie('jeff'));
    expect(replay.status).toBe(409);
    expect(replay.json.error).toBe('bang-replay');
    expect(executed).toHaveLength(1);
    expect(spineEvents).toHaveLength(1);
  });

  test('AC3 NEGATIVE PROOF: normal message and mid-line ! are delivered to Pulse unchanged and run nothing', async () => {
    const ev1 = signEvent(JEFF, '@wren hello there');
    const r1 = await postSend(baseUrl, { event: ev1 }, mintCookie('jeff'));
    expect(r1.status).toBe(200);

    const ev2 = signEvent(JEFF, '@wren check this ! echo nope');
    const r2 = await postSend(baseUrl, { event: ev2 }, mintCookie('jeff'));
    expect(r2.status).toBe(200);

    await new Promise((r) => setTimeout(r, 40));
    expect(executed).toEqual([]);
    expect(spineEvents).toEqual([]);
    expect(pulse.received).toEqual([
      { to: 'wren', content: '@wren hello there' },
      { to: 'wren', content: '@wren check this ! echo nope' },
    ]);
  });

  test('filter visibility: shell output remains visible under active role tile filter', () => {
    clearingApp.setRoleFilter('wren');
    expect(clearingApp.isMessageVisibleWithFilters('shell', '$ echo hi (exit 0)\nhi')).toBe(true);
    clearingApp.setRoleFilter(null);
  });

  test('AC2 NEGATIVE PROOF: readOnly demo mode refuses ! command and runs nothing', async () => {
    const demoExec: string[] = [];
    const demoHandle = createApp({
      pulseUrl: pulse.url,
      relayUrl: '',
      relaySigner: null,
      knownKeys: new Map([[JEFF.pk, 'jeff']]),
      cookieKey: COOKIE_KEY,
      now: () => NOW_MS,
      readOnly: true,
      runBangCommand: async (cmd) => { demoExec.push(cmd); return { stdout: '', stderr: '', exitCode: 0, timedOut: false }; },
      emitBangSpine: () => {},
    });
    const demoSrv = await new Promise<http.Server>((resolve) => {
      const s = demoHandle.app.listen(0, '127.0.0.1', () => resolve(s));
    });
    try {
      const demoUrl = `http://127.0.0.1:${(demoSrv.address() as AddressInfo).port}`;
      const res = await postSend(demoUrl, { event: signEvent(JEFF, '! echo demo') }, mintCookie('jeff'));
      expect(res.status).toBe(403);
      expect(demoExec).toEqual([]);
    } finally {
      demoHandle.stopKeys();
      await new Promise<void>((r) => { demoSrv.closeAllConnections?.(); demoSrv.close(() => r()); });
    }
  });

  test('AC2 NEGATIVE PROOF: Buzz relay replay of a Jeff-signed ! event never executes or forwards to Pulse', async () => {
    const relayEv = signEvent(JEFF, '! echo from-relay');
    const router = new MessageRouter(100);
    const seen: unknown[] = [];
    const onInbound = makeInboundHandler({
      router,
      keys: new Map([[JEFF.pk, 'jeff']]),
      pulseUrl: pulse.url,
      broadcastSSE: (_t, d) => seen.push(d),
      isRelayConnected: () => true,
      readOnly: false,
    });
    onInbound(relayEv);
    await new Promise((r) => setTimeout(r, 40));
    expect(seen).toHaveLength(1);
    expect(executed).toEqual([]);
    expect(spineEvents).toEqual([]);
    expect(pulse.received).toEqual([]);
  });

  test('AC1: SSE stream broadcasts Jeff line followed by shell output live', async () => {
    const sseChunks: string[] = [];
    const sseReq = http.get(`${baseUrl}/api/events`, { headers: { Cookie: mintCookie('jeff') } });
    const sseRes = await new Promise<http.IncomingMessage>((resolve) => sseReq.on('response', resolve));
    sseRes.setEncoding('utf8');
    sseRes.on('data', (chunk: string) => sseChunks.push(chunk));
    await new Promise((r) => setTimeout(r, 30));

    const res = await postSend(baseUrl, { event: signEvent(JEFF, '! echo live-sse') }, mintCookie('jeff'));
    expect(res.status).toBe(200);
    await new Promise((r) => setTimeout(r, 30));
    sseReq.destroy();

    const full = sseChunks.join('');
    const idxCmd = full.indexOf('! echo live-sse');
    const idxOut = full.indexOf('ran:echo live-sse');
    expect(idxCmd).toBeGreaterThan(-1);
    expect(idxOut).toBeGreaterThan(idxCmd);
  });
});
