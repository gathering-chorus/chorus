// @test-type: e2e:ui — playwright: the principles page at phone width has no unfinished fold
// @domain: principles
/**
 * #5056 AC5 — Jeff, 2026-11-30 10:23, looking at the principles page on his phone: "gaps +
 * dependencies + … principles design doc + linking decisions to graph". Four folds were unfinished:
 * nobody shown as reading principles, Loom's design doc in place of its own, 0 decisions, 0
 * infrastructure; and the version tile read "version not reported".
 *
 * The rows that fill those folds are written at the land (platform/scripts/land-5056-rows, after the
 * model deploy), so before the land no copy of the store holds them. This suite therefore answers
 * the page's five reads of those rows with what the land leaves, built from the same files the land
 * writes from (the plan file, the row script's document row, the model edge), and then reads the
 * page as drawn, from this tree's page code. Everything else on the page is read live.
 * The NEGATIVE cases answer the same reads as they stand today and show the suite's own detector
 * calling the page unfinished.
 *
 * Page code this suite opens and reads, named so a change to any of it runs this suite:
 *   platform/api/public/athena/domain.html (version tile, design doc, conformance re-read),
 *   platform/api/public/athena/facets.js (Decisions, Dependencies, Infrastructure folds).
 *
 * RUN: ATHENA_URL=http://localhost:3340 npx playwright test proving/flows/principles-page-whole.spec.cjs
 */
const { test, expect } = require('@playwright/test');
const fs = require('fs');
const path = require('path');
const { BASE, PHONE, openDomainPage, rewriteLive, letRoutesGo } = require('./lib/athena-page-5034.cjs');

test.afterEach(letRoutesGo);

const ROOT = path.join(__dirname, '..', '..');
const PLAN = JSON.parse(fs.readFileSync(path.join(ROOT, 'designing/domains/decisions/decisions-5056.json'), 'utf8'));
const DOC = { name: 'domain-design-principles', label: 'domain-design-principles', docTitle: 'Principles — Domain Design',
  docHref: '/designing/docs/principles-domain-design.html', docState: 'current', hasDomain: 'principles', ownedBy: 'principal-wren' };
const at = (re) => (url) => url.origin === new URL(BASE).origin && re.test(url.pathname);
const json = (body) => (route) => route.fulfill({ status: 200, contentType: 'application/json', body: JSON.stringify(body) });

/** Answer the page's reads of the rows this card's land writes: `landed` as the land leaves them, or as they stand today. */
async function serveRows(page, landed) {
  // the Decisions fold's read, in the handler's own answer shape (domain-facets.ts fetchDomainDecisions)
  const decisions = !landed ? [] : PLAN.map((r) => ({ id: `business-decision-${r.name}`, title: r.label, date: r.decidedOn, status: r.status, type: 'BusinessDecision', number: r.decisionNumber }));
  await page.route(at(/\/api\/chorus\/domain\/principles\/decisions$/), json({ _meta: { count: decisions.length }, data: { domain: 'principles', decisions } }));
  // Infrastructure: the unit the services crawl found running the principles API (fetchDomainInfra)
  const environments = !landed ? [] : [{ name: 'com.chorus.principles-api', port: null, health: 'running', host: 'Library', engine: 'launchd', dependsOn: [] }];
  await page.route(at(/\/api\/chorus\/domain\/principles\/infra$/), json({ _meta: { count: environments.length }, data: { domain: 'principles', environments } }));
  // Dependencies: the live answer, with roles as a reader once the model edge is deployed
  await page.route(at(/\/api\/chorus\/domain\/principles\/dependencies$/), rewriteLive((body) => {
    const dir = (body.data && body.data.direct) || {};
    const readers = (dir.consumedBy || []).filter((x) => String(x.id || x) !== 'roles');
    dir.consumedBy = landed ? [...readers, { id: 'roles', label: 'roles', kind: 'domain' }] : readers;
  }));
  // the principles Domain row: its own design doc, and no hand-written fold notes
  const row = (r) => { if (r && r.name === 'principles') { if (landed) { r.hasDesignDoc = `document-${DOC.name}`; delete r.foldNote; } else { r.hasDesignDoc = 'document-loom-subproduct-design'; delete r.foldNote; } } return r; };
  await page.route(at(/\/owl\/domains$/), rewriteLive((body) => { body.data = (body.data || []).map(row); }));
  await page.route(at(/\/owl\/domains\/principles$/), rewriteLive((body) => { if (body.data) { delete body.data.foldNote; delete body.data.hasDesignDoc; } }));
  await page.route(at(/\/owl\/knowledge\/documents$/), rewriteLive((body) => {
    body.data = (body.data || []).filter((d) => d.name !== DOC.name);
    if (landed) body.data.push(DOC);
  }));
}

