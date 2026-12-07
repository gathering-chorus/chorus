/* #3992 — Class Atlas: the OWL model as UML, per domain, straight from the
 * store. One SPARQL query against urn:chorus:ontology returns every
 * (domain, class, property-shape, subclass) row; buildClassAtlas is the pure
 * fold from those rows to the view the page renders. Zero hardcoded model
 * content — a class added through the pen appears on the next load because
 * the query walks definesVocabulary, not a list in this file.
 */
import type { Request, Response } from 'express';
import { spawn } from 'child_process';
import path from 'path';
import { generatedApis, routeOwl, servedKinds, type FetchLike } from './owl-generated-apis';

export interface SparqlTerm { type: string; value: string; datatype?: string }
export interface SparqlBinding {
  product?: SparqlTerm; domain?: SparqlTerm; class?: SparqlTerm; prop?: SparqlTerm;
  min?: SparqlTerm; max?: SparqlTerm; dt?: SparqlTerm; rc?: SparqlTerm; parent?: SparqlTerm;
  // #4053 — one row per sh:in list member (rdf:rest*/rdf:first), so a four-value
  // enum arrives as four rows that must fold into one attribute.
  inValue?: SparqlTerm;
  // #4053 — one row per sh:or alternative. A polymorphic edge (consumes may
  // target a Service OR a Domain) has no sh:class, so reading only sh:class
  // left it invisible — which is exactly why the atlas showed no Product→Service.
  orClass?: SparqlTerm;
  // #4053 — the predicate behind an sh:inversePath, and a field's sh:pattern.
  // Both are constraints the model already carries and the diagram dropped.
  invOf?: SparqlTerm;
  pattern?: SparqlTerm;
  // #4053 — the semantic layer: rdfs:comment on the class and on the property.
  // Structure without meaning lets the atlas say a field exists and never what
  // it is for. Missing ones stay undefined so the gap is countable, not hidden.
  classDef?: SparqlTerm;
  propDef?: SparqlTerm;
  /** rdfs:comment of the predicate BEHIND an inverse path. */
  invDef?: SparqlTerm;
  /** #4358 — sh:description on the property shape: what the field means for
   *  THIS class. It wins over the property's rdfs:comment, which is global and
   *  absent for shared predicates such as rdfs:label and rdfs:comment. */
  shapeDef?: SparqlTerm;
  /** #5065 AC7 — the value rules a field carries (Abby's model audit, Borg Queen 17:50). */
  lo?: SparqlTerm; hi?: SparqlTerm; minLen?: SparqlTerm;
  /** #5065 AC7 — the sh:message of a class's sh:sparql rule. */
  rule?: SparqlTerm;
}

export interface AtlasAttribute {
  name: string; type: string; min: number; max: number | null;
  allowed?: string[];
  /** sh:pattern — the regex a value must match. */
  pattern?: string;
  /** rdfs:comment on the property. Absent when the model never defined it. */
  definition?: string;
  /** #5065 AC7 — sh:minInclusive / sh:maxInclusive / sh:minLength. */
  minInclusive?: string; maxInclusive?: string; minLength?: number;
}
export interface AtlasEdge {
  name: string; to: string; multiplicity: string; crossDomain: boolean;
  // #4163 — min/max, so the page can band a required edge the same way it bands
  // a required attribute. Without these the page's `m.min >= 1` test was always
  // false for edges.
  min: number; max: number | null;
  // #4053 — an inverse-path edge is a requirement on the OTHER end: something
  // must point at me. Domain requires EXACTLY ONE Product to claim it, and no
  // amount of authoring on Domain can satisfy that. Drawing it as a bare
  // "(inverse path)" hid the strongest rules in the model.
  inverse?: boolean;
  /** rdfs:comment on the property. Absent when the model never defined it. */
  definition?: string;
}
export interface AtlasClass {
  name: string; attributes: AtlasAttribute[]; edges: AtlasEdge[]; parents: string[];
  // #4053 — DECLARED (in the pen) and SERVED (mounted by athena-make) are two
  // different claims. served=false is the fail-closed default: if discovery
  // cannot be read we say "not confirmed", never "fine".
  /** rdfs:comment on the class. Absent when the model never defined it. */
  definition?: string;
  /** members (attributes + edges) carrying a definition, and the total. */
  definedCount?: number;
  memberCount?: number;
  served?: boolean;
  /** #5065 AC7 — the class's cross-row rules (sh:sparql), by their message. */
  rules?: string[];
  // Present only when a count actually resolved. 0 means asked-and-empty;
  // undefined means could-not-ask. Collapsing them rebuilds the ambiguity.
  rowCount?: number;
}

