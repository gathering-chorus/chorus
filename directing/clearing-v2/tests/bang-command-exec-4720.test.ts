// @test-type: unit — AC1 (#4720): Jeff's leading ! or @<role> ! command runs in Clearing v2 and shows output under his line; no live services.
// @domain: messages
// @card: #4720
// @owner: abby-normal
import http from 'http';
import { formatBangOutput, parseBangCommand, runShellCommand } from '../src/bang-command';
import { JEFF, mintCookie, postSend, signEvent, startTestClearing } from './helpers/bang-4720-harness';

const clearingApp = require('../public/app.js');

describe('#4720 AC1: Jeff ! command execution and room output', () => {
  const roles = ['jeff', 'wren', 'silas', 'kade', 'abby-normal', 'borg-queen'];

  test('parses leading ! and @<role> ! commands', () => {
    expect(parseBangCommand('! echo hello', roles)).toEqual({ role: 'jeff', command: 'echo hello' });
    expect(parseBangCommand('  !sh /tmp/jeff-next.sh', roles)).toEqual({ role: 'jeff', command: 'sh /tmp/jeff-next.sh' });
    expect(parseBangCommand('@wren ! git status', roles)).toEqual({ role: 'wren', command: 'git status' });
    expect(parseBangCommand('@Abby-Normal ! pwd', roles)).toEqual({ role: 'abby-normal', command: 'pwd' });
  });

  test('executes a real shell command and captures stdout, stderr, exit code, timeout, and output cap', async () => {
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
  });

  test('formatBangOutput includes command, exit code, and output block', () => {
    const out = formatBangOutput('echo hi', { stdout: 'hi\n', stderr: '', exitCode: 0, timedOut: false });
    expect(out).toContain('$ echo hi');
    expect(out).toContain('exit 0');
    expect(out).toContain('hi');
  });

  test('Jeff sends ! <command> and output shows in room directly under his line, not forwarded to Pulse', async () => {
    const h = await startTestClearing();
    try {
      const ev = signEvent(JEFF, '! echo hello-4720');
      const res = await postSend(h.baseUrl, { event: ev }, mintCookie('jeff'));
      expect(res.status).toBe(200);
      expect(res.json.ok).toBe(true);
      expect(h.executed).toEqual([{ command: 'echo hello-4720', role: 'jeff' }]);

      const msgs = h.appHandle.router.getRecent(10, 'team');
      expect(msgs.length).toBe(2);
      expect(msgs[0].from).toBe('jeff');
      expect(msgs[0].text).toBe('! echo hello-4720');
      expect(msgs[1].from).toBe('shell');
      expect(msgs[1].text).toContain('ran:echo hello-4720');
      expect(msgs[1].text).toContain('exit 0');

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
