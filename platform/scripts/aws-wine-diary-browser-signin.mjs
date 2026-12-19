#!/usr/bin/env node
// aws-wine-diary-browser-signin.mjs (#5123 R1) — is a real browser signed in to the diary, with
// bottles and a loaded label photo? Two halves:
//   signedInVerdict(facts)  PURE: decides from what the page showed. Tested with fixtures, no browser.
//   main()                  LIVE (the live arm, as jeffbridwell): drives headless Chromium through the
//                           sign-in at <base>, collects the facts, prints the verdict. The password is
//                           read from WD_MEMBER_PW (fetched from the box at run time), never printed.
// The facts the page gives: { url, signedIn, bottleCount, imagesTotal, imagesLoaded, errorText }.

/** The verdict: green only when signed in, at least one bottle, and every label photo loaded. */
export function signedInVerdict(f) {
  const why = [];
  if (!f || typeof f !== 'object') return { ok: false, why: ['no page facts'] };
  if (f.errorText) why.push(`the page shows an error: ${String(f.errorText).slice(0, 120)}`);
  if (!f.signedIn) why.push('not signed in');
  if (!(f.bottleCount > 0)) why.push('no bottles on the page (a blank page)');
  if (!(f.imagesTotal > 0)) why.push('no label photo on the page');
  else if (f.imagesLoaded !== f.imagesTotal) why.push(`${f.imagesTotal - f.imagesLoaded} of ${f.imagesTotal} label photos did not load`);
  return { ok: why.length === 0, why };
}

async function main() {
  const base = process.argv[2];
  const member = process.env.WD_MEMBER || 'aws-probe';
  const pw = process.env.WD_MEMBER_PW;
  if (!base || !pw) { console.error('usage: WD_MEMBER_PW=… aws-wine-diary-browser-signin.mjs <base-url>'); process.exit(2); }
  const { chromium } = await import(process.env.WD_PLAYWRIGHT || 'playwright-core');
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage();
    // run 21 (12-19): signed in, 0 bottles, no error text, so the page is blank for a reason the facts
    // did not show. Record what the browser saw: console errors, failed requests (path + status, never
    // a query string or a header), and the visible text, so one run names the cause.
    const diag = { console: [], failed: [] };
    page.on('console', (m) => { if (m.type() === 'error' && diag.console.length < 10) diag.console.push(m.text().replace(/\?[^\s"']*/g, '?…').slice(0, 200)); });
    page.on('requestfailed', (r) => { if (diag.failed.length < 10) diag.failed.push(`${r.method()} ${new URL(r.url()).pathname} ${r.failure()?.errorText || 'failed'}`); });
    page.on('response', (r) => { if (r.status() >= 400 && diag.failed.length < 10) diag.failed.push(`${r.request().method()} ${new URL(r.url()).pathname} ${r.status()}`); });
    await page.goto(base, { waitUntil: 'networkidle', timeout: 60000 });
    // run 22 (12-19): the diary opens on its own "Sign in" button; the identity provider's form comes
    // only after it is pressed. Press it first, or the check never signs in at all.
    const start = page.getByRole('button', { name: /^sign in$/i });
    if (await start.count()) await Promise.all([page.waitForLoadState('networkidle'), start.first().click()]);
    await page.waitForLoadState('networkidle');
    // the sign-in form at the identity provider (Solid community server): email + password
    if (await page.locator('input[type=password]').count()) {
      await page.fill('input[name=email], input[type=email]', `${member}@wine-diary.test`).catch(() => {});
      await page.fill('input[type=password]', pw);
      await Promise.all([page.waitForLoadState('networkidle'), page.locator('button[type=submit]').first().click()]);
      const consent = page.locator('button:has-text("Authorize"), button:has-text("Yes")');
      if (await consent.count()) await Promise.all([page.waitForLoadState('networkidle'), consent.first().click()]);
    }
    await page.waitForTimeout(3000);
    const facts = await page.evaluate(() => {
      const imgs = [...document.querySelectorAll('img')].filter((i) => i.closest('[data-bottle], .bottle, li'));
      return {
        url: location.href,
        // run 22: no password box was read as signed in while the page still offered "Sign in"
        signedIn: !document.querySelector('input[type=password]') && !/sign in/i.test(document.title)
          && ![...document.querySelectorAll('button, a')].some((b) => /^\s*sign in\s*$/i.test(b.textContent || '')),
        bottleCount: document.querySelectorAll('[data-bottle], .bottle').length,
        imagesTotal: imgs.length,
        imagesLoaded: imgs.filter((i) => i.complete && i.naturalWidth > 0).length,
        errorText: document.querySelector('.error, [role=alert]')?.textContent?.trim() || '',
        pageText: (document.body?.innerText || '').replace(/\s+/g, ' ').trim().slice(0, 300),
      };
    });
    const v = signedInVerdict(facts);
    console.log(JSON.stringify({ ...v, facts: { ...facts, url: facts.url.split('?')[0] }, diag }));
    process.exit(v.ok ? 0 : 1);
  } finally { await browser.close(); }
}

if (import.meta.url === `file://${process.argv[1]}`) main().catch((e) => { console.error(`browser-signin: ${e.message || e}`); process.exit(2); });
