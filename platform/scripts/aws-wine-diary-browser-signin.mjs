#!/usr/bin/env node
// aws-wine-diary-browser-signin.mjs (#5123 R1) — is a real browser signed in to the diary, with
// bottles and a loaded label photo? Two halves:
//   signedInVerdict(facts)  PURE: decides from what the page showed. Tested with fixtures, no browser.
//   main()                  LIVE (the live arm, as jeffbridwell): drives headless Chromium through the
//                           sign-in at <base>, collects the facts, prints the verdict. The password is
//                           read from WD_MEMBER_PW (fetched from the box at run time), never printed.
// The facts the page gives: { url, signedIn, bottleCount, imagesTotal, imagesLoaded, errorText, msgText, nameTried, nameSaved }.

/** The verdict: green only when signed in, at least one bottle, and every label photo loaded. */
export function signedInVerdict(f) {
  const why = [];
  if (!f || typeof f !== 'object') return { ok: false, why: ['no page facts'] };
  if (f.errorText) why.push(`the page shows an error: ${String(f.errorText).slice(0, 120)}`);
  if (!f.signedIn) why.push('not signed in');
  if (!(f.bottleCount > 0)) why.push('no bottles on the page (a blank page)');
  // #5150 (Silas 12-31): imagesTotal/imagesLoaded are the photos ON SCREEN — the diary lazy-loads a row's
  // thumbnail only as it nears the viewport (main.ts nearScreen), so off-screen rows among 1000 are not meant to load.
  if (!(f.imagesTotal > 0)) why.push('no label photo on screen');
  else if (f.imagesLoaded !== f.imagesTotal) why.push(`${f.imagesTotal - f.imagesLoaded} of ${f.imagesTotal} on-screen label photos did not load`);
  // #5151 (Jeff 12-21 12:15 and 18:04): the banner must clear, and the person's name must save and read back
  if (f.msgText === 'Signing you in…') why.push('stuck on "Signing you in…"');
  // #5150 (Silas 12-31): a name is offered to SET only when none is set; an already-set name is success.
  if (!f.nameAlreadySet && !f.nameSaved) why.push(f.nameTried ? 'the name did not save and read back' : 'no way to save a name was offered');
  // #5153 AC1 (#5149 run 2 read "Wine Diary ⋯" with 0 bottles while the API had 9): a list that never
  // drew within the wait is its own red, named as a timeout, never read as an empty diary
  if (f.bottlesAppeared === false) why.push(`the bottles did not appear within ${f.readyWaitSecs || '?'} s (timed out waiting; the page was still loading or blank)`);
  return { ok: why.length === 0, why };
}

/** #5153 AC1 — wait until the diary has drawn at least one bottle, up to `ms`. Resolves
 *  { appeared, secs }; never throws and never returns early: a timeout is reported, not swallowed,
 *  so the facts are read only after the list is on screen or the wait has run out. */
export async function waitForBottles(page, ms = 60000) {
  const t0 = Date.now();
  let error = '';
  const appeared = await page.locator('[data-bottle], .bottle').first().waitFor({ state: 'visible', timeout: ms })
    .then(() => true, (e) => { if (!/Timeout/i.test(String(e))) error = String(e).slice(0, 160); return false; });
  return { appeared, secs: Math.round((Date.now() - t0) / 1000), limitSecs: Math.round(ms / 1000), error };
}

/** PURE (run 22, 12-19): signed in only with no password box, no sign-in title, and no Sign in or
 *  Log in control still offered. Run 22 read "no password box" alone as signed in on the diary's own
 *  sign-in screen; this is the predicate the fixtures reach. */
export function signedInFromPage(p) {
  if (!p || typeof p !== 'object') return false;
  if (p.hasPassword) return false;
  if (/sign in|log in/i.test(p.title || '')) return false;
  return !(p.controls || []).some((t) => /^\s*(sign in|log in)\s*$/i.test(String(t)));
}

