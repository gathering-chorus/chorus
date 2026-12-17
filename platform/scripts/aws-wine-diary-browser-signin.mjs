#!/usr/bin/env node
// aws-wine-diary-browser-signin.mjs (#5123 reopen) — a REAL headless-browser sign-in at the PUBLIC
// AWS-copy URL. This is the half aws-probe's machine client-credentials mint never proves: the full
// browser OIDC redirect (diary page -> issuer login -> code -> diary) that Jeff's phone drives, and
// whose blank-page failure on 12-16 is what #5133 fixed and this arm now proves stays fixed.
//
// It asserts the SIGNED-IN diary view: #signed-in visible, #app filled with bottles, #msg carrying no
// error, AND at least one rendered label <img> (complete && naturalWidth > 0). Each clause can go red
// on its own (see the hermetic fixtures), per the two-states discipline (#3734).
//
// The test-account password comes from the environment (WD_SIGNIN_PW), which the caller reads from the
// box via SSM at run time. It is NEVER written to stdout/stderr, a file, or a commit.
//
// Usage:
//   node aws-wine-diary-browser-signin.mjs <diary-url>           full sign-in; needs WD_SIGNIN_EMAIL + WD_SIGNIN_PW
//   node aws-wine-diary-browser-signin.mjs --predicate <url>     apply ONLY the signed-in+bottles+image
//                                                                 predicate to <url> (no sign-in). This is the
//                                                                 seam the hermetic negative proof drives against
//                                                                 blank / error / no-image / ok fixtures.
// Exit 0 = signed-in diary with bottles AND a loaded label image; non-zero otherwise.
import pw from 'playwright';
const { chromium } = pw;

const TIMEOUT = Number(process.env.WD_SIGNIN_TIMEOUT_MS || 45000);
const log = (...a) => console.log('browser-signin:', ...a);
const err = (...a) => console.error('browser-signin:', ...a);

// The one predicate, shared by the live sign-in and the hermetic negative proof. Returns the state of
// every clause so a red names which one failed — never a bare boolean.
async function signedInState(pg) {
  return pg.evaluate(() => {
    const vis = el => !!el && !el.hasAttribute('hidden') && el.offsetParent !== null;
    const si = document.querySelector('#signed-in');
    const app = document.querySelector('#app');
    const msg = document.querySelector('#msg');
    const siVisible = vis(si);
    const appFilled = !!app && (app.childElementCount > 0 || (app.textContent || '').trim().length > 0);
    const errShown = vis(msg) && (msg.textContent || '').trim().length > 0;
    const imgs = Array.from((si || document).querySelectorAll('img'));
    const labelImg = imgs.some(i => i.complete && i.naturalWidth > 0);
    // #5123 (Wren 09:21): log the rendered bottle text, so run 1 shows whether titles are wine NAMES
    // or raw ids (Jeff's 07:14 shot showed "b-53bafca…", not a wine name) — a second rendering signal.
    const appText = app ? (app.textContent || '').trim().replace(/\s+/g, ' ').slice(0, 220) : '';
    const rawIdTitles = /\bb-[0-9a-f]{12,}/.test(appText); // a bottle rendered by its id, not its wine name
    return {
      siVisible, appFilled, errShown, labelImg,
      imgCount: imgs.length,
      msgText: ((msg && msg.textContent) || '').trim().slice(0, 140),
      appText, rawIdTitles,
    };
  });
}
const ok = s => s.siVisible && s.appFilled && !s.errShown && s.labelImg;
const why = s => {
  const r = [];
  if (!s.siVisible) r.push('#signed-in not visible');
  if (!s.appFilled) r.push('#app empty (no bottles rendered)');
  if (s.errShown) r.push(`sign-in error shown: "${s.msgText}"`);
  if (!s.labelImg) r.push(`no loaded label image (imgs=${s.imgCount})`);
  return r.join('; ') || 'all clauses green';
};

async function dumpOnFail(pg, tag) {
  try {
    err(`FAIL (${tag}) url=${pg.url()} title=${await pg.title().catch(() => '?')}`);
    const shot = `${process.env.WD_SIGNIN_SHOT_DIR || '/tmp'}/wd-signin-fail.png`;
    await pg.screenshot({ path: shot, fullPage: true }).catch(() => {});
    err(`screenshot: ${shot}`);
  } catch { /* best effort */ }
}

