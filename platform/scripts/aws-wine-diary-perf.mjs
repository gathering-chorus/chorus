#!/usr/bin/env node
// aws-wine-diary-perf.mjs (#5154 AC2) — is the Wine Diary fast on a phone at 2,000 bottles? Two halves:
//   p95(ms), speedVerdict(m)  PURE: decide from measured times. Tested with fixtures, no browser.
//   main()                    LIVE (on the AWS box, in the live arm, after the speed-check bottles are
//                             added): signs in as a person does, then on a throttled phone profile times
//                             LOADS reloads of the list (until the first bottle is drawn) and LOADS
//                             openings of a bottle (tap a row until its page shows), and prints the verdict.
// The password is read from WD_MEMBER_PW (read on the box at run time), never printed.

// The stated budget (Jeff 12-22 15:30 "AWS mirrors Library"; the 2,000 live on the box only): on a
// mid-range phone over a slow 4G link, the list draws within 6 s and a bottle opens within 2 s, at p95.
// shownAtLeast: the diary's list asks for at most 1,000 bottles (wine-diary web/src/search.ts
// searchPath, limit=1000), so with 2,000 stored it draws 1,000: measured and reported as listCap, a
// finding for the diary, never hidden. Fewer than that drawn is red.
export const LIMITS = { listP95Ms: 6000, bottleP95Ms: 2000, loads: 20, bottles: 2000, shownAtLeast: 1000 };
// a mid-range phone on slow 4G: 1.6 Mb/s down, 750 kb/s up, 150 ms round trip, CPU 4x slower
export const PHONE = { latency: 150, downloadThroughput: (1.6 * 1024 * 1024) / 8, uploadThroughput: (750 * 1024) / 8, cpuRate: 4 };

/** PURE: the 95th percentile by nearest rank (the value at or under which 95% of the loads fall). */
export function p95(ms) {
  const a = (ms || []).filter((x) => Number.isFinite(x)).sort((x, y) => x - y);
  if (a.length === 0) return NaN;
  return a[Math.ceil(0.95 * a.length) - 1];
}

/** PURE: green only when every load was measured, the page held the 2,000 bottles, and both p95s are
 *  under budget. A missing measure is red with its own reason, never read as fast. */
export function speedVerdict(m, limits = LIMITS) {
  const why = [];
  if (!m || typeof m !== 'object') return { ok: false, why: ['no measures'] };
  if (!m.signedIn) why.push('not signed in, so nothing was timed');
  if (!(m.bottlesShown >= limits.shownAtLeast)) why.push(`the list drew ${m.bottlesShown ?? 0} bottles, under ${limits.shownAtLeast}: the speed was not measured at scale`);
  const list = m.listMs || [], bottle = m.bottleMs || [];
  if (list.length < limits.loads) why.push(`only ${list.length} of ${limits.loads} list loads were timed`);
  if (bottle.length < limits.loads) why.push(`only ${bottle.length} of ${limits.loads} bottle openings were timed`);
  const lp = p95(list), bp = p95(bottle);
  if (Number.isFinite(lp) && lp > limits.listP95Ms) why.push(`the list took ${lp} ms at p95, over ${limits.listP95Ms} ms`);
  if (Number.isFinite(bp) && bp > limits.bottleP95Ms) why.push(`a bottle took ${bp} ms to open at p95, over ${limits.bottleP95Ms} ms`);
  // the finding, said every time: how many of the stored bottles the list could show
  const listCap = m.bottlesShown < (m.bottlesStored ?? limits.bottles) ? `the list shows ${m.bottlesShown} of ${m.bottlesStored ?? limits.bottles} stored bottles` : '';
  return { ok: why.length === 0, why, listP95Ms: lp, bottleP95Ms: bp, listCap };
}

async function main() {
  const base = process.argv[2];
  const pw = process.env.WD_MEMBER_PW;
  if (!base || !pw) { console.error('usage: WD_MEMBER_PW=… aws-wine-diary-perf.mjs <base-url>'); process.exitCode = 2; return; }
  const { signIn, waitForBottles } = await import(process.env.WD_SIGNIN_MODULE || './signin.mjs');
  const { chromium } = await import(process.env.WD_PLAYWRIGHT || 'playwright-core');
  const browser = await chromium.launch();
  const m = { signedIn: false, bottlesShown: 0, listMs: [], bottleMs: [] };
  const diag = {};
  try {
    const page = await browser.newPage({ viewport: { width: 390, height: 844 } });
    await signIn(page, base, process.env.WD_MEMBER_EMAIL || 'diary-test@wine-diary.test', pw, diag);
    const first = await waitForBottles(page, 60000);
    m.signedIn = !diag.login && first.appeared;
    if (m.signedIn) {
      // throttle only after sign-in: the budget is the diary's, not the sign-in server's
      const cdp = await page.context().newCDPSession(page);
      await cdp.send('Network.enable');
      await cdp.send('Network.emulateNetworkConditions', { offline: false, latency: PHONE.latency, downloadThroughput: PHONE.downloadThroughput, uploadThroughput: PHONE.uploadThroughput });
      await cdp.send('Emulation.setCPUThrottlingRate', { rate: PHONE.cpuRate });
      for (let i = 0; i < LIMITS.loads; i++) {
        const t0 = Date.now();
        await page.reload({ waitUntil: 'commit' });
        const r = await waitForBottles(page, 30000);
        if (r.appeared) m.listMs.push(Date.now() - t0); else diag.list = r.error || `no bottle drawn within 30 s on load ${i + 1}`;
      }
      m.bottlesShown = await page.locator('[data-bottle]').count();
      for (let i = 0; i < LIMITS.loads; i++) {
        const row = page.locator('[data-bottle]').nth(i * 7 % Math.max(1, Math.min(m.bottlesShown, 140)));
        const t0 = Date.now();
        const opened = await row.click({ timeout: 10000 }).then(() => page.locator('button.back').first().waitFor({ state: 'visible', timeout: 10000 })).then(() => true, (e) => { diag.bottle = String(e).slice(0, 160); return false; });
        if (opened) m.bottleMs.push(Date.now() - t0);
        await page.locator('button.back').first().click({ timeout: 10000 }).catch(() => {});
        await waitForBottles(page, 30000);
      }
    }
  } catch (e) { diag.error = String(e).slice(0, 200); } finally { await browser.close(); }
  const v = speedVerdict(m);
  const out = JSON.stringify({ ...v, measured: { signedIn: m.signedIn, bottlesShown: m.bottlesShown, listMs: m.listMs, bottleMs: m.bottleMs }, diag });
  console.log(out);
  if (!v.ok) console.error(`perf: not ok: ${out}`);
  process.exitCode = v.ok ? 0 : 1;
}

if (import.meta.url === `file://${process.argv[1]}`) main().catch((e) => { console.error(`perf: ${e.message || e}`); process.exitCode = 2; });
