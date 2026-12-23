// @test-type: unit — AC3 (#4720): lines without a leading ! (including mid-line !) are delivered as normal messages unchanged and run nothing; no live services.
// @domain: messages
// @card: #4720
// @owner: abby-normal
import { parseBangCommand } from '../src/bang-command';
import { JEFF, mintCookie, postSend, signEvent, startTestClearing } from './helpers/bang-4720-harness';

describe('#4720 AC3: non-leading ! lines remain normal messages', () => {
  const roles = ['jeff', 'wren', 'silas', 'kade', 'abby-normal', 'borg-queen'];

  test('NEGATIVE PROOF: mid-line !, bare !, emphatic !without-space, or unknown @role never parses as a command', () => {
    expect(parseBangCommand('hello ! echo nope', roles)).toBeNull();
    expect(parseBangCommand('@wren please check ! echo nope', roles)).toBeNull();
    expect(parseBangCommand('great! thanks', roles)).toBeNull();
    expect(parseBangCommand('!!!', roles)).toBeNull();
    expect(parseBangCommand('!important note', roles)).toBeNull();
    expect(parseBangCommand('!', roles)).toBeNull();
    expect(parseBangCommand('!   ', roles)).toBeNull();
    expect(parseBangCommand('@wren !   ', roles)).toBeNull();
    expect(parseBangCommand('@ghost ! echo nope', roles)).toBeNull();
    expect(parseBangCommand('@jeff ! echo nope', roles)).toBeNull();
  });

  test('NEGATIVE PROOF: normal message and mid-line ! deliver to Pulse unchanged and run nothing', async () => {
    const h = await startTestClearing();
    try {
      const r1 = await postSend(h.baseUrl, { event: signEvent(JEFF, '@wren hello there') }, mintCookie('jeff'));
      expect(r1.status).toBe(200);

      const r2 = await postSend(h.baseUrl, { event: signEvent(JEFF, '@wren check this ! echo nope') }, mintCookie('jeff'));
      expect(r2.status).toBe(200);

      await new Promise((r) => setTimeout(r, 40));
      expect(h.executed).toEqual([]);
      expect(h.spineEvents).toEqual([]);
      expect(h.pulse.received).toEqual([
        { to: 'wren', content: '@wren hello there' },
        { to: 'wren', content: '@wren check this ! echo nope' },
      ]);
    } finally {
      await h.close();
    }
  });
});
