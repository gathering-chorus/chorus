// @test-type: unit
// @domain: cards
// @card: #5117
/**
 * #5117 AC2 (Cards, Pipeline) — a product's domain page also lists the product's cards that name
 * none of its domains (chunk:<product> / repo:<product>), each marked productWide; a card tagged
 * with one of the product's domains shows only on that page (Silas 12-11 20:55); Chorus's own
 * domains are unchanged. The Pipeline's shape row reads this same route, so it follows.
 * NEGATIVE PROOFS: a domain:wine-diary-wines card is absent from the access page; a product card
 * never shows on a Chorus domain; a Chorus domain's rows keep their #5021 shape.
 */
import { fetchDomainCards, productOfDomain, productRows, type BoardCard, type DomainProduct } from '../../src/handlers/domain-cards';

const card = (id: string, status: string, tags: string): BoardCard => ({ id, title: `card ${id}`, status, owner: 'Kade', priority: 'P2', tags });
const WD: DomainProduct = { name: 'wine-diary', domains: ['wine-diary-access', 'wine-diary-wines'] };
const board = [
  card('5110', 'Next', 'Kade|P3|domain:chorus|type:new|repo:wine-diary|chunk:wine-diary'),
  card('5092', 'Done', 'Wren|P2|domain:product|type:new|chunk:wine-diary'),
  card('5200', 'Next', 'Kade|P2|domain:wine-diary-wines|chunk:wine-diary'),
  card('5201', 'WIP', 'Kade|P2|domain:wine-diary-access|repo:wine-diary'),
  card('4900', 'Next', 'Silas|P2|domain:pulse|type:fix'),
  card('4901', 'Next', 'Silas|P2|domain:chorus|chunk:wine-diary-old'),
];
const ids = (r: { body: unknown }) => (r.body as { cards: Array<{ id: string }> }).cards.map((c) => c.id);
const rows = (r: { body: unknown }) => (r.body as { cards: Array<Record<string, unknown>> }).cards;

test('a product domain lists its own tagged cards, then the product-wide ones, each marked', () => {
  const r = fetchDomainCards(() => board, 'wine-diary-access', WD);
  expect(r.status).toBe(200);
  expect(ids(r)).toEqual(['5201', '5110', '5092']);
  expect(rows(r).map((c) => c.productWide)).toEqual([false, true, true]);
  expect((r.body as { product: string }).product).toBe('wine-diary');
});

test('NEGATIVE: a domain:wine-diary-wines card is absent from the access page', () => {
  expect(ids(fetchDomainCards(() => board, 'wine-diary-access', WD))).not.toContain('5200');
  // and the proof can go red: it is on the wines page, as that page's own card
  const wines = fetchDomainCards(() => board, 'wine-diary-wines', WD);
  expect(rows(wines).find((c) => c.id === '5200')?.productWide).toBe(false);
});

test('NEGATIVE: a product card never shows on a Chorus domain, whose rows keep their #5021 shape', () => {
  const r = fetchDomainCards(() => board, 'pulse', null);
  expect(ids(r)).toEqual(['4900']);
  expect(Object.keys(rows(r)[0]).sort()).toEqual(['id', 'owner', 'priority', 'status', 'title']);
  expect(r.body).not.toHaveProperty('product');
  // a product passed for a domain it does not list changes nothing
  expect(ids(fetchDomainCards(() => board, 'pulse', WD))).toEqual(['4900']);
});

test('NEGATIVE: a lookalike chunk label (chunk:wine-diary-old) is not the product', () => {
  expect(ids(fetchDomainCards(() => board, 'wine-diary-access', WD))).not.toContain('4901');
});


const PRODUCTS = {
  data: [
    { name: 'chorus', hasDomain: ['board', 'search'] },
    { name: 'werk', hasDomain: ['code', 'tests'] },
    { name: 'wine-diary', inRepository: 'https://jeffbridwell.com/chorus#repository-wine-diary', hasDomain: ['wine-diary-access', 'wine-diary-wines'] },
  ],
};

test('productOfDomain finds the non-Chorus product that lists the domain', () => {
  expect(productOfDomain(PRODUCTS, 'wine-diary-wines')).toEqual({ name: 'wine-diary', domains: ['wine-diary-access', 'wine-diary-wines'] });
});

test('NEGATIVE: a Chorus domain, or a product on Chorus\'s own repo, gets no product', () => {
  expect(productOfDomain(PRODUCTS, 'search')).toBeNull();
  expect(productOfDomain({ data: [{ name: 'x', inRepository: 'chorus:repository-chorus', hasDomain: 'code' }] }, 'code')).toBeNull();
  expect(productOfDomain(null, 'wine-diary-wines')).toBeNull();
  // and the proof can go red: the same row on its own repo is found
  expect(productOfDomain({ data: [{ name: 'x', inRepository: 'chorus:repository-x', hasDomain: 'code' }] }, 'code')?.name).toBe('x');
});

test('productRows reads the door once a minute, and never keeps a failed read', async () => {
  let reads = 0;
  const ok = async () => { reads++; return PRODUCTS; };
  expect(await productRows(ok, 1_000_000)).toBe(PRODUCTS);
  expect(await productRows(ok, 1_030_000)).toBe(PRODUCTS);
  expect(reads).toBe(1);
  // and the proof can go red: past the minute it reads again
  await productRows(ok, 1_061_000);
  expect(reads).toBe(2);
  const down = async () => { reads++; throw new Error('door down'); };
  expect(await productRows(down, 2_000_000)).toBeNull();
  expect(await productRows(down, 2_000_001)).toBeNull();
  expect(reads).toBe(4);
});
