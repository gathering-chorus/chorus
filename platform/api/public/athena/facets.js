// #4093 — the ONE renderer for the domain's materialized facets (cards, code, tests, logs,
// alerts, decisions, deps, …). domain.html draws all 17 for a domain; service.html composes
// the ones a service needs (Jeff, 2026-09-03: the domains show TRUE state; a service page
// reads its hosting domain's facets and adds only what a service owns — interfaces,
// runs-as, depends-on, commitments, flows). A second copy of this table anywhere is the
// defect this file exists to prevent (negative proof in service-engineering-4093.test.ts).
// #4084's Logs fold (chorus:LogSource rows read from the graph, filtered on hasDomain) and
// the phone-safe scrolling table live here now, once, for both pages.
//
// renderFacetTables(el, fid, { only: ['Tests', ...], heading: t => label, src: 'text', domain: 'tests' })
//   fid     the materialized-view id (<name>-domain or bare name; resolveFacetId finds it)
//   only    optional subset of facet titles, rendered in the order given
//   domain  the bare domain name (defaults to fid without -domain); the graph folds filter on it
// The facet id is the bare domain name.
async function resolveFacetId(d) {
  return d;
}
async function renderFacetTables(el, fid, opts) {
  opts = opts || {};
  const dname = opts.domain || String(fid).replace(/-domain$/, '');
  // one page-wide model base (#4064/#4084): the page may define OWL; otherwise the same-origin /owl proxy
  // #5040 — both bases go through window.basePath (the one mount helper every page that loads
  // this file defines in its head), asked here at call time. The model base was taken from a
  // page constant captured before the page knew its mount, and the facet base was root-absolute
  // with no mount: under lightlifeurbangardens.com/chorus every fold asked the garden site
  // (Jeff's phone, 2026-11-25 08:02: "could not read … HTTP 404" down the page).
  const OWL = window.basePath('/owl');
  const DOM = window.basePath('/api/chorus/domain/');
  // #4353 — code, pages and endpoints are graph rows carrying hasDomain; read them
  // like the Logs fold.
  // hasDomain is one name or a list of them (115 of 6,329 code files name several)
  const onDomain = r => [].concat(r.hasDomain || (r.links && r.links.hasDomain) || []).some(v => tail(v) === dname);
  // #5040 — the door filters on hasDomain itself. The page read whole tables (20,000 code files,
  // 14 to 19 s) to keep 50 rows; a phone connection gave up ("could not read Code: no answer").
  // The client filter stays, so a door that ignored the filter could not widen what is shown.
  const forDomain = '?hasDomain=' + encodeURIComponent(dname) + '&limit=5000';
  // #5041 — listed in the order a reader needs: what the domain exposes, whether it is healthy,
  // then the work and the code. A page that draws them all (no `only`) draws them in this order.
  // The NAMES are fixed by the model's Domain shape and the folds counter; only the order moved.
  // #5042 — the domain's collections that serve an OpenAPI document, then each document
  async function apiContract() {
    const r = await fetch(OWL + '/');
    if (!r.ok) return { _failed: 'HTTP ' + r.status };
    const disc = await r.json();
    const mine = (disc.primitives || []).filter(p => p.openapi && String(p.collection || '').split('/')[2] === dname);
    // #5117 — a product's domain has no collection on the Chorus door: its API Contract is the
    // Endpoint rows the product crawl wrote from its own api/surfaces/<Class>.openapi.json, one
    // group per surface file, read from the graph like UI Pages and Code (never the door's list)
    if (!mine.length) {
      const e = await fetch(OWL + '/code/endpoints' + forDomain).then(x => x.ok ? x.json() : null).catch(() => null);
      const rows = ((e && (e.data || e.items)) || []).filter(onDomain);
      if (rows.length) {
        const byFile = {};
        for (const r of rows) {
          const doc = (byFile[r.filePath] = byFile[r.filePath] || { paths: {} });
          (doc.paths[r.routePath] = doc.paths[r.routePath] || {})[String(r.httpMethod || '').toLowerCase()] = {};
        }
        return { _api: Object.entries(byFile).map(([file, doc]) => ({ href: null, docHref: null, at: file, doc })) };
      }
    }
    const docs = await Promise.all(mine.map(p => fetch(OWL + p.openapi)
      .then(d => d.ok ? d.json() : { _failed: 'HTTP ' + d.status }).catch(e => ({ _failed: e && e.message || 'no answer' }))
      // #5042 (Jeff 16:26: "giving me a link to json is crap") — the link opens the document drawn as a
      // page (swagger-ui-express, read-only), not the raw document; its words say so (Wren 22:23: a
      // label that reads like a .json path looks like the link he called crap)
      .then(doc => ({ href: window.basePath('/athena/api-docs' + String(p.collection).replace(/^\/v1/, '') + '/'), docHref: OWL + p.openapi, at: 'Browse the ' + String(p.collection).split('/').pop() + ' API', doc }))));
    return { _api: docs };
  }
  const FACETS = [
    // #5042 — Jeff 11-25 10:31: "api contract must be link to generated open api doc". The fold is the
    // domain's OpenAPI documents (each collection's, as the model door's discovery names them): a link
    // to each, and the routes each describes. The code crawl's endpoints were chorus-api's old routes.
    { t: 'API Contract', u: OWL + '/', k: '_api', load: apiContract, cols: ['httpMethod', 'routePath'], src: 'OpenAPI · model door discovery' },
    { t: 'Dependencies', u: DOM + fid + '/dependencies', k: '_deps' },
    // #5056 — a decision is shown by the number the team cites (DEC-3749), not by its row id
    // (the `id` column is drawn with a card's "#"). An ADR or Approval row carries no number,
    // so its own name stands in. The kind reads as words: "BusinessDecision" is "business".
    { t: 'Decisions', u: DOM + fid + '/decisions', k: 'decisions', cols: ['number', 'title', 'kind', 'date'], one: ['number', 'date'],
      prep: r => ({ ...r, number: r.number || r.id, kind: String(r.type || '').replace(/Decision$/, '').toLowerCase() || String(r.type || '') }) },
    // #5041 — Jeff, 2026-11-25 10:59: "the ui interfaces fold must give clickable links". A route
    // is the page's own address, so it is a link to that page, through the mount.
    { t: 'UI Pages', u: OWL + '/code/pages' + forDomain, k: 'items', graph: true, filter: onDomain, cols: ['route', 'filePath', 'pageType'], src: 'chorus:Page · hasDomain = ' + dname,
      link: { route: v => v.charAt(0) === '/' ? window.basePath(v) : null } },
    { t: 'Alerts', u: DOM + fid + '/alerts', k: 'alerts', cols: ['name', 'file', 'source'] },   // #4285: rows from the alerts graph
    // #4084 — the FIRST fold read from the graph, not a v1 registry: chorus:LogSource rows (harvested hourly by
    // log-harvest.sh) carrying hasDomain from the authored UnitDomainMapping rows. Filtered client-side on the
    // domain edge; the query is shown in the fold so a zero is 'no rows for this domain', never a lookup miss.
    // #4085 AC9 — one log may sit on several domains (the diary's API on its five): onDomain reads every edge
    { t: 'Logs', u: OWL + '/logs/sources' + forDomain, k: 'items', graph: true, filter: onDomain,
      cols: ['launchdLabel', 'logStatus', 'lokiJob', 'lastWrittenAt', 'logPath'], src: 'chorus:LogSource · hasDomain = ' + dname },
    // #5021 — its own route: the board's domain:<name> cards as a list (the old read answered 25 v1 names only)
    // #5044 — a card number is a link to the card (Jeff, 2026-11-25 15:50: "cant link to cards
    // like clearing v2 does"); cardHref knows where Clearing v2 is from here. The link is HERE
    // only: Releases names the same cards, and one piece of data has one link on this page
    // (his rule of 10:40, held by the links suite). Releases shows the number as "#5033", unlinked.
    // #5117 — a product's domain also lists the product's cards that name none of its domains; the
    // row says so, so a bottles count is never read as bottles-only (Wren 12-11 20:55)
    { t: 'Cards', u: DOM + dname + '/cards', k: 'cards', cols: ['id', 'title', 'owner', 'status', 'priority'], link: { id: v => cardHref(v) },
      prep: r => r.productWide ? { ...r, title: 'product-wide · ' + r.title } : r },
    // #5044 — each row counts what the fold beside it lists; `dname`, like Cards: any domain's name is asked
    // (its step names are one short word each: one line; and the table is `fit`: it takes the fold's
    // width and the summary wraps inside it. Wider than the fold, the summary ran off the right
    // edge on one line: the cut Jeff photographed at 15:45, read again from this page at 19:47)
    { t: 'Pipeline', u: DOM + dname + '/pipeline', k: 'stages', cols: ['name', 'status', 'summary'], one: ['name'], fit: true },
    { t: 'Releases', u: DOM + fid + '/releases', k: 'releases', cols: ['timestamp', 'cardId', 'title', 'role'] },
    // #5056 — `health` is the state the crawl last saw for a unit ("running"), so a stopped unit is not read as running
    { t: 'Infrastructure', u: DOM + fid + '/infra', k: 'environments', cols: ['name', 'host', 'engine', 'health', 'port'] },
    { t: 'Tests', u: DOM + fid + '/tests', k: 'tests', cols: ['path', 'type'] },
    { t: 'Code', u: OWL + '/code/files' + forDomain, k: 'items', graph: true, filter: onDomain, cols: ['filePath', 'hasLanguage'], src: 'chorus:SourceFile · hasDomain = ' + dname },
  ];
  // #5041 — Jeff's phone, 2026-11-25: a card id drawn one character a line (#/5/0/2/1), a release
  // time broken over three lines, a path cut mid-word. The fold's wrap-anywhere rule did that to
  // every narrow column. These columns are one line each (class "one"; athena-flow.css decides
  // what that means, and the table scrolls inside its fold); prose columns still wrap. A route
  // and its method are addresses too: beside a one-line file path the UI Pages route wrapped
  // five letters a line (Borg Queen at 390px, 2026-11-25 12:34).
  const ONE_LINE = ['id', 'cardId', 'owner', 'role', 'status', 'priority', 'timestamp', 'filePath', 'path', 'file', 'logPath', 'route', 'routePath', 'httpMethod'];
  // how a column's value is shown: a card id with its #, a stored time in the viewer's own zone
  // (localTime gives '' for a value that is not a time: the stored text is shown then), a bare owner
  const SHOWN = { id: v => '#' + v, cardId: v => '#' + v, timestamp: v => localTime(v) || v, owner: v => ownerLocal(v), role: v => ownerLocal(v) };
  function tail(iri) { return String(iri || '').split('#').pop().replace(/^chorus:/, ''); }
  // #5045 — "consumed by" names services as well as domains (the read says which, in `kind`).
  // A service opens its own page and says it is a service; it was linked as a domain, and a
  // domain page for a service's name says "the model has no domain named …".
  function readerChip(x) {
    const id = String(x.id || x);
    // #5054 — a product reader links to its product page
    if (x.kind === 'product') return `<a class="chip" data-reader="product" href="product.html?p=${encodeURIComponent(id)}">${esc(x.label || id)} <span class="src">product</span></a>`;
    if (x.kind === 'service') return `<a class="chip" data-reader="service" href="service.html?s=${encodeURIComponent(id.replace(/^service-/, ''))}">${esc(x.label || id)} <span class="src">service</span></a>`;
    return `<a class="chip" data-reader="domain" href="domain.html?d=${encodeURIComponent(id.replace(/-domain$/, ''))}">${esc(x.label || id)}</a>`;
  }
  function unwrap(b, k, alt) {
    if (b && Array.isArray(b.data)) return b.data;   // #4084: an athena-make collection envelope carries its rows in `data`
    const dd = (b && b.data) || b || {};
    const v = dd[k] || (alt ? dd[alt] : null) || [];
    return Array.isArray(v) ? v : [];
  }
  // `link` (optional) maps a column to the address its value opens; no address, plain text
  // `one` (optional) names more columns of THIS fold that are one line each; `fit` (optional)
  // marks a table that is to fit its fold, not scroll
  function table(items, cols, link, one, fit) {
    const oneLine = c => ONE_LINE.includes(c) || (one || []).includes(c);
    const cell = (c, v) => {
      const text = esc(v && SHOWN[c] ? SHOWN[c](v) : v);
      const href = v && link && link[c] ? link[c](v) : null;
      return href ? `<a class="edge" href="${esc(href)}">${text}</a>` : text;
    };
    const head = cols.map(c => `<th>${esc(c)}</th>`).join('');
    const rows = items.slice(0, 40).map(it =>
      // #5034 — the whole value, always: a path was shortened to '…/name' with the rest in a hover
      // title, which a phone cannot read (and it mangled any text that merely began with a slash)
      `<tr>${cols.map(c => { const v = String(it[c] ?? ''); return `<td${oneLine(c) ? ' class="one"' : ''}>${cell(c, v)}</td>`; }).join('')}</tr>`).join('');
    const more = items.length > 40 ? `<p class="empty">…and ${items.length - 40} more</p>` : '';
    return `<div class="tbl"><table${fit ? ' class="fit"' : ''}><tr>${head}</tr>${rows}</table></div>${more}`;   // #4084: Jeff on his phone: the Logs table ran off the right edge; the fold scrolls its own table now
  }
  // #4285 — `except` lets a page mount some folds elsewhere (Actors/Scenarios by the Model, gaps in the Gaps fold)
  const CHOSEN = opts.only ? opts.only.map(t => FACETS.find(f => f.t === t)).filter(Boolean)
    : opts.except ? FACETS.filter(f => !opts.except.includes(f.t)) : FACETS;
  const bodies = await Promise.all(CHOSEN.map(f =>
    // #5021 — a read that fails is kept as a failure (status + message), never turned into an empty fold
    f.load ? f.load().catch(e => ({ _failed: 'no answer (' + (e && e.message || 'network') + ')' })) : fetch(f.u).then(async r => r.ok ? r.json() : { _failed: 'HTTP ' + r.status, _body: await r.json().catch(() => null) })
      .catch(e => ({ _failed: 'no answer (' + (e && e.message || 'network') + ')' }))));
  el.innerHTML = CHOSEN.map((f, i) => {
    const b = bodies[i];
    let inner, count;
    if (b && b._failed) {
      const why = b._body && ((b._body.data && b._body.data.error) || b._body.error);
      const heading = opts.heading ? opts.heading(f.t) : f.t;
      return `<details class="fold" open><summary>${esc(heading)} (?) <span class="src">could not read</span></summary><div class="body"><div class="bad">could not read ${esc(f.t)}: ${esc(b._failed)}${why ? ' &middot; ' + esc(why) : ''}</div></div></details>`;
    }
    if (f.k === '_api') {
      const docs = b._api || [];
      const rows = [];
      for (const d of docs) for (const [route, ops] of Object.entries((d.doc && d.doc.paths) || {}))
        for (const m of Object.keys(ops || {})) rows.push({ httpMethod: m.toUpperCase(), routePath: route });
      count = rows.length;
      const links = docs.map(d => `<div style="margin-bottom:6px"><span class="lbl">OpenAPI</span> ${d.href ? `<a class="edge" data-openapi="${esc(d.docHref)}" href="${esc(d.href)}">` : '<span class="chip">'}${esc(d.at)}${d.href ? '</a>' : '</span>'}${d.doc && d.doc._failed ? ` <span class="bad">could not read: ${esc(d.doc._failed)}</span>` : ''}</div>`).join('');
      inner = docs.length ? links + (count ? table(rows, f.cols) : '<div class="empty">the document names no routes</div>')
        : '<div class="empty">no OpenAPI document for this domain</div>';
    } else if (f.k === '_deps') {
      const dd = (b && b.data) || {};
      const dir = dd.direct || { consumes: [], consumedBy: [] };
      count = (dir.consumes || []).length + (dir.consumedBy || []).length;
      // #4293 — the CMDB half: which layer the domain sits in and which services it
      // hosts, shown even when it has no explicit dependency (a foundation domain
      // with none is still a fact worth reading).
      const layerLine = dd.layer
        ? `<div style="margin-bottom:6px"><span class="lbl">layer</span> <span class="chip">${esc(dd.layer.label || dd.layer.id)}</span></div>`
        : '<div style="margin-bottom:6px"><span class="lbl">layer</span> <span class="empty">none recorded</span></div>';
      const hostsLine = (dd.hosts || []).length
        ? `<div style="margin-bottom:6px"><span class="lbl">hosts</span> ${dd.hosts.map(x => `<span class="chip">${esc(x.label || x.id)}</span>`).join('')}</div>`
        : '';
      const failed = b && b._meta && b._meta.error ? `<div class="empty">could not read dependencies: ${esc(b._meta.message || 'store error')}</div>` : '';
      inner = layerLine + hostsLine + failed + (count
        ? `<div><span class="lbl">depends on</span> ${(dir.consumes || []).map(x => `<a class="chip" href="domain.html?d=${encodeURIComponent(String(x.id || x).replace(/-domain$/, ''))}">${esc(x.label || x.id || x)}</a>`).join('') || '<span class="empty">none</span>'}</div>
           <div style="margin-top:6px"><span class="lbl">consumed by</span> ${(dir.consumedBy || []).map(readerChip).join('') || '<span class="empty">none</span>'}</div>`
        : '<div class="empty">no dependencies recorded</div>');
    } else {
      const items = unwrap(b, f.k, f.alt);
      const kept = f.filter ? items.filter(f.filter) : items;
      const rows = f.prep ? kept.map(f.prep) : kept;   // #5056: a fold may shape a row for reading
      count = rows.length;
      // #4285 — a zero names the graph that was asked, so "0" can never mean
      // "the page asked the wrong graph" without saying so.
      const askedGraph = b && b._meta && b._meta.graph ? ` &middot; graph asked: <code>${esc(b._meta.graph)}</code>` : '';
      inner = count ? table(rows, f.cols, f.link, f.one, f.fit) : `<div class="empty">no ${f.t.toLowerCase()} for this domain${askedGraph}</div>`;
    }
    // #5021 — an empty fold shows the Domain row's written reason for it (chorus:foldNote "<Fold>: <why>")
    const note = !count && opts.notes && opts.notes[f.t];
    if (note) inner = `<p class="note"><strong>Why empty:</strong> ${esc(note)}</p>` + inner;
    const heading = opts.heading ? opts.heading(f.t) : f.t;
    // #4285 — the Tests fold lists FILES; the store counts CASES. Say both.
    const total = b && b.data && typeof b.data.total === 'number' ? b.data.total : null;
    const countTxt = f.k === 'tests' && total !== null && total !== count ? `${count} files &middot; ${total} cases` : String(count);
    const srcTxt = f.graph ? esc(f.src) + ' &middot; graph' : (opts.src ? opts.src : 'materialized &middot; live');
    return `<details class="fold"${count ? ' open' : ''}><summary>${esc(heading)} (${countTxt}) <span class="src">${srcTxt}</span></summary><div class="body">${inner}</div></details>`;
  }).join('');
}