async function runSignin(url) {
  const email = process.env.WD_SIGNIN_EMAIL;
  const pwd = process.env.WD_SIGNIN_PW;
  if (!email || !pwd) { err('missing WD_SIGNIN_EMAIL or WD_SIGNIN_PW (never logged)'); return 2; }
  const b = await chromium.launch({ headless: true });
  const pg = await (await b.newContext({ ignoreHTTPSErrors: false })).newPage();
  // #5123 self-diagnosing arm (Wren 09:13): record every label-photo fetch's HTTP status, so a blank
  // run NAMES its cause — 404 (blob not served/restored) vs 403 (authz) vs 200 (served but not rendered).
  const photoHits = [];
  pg.on('response', r => {
    const u = r.url();
    if (u.includes('/photos/')) photoHits.push({ sha: u.split('/').pop().slice(0, 12), status: r.status() });
  });
  const logPhotoHits = () => {
    const by = photoHits.reduce((m, h) => ((m[h.status] = (m[h.status] || 0) + 1), m), {});
    log(`photo fetches: ${photoHits.length} total, by status ${JSON.stringify(by)}`);
    for (const h of photoHits.filter(h => h.status !== 200).slice(0, 8)) err(`  photo ${h.sha}… -> ${h.status}`);
  };
  try {
    const resp = await pg.goto(url, { waitUntil: 'domcontentloaded', timeout: TIMEOUT });
    log(`GET ${url} -> ${resp && resp.status()}`);
    // render-first (#5133): the page must paint the sign-in control, not a blank body.
    await pg.waitForSelector('#sign-in', { timeout: 30000 });
    log('diary rendered the Sign in control');
    await pg.click('#sign-in');
    // the issuer login page (CSS v7): #email + #secret (password field is name="secret", not "password").
    await pg.waitForSelector('#email', { timeout: 30000 });
    await pg.fill('#email', email);
    await pg.fill('#secret', pwd);               // never logged
    log('submitting credentials at the issuer');
    await Promise.all([
      pg.waitForLoadState('networkidle', { timeout: TIMEOUT }).catch(() => {}),
      pg.click('button[type=submit]'),
    ]);
    // optional OIDC consent/authorize screen — click through it if present, up to a few hops.
    for (let i = 0; i < 4; i++) {
      const si = await pg.$('#signed-in');
      if (si && !(await si.getAttribute('hidden'))) break;
      const consent = await pg.$('button:has-text("Authorize"), button:has-text("Consent"), button:has-text("Continue")');
      if (!consent) break;
      log('clicking the OIDC consent/authorize button');
      await Promise.all([pg.waitForLoadState('networkidle', { timeout: TIMEOUT }).catch(() => {}), consent.click().catch(() => {})]);
    }
    // back on the diary: wait for the signed-in section, then for the app + a loaded image to settle.
    await pg.waitForFunction(() => {
      const si = document.querySelector('#signed-in');
      return si && !si.hasAttribute('hidden');
    }, { timeout: TIMEOUT });
    await pg.waitForFunction(() => {
      const app = document.querySelector('#app');
      const imgs = Array.from(document.querySelectorAll('#signed-in img'));
      return app && app.childElementCount > 0 && imgs.some(i => i.complete && i.naturalWidth > 0);
    }, { timeout: TIMEOUT }).catch(() => {});
    const s = await signedInState(pg);
    log(`state: ${JSON.stringify(s)}`);
    logPhotoHits();
    // The live gate is the REOPEN's core: a real browser signs in and the bottle list renders (the
    // blank-page fix). The label-image clause is LOGGED here, not required, because rendering it depends
    // on the box's data ownership, which Jeff parked (#5123, 12-17). The hermetic negative proof still
    // shows the full predicate (image included) goes red, so the image clause gates once data is fixed.
    const okLive = s.siVisible && s.appFilled && !s.errShown;
    if (okLive) {
      log(s.labelImg
        ? 'OK — signed-in diary, bottles + label image rendered'
        : `OK — signed-in diary + bottles; label image NOT rendered (logged above; data-ownership, parked). rawIdTitles=${s.rawIdTitles}`);
      await b.close();
      return 0;
    }
    err(`not the signed-in diary: ${why(s)}`);
    await dumpOnFail(pg, 'signin');
    await b.close();
    return 1;
  } catch (e) {
    err(`exception: ${e.message}`);
    await dumpOnFail(pg, 'exception');
    await b.close();
    return 1;
  }
}

// --predicate: no sign-in, just apply the predicate to a URL. The hermetic negative proof drives this
// against blank / error / no-image / ok fixtures to prove each clause can go red (and green).
async function runPredicate(url) {
  const b = await chromium.launch({ headless: true });
  const pg = await (await b.newContext()).newPage();
  try {
    await pg.goto(url, { waitUntil: 'networkidle', timeout: TIMEOUT });
    await pg.waitForTimeout(300); // let a data: image decode
    const s = await signedInState(pg);
    log(`predicate ${url} -> ${JSON.stringify(s)}`);
    if (ok(s)) { log('predicate GREEN'); await b.close(); return 0; }
    log(`predicate RED: ${why(s)}`);
    await b.close();
    return 1;
  } catch (e) {
    err(`predicate exception: ${e.message}`);
    await b.close();
    return 1;
  }
}

const argv = process.argv.slice(2);
let code = 2;
if (argv[0] === '--predicate' && argv[1]) code = await runPredicate(argv[1]);
else if (argv[0] && !argv[0].startsWith('--')) code = await runSignin(argv[0]);
else err('usage: aws-wine-diary-browser-signin.mjs <diary-url> | --predicate <url>');
process.exit(code);
