// @test-type: integration — the Class Atlas handler over a fixture product repo, read by the real
// athena-gen binary (ATHENA_GEN_BIN); Chorus's store is never asked (fetch throws if it is)
// @domain: domains
// @card: #5065
// #5065 AC7 (Jeff 16:28) — the Class Atlas shows a product's domains from that product's own
// model files, with their classes and rules, and writes nothing into Chorus's graph.
// NEGATIVE PROOF: with the product's model path missing, the atlas says so (404, store not
// reachable), never an empty list.
import fs from 'fs';
import os from 'os';
import path from 'path';
import { execFileSync } from 'child_process';
import { classAtlasHandler, productAtlas, athenaGenReader } from '../src/handlers/class-atlas';

// #5175 (Jeff 10:20: timeouts are a smell; Wren 12:17/12:22) — resolve the already-built
// athena-gen through the workspace_bin helper (the one sanctioned resolver, #4915), never a
// hand-built target/<profile> path (that is what 4915-workspace-target-paths flags) and never a
// cargo build in the test (the build in beforeAll is what forced the 5-minute jest timeout). The
// pipeline's build step produces athena-gen before werk-test runs. ATHENA_GEN_BIN overrides. Fail
// loud if the helper names no existing binary — a test that cannot find the generator is
// unmeasured, never a silent pass and never a build.
function athenaGen(): string {
  if (process.env.ATHENA_GEN_BIN) return process.env.ATHENA_GEN_BIN;
  const root = path.resolve(__dirname, '../../..');
  const helper = path.join(root, 'platform/scripts/lib/workspace-bin.sh');
  const bin = execFileSync('bash', ['-c', '. "$1" && workspace_bin "$2" any athena-gen', 'bash', helper, root], { encoding: 'utf8' }).trim();
  if (!bin || !fs.existsSync(bin)) {
    throw new Error(`athena-gen is not built (workspace_bin resolved '${bin || 'nothing'}'). Build it (cargo build -p athena-gen) or set ATHENA_GEN_BIN.`);
  }
  return bin;
}
let BIN = '';
const MODEL = `
@prefix c: <https://jeffbridwell.com/chorus#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix wd: <https://wine.example/diary#> .
c:wine-fixture a c:Product ; c:hasDomain c:purchases, c:tastings .
c:purchases c:definesVocabulary wd:Purchase .
c:tastings c:definesVocabulary wd:Rating .
wd:PurchaseShape a sh:NodeShape ; sh:targetClass wd:Purchase ;
  sh:property [ sh:path wd:priceUsd ; sh:maxCount 1 ; sh:datatype xsd:decimal ; sh:minInclusive 0 ] .
wd:RatingShape a sh:NodeShape ; sh:targetClass wd:Rating ;
  sh:property [ sh:path wd:verdict ; sh:minCount 1 ; sh:in ( "again" "fine" ) ] ;
  sh:sparql [ sh:message "one rating per person per bottle" ; sh:select "SELECT $this WHERE { }" ] .
`;

let base = '';
const realFetch = global.fetch;

beforeAll(() => {
  BIN = athenaGen();
  base = fs.mkdtempSync(path.join(os.tmpdir(), 'atlas-5065-'));
  fs.mkdirSync(path.join(base, 'wine-fixture/designing/ontology'), { recursive: true });
  fs.writeFileSync(path.join(base, 'wine-fixture/designing/ontology/m.ttl'), MODEL);
  fs.mkdirSync(path.join(base, 'wine-fixture/.git'));
  // #5096: the repo is the one the Product row links, asked of crawl-products --root
  fs.writeFileSync(path.join(base, 'products.json'), JSON.stringify({ data: [
    { name: 'wine-fixture', inRepository: 'repository-wine-fixture' },
    { name: 'unlinked' },
  ] }));
  process.env.CRAWL_PRODUCTS_JSON = path.join(base, 'products.json');
  process.env.CHORUS_HOME = path.resolve(__dirname, '../../..');
  process.env.PRODUCT_REPOS_DIR = base;
  // the product's atlas never asks Chorus's store
  global.fetch = (async () => { throw new Error('the product atlas asked a store'); }) as unknown as typeof fetch;
});
afterAll(() => {
  global.fetch = realFetch;
  fs.rmSync(base, { recursive: true, force: true });
});

/** A response that records its status and body. */
function recorder(): { res: any; got: { code: number; body: any } } {
  const got = { code: 200, body: undefined as any };
  const res: any = { status: (c: number) => { got.code = c; return res; }, json: (b: unknown) => { got.body = b; return res; } };
  return { res, got };
}

describe('#5065 AC7 the Class Atlas reads a product from its own model', () => {
  it('shows the product, its domains, classes and rules, from its files', async () => {
    expect(BIN).not.toBe('');
    const { res, got } = recorder();
    await classAtlasHandler(athenaGenReader(BIN))({ query: { product: 'wine-fixture' } } as any, res);
    expect(got.code).toBe(200);
    expect(got.body.storeReachable).toBe(true);
    expect(got.body.graph).toBe(`file:${path.join(base, 'wine-fixture')}`);
    expect(got.body.domains.map((d: any) => d.name)).toEqual(['purchases', 'tastings']);
    expect(got.body.domains.every((d: any) => d.product === 'wine-fixture')).toBe(true);
    const price = got.body.domains[0].classes[0].attributes.find((a: any) => a.name === 'priceUsd');
    expect(price.minInclusive).toBe('0');
    const rating = got.body.domains[1].classes[0];
    expect(rating.rules).toEqual(['one rating per person per bottle']);
    expect([...rating.attributes.find((a: any) => a.name === 'verdict').allowed].sort()).toEqual(['again', 'fine']);
  });

  it('NEGATIVE PROOF: a product with no Product row is said by name, never an empty list', async () => {
    const { res, got } = recorder();
    await classAtlasHandler(athenaGenReader(BIN))({ query: { product: 'no-such-product' } } as any, res);
    expect(got.code).toBe(404);
    expect(got.body.storeReachable).toBe(false);
    expect(got.body.error).toBe('product-repository-missing');
    expect(got.body.message).toContain('no Product row named no-such-product');
    expect(got.body.domains).toBeUndefined();
  });

  it('#5096 NEGATIVE PROOF: a Product row with no repository link is said, never guessed from its name', async () => {
    fs.mkdirSync(path.join(base, 'unlinked/designing/ontology'), { recursive: true });
    fs.mkdirSync(path.join(base, 'unlinked/.git'), { recursive: true });
    fs.writeFileSync(path.join(base, 'unlinked/designing/ontology/m.ttl'), MODEL);
    const { res, got } = recorder();
    await classAtlasHandler(athenaGenReader(BIN))({ query: { product: 'unlinked' } } as any, res);
    expect(got.code).toBe(404);
    expect(got.body.error).toBe('product-repository-missing');
    expect(got.body.message).toContain('unlinked has no repository link');
  });

  it('NEGATIVE PROOF: a linked repo with no model is said, never an empty list', async () => {
    const r = await productAtlas('wine-fixture', async () => { throw new Error('no model files'); });
    expect(r.code).toBe(404);
    expect(r.body.error).toBe('product-model-missing');
  });

  it('NEGATIVE PROOF: a product name that is a path is refused before anything is read', async () => {
    const r = await productAtlas('../etc', async () => { throw new Error('read'); });
    expect(r.code).toBe(400);
  });
});