async function main() {
  const base = process.argv[2];
  const member = process.env.WD_MEMBER || 'aws-probe';
  const pw = process.env.WD_MEMBER_PW;
  if (!base || !pw) { console.error('usage: WD_MEMBER_PW=… aws-wine-diary-browser-signin.mjs <base-url>'); process.exitCode = 2; return; }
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
    // #5123 run 29: 'networkidle' never came (timed out 60 s) — wait for the document, then the steps below wait for the page's own elements
    // #5143 run 4: the first navigation got no answer in 60 s while curl from the same box answered in
    // 0.1 s (run 5's measure). One retry on a timeout; a second timeout is still a failure.
    await page.goto(base, { waitUntil: 'domcontentloaded', timeout: 60000 })
      .catch((e) => { if (!/Timeout/.test(String(e))) throw e; return page.goto(base, { waitUntil: 'domcontentloaded', timeout: 60000 }); });
    // run 22 (12-19): the diary opens on its own "Sign in" button; the identity provider's form comes
    // only after it is pressed. Press it first, or the check never signs in at all.
    const start = page.getByRole('button', { name: /^sign in$/i });
    // run 29: network idle may never come; a short bounded wait, never a failure on its own
    const settle = () => page.waitForLoadState('networkidle', { timeout: 15000 }).catch(() => {});
    if (await start.count()) await Promise.all([settle(), start.first().click()]);
    await settle();
    // the sign-in form at the identity provider (Solid community server): email + password
    // run 24 (12-19): the login form is drawn by script after the page loads, so a count() taken at once
    // saw no form and the login was skipped (no login attempt was ever recorded). Wait for it to appear.
    const form = await page.locator('input[type=password]').first().waitFor({ timeout: 20000 }).then(() => true, () => false);
    if (!form) diag.login = 'no login form appeared within 20 s';
    if (form) {
      await page.fill('input[name=email], input[type=email]', process.env.WD_MEMBER_EMAIL || `${member}@wine-diary.test`).catch(() => {});
      await page.fill('input[type=password]', pw);
      // run 23 (12-19): the login form posts by script and moves on later, so "network idle" came before
      // the move and the check read the login page. Wait for the page to leave the form (or say why not).
      await page.locator('button[type=submit]').first().click();
      const left = await page.waitForURL((u) => !/\/login\/password\//.test(String(u)), { timeout: 20000 }).then(() => true, () => false);
      if (!left) diag.login = (await page.locator('#error, .error, [role=alert]').allTextContents().catch(() => [])).join(' ').trim().slice(0, 200) || 'stayed on the login form, no error shown';
      const consent = page.locator('button:has-text("Authorize"), button:has-text("Yes")');
      if (await consent.first().waitFor({ timeout: 10000 }).then(() => true, () => false)) await consent.first().click();
    }
    // #5153 AC1: signed in or not by the form above, the facts are read only once the list has drawn,
    // or the wait has run out and says so (the old 20 s wait swallowed its timeout and read an empty list)
    // a sign-in already known to have failed gets no 60 s wait: the facts below say why
    const ready = diag.login ? { appeared: false, secs: 0, limitSecs: 0, error: 'sign-in failed' }
      : await waitForBottles(page, Number(process.env.WD_READY_WAIT_MS) || 60000);
    if (!ready.appeared) diag.ready = ready.error ? `the bottle wait stopped: ${ready.error}` : `no bottle drawn after ${ready.limitSecs} s`;
    // #5123 run 28 (measured: all 12 thumbnails 200 in ~0.7 s, all JPEG; the browser still saw 5 of 9
    // blank): the page asks for a row's thumbnail only as it scrolls near the screen (wine-diary
    // main.ts nearScreen, #5111 AC15). Scroll through the list like a person, then read the facts.
    for (let i = 0; i < 40; i++) {
      const done = await page.evaluate(() => { window.scrollBy(0, window.innerHeight); return window.innerHeight + window.scrollY >= document.body.scrollHeight - 2; });
      await page.waitForTimeout(400);
      if (done) break;
    }
    await page.waitForTimeout(2000);
    const facts = await page.evaluate(() => {
      // #5150 (Silas 12-31): only the label photos ON SCREEN; off-screen rows (of 1000) lazy-load as they near the viewport.
      const onScreen = (el) => { const r = el.getBoundingClientRect(); return r.bottom > 0 && r.top < (window.innerHeight || document.documentElement.clientHeight); };
      const imgs = [...document.querySelectorAll('img')].filter((i) => i.closest('[data-bottle], .bottle, li') && onScreen(i));
      return {
        url: location.href,
        // run 22: no password box was read as signed in while the page still offered "Sign in"
        hasPassword: !!document.querySelector('input[type=password]'),
        title: document.title,
        // only controls a person can see: a hidden Sign in link in the signed-in page is not an offer
        controls: [...document.querySelectorAll('button, a')].filter((b) => b.getClientRects().length > 0 && getComputedStyle(b).visibility !== 'hidden')
          .map((b) => (b.textContent || '').trim()).slice(0, 50),
        bottleCount: document.querySelectorAll('[data-bottle], .bottle').length,
        imagesTotal: imgs.length,
        imagesLoaded: imgs.filter((i) => i.complete && i.naturalWidth > 0).length,
        errorText: document.querySelector('.error, [role=alert]')?.textContent?.trim() || '',
        pageText: (document.body?.innerText || '').replace(/\s+/g, ' ').trim().slice(0, 300),
      };
    });
    // #5151: what a person sees in the message line, then save a name the way a person does and read it back
    facts.msgText = await page.locator('#msg').textContent().then((t) => (t || '').trim(), () => '');
    facts.nameTried = false; facts.nameSaved = false;
    // #5150 (Silas 12-31): read the name the member already has (the page's own "who am I"); an already-set
    // name is success, and the set-a-name form is expected only when none is set.
    const existingName = await page.evaluate(async (b) => {
      const tok = sessionStorage.getItem('wd.token'); if (!tok) return '';
      const r = await fetch(new URL('wine-diary-access/members', b), { headers: { Authorization: 'Bearer ' + tok } });
      const d = await r.json().catch(() => ({})); return (((d.me || {}).label) || '').trim();
    }, base).catch(() => '');
    facts.nameAlreadySet = !!existingName;
    const nameForm = page.locator('#name-form');
    if (!facts.nameAlreadySet && await nameForm.count()) try {
      const name = `Probe ${Date.now() % 100000}`;
      facts.nameTried = true;
      await nameForm.locator('input[name=label]').fill(name);
      await nameForm.locator('button[type=submit]').click();
      await page.waitForTimeout(3000);
      await page.reload({ waitUntil: 'domcontentloaded' });
      await page.waitForTimeout(5000);
      // read it back from the diary itself, with the page's own sign-in, through the same call the page
      // makes for "who am I" (/members → me.label). Run 3 (12-21): the profile label read empty after a reload.
      const back = await page.evaluate(async (base) => {
        const tok = sessionStorage.getItem('wd.token');
        if (!tok) return { err: 'no sign-in kept after the reload' };
        const r = await fetch(new URL('wine-diary-access/members', base), { headers: { Authorization: 'Bearer ' + tok } });
        const d = await r.json().catch(() => ({}));
        return { status: r.status, label: (d.me || {}).label || '' };
      }, base).catch((e) => ({ err: String(e).slice(0, 120) }));
      // and what a person SEES (Silas 19:39): tap the profile, read the sheet's heading
      await page.locator('#profile').click().catch(() => {});
      const seen = await page.locator('#profile-name').textContent({ timeout: 10000 }).then((t) => (t || '').trim(), () => '');
      facts.nameSeen = seen;
      facts.nameSaved = back.label === name && seen === name;
      if (!facts.nameSaved) diag.name = JSON.stringify({ ...back, seen }).slice(0, 200);
    } catch (e) { facts.nameSaved = false; diag.name = `the name steps failed: ${String(e).slice(0, 160)}`; }
    facts.signedIn = signedInFromPage(facts);
    facts.bottlesAppeared = ready.appeared; facts.readyWaitSecs = ready.limitSecs;
    delete facts.controls;
    const v = signedInVerdict(facts);
    const out = JSON.stringify({ ...v, facts: { ...facts, url: facts.url.split('?')[0] }, diag });
    console.log(out);
    // #5143: the live arm shows only stderr of a failed step, so a red verdict said nothing about why
    if (!v.ok) console.error(`browser-signin: not ok: ${out}`);
    // exitCode, not exit(): exit() can end the process before a piped stderr is written (run 6)
    process.exitCode = v.ok ? 0 : 1;
  } finally { await browser.close(); }
}

if (import.meta.url === `file://${process.argv[1]}`) main().catch((e) => { console.error(`browser-signin: ${e.message || e}`); process.exitCode = 2; });