/** Run in the page: every fold as drawn, { title, count, text, hasNote }. */
function folds() {
  const clean = (n) => (n?.textContent || '').replace(/\s+/g, ' ').trim();
  return [...document.querySelectorAll('#main details.fold')].map((f) => {
    const summary = clean(f.querySelector('summary'));
    const m = /^([A-Za-z ]+?)\s*\(([^)]*)\)/.exec(summary);
    return { title: (m ? m[1] : summary.split(/\s{2,}| chorus:| rdfs:| \(/)[0]).trim(), count: m ? m[2] : null, text: clean(f.querySelector('.body')),
      hasNote: !!f.querySelector('.body .note'), unread: /could not read|cannot reach|cannot measure/i.test(clean(f)) };
  });
}

/** The folds a reader would call unfinished: unread, or empty with no stated reason. */
function unfinished(drawn) {
  return drawn.filter((f) => f.unread
    || ((f.count === '0' || /^no [a-z ]+ for this domain|^none$/i.test(f.text) || f.text === '') && !f.hasNote)
    || /consumed by none/i.test(f.text))
    .map((f) => `${f.title}${f.count === null ? '' : ` (${f.count})`}: ${f.text.slice(0, 80) || 'empty'}`);
}

const tile = (page) => page.evaluate(() => {
  const t = document.querySelector('#main .stats .stat[data-api]');
  return t ? { state: t.getAttribute('data-api'), value: t.querySelector('.v').textContent.trim() } : null;
});

