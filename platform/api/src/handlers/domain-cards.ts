/**
 * #5021 — GET /api/chorus/domain/:name/cards: the Cards fold on /athena/domain.html. The board's
 * cards carrying the `domain:<name>` label, open first, then by number, newest first. Any domain
 * name is asked of the board itself, never of a list kept here: the fold read
 * /api/chorus/domain/:name, which answers only the 25 names of the v1 registry (principles got a
 * 404) and carries its cards as an object the fold could not read (every domain showed none).
 *
 * #5117 — a product's domain (one a non-Chorus Product lists in hasDomain) also takes the
 * product's cards that name none of its domains: labelled chunk:<product> or repo:<product>, they
 * are the product's work with no one domain (a card has one domain label: domain:chorus). Each is
 * marked productWide, and the page says so (Wren 12-11 20:55: a bottles count is never read as
 * bottles-only). A card tagged with one of the product's domains shows only on that domain's page
 * (Silas 20:55). Chorus's own domains are unchanged: they pass no product.
 */
// @domain: cards

import { isDomainName } from './util';

export interface BoardCard {
  id: string;
  title: string;
  status: string;
  owner: string;
  priority: string;
  tags: string;
}

/** The non-Chorus product a domain belongs to: its name and every domain it lists. */
export interface DomainProduct {
  name: string;
  domains: string[];
}

const CLOSED = new Set(['Done', "Won't Do"]);

export function fetchDomainCards(
  getCards: () => BoardCard[],
  name: string,
  product: DomainProduct | null = null,
): { status: number; body: unknown } {
  if (!isDomainName(name)) return { status: 400, body: { error: 'domain must be a domain name, e.g. principles' } };
  // the board cache keeps a card's labels as `cards list` prints them: Owner|P2|domain:x|type:fix
  const label = `domain:${name}`;
  const own = product && product.domains.includes(name) ? product : null;
  const productLabels = own ? [`chunk:${own.name}`, `repo:${own.name}`] : [];
  const productDomainLabels = own ? own.domains.map((d) => `domain:${d}`) : [];
  const cards = getCards()
    .map((c) => {
      const tags = c.tags.split(/[|,\s]+/);
      if (tags.includes(label)) return { c, productWide: false };
      const wide = own && tags.some((t) => productLabels.includes(t)) && !tags.some((t) => productDomainLabels.includes(t));
      return wide ? { c, productWide: true } : null;
    })
    .filter((x): x is { c: BoardCard; productWide: boolean } => x !== null)
    .sort((a, b) => Number(CLOSED.has(a.c.status)) - Number(CLOSED.has(b.c.status)) || Number(b.c.id) - Number(a.c.id))
    // a Chorus domain's rows keep exactly their #5021 shape; only a product's carry productWide
    .map(({ c: { id, title, owner, status, priority }, productWide }) =>
      own ? { id, title, owner, status, priority, productWide } : { id, title, owner, status, priority });
  return { status: 200, body: own ? { domain: name, product: own.name, cards } : { domain: name, cards } };
}

/**
 * #5117 — the non-Chorus product a domain belongs to, from the door's Product rows
 * (/v1/products/products): the one whose hasDomain names it and whose inRepository is a repo
 * other than Chorus's own. Chorus's sub-products (athena, werk...) name no repository, so their
 * domains get null and keep the #5021 shape.
 */
const localName = (x: unknown) => String(x).replace(/^.*[#/:]/, '');

/** A Product row as a DomainProduct, or null for one on Chorus's own repo (or none). */
function foreignProduct(r: Record<string, unknown>): DomainProduct | null {
  const repo = r.inRepository ? localName(r.inRepository) : '';
  if (!repo || repo === 'repository-chorus') return null;
  const hd = r.hasDomain;
  return { name: String(r.name), domains: (Array.isArray(hd) ? hd : hd ? [hd] : []).map(localName) };
}

export function productOfDomain(rows: unknown, name: string): DomainProduct | null {
  const data = (rows as { data?: unknown } | null)?.data;
  for (const r of Array.isArray(data) ? (data as Array<Record<string, unknown>>) : []) {
    const p = foreignProduct(r);
    if (p && p.domains.includes(name)) return p;
  }
  return null;
}

/**
 * #5117 (Silas 12-12 03:52: the Product read cost every Cards request 0.15-0.2 s, Chorus domains
 * too) — the door's Product rows, read once a minute. A failed read is not kept, so the next
 * request asks again; until then the #5021 answer stands (no product).
 */
const PRODUCTS_TTL_MS = 60_000;
let productsCache: { at: number; rows: unknown } | null = null;
export async function productRows(read: () => Promise<unknown>, now: number = Date.now()): Promise<unknown> {
  if (productsCache && now - productsCache.at < PRODUCTS_TTL_MS) return productsCache.rows;
  const rows = await read().catch(() => null);
  if (rows !== null) productsCache = { at: now, rows };
  return rows;
}
