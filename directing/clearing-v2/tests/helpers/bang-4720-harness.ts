// @domain: messages
// Shared test harness for #4720 bang-command per-AC suites.
import crypto from 'crypto';
import http from 'http';
import { AddressInfo } from 'net';
import { schnorr } from '@noble/curves/secp256k1';
import { bytesToHex, hexToBytes } from '@noble/hashes/utils';
import { createApp } from '../../src/server';
import { buildEventId, serializeEvent } from '../../src/identity';
import { SHARE_COOKIE_NAME } from '../../src/share-session';
import { NostrEvent } from '../../src/types';
import { BangExecResult, BangSpineEvent } from '../../src/bang-command';

export const COOKIE_KEY = crypto.randomBytes(32);
export const NOW_SEC = 1_800_000_000;
export const NOW_MS = NOW_SEC * 1000;

function b64url(b: Buffer): string {
  return b.toString('base64').replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

export function mintWebIdCookie(webid: string, exp = NOW_SEC + 3600): string {
  const payload = b64url(Buffer.from(JSON.stringify({ webid, exp, sid: 'sid-custom' })));
  const mac = b64url(crypto.createHmac('sha256', COOKIE_KEY).update(payload).digest());
  return `${SHARE_COOKIE_NAME}=${payload}.${mac}`;
}

export function mintCookie(role: string, exp = NOW_SEC + 3600): string {
  return mintWebIdCookie(`https://id.lightlifeurbangardens.com/${role}/profile/card#me`, exp);
}

export function makeKeypair(seed: number) {
  const sk = new Uint8Array(32).fill(seed);
  const pk = bytesToHex(schnorr.getPublicKey(sk));
  return { sk, pk };
}

export const JEFF = makeKeypair(11);
export const WREN = makeKeypair(22);
export const ABBY = makeKeypair(33);
export const SILAS = makeKeypair(44);

export function signEvent(
  kp: { sk: Uint8Array; pk: string },
  content: string,
  room = 'team',
  createdAt = NOW_SEC,
): NostrEvent {
  const tags = [['room', room]];
  const id = buildEventId(serializeEvent(kp.pk, createdAt, 1, tags, content));
  const sig = bytesToHex(schnorr.sign(hexToBytes(id), kp.sk));
  return { id, pubkey: kp.pk, created_at: createdAt, kind: 1, tags, content, sig };
}

export async function startStubPulse() {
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
    close: () => new Promise<void>((r) => { srv.closeAllConnections(); srv.close(() => r()); }),
  };
}

export async function postSend(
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

export async function startTestClearing(options?: {
  readOnly?: boolean;
  bangSeenFile?: string;
  execResult?: (command: string, role: string) => BangExecResult;
}) {
  const pulse = await startStubPulse();
  const executed: Array<{ command: string; role: string }> = [];
  const spineEvents: BangSpineEvent[] = [];
  const knownKeys = new Map<string, string>([
    [JEFF.pk, 'jeff'],
    [WREN.pk, 'wren'],
    [ABBY.pk, 'abby-normal'],
    [SILAS.pk, 'silas'],
  ]);
  const appHandle = createApp({
    pulseUrl: pulse.url,
    relayUrl: '',
    relaySigner: null,
    knownKeys,
    cookieKey: COOKIE_KEY,
    now: () => NOW_MS,
    readOnly: options?.readOnly ?? false,
    bangSeenFile: options?.bangSeenFile,
    runBangCommand: async (cmd, opts) => {
      executed.push({ command: cmd, role: opts.role });
      if (options?.execResult) return options.execResult(cmd, opts.role);
      return { stdout: `ran:${cmd}\n`, stderr: '', exitCode: 0, timedOut: false };
    },
    emitBangSpine: (ev) => { spineEvents.push(ev); },
  });
  const server = await new Promise<http.Server>((resolve) => {
    const s = appHandle.app.listen(0, '127.0.0.1', () => resolve(s));
  });
  const baseUrl = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  const close = async () => {
    appHandle.stopKeys();
    await new Promise<void>((r) => { server.closeAllConnections(); server.close(() => r()); });
    await pulse.close();
  };
  return { baseUrl, pulse, executed, spineEvents, appHandle, close };
}
