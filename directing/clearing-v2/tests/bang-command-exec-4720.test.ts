// @test-type: unit — AC1 (#4720): Jeff's leading ! or @<role> ! command runs in Clearing v2 and shows output under his line; no live services.
// @domain: messages
// @card: #4720
// @owner: abby-normal
import http from 'http';
import { decodeUtf8Safe, formatBangOutput, parseBangCommand, runShellCommand } from '../src/bang-command';
import { toClearingMessage } from '../src/converters';
import { JEFF, NOW_SEC, mintCookie, postSend, signEvent, startTestClearing } from './helpers/bang-4720-harness';

const clearingApp = require('../public/app.js');

describe('#4720 AC1: Jeff ! command execution and room output', () => {
  const roles = ['jeff', 'wren', 'silas', 'kade', 'abby-normal', 'borg-queen'];

  test('parses leading ! <cmd> and @<role> ! <cmd>', () => {
    expect(parseBangCommand('! echo hello', roles)).toEqual({ role: 'jeff', command: 'echo hello' });
    expect(parseBangCommand('  ! sh /tmp/jeff-next.sh', roles)).toEqual({ role: 'jeff', command: 'sh /tmp/jeff-next.sh' });
    expect(parseBangCommand('@wren ! git status', roles)).toEqual({ role: 'wren', command: 'git status' });
    expect(parseBangCommand('@Abby-Normal ! pwd', roles)).toEqual({ role: 'abby-normal', command: 'pwd' });
  });

  test('executes real shell commands with stdout, stderr, exit code, timeout, UTF-8-safe cap, and daemon drain', async () => {
    const ok = await runShellCommand('echo bang-ok-4720', { timeoutMs: 5000 });
    expect(ok.exitCode).toBe(0);
    expect(ok.timedOut).toBe(false);
    expect(ok.stdout.trim()).toBe('bang-ok-4720');

    const fail = await runShellCommand('echo err-4720 >&2; exit 7', { timeoutMs: 5000 });
    expect(fail.exitCode).toBe(7);
    expect(fail.stderr.trim()).toBe('err-4720');

    const slow = await runShellCommand('sleep 5', { timeoutMs: 150 });
    expect(slow.timedOut).toBe(true);
    expect(slow.exitCode).not.toBe(0);

    const capped = await runShellCommand('printf "0123456789abcdef0123456789abcdef0123456789"', {
      timeoutMs: 5000,
      maxOutputBytes: 16,
    });
    expect(capped.stdout).toContain('0123456789abcdef');
    expect(capped.stdout).toContain('(output truncated)');

    // UTF-8 safety: cutting mid-sequence on a 4-byte emoji drops the partial trailing bytes cleanly
    const partial = Buffer.from('ok🎉', 'utf8').subarray(0, 4);
    expect(decodeUtf8Safe(partial)).toBe('ok');

    // Background child holding stdout open settles promptly after parent exits
    const bg = await runShellCommand('(sleep 3 &) ; echo bg-done', { timeoutMs: 2000 });
    expect(bg.timedOut).toBe(false);
    expect(bg.exitCode).toBe(0);
    expect(bg.stdout).toContain('bg-done');
  });

  test('formatBangOutput uses a non-colliding fence, redacts secrets, and toClearingMessage keeps shell type=system', () => {
    const out = formatBangOutput('echo hi', {
      stdout: '```inner```\nAKIAIOSFODNN7EXAMPLE\n',
      stderr: '',
      exitCode: 0,
      timedOut: false,
    });
    expect(out).toContain('````\n```inner```');
    expect(out).toContain('[REDACTED_AWS_KEY]');
    expect(out).not.toContain('AKIAIOSFODNN7EXAMPLE');

    const rebuilt = toClearingMessage(signEvent(JEFF, out), 'shell', true, 'bridge');
    expect(rebuilt.type).toBe('system');
  });

  test('Jeff sends ! <command> (including repeated identical output); both outputs appear in room under his lines, not sent to Pulse', async () => {
    const h = await startTestClearing();
    try {
      const r1 = await postSend(h.baseUrl, { event: signEvent(JEFF, '! echo hello-4720', 'team', NOW_SEC) }, mintCookie('jeff'));
      expect(r1.status).toBe(200);
      expect(r1.json.ok).toBe(true);

      const r2 = await postSend(h.baseUrl, { event: signEvent(JEFF, '! echo hello-4720', 'team', NOW_SEC + 1) }, mintCookie('jeff'));
      expect(r2.status).toBe(200);
      expect(h.executed).toHaveLength(2);

      const msgs = h.appHandle.router.getRecent(10, 'team');
      const shellMsgs = msgs.filter((m) => m.from === 'shell');
      expect(shellMsgs).toHaveLength(2);
      expect(shellMsgs[0].text).toContain('ran:echo hello-4720');
      expect(shellMsgs[1].text).toContain('ran:echo hello-4720');

      await new Promise((r) => setTimeout(r, 30));
      expect(h.pulse.received).toEqual([]);
    } finally {
      await h.close();
    }
  });

  test('SSE stream broadcasts Jeff line followed live by shell output', async () => {
    const h = await startTestClearing();
    try {
      const sseChunks: string[] = [];
      const sseReq = http.get(`${h.baseUrl}/api/events`, { headers: { Cookie: mintCookie('jeff') } });
      const sseRes = await new Promise<http.IncomingMessage>((resolve) => sseReq.on('response', resolve));
      sseRes.setEncoding('utf8');
      sseRes.on('data', (chunk: string) => sseChunks.push(chunk));
      await new Promise((r) => setTimeout(r, 30));

      const res = await postSend(h.baseUrl, { event: signEvent(JEFF, '! echo live-sse') }, mintCookie('jeff'));
      expect(res.status).toBe(200);
      await new Promise((r) => setTimeout(r, 30));
      sseReq.destroy();

      const full = sseChunks.join('');
      const idxCmd = full.indexOf('! echo live-sse');
      const idxOut = full.indexOf('ran:echo live-sse');
      expect(idxCmd).toBeGreaterThan(-1);
      expect(idxOut).toBeGreaterThan(idxCmd);
    } finally {
      await h.close();
    }
  });

  test('shell output remains visible under active role tile filter', () => {
    clearingApp.setRoleFilter('wren');
    expect(clearingApp.isMessageVisibleWithFilters('shell', '$ echo hi (exit 0)\nhi')).toBe(true);
    clearingApp.setRoleFilter(null);
  });
});