/** One row of athena-make's discovery document, plus the collection's live count. */
export interface ServedInfo { kind: string; collection: string; count?: number }
export interface AtlasDomain { name: string; product?: string; classes: AtlasClass[] }
export interface Atlas { domains: AtlasDomain[] }

const local = (v: string | undefined): string => String(v || '').split(/[#/]/).pop() || '';

/** min..max as UML multiplicity; missing max is unbounded (*). */
const multiplicity = (min: number, max: number | null): string => `${min}..${max === null ? '*' : max}`;

function addPropertyRow(
  entry: AtlasClass,
  row: SparqlBinding,
  dom: string,
  classHomes: ReadonlyMap<string, string>
): void {
  if (!row.prop) return;
  // A blank-node path is an inverse-path constraint — a real requirement
  // that authoring cannot satisfy, so it is SHOWN and labelled, not dropped.
  // #4053 — and now NAMED: the predicate is on the blank node, so the edge can
  // read `hasDomain (inverse) 1..1 Product` instead of an anonymous stub.
  const inverse = row.prop.type === 'bnode';
  const invName = local(row.invOf?.value);
  const name = inverse ? (invName || '(inverse path)') : local(row.prop.value);
  if (!name) return;

  const min = row.min?.value ? Number(row.min.value) : 0;
  const max = row.max?.value ? Number(row.max.value) : null;
  // #4053 — sh:class OR one sh:or alternative. Both name a target class; a
  // polymorphic edge simply arrives as several rows, one per branch.
  const rangeClass = local(row.rc?.value) || local(row.orClass?.value);

  if (rangeClass) {
    addEdgeRow(entry, { name, rangeClass, min, max, inverse, dom }, row, classHomes);
    return;
  }

  addAttributeRow(entry, name, row, min, max);
}

interface EdgeSpec { name: string; rangeClass: string; min: number; max: number | null; inverse: boolean; dom: string }

/** #4358 — the field's shape description, else its property's rdfs:comment. */
function fieldDefinition(row: SparqlBinding): string | undefined {
  return row.shapeDef?.value ?? row.propDef?.value;
}

/** Split out to keep addPropertyRow under the complexity ratchet. */
function addEdgeRow(
  entry: AtlasClass,
  spec: EdgeSpec,
  row: SparqlBinding,
  classHomes: ReadonlyMap<string, string>
): void {
  if (entry.edges.some((e) => e.name === spec.name && e.to === spec.rangeClass)) return;
  // An inverse edge takes its definition from the predicate being inverted.
  const definition = fieldDefinition(row) ?? row.invDef?.value;
  // cross-domain when the target class's home domain is not this one;
  // an unknown home is treated as cross — an honest "elsewhere".
  entry.edges.push({
    name: spec.name, to: spec.rangeClass,
    // #4163 — carry min/max, not only the rendered multiplicity string. The
    // atlas page bands members with `m.min >= 1`, and attributes carried `min`
    // while edges did not — so `undefined >= 1` was false and EVERY required
    // edge rendered as optional. Measured 2026-09-13 on Test: inFile and covers
    // both come back multiplicity "1..*" with no min field, which is why the
    // class read as less rigorous than it is and why its two required edges
    // looked absent from the model.
    min: spec.min, max: spec.max,
    multiplicity: multiplicity(spec.min, spec.max),
    crossDomain: classHomes.get(spec.rangeClass) !== spec.dom,
    ...(definition ? { definition } : {}),
    ...(spec.inverse ? { inverse: true } : {}),
  });
}

/** #4053 — sh:in members arrive one row each, so an attribute accumulates its
 *  allowed values across rows. Split out to keep addPropertyRow under the
 *  complexity ratchet. */
function addAttributeRow(
  entry: AtlasClass,
  name: string,
  row: SparqlBinding,
  min: number,
  max: number | null
): void {
  const member = row.inValue?.value;
  const existing = entry.attributes.find((a) => a.name === name);
  if (existing) {
    if (member !== undefined && !existing.allowed?.includes(member)) {
      existing.allowed = [...(existing.allowed ?? []), member];
    }
    return;
  }
  // A shape may constrain values without declaring a datatype (ProductShape's
  // status does exactly that); an enum IS the type in that case.
  const declared = local(row.dt?.value);
  // #5096 AC3 — an inverse field with no sh:class lands here, and it is defined by the
  // predicate it inverts, as on an edge and as athena-validate --product reads it.
  const definition = fieldDefinition(row) ?? row.invDef?.value;
  entry.attributes.push({
    name,
    type: declared || (member !== undefined ? 'enum' : ''),
    min,
    max,
    ...(member !== undefined ? { allowed: [member] } : {}),
    ...(row.pattern?.value ? { pattern: row.pattern.value } : {}),
    ...(definition ? { definition } : {}),
    ...valueRules(row),
  });
}

/** #5065 AC7 — a field's value rules (bounds and least length), only those the model states. */
function valueRules(row: SparqlBinding): Pick<AtlasAttribute, 'minInclusive' | 'maxInclusive' | 'minLength'> {
  const out: Pick<AtlasAttribute, 'minInclusive' | 'maxInclusive' | 'minLength'> = {};
  if (row.lo?.value) out.minInclusive = row.lo.value;
  if (row.hi?.value) out.maxInclusive = row.hi.value;
  if (row.minLen?.value) out.minLength = Number(row.minLen.value);
  return out;
}

/** #5065 AC7 — a class's cross-row rule (sh:sparql message) rides any row of the class. */
function addClassRule(entry: AtlasClass, row: SparqlBinding): void {
  const rule = row.rule?.value;
  if (rule && !(entry.rules ?? []).includes(rule)) entry.rules = [...(entry.rules ?? []), rule];
}

/**
 * #4053 — fold athena-make's discovery document onto the atlas so DECLARED
 * (the pen said this class exists) and SERVED (athena-make mounted it) are
 * two visible claims rather than one assumed one. Jeff reads the atlas to
 * consume the athena-* pipeline; without this a green verb is unfalsifiable.
 *
 * Fail-closed by construction: a class not present in `served` is marked
 * false, so an athena-make outage renders as "not confirmed" and can never
 * render as a clean bill of health.
 */
export function annotateServed(atlas: Atlas, served: readonly ServedInfo[]): Atlas {
  const byKind = new Map(served.map((s) => [s.kind, s]));
  for (const domain of atlas.domains) {
    for (const cls of domain.classes) {
      const hit = byKind.get(cls.name);
      cls.served = hit !== undefined;
      // Only set rowCount when a count actually resolved: 0 is
      // asked-and-empty, undefined is could-not-ask.
      if (hit?.count !== undefined) cls.rowCount = hit.count;
    }
  }
  return atlas;
}

function domainProductMap(rows: SparqlBinding[]): Map<string, string> {
  const out = new Map<string, string>();
  for (const row of rows) {
    const dom = local(row.domain?.value);
    const prod = local(row.product?.value);
    if (dom && prod && !out.has(dom)) out.set(dom, prod);
  }
  return out;
}

function toAtlasDomain(
  name: string,
  classes: Map<string, AtlasClass>,
  domainProducts: ReadonlyMap<string, string>
): AtlasDomain {
  const product = domainProducts.get(name);
  return {
    name,
    ...(product ? { product } : {}),
    classes: [...classes.values()].sort((a, b) => a.name.localeCompare(b.name)),
  };
}

export function buildClassAtlas(
  rows: SparqlBinding[],
  classHomes: ReadonlyMap<string, string>
): Atlas {
  // domain → class → accumulated view. A property can appear in several rows
  // (one per OPTIONAL combination); merge by name, never duplicate.
  const domains = new Map<string, Map<string, AtlasClass>>();
  const domainProducts = domainProductMap(rows);

  for (const row of rows) {
    const dom = local(row.domain?.value);
    const cls = local(row.class?.value);
    if (!dom || !cls) continue;

    const classes = domains.get(dom) ?? new Map<string, AtlasClass>();
    domains.set(dom, classes);
    const entry = classes.get(cls) ?? { name: cls, attributes: [], edges: [], parents: [] };
    classes.set(cls, entry);

    // #4053 — the class's own definition rides any row for that class.
    if (!entry.definition && row.classDef?.value) entry.definition = row.classDef.value;

    // Subclass edge (may ride any row for the class).
    const parent = local(row.parent?.value);
    if (parent && !entry.parents.includes(parent)) entry.parents.push(parent);
    addClassRule(entry, row);

    addPropertyRow(entry, row, dom, classHomes);
  }

  countDefinitions(domains);

  return {
    domains: [...domains.entries()]
      .map(([name, classes]) => toAtlasDomain(name, classes, domainProducts))
      .sort((a, b) => a.name.localeCompare(b.name)),
  };
}

/** #4053 — definition coverage per class, once every member is known. */
function countDefinitions(domains: ReadonlyMap<string, Map<string, AtlasClass>>): void {
  for (const classes of domains.values()) {
    for (const c of classes.values()) {
      const members = [...c.attributes, ...c.edges];
      c.memberCount = members.length;
      c.definedCount = members.filter((m) => m.definition).length;
    }
  }
}

/** #5065 AC7 — the one atlas query. `graphs`: read Chorus's store (its named graphs); without,
 *  read a product's own model files, where every triple sits in one default graph. */
export function atlasQuery(graphs: boolean): string {
  const g = (name: string, body: string): string => (graphs ? `GRAPH <${name}> { ${body} }` : body);
  return `PREFIX chorus: <https://jeffbridwell.com/chorus#>
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>
PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>
PREFIX sh: <http://www.w3.org/ns/shacl#>
SELECT ?product ?domain ?class ?prop ?min ?max ?dt ?rc ?parent ?inValue ?orClass ?invOf ?pattern ?classDef ?propDef ?invDef ?shapeDef ?lo ?hi ?minLen ?rule WHERE { ${g('urn:chorus:domains:domains', '?domain chorus:definesVocabulary ?class')} OPTIONAL { ${g('urn:chorus:domains:products', '?product a chorus:Product ; chorus:hasDomain ?domain')} } ${g('urn:chorus:ontology', `
  OPTIONAL { ?class rdfs:comment ?classDef }
  OPTIONAL { ?shp sh:targetClass ?class ; sh:property ?b . ?b sh:path ?prop .
    OPTIONAL { ?prop sh:inversePath ?invOf . OPTIONAL { ?invOf rdfs:comment ?invDef } }
    OPTIONAL { ?b sh:pattern ?pattern }
    OPTIONAL { ?prop rdfs:comment ?propDef }
    OPTIONAL { ?b sh:description ?shapeDef }
    OPTIONAL { ?b sh:minCount ?min } OPTIONAL { ?b sh:maxCount ?max }
    OPTIONAL { ?b sh:datatype ?dt } OPTIONAL { ?b sh:class ?rc }
    OPTIONAL { ?b sh:minInclusive ?lo } OPTIONAL { ?b sh:maxInclusive ?hi } OPTIONAL { ?b sh:minLength ?minLen }
    OPTIONAL { ?b sh:in ?inList . ?inList rdf:rest*/rdf:first ?inValue }
    OPTIONAL { ?b sh:or ?orList . ?orList rdf:rest*/rdf:first ?alt . ?alt sh:class ?orClass } }
  OPTIONAL { ?rs sh:targetClass ?class ; sh:sparql ?sr . ?sr sh:message ?rule }
  OPTIONAL { ?class rdfs:subClassOf ?parent FILTER(!isBlank(?parent)) }
`)} }`;
}

const ATLAS_QUERY = atlasQuery(true);

/**
 * #4053 — ask what is actually served, and how many rows each collection holds.
 * Never throws: an unreachable athena-make returns [], which annotateServed reads
 * as "nothing confirmed served" — the fail-closed direction. Counts are fetched in
 * parallel and a failed count is simply absent, so could-not-ask stays
 * distinguishable from asked-and-empty.
 *
 * #5034 — this was a second reader of athena-make's discovery, so a kind served by
 * a domain's own generated API (Principle) read as not served. It now reads the ONE
 * merged discovery (servedKinds: athena-make's entries plus each generated API's),
 * and counts each collection at the path discovery names, sent to the upstream
 * routeOwl gives for it — athena-make, or the domain's own API — exactly as the
 * /owl proxy would. `ownPort` is this server's port (a bind on it is never used).
 */
export async function fetchServed(base: string, ownPort: number, fetchImpl: FetchLike = fetch): Promise<ServedInfo[]> {
  try {
    const apis = await generatedApis(base, fetchImpl, ownPort);
    const served = await servedKinds(apis, base, fetchImpl);
    if (typeof served === 'string') return [];
    const rows = served.primitives.flatMap((p): ServedInfo[] =>
      typeof p.kind === 'string' && p.kind && typeof p.collection === 'string' && p.collection
        ? [{ kind: p.kind, collection: p.collection }]
        : []);
    // #4531 — the door counts a collection only when asked.
    return await Promise.all(rows.map((p) =>
      withCount(p, routeOwl(`${p.collection}?limit=1&count=true`, apis, base).target, fetchImpl)));
  } catch {
    return [];
  }
}

/** The row with its collection's count when the upstream gives one; the bare row otherwise. */
async function withCount(p: ServedInfo, url: string, fetchImpl: FetchLike): Promise<ServedInfo> {
  try {
    const c = await fetchImpl(url);
    if (!c.ok) return p;
    const body = (await c.json()) as { count?: unknown } | null;
    return typeof body?.count === 'number' ? { ...p, count: body.count } : p;
  } catch {
    return p;
  }
}

/** The port that took the request; chorus-api's configured port when the socket does not say. */
const ownPortOf = (req: { socket?: { localPort?: number } }): number =>
  req.socket?.localPort ?? Number.parseInt(process.env.CHORUS_API_PORT || '3340', 10);

/** Runs one SELECT over a product repo's model files; resolves the bindings, rejects with
 *  the reader's own words (e.g. "no model files under …"). */
export type ModelReader = (root: string, query: string) => Promise<SparqlBinding[]>;

/** #5065 AC7 — the one model reader (athena-gen select), over the repo's files. Nothing is
 *  written anywhere: a product's model is read where it lives, never loaded into Chorus. */
export const athenaGenReader = (bin: string): ModelReader => (root, query) =>
  new Promise((resolve, reject) => {
    const p = spawn(bin, ['select', '--root', root], { stdio: ['pipe', 'pipe', 'pipe'] });
    let out = '';
    let err = '';
    const t = setTimeout(() => p.kill(), 20000);
    p.stdout.on('data', (d) => { out += d; });
    p.stderr.on('data', (d) => { err += d; });
    p.on('error', (e) => { clearTimeout(t); reject(new Error(`${bin}: ${e.message}`)); });
    p.on('close', (code) => {
      clearTimeout(t);
      if (code !== 0) { reject(new Error(err.trim() || `${bin} exited ${code}`)); return; }
      try {
        resolve(((JSON.parse(out) as { results?: { bindings?: SparqlBinding[] } }).results?.bindings) ?? []);
      } catch (e) {
        reject(new Error(`${bin}: unreadable answer: ${(e as Error).message}`));
      }
    });
    p.stdin.end(query);
  });

/** #5096 — where a product's repo is: the Repository its Product row links (inRepository),
 *  asked of crawl-products --root, the one rule the crawler and athena-validate --product
 *  share. Resolves the root, or rejects with the resolver's reason (no row, no link, or the
 *  linked repo is not checked out), never a folder-name guess. */
export type RootResolver = (product: string) => Promise<string>;
export const crawlProductsRoot: RootResolver = (product) => new Promise((resolve, reject) => {
  const home = process.env.CHORUS_HOME || path.resolve(process.cwd(), '../..');
  const p = spawn(path.join(home, 'platform/scripts/crawl-products'), ['--root', product], { stdio: ['ignore', 'pipe', 'pipe'], env: process.env });
  let out = '', err = '';
  p.stdout.on('data', (d) => { out += d; });
  p.stderr.on('data', (d) => { err += d; });
  p.on('error', (e) => reject(e));
  p.on('close', (code) => (code === 0 && out.trim() ? resolve(out.trim()) : reject(new Error(err.trim() || `crawl-products --root ${product} exited ${code}`))));
});

/** #5065 AC7 (Jeff 16:28) — the atlas of a product from its own model: no Chorus graph is
 *  read or written. A model that cannot be read is said (404, storeReachable false), never
 *  an empty list that looks fine. */
export async function productAtlas(product: string, read: ModelReader, resolveRoot: RootResolver = crawlProductsRoot): Promise<{ code: number; body: Record<string, unknown> }> {
  if (!/^[a-z0-9][a-z0-9-]*$/.test(product)) return { code: 400, body: { error: 'bad-product', storeReachable: false, product } };
  let root: string;
  try {
    root = await resolveRoot(product);
  } catch (e) {
    return { code: 404, body: { error: 'product-repository-missing', storeReachable: false, product, message: (e as Error).message } };
  }
  try {
    const rows = await read(root, atlasQuery(false));
    const homes = new Map<string, string>();
    for (const row of rows) {
      const cls = local(row.class?.value);
      if (cls && !homes.has(cls)) homes.set(cls, local(row.domain?.value));
    }
    const atlas = buildClassAtlas(rows, homes);
    if (atlas.domains.length === 0) {
      return { code: 404, body: { error: 'product-model-empty', storeReachable: false, product, message: `${root} defines no domain` } };
    }
    return { code: 200, body: { storeReachable: true, product, graph: `file:${root}`, servedReachable: false, ...atlas } };
  } catch (e) {
    return { code: 404, body: { error: 'product-model-missing', storeReachable: false, product, message: (e as Error).message } };
  }
}

export function classAtlasHandler(read: ModelReader = athenaGenReader(process.env.ATHENA_GEN_BIN
    || path.join(process.env.HOME || '', '.chorus/bin/athena-gen')), resolveRoot: RootResolver = crawlProductsRoot) {
  return async (req: Request, res: Response): Promise<void> => {
    const product = typeof req.query?.product === 'string' ? req.query.product : '';
    if (product) {
      const r = await productAtlas(product, read, resolveRoot);
      res.status(r.code).json(r.body);
      return;
    }
    const endpoint = (process.env.CHORUS_FUSEKI || 'http://localhost:3030/pods') + '/query';
    try {
      const r = await fetch(endpoint, {
        method: 'POST',
        headers: { 'Content-Type': 'application/x-www-form-urlencoded', Accept: 'application/sparql-results+json' },
        body: 'query=' + encodeURIComponent(ATLAS_QUERY),
      });
      if (!r.ok) {
        // storeReachable is explicit so an empty atlas can never be read as
        // "the model has no classes" when the truth is "we could not ask".
        res.status(502).json({ error: 'store-unreachable', storeReachable: false, http: r.status });
        return;
      }
      const body = (await r.json()) as { results?: { bindings?: SparqlBinding[] } };
      const rows = body.results?.bindings ?? [];
      // class → home domain, derived from the same rows (definesVocabulary).
      const homes = new Map<string, string>();
      for (const row of rows) {
        const cls = local(row.class?.value);
        if (cls && !homes.has(cls)) homes.set(cls, local(row.domain?.value));
      }
      // #4053 — the atlas answers DECLARED (the pen) and SERVED (athena-make)
      // in one payload, so a green verb becomes falsifiable on the page.
      const makeBase = process.env.OWL_API_URL || 'http://localhost:3360';
      const served = await fetchServed(makeBase, ownPortOf(req));
      res.json({
        storeReachable: true,
        graph: 'urn:chorus:ontology',
        servedFrom: makeBase,
        servedReachable: served.length > 0,
        ...annotateServed(buildClassAtlas(rows, homes), served),
      });
    } catch {
      res.status(502).json({ error: 'store-unreachable', storeReachable: false });
    }
  };
}