test.describe('#5056 AC5 the principles page has no unfinished fold at phone width', () => {
  test.setTimeout(240_000);

  test('with the rows the land leaves, every fold opens, none is empty without a reason, and it fits the phone', async ({ page }) => {
    await serveRows(page, true);
    const { errors } = await openDomainPage(page, { domain: 'principles' });
    const drawn = await page.evaluate(folds);
    expect(drawn.length, 'the page drew no folds').toBeGreaterThan(10);
    expect(unfinished(drawn), `unfinished folds:\n${unfinished(drawn).join('\n')}`).toEqual([]);
    expect(errors, 'the page raised script errors').toEqual([]);
    expect(await page.evaluate(() => document.documentElement.scrollWidth), 'the page is wider than the phone').toBeLessThanOrEqual(PHONE.width);
  });

  test('AC3: the Decisions fold lists the 11 decisions by the number the team cites, oldest first as answered', async ({ page }) => {
    await serveRows(page, true);
    await openDomainPage(page, { domain: 'principles' });
    const d = (await page.evaluate(folds)).find((f) => f.title === 'Decisions');
    expect(d.count).toBe(String(PLAN.length));
    for (const r of PLAN) expect(d.text, `${r.decisionNumber} is not shown`).toContain(r.decisionNumber);
    expect(d.text).toContain('Only the 14 permaculture principles remain');
    expect(d.text, 'a decision is shown by its number, not as a card id').not.toContain('#business-decision');
    expect(d.text).toContain('business');
  });

  test('AC1 and AC2: roles is shown as a reader, and the design doc is principles\' own', async ({ page }) => {
    await serveRows(page, true);
    await openDomainPage(page, { domain: 'principles' });
    const reader = page.locator('#facets-deps a.chip[data-reader="domain"]', { hasText: 'roles' });
    await expect(reader).toHaveAttribute('href', 'domain.html?d=roles');
    const dd = page.locator('#main details.fold[data-dd]');
    await expect(dd).toHaveAttribute('data-dd', 'own');
    await expect(dd.locator('a.edge')).toHaveText('Principles — Domain Design');
    await expect(dd).not.toContainText('Loom');
    // the document it names is in this tree and opens
    expect(fs.existsSync(path.join(ROOT, DOC.docHref))).toBe(true);
  });

  test('AC4: Infrastructure says where the principles API runs, and the tile shows the version the API states', async ({ page }) => {
    await serveRows(page, true);
    await openDomainPage(page, { domain: 'principles' });
    const infra = (await page.evaluate(folds)).find((f) => f.title === 'Infrastructure');
    expect(infra.count).toBe('1');
    expect(infra.text).toContain('com.chorus.principles-api');
    expect(infra.text).toContain('Library');
    // the truth is asked of the API directly, never through the page's lookup
    const r = await page.request.get(`${BASE}/owl/v1/principles/principles?limit=1`);
    expect(r.ok(), `the principles API: HTTP ${r.status()}`).toBe(true);
    const stated = (await r.json()).productVersion;
    expect(stated, 'the principles API states no productVersion: this case has nothing to hold the page to').toBeTruthy();
    expect(await tile(page)).toEqual({ state: 'live', value: String(stated).slice(0, 8) });
  });

  test('NEGATIVE: with the rows as they stand today the same detector calls the page unfinished, naming each fold', async ({ page }) => {
    await serveRows(page, false);
    await openDomainPage(page, { domain: 'principles' });
    const bad = unfinished(await page.evaluate(folds)).join('\n');
    expect(bad).toMatch(/^Decisions \(0\)/m);
    expect(bad).toMatch(/^Infrastructure \(0\)/m);
    expect(bad).toMatch(/^Dependencies.*consumed by none/im);
    // and the design doc offered is Loom's (the row's link today), not one of principles' own
    const dd = page.locator('#main details.fold[data-dd]');
    await expect(dd).toContainText('Loom');
    await expect(dd).not.toContainText('Principles — Domain Design');
  });

  test('NEGATIVE AC4: an API that states no version reads "version not reported", never a version', async ({ page }) => {
    await serveRows(page, true);
    await page.route(at(/\/owl(\/v1)?\/principles\/principles$/), rewriteLive((body) => { delete body.productVersion; }));
    await openDomainPage(page, { domain: 'principles' });
    expect(await tile(page)).toEqual({ state: 'unreported', value: 'version not reported' });
  });

  test('NEGATIVE AC4: a conformance reading past ten minutes is labelled old with the time it was measured, never shown as current', async ({ page }) => {
    await serveRows(page, true);
    const measuredAt = new Date(Date.now() - 3 * 3600 * 1000).toISOString();
    await openDomainPage(page, { domain: 'principles' });
    // registered after the page opened so it is the one that answers; then the fold is read again
    await page.route((url) => /\/api\/chorus\/policies\/counts$/.test(url.pathname), json({ domain: 'principles', measuredAt, stale: true, checking: false,
      policies: [{ name: 'p-one', label: 'one', verdict: 'pass', count: 0, baseline: 0, scope: 'global' }] }));
    await page.evaluate(() => renderConformance('principles'));
    const when = page.locator('#conf-slot [data-conf]');
    await expect(when).toHaveAttribute('data-conf', 'stale');
    await expect(when).toHaveAttribute('data-measured', measuredAt);
    await expect(when).toContainText('old');
    await expect(page.locator('#conf-slot summary')).toContainText(', old');
  });
});
