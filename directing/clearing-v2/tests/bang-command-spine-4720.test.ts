// @test-type: unit — AC4 (#4720): each ! command run emits a spine event with who, role, command, and exit code; refused runs emit nothing; no live services.
// @domain: messages
// @card: #4720
// @owner: abby-normal
import { buildSpineArgs } from '../src/bang-command';
import { ABBY, JEFF, mintCookie, postSend, signEvent, startTestClearing } from './helpers/bang-4720-harness';

describe('#4720 AC4: spine audit event per ! command run', () => {
  test('buildSpineArgs formats clearing.command.ran with who, role, redacted command, and exit_code', () => {
    expect(buildSpineArgs({ who: 'jeff', role: 'wren', command: 'echo ok AKIAIOSFODNN7EXAMPLE', exitCode: 0 })).toEqual([
      'clearing.command.ran',
      'jeff',
      'who=jeff',
      'role=wren',
      'command=echo ok [REDACTED_AWS_KEY]',
      'exit_code=0',
    ]);
  });

  test('emits spine event with who, role, command, and non-zero exit code on @<role> ! run', async () => {
    const h = await startTestClearing({
      execResult: () => ({ stdout: '', stderr: 'boom\n', exitCode: 2, timedOut: false }),
    });
    try {
      const res = await postSend(h.baseUrl, { event: signEvent(JEFF, '@wren ! sh /tmp/jeff-next.sh') }, mintCookie('jeff'));
      expect(res.status).toBe(200);
      expect(h.spineEvents).toEqual([{
        who: 'jeff',
        role: 'wren',
        command: 'sh /tmp/jeff-next.sh',
        exitCode: 2,
      }]);
      const msgs = h.appHandle.router.getRecent(10, 'team');
      expect(msgs[1].text).toContain('boom');
      expect(msgs[1].text).toContain('exit 2');
    } finally {
      await h.close();
    }
  });

  test('NEGATIVE PROOF: refused ! command emits no clearing.command.ran spine event', async () => {
    const h = await startTestClearing();
    try {
      const refused = await postSend(h.baseUrl, { event: signEvent(ABBY, '@wren ! whoami') }, mintCookie('abby-normal'));
      expect(refused.status).toBe(403);
      expect(h.spineEvents).toEqual([]);
    } finally {
      await h.close();
    }
  });
});
