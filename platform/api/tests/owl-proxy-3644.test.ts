// @test-type: integration:api — the page cases run domain.html's real script in a vm against the proxy; no browser
// @domain: domains — picked by its owner, Kade, from the crawler's candidates (#4538)
/**
 * #3644 — same-origin /owl proxy: the Athena page family reaches athena-make
 * through chorus-api instead of hardcoding hostname:3360 (which broke every
 * off-LAN origin, live specimen: the share tunnel).
 * Hermetic: OWL_UPSTREAM points at a stub server in this test — no live :3360.
 */
// @test-type: api
import { createServer, Server } from 'http';
import type { AddressInfo } from 'net';
import app from '../src/server';
import { readFileSync } from 'fs';
import { join } from 'path';
import vm from 'vm';

let stub: Server;
// #5055 — what the stub door does: answer properly, or answer Discovery for everything
let door: 'good' | 'unread' = 'good';
const DISCOVERY = { apiVersion: 'v1', service: 'athena-make', kind: 'Discovery', count: 1, primitives: [{ kind: 'Domain', collection: '/v1/domains/domains' }] };

beforeAll(async () => {
  stub = createServer((req, res) => {
    if (req.method !== 'GET') {
      res.writeHead(500);
      return res.end('stub: write verb reached upstream — proxy must never forward these');
    }
    const json = (code: number, body: unknown) => { res.writeHead(code, { 'Content-Type': 'application/json' }); res.end(JSON.stringify(body)); };
    // #5055 — 'unread' is the door of 2026-11-29: every read answered 200 with its Discovery index
    if (door === 'unread' && req.url !== '/' && req.url !== '/v1') return json(200, DISCOVERY);
    if (req.url === '/' || req.url === '/v1') return json(200, DISCOVERY);
    if (req.url === '/products') return json(200, { data: [{ name: 'werk', hasDomain: ['alerts'] }] });
    if (req.url === '/domains') return json(200, { kind: 'Domain', data: [{ name: 'alerts' }] });
    if (req.url === '/domains/alerts') return json(200, { kind: 'Domain', data: { name: 'alerts', label: 'alerts' } });
    if (req.url?.startsWith('/domains/')) return json(404, { kind: 'Domain', data: { status: 404, detail: 'no such domain' } });
    res.writeHead(404, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ error: 'not found' }));
  });
  await new Promise<void>((r) => stub.listen(0, '127.0.0.1', () => r()));
  // the proxy reads OWL_UPSTREAM per-request, so setting it post-import is honored
  process.env.OWL_UPSTREAM = `http://127.0.0.1:${(stub.address() as AddressInfo).port}`;
});

afterAll(async () => {
  delete process.env.OWL_UPSTREAM;
  await new Promise<void>((r) => stub.close(() => r()));
});

async function hit(srv: Server, path: string, method = 'GET') {
  await new Promise<void>((r) => (srv.listening ? r() : srv.once('listening', () => r())));
  const port = (srv.address() as AddressInfo).port;
  const res = await fetch(`http://127.0.0.1:${port}${path}`, { method });
  return { status: res.status, body: await res.text() };
}

const close = (srv: Server) => new Promise<void>((r) => srv.close(() => r()));

describe('#3644 — /owl same-origin proxy', () => {
  test('GET /owl/products proxies the model API', async () => {
    const srv = app.listen(0, '127.0.0.1');
    try {
      const r = await hit(srv, '/owl/products');
      expect(r.status).toBe(200);
      expect(JSON.parse(r.body).data[0].name).toBe('werk');
    } finally {
      await close(srv);
    }
  });

  test('upstream 404 passes through honestly', async () => {
    const srv = app.listen(0, '127.0.0.1');
    try {
      const r = await hit(srv, '/owl/no-such-collection');
      expect(r.status).toBe(404);
    } finally {
      await close(srv);
    }
  });

  test('write verbs are 405 at the proxy — never reach athena-make', async () => {
    const srv = app.listen(0, '127.0.0.1');
    try {
      for (const method of ['POST', 'PUT', 'DELETE', 'PATCH']) {
        const r = await hit(srv, '/owl/products', method);
        expect(r.status).toBe(405);
      }
    } finally {
      await close(srv);
    }
  });
});

/**
 * #5055 AC5 — the /owl proxy answers 502 naming the model door when the upstream
 * answers a collection path with its Discovery index, and the domain page then says it
 * could not read the model, never "no domain named". A domain truly absent from a good
 * list still says "no domain named". On 2026-11-29 the alerts page told Jeff "The model
 * has no domain named alerts — that is the graph's answer, not a fetch failure".
 *
 * NEGATIVE PROOF (#3734): with the proxy's Discovery check removed, the first case gets
 * 200 + Discovery and goes red.
 */
describe('#5055 — a Discovery answer to a collection path is unread', () => {
  afterEach(() => { door = 'good'; });

  test('the proxy answers 502 naming the model door; the discovery root still answers 200', async () => {
    door = 'unread';
    const srv = app.listen(0, '127.0.0.1');
    try {
      for (const p of ['/owl/domains', '/owl/domains/alerts', '/owl/v1/identity/principals/wren']) {
        const r = await hit(srv, p);
        expect(r.status).toBe(502);
        expect(JSON.parse(r.body)).toEqual({ error: 'unread', message: expect.stringContaining('the model door (athena-make)') });
      }
      const root = await hit(srv, '/owl/');
      expect(root.status).toBe(200);
      expect(JSON.parse(root.body).kind).toBe('Discovery');
    } finally {
      await close(srv);
    }
  });

  /** Runs the domain page's real main script (and athena-flow.js) against this proxy. */
  async function domainPage(srv: Server, d: string): Promise<string> {
    await new Promise<void>((r) => (srv.listening ? r() : srv.once('listening', () => r())));
    const base = `http://127.0.0.1:${(srv.address() as AddressInfo).port}`;
    const html = readFileSync(join(__dirname, '..', 'public', 'athena', 'domain.html'), 'utf-8');
    const start = html.indexOf('<script>\n(async function () {');
    const main = html.slice(start + '<script>'.length, html.indexOf('})();', start) + '})();'.length);
    const flow = readFileSync(join(__dirname, '..', 'public', 'athena', 'athena-flow.js'), 'utf-8');
    const els: Record<string, { innerHTML: string }> = {};
    const document = { getElementById: (id: string) => (els[id] ??= { innerHTML: id === 'main' ? 'loading' : '' }), addEventListener: () => {}, querySelector: () => null, querySelectorAll: () => [], title: '' };
    const window = { basePath: (p: string) => base + p, addEventListener: () => {} };
    const ctx = vm.createContext({ window, document, location: { search: `?d=${d}` }, URLSearchParams, fetch, console, setTimeout });
    vm.runInContext(flow, ctx);
    vm.runInContext(main, ctx);
    for (let i = 0; i < 100 && els.main.innerHTML === 'loading'; i++) await new Promise((r) => setTimeout(r, 20));
    return els.main.innerHTML;
  }

  test('the domain page says it could not read the model, never "no domain named"', async () => {
    door = 'unread';
    const srv = app.listen(0, '127.0.0.1');
    try {
      const page = await domainPage(srv, 'alerts');
      expect(page).toContain('could not read the model');
      expect(page).not.toContain('no domain named');
    } finally {
      await close(srv);
    }
  });

  test('a domain truly absent from a good list still says "no domain named"', async () => {
    const srv = app.listen(0, '127.0.0.1');
    try {
      const page = await domainPage(srv, 'ghost');
      expect(page).toContain('The model has no domain named "ghost"');
    } finally {
      await close(srv);
    }
  });
});
