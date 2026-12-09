// @domain: domains
//! #4490 — read one product's slice of the model from the source TTL files.
//!
//! The generator reads the model the repo authors (roles/*/ontology, designing/data),
//! never a running store: the same commit always yields the same API, and generating
//! needs no Fuseki. Files load into an in-memory Oxigraph store and are asked with
//! SPARQL, the same language the generated APIs speak.

use oxigraph::io::{RdfFormat, RdfParser};
use oxigraph::model::Term;
use oxigraph::sparql::{QueryResults, SparqlEvaluator};
use oxigraph::store::Store;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The modelling language's namespace: the vocabulary the model is AUTHORED in
/// (c:Product, c:hasDomain, sh shapes). Build time only. A product's own namespace,
/// the one its API serves, is its `model.namespace` setting (#4519).
pub const NS: &str = "https://jeffbridwell.com/chorus#";
const PREFIXES: &str = "PREFIX c: <https://jeffbridwell.com/chorus#> \
PREFIX sh: <http://www.w3.org/ns/shacl#> \
PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> \
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#> \
PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> ";

/// What a field holds: a typed literal, or a link to a row of a class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Literal { datatype: String },
    Link { class: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    /// #4995 — every sh:path with this local name, whole, the unit's namespace first.
    /// athena-make's rule (#3749/#4291): one field per name; a read takes the first
    /// IRI that holds a value (chorus: wins ties), a write goes to every IRI. A path that
    /// is not an IRI (a blank-node sh:inversePath) is no field at all (#5065 AC3).
    pub iris: Vec<String>,
    pub kind: Kind,
    pub required: bool,
    pub many: bool,
    /// sh:in — the only values a field may hold, in model order.
    pub allowed: Vec<String>,
    /// #5100 — when sh:in lists IRIs (Permission.mode in acl:Read..), the IRIs, in the same
    /// order as `allowed` (which holds their local names, the API's words). The generated API
    /// writes the IRI, so a read filter that matches acl:Read finds what the API wrote.
    pub allowed_iris: Vec<String>,
    /// #5065 AC6 — the value rules the shape puts on the field (bounds, lengths, pattern)
    pub checks: Checks,
}

/// #5065 AC6 (Abby's model audit) — sh:minInclusive, sh:maxInclusive, sh:minLength,
/// sh:maxLength and sh:pattern on a property, as the model writes them. The generated API
/// refuses a value that breaks one; before this the generator dropped them all, so
/// `priceUsd: "-5.00"` was written although the model says `sh:minInclusive 0`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Checks {
    pub min_inclusive: Option<String>,
    pub max_inclusive: Option<String>,
    pub min_length: Option<u32>,
    pub max_length: Option<u32>,
    pub pattern: Option<String>,
}

impl Checks {
    pub fn is_empty(&self) -> bool {
        *self == Checks::default()
    }
    /// The first rule each of `self` and `other` holds (a field named by two paths keeps both).
    fn or(self, other: Checks) -> Checks {
        Checks {
            min_inclusive: self.min_inclusive.or(other.min_inclusive),
            max_inclusive: self.max_inclusive.or(other.max_inclusive),
            min_length: self.min_length.or(other.min_length),
            max_length: self.max_length.or(other.max_length),
            pattern: self.pattern.or(other.pattern),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Class {
    pub name: String,
    /// The collection segment: `/<domain>/<segment>` (v1's #4158 rule, kept so paths match).
    pub segment: String,
    pub graph: String,
    /// #4766 — where the rows live: "graph" (the model store) or "spine" (the spine log,
    /// read from its end). Said on the shape as chorus:instancesStore; unsaid is the graph.
    pub store: String,
    pub fields: Vec<Field>,
    /// #5065 AC4 — the shape's sh:sparql rules: (sh:select, sh:message). A write whose
    /// result makes the SELECT answer for the written row is refused and undone.
    pub sparql_rules: Vec<(String, String)>,
    /// #5065 AC4 (Borg Queen 17:47) — `sh:property [ sh:path [ sh:inversePath P ] ; sh:maxCount N ]`:
    /// at most N rows may point at a row of this class through P (one rating per tasting).
    pub inverse_max: Vec<(String, u32)>,
    /// #5069 AC11 — `c:readableByRole <role>` on the shape: a caller holding that role (its
    /// Principal row's holdsRole, a server row) reads every row of this class
    pub readable_by: Vec<String>,
    /// #5069 AC8 — `c:searchPath ( step … )` on the shape: the paths a text search of this class
    /// also reads. A step is a predicate IRI followed forward, or `[ sh:inversePath p ]` (back);
    /// the last step lands on the text. Each path in model order of its steps.
    pub search_paths: Vec<Vec<(String, bool)>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Domain {
    pub name: String,
    /// #4742 — homed in another product and composed here: served read-only, from the owner's graph.
    pub composed: bool,
    pub classes: Vec<Class>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Product {
    pub name: String,
    pub domains: Vec<Domain>,
    /// #4744 — analytical operations (a live computation, not stored rows) the product serves
    pub operations: Vec<Operation>,
    /// #5069 AC1 — byte operations (`c:operationKind "bytes"`): content-addressed uploads the
    /// generator writes whole (no handler)
    pub byte_ops: Vec<ByteOp>,
    /// #5101 AC1 — redeem operations (`c:operationKind "redeem"`): a one-time code turned, once,
    /// into a new Principal and a Read grant; generated whole (no handler)
    pub redeem_ops: Vec<RedeemOp>,
    /// #4995 — built for one domain (`--domain`): routes are `/<domain>/<segment>`, not
    /// `/<product>/<domain>/<segment>`
    pub domain_unit: bool,
}

/// #5069 AC1 — a byte Operation: POST `<route>/<sha256>` stores the body under that sha,
/// GET `<route>/<sha256>` returns it. The model says which media types it takes and how big
/// a body may be; the bytes live in the product's `server.bytes_dir`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByteOp {
    pub name: String,
    pub domain: String,
    pub segment: String,
    pub media_types: Vec<String>,
    pub max_bytes: u64,
}

/// #5101 AC1 — a redeem Operation (Jeff 12-07: forwarded invites allowed, first redeem wins,
/// once). POST `<route>/check` answers whether a code is unused and spends nothing; POST
/// `<route>/redeem` turns it, in one conditional store update, into a Principal for the signed
/// caller and a Read Permission on what the invite shares, and marks it used. The code travels
/// only in the request body, never the path, so no log line holds it (Wren 19:04). The caller
/// is a verified token whose WebID has no Principal yet: redeem alone skips the allow-set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedeemOp {
    pub name: String,
    pub domain: String,
    pub segment: String,
    /// the class whose rows the codes name (Invite) and its graph
    pub class: String,
    pub graph: String,
    /// IRIs: the code's sha-256, the status (pending → accepted), the Principal it becomes, what it shares
    pub code_field: String,
    pub status_field: String,
    pub binds_field: String,
    pub grants_field: String,
}

/// #4744 — an Operation row: served at `/<product>/<domain>/<segment>`, computed by the
/// handler at `handler` (repo-relative), homed in a domain the product owns or composes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operation {
    pub name: String,
    pub domain: String,
    pub segment: String,
    pub handler: String,
    /// #5069 AC6 — "GET" (a computation read under the read rule) or "POST" (a computation that
    /// creates rows): `c:operationMethod`, GET when unsaid
    pub method: String,
    /// #5069 AC6 — a POST operation's input (`c:inputClass`, a class whose shape the request body
    /// is checked against with the write door's own rules); None for GET
    pub input: Option<Class>,
}

#[derive(Debug)]
pub struct ModelError(pub String);

impl std::fmt::Display for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ModelError {}

fn err(e: impl std::fmt::Display) -> ModelError {
    ModelError(e.to_string())
}

/// The model's source files: every .ttl under roles/*/ontology and designing/data,
/// sorted so the load order (and so the output) never depends on the filesystem.
pub fn model_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    // #4519 — a product repo (the wine diary) keeps its model in designing/ontology
    let mut dirs: Vec<PathBuf> = vec![root.join("designing/data"), root.join("designing/ontology")];
    if let Ok(roles) = std::fs::read_dir(root.join("roles")) {
        for r in roles.flatten() {
            dirs.push(r.path().join("ontology"));
        }
    }
    for d in dirs {
        if let Ok(rd) = std::fs::read_dir(&d) {
            for f in rd.flatten() {
                let p = f.path();
                if p.extension().is_some_and(|e| e == "ttl") {
                    out.push(p);
                }
            }
        }
    }
    out.sort();
    out
}

/// Load the files. A file that does not parse is reported and left out; it never
/// half-loads, because each file loads in its own transaction.
pub fn load(files: &[PathBuf]) -> Result<(Store, Vec<String>), ModelError> {
    let store = Store::new().map_err(err)?;
    let mut skipped = Vec::new();
    for f in files {
        let bytes = std::fs::read(f).map_err(err)?;
        if let Err(e) = store.load_from_slice(RdfParser::from_format(RdfFormat::Turtle), &bytes) {
            skipped.push(format!("{}: {}", f.display(), e));
        }
    }
    Ok((store, skipped))
}

fn local(t: &Term) -> String {
    match t {
        Term::NamedNode(n) => n.as_str().rsplit(['#', '/']).next().unwrap_or("").to_string(),
        Term::Literal(l) => l.value().to_string(),
        other => other.to_string(),
    }
}

/// Run a SELECT and return each solution as name → local value.
fn select(store: &Store, q: &str) -> Result<Vec<BTreeMap<String, String>>, ModelError> {
    let query = format!("{PREFIXES}{q}");
    let results = SparqlEvaluator::new().parse_query(&query).map_err(err)?.on_store(store).execute().map_err(err)?;
    let mut rows = Vec::new();
    if let QueryResults::Solutions(solutions) = results {
        for s in solutions {
            let s = s.map_err(err)?;
            let mut row = BTreeMap::new();
            for (v, t) in s.iter() {
                row.insert(v.as_str().to_string(), local(t));
            }
            rows.push(row);
        }
    }
    Ok(rows)
}

/// #4519 — like `select`, but IRIs stay whole: a product's classes and fields live in
/// the product's own namespace, so a local name alone cannot find them again.
pub(crate) fn select_iri(store: &Store, q: &str) -> Result<Vec<BTreeMap<String, String>>, ModelError> {
    let query = format!("{PREFIXES}{q}");
    let results = SparqlEvaluator::new().parse_query(&query).map_err(err)?.on_store(store).execute().map_err(err)?;
    let mut rows = Vec::new();
    if let QueryResults::Solutions(solutions) = results {
        for s in solutions {
            let s = s.map_err(err)?;
            rows.push(s.iter().map(|(v, t)| (v.as_str().to_string(), match t {
                Term::NamedNode(n) => n.as_str().to_string(),
                other => local(other),
            })).collect());
        }
    }
    Ok(rows)
}

/// #5065 AC7 — any SELECT over the loaded model, as a SPARQL-JSON results body (the shape a
/// store's endpoint answers), so a reader written for the store reads a product's files too.
pub fn select_json(store: &Store, query: &str) -> Result<String, ModelError> {
    let results = SparqlEvaluator::new().parse_query(query).map_err(err)?.on_store(store).execute().map_err(err)?;
    let QueryResults::Solutions(solutions) = results else { return Err(ModelError("only a SELECT is answered".into())) };
    let vars: Vec<String> = solutions.variables().iter().map(|v| v.as_str().to_string()).collect();
    let mut bindings = Vec::new();
    for s in solutions {
        let s = s.map_err(err)?;
        let mut row = serde_json::Map::new();
        for (v, t) in s.iter() {
            let term = match t {
                Term::NamedNode(n) => serde_json::json!({ "type": "uri", "value": n.as_str() }),
                Term::BlankNode(b) => serde_json::json!({ "type": "bnode", "value": b.as_str() }),
                Term::Literal(l) => serde_json::json!({ "type": "literal", "value": l.value(), "datatype": l.datatype().as_str() }),
                #[allow(unreachable_patterns)]
                other => serde_json::json!({ "type": "literal", "value": other.to_string() }),
            };
            row.insert(v.as_str().to_string(), term);
        }
        bindings.push(serde_json::Value::Object(row));
    }
    Ok(serde_json::json!({ "head": { "vars": vars }, "results": { "bindings": bindings } }).to_string())
}

fn local_name(iri: &str) -> String {
    iri.rsplit(['#', '/']).next().unwrap_or(iri).to_string()
}

/// v1's English plural (athena-make lib.rs pluralize), kept so generated paths match.
pub fn pluralize(s: &str) -> String {
    let s = s.to_lowercase();
    if let Some(stem) = s.strip_suffix('y') {
        let last = stem.chars().last();
        if last.is_some() && !matches!(last, Some('a' | 'e' | 'i' | 'o' | 'u')) {
            return format!("{stem}ies");
        }
    }
    if ["s", "x", "z", "ch", "sh"].iter().any(|suf| s.ends_with(suf)) {
        return format!("{s}es");
    }
    format!("{s}s")
}

fn singularize(w: &str) -> String {
    if let Some(stem) = w.strip_suffix("ies") {
        return format!("{stem}y");
    }
    for suf in ["ses", "xes", "zes", "ches", "shes"] {
        if w.ends_with(suf) {
            return w[..w.len() - 2].to_string();
        }
    }
    if w.ends_with("ss") {
        return w.to_string();
    }
    match w.strip_suffix('s') {
        Some(stem) if !stem.is_empty() => stem.to_string(),
        _ => w.to_string(),
    }
}

/// v1's #4158 rule: the class's plural with the domain's own prefix stripped
/// (StreamEvent in `streams` → `events`; RoleState in `awareness` → `rolestates`).
pub fn segment(domain: &str, class: &str) -> String {
    let prefix: String = domain
        .split('-')
        .enumerate()
        .map(|(i, w)| {
            let w = if i == domain.split('-').count() - 1 { singularize(w) } else { w.to_string() };
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .collect();
    let stem = class
        .strip_prefix(&prefix)
        .filter(|rest| !rest.is_empty() && rest.starts_with(char::is_uppercase))
        .unwrap_or(class);
    pluralize(stem)
}

/// One product: its domains (hasDomain), each domain's classes (definesVocabulary),
/// each class's fields (its SHACL shape). Everything sorted by name.
pub fn product(store: &Store, name: &str) -> Result<Product, ModelError> {
    let owned = select(store, &format!("SELECT DISTINCT ?d WHERE {{ c:{name} a c:Product ; c:hasDomain ?d }} ORDER BY ?d"))?;
    if owned.is_empty() {
        return Err(ModelError(format!("product '{name}' has no domains in the model (c:{name} a c:Product ; c:hasDomain …)")));
    }
    // #4995 (AC4) — a product only composes domains; a class it defines itself has no domain
    if let Some(c) = select(store, &format!("SELECT ?c WHERE {{ c:{name} a c:Product ; c:definesVocabulary ?c }} ORDER BY ?c LIMIT 1"))?.first() {
        return Err(ModelError(format!("{name} defines {} itself: a product only composes domains; move the class into one of its domains", c["c"])));
    }
    // #4742 — the product's child routes are the domains it owns, then the ones it composes
    // (a composition, not an orchestration); a domain it also owns is served once, as owned.
    let composed = select(store, &format!(
        "SELECT DISTINCT ?d WHERE {{ c:{name} c:composes ?d FILTER NOT EXISTS {{ c:{name} c:hasDomain ?d }} }} ORDER BY ?d"))?;
    let domains: Vec<(String, bool)> = owned.into_iter().map(|d| (d["d"].clone(), false))
        .chain(composed.into_iter().map(|d| (d["d"].clone(), true))).collect();
    build(store, name, &domains)
}

/// #4995 — the domain is the generator's unit (Jeff 11-12: "athena-gen is supposed to be
/// athena-make (v2) for generating domain apis"). One domain, owned, read from its own
/// rows and its own settings (`c:<domain> c:hasProperty …`); no product row is needed.
pub fn domain(store: &Store, name: &str) -> Result<Product, ModelError> {
    if select(store, &format!("SELECT ?d WHERE {{ BIND(c:{name} AS ?d) c:{name} a c:Domain }} LIMIT 1"))?.is_empty() {
        return Err(ModelError(format!("domain '{name}' is not in the model (c:{name} a c:Domain)")));
    }
    // #4995 AC2 — a domain with nothing to serve, or nothing to run on, is refused by name
    let declared = settings(store, name)?;
    if declared.is_empty() {
        return Err(ModelError(format!("domain '{name}' declares no settings: add Property rows (c:{name} c:hasProperty …)")));
    }
    // #5069 AC2 (Kade 11:29) — a page lives under /<product>/; a domain's crate has no product
    // prefix, so a static_dir there is refused rather than served from a guessed root
    if declared.iter().any(|(k, v)| k == "server.static_dir" && !v.is_empty()) {
        return Err(ModelError(format!("domain '{name}' declares server.static_dir: a page is a product's, served under /<product>/")));
    }
    let mut p = build(store, name, &[(name.to_string(), false)])?;
    if p.domains.iter().all(|d| d.classes.is_empty()) {
        return Err(ModelError(format!("domain '{name}' defines no classes: nothing to generate (c:{name} c:definesVocabulary …)")));
    }
    p.domain_unit = true;
    Ok(p)
}

/// #4995 (Jeff 18:40 via Wren 18:41) — where a domain's generated API lands, from ONE
/// athena-gen Property row (`athena-gen.domain_out`, a template over `{step}` and
/// `{domain}`) and the domain's atStep (value-stream-step-shaping → shaping). Jeff
/// changes one row to move every domain. Refused by name with no row, two rows, or
/// no atStep — never a path the code invents.
pub fn domain_out(store: &Store, name: &str) -> Result<String, ModelError> {
    let rows = select(store, "SELECT ?v WHERE { ?p c:propertyKey \"athena-gen.domain_out\" ; c:propertyValue ?v }")?;
    let template = match rows.as_slice() {
        [one] => one["v"].clone(),
        [] => return Err(ModelError("no Property row holds athena-gen.domain_out (the template for where a domain's API lands)".into())),
        _ => return Err(ModelError(format!("{} Property rows hold athena-gen.domain_out; keep one", rows.len()))),
    };
    let steps = select(store, &format!("SELECT DISTINCT ?s WHERE {{ c:{name} c:atStep ?s }}"))?;
    let step = match steps.as_slice() {
        [one] => one["s"].trim_start_matches("value-stream-step-").to_string(),
        [] => return Err(ModelError(format!("{name} declares no atStep: its API's home is <step>/domains/{name} (ADR-041)"))),
        _ => return Err(ModelError(format!("{name} declares {} atStep values: one home per domain (ADR-041)", steps.len()))),
    };
    Ok(template.replace("{step}", &step).replace("{domain}", name))
}

/// #4995 (AC4) — ONE domain, built from its own rows: its classes (definesVocabulary),
/// each with its fields. The single place a domain is turned into classes; a product
/// and a domain unit both call it, passing the unit's settings (namespace, graph prefix).
pub fn domain_slice(store: &Store, dname: &str, composed: bool, unit: &str, declared: &[(String, String)]) -> Result<Domain, ModelError> {
    // #4519 — a class with no instancesGraph lives under the unit's own graph prefix
    let prefix = declared.iter().find(|(k, _)| k == "store.graph_prefix").map(|(_, v)| v.clone());
    // #4519 reopen — the unit's classes are named in its own namespace; none declared is refused
    let Some(ns) = declared.iter().find(|(k, _)| k == "model.namespace").map(|(_, v)| v.clone()) else {
        return Err(ModelError(format!("{unit} declares no model.namespace: add a Property row (c:{unit} c:hasProperty …)")));
    };
    let mut domain = Domain { name: dname.to_string(), composed, classes: Vec::new() };
    for c in select_iri(store, &format!("SELECT DISTINCT ?c WHERE {{ c:{dname} c:definesVocabulary ?c }} ORDER BY ?c"))? {
        let iri = &c["c"];
        if !iri.starts_with(&ns) {
            return Err(ModelError(format!(
                "{dname} defines {iri}, which is not in {unit}'s namespace {ns}: a product serves only its own classes")));
        }
        domain.classes.push(class(store, dname, iri, prefix.as_deref(), unit)?);
    }
    Ok(domain)
}

/// #4995 — the one path that turns domains into classes. A product and a domain both
/// come through here; the product adds only which domains it owns and composes.
fn build(store: &Store, name: &str, domains: &[(String, bool)]) -> Result<Product, ModelError> {
    let mut out = Product { name: name.to_string(), domains: Vec::new(), operations: Vec::new(), byte_ops: Vec::new(), redeem_ops: Vec::new(), domain_unit: false };
    let declared = settings(store, name)?;
    for (dname, composed) in domains {
        out.domains.push(domain_slice(store, dname, *composed, name, &declared)?);
    }
    // #4744 — an operation lives in one of the unit's own domains, or it is refused by name
    let prefix = declared.iter().find(|(k, _)| k == "store.graph_prefix").map(|(_, v)| v.clone());
    for o in select_iri(store, &format!(
        "SELECT ?o ?d ?seg ?h ?m ?ic WHERE {{ c:{name} c:servesOperation ?o . ?o c:homeDomain ?d ; c:operationPath ?seg ; c:handlerPath ?h \
           OPTIONAL {{ ?o c:operationMethod ?m }} OPTIONAL {{ ?o c:inputClass ?ic }} }} ORDER BY ?o"))? {
        let (oname, d) = (local_name(&o["o"]), local_name(&o["d"]));
        if !out.domains.iter().any(|x| x.name == d) {
            return Err(ModelError(format!("operation {oname} is homed in {d}, which {name} neither owns nor composes")));
        }
        // #5069 AC6 — a POST operation names the class its input is checked against; GET names none
        let method = o.get("m").cloned().unwrap_or_else(|| "GET".into());
        let input = match (method.as_str(), o.get("ic")) {
            ("GET", None) => None,
            ("GET", Some(_)) => return Err(ModelError(format!("operation {oname} is GET and names a c:inputClass: only a POST operation takes input"))),
            ("POST", Some(ic)) => Some(class(store, &d, ic, prefix.as_deref(), name)?),
            ("POST", None) => return Err(ModelError(format!("POST operation {oname} names no c:inputClass: its input is checked against one"))),
            (m, _) => return Err(ModelError(format!("operation {oname}: c:operationMethod \"{m}\" is not GET or POST"))),
        };
        out.operations.push(Operation { name: oname, domain: d, segment: o["seg"].clone(), handler: o["h"].clone(), method, input });
    }
    out.byte_ops = byte_ops(store, name, &out.domains, &declared)?;
    out.redeem_ops = redeem_ops(store, name, &out.domains)?;
    Ok(out)
}

/// #5069 AC1 — the unit's byte operations. Each is homed in one of its domains, names its
/// media types and a positive max size, and the unit declares where the bytes live
/// (`server.bytes_dir`); anything less is refused by name, never generated with a default.
fn byte_ops(store: &Store, name: &str, domains: &[Domain], declared: &[(String, String)]) -> Result<Vec<ByteOp>, ModelError> {
    let mut out = Vec::new();
    for o in select(store, &format!(
        "SELECT ?o ?d ?seg (SAMPLE(?mx) AS ?max) (GROUP_CONCAT(DISTINCT ?mt; SEPARATOR=\" \") AS ?types) WHERE {{ \
           c:{name} c:servesOperation ?o . ?o c:operationKind \"bytes\" ; c:homeDomain ?d ; c:operationPath ?seg . \
           OPTIONAL {{ ?o c:maxBytes ?mx }} OPTIONAL {{ ?o c:mediaType ?mt }} }} GROUP BY ?o ?d ?seg ORDER BY ?o"))? {
        let (oname, d) = (o["o"].clone(), o["d"].clone());
        let Some(home) = domains.iter().find(|x| x.name == d) else {
            return Err(ModelError(format!("operation {oname} is homed in {d}, which {name} neither owns nor composes")));
        };
        // Kade 11:23 — a byte route and a collection on one segment would clash: refused by name
        if home.classes.iter().any(|c| c.segment == o["seg"]) {
            return Err(ModelError(format!("byte operation {oname} uses segment {} in {d}, which a class there already serves", o["seg"])));
        }
        let max_bytes = o.get("max").and_then(|m| m.parse::<u64>().ok()).filter(|m| *m > 0)
            .ok_or_else(|| ModelError(format!("byte operation {oname} names no positive c:maxBytes")))?;
        let mut media_types: Vec<String> = o.get("types").map(|t| t.split_whitespace().map(String::from).collect()).unwrap_or_default();
        media_types.sort();
        if media_types.is_empty() {
            return Err(ModelError(format!("byte operation {oname} names no c:mediaType")));
        }
        out.push(ByteOp { name: oname, domain: d, segment: o["seg"].clone(), media_types, max_bytes });
    }
    if !out.is_empty() && !declared.iter().any(|(k, v)| k == "server.bytes_dir" && !v.is_empty()) {
        return Err(ModelError(format!("{name} serves byte operations but declares no server.bytes_dir: add a Property row (c:{name} c:hasProperty …)")));
    }
    Ok(out)
}

/// #5101 AC1 — the unit's redeem operations. Each is homed in one of its domains and names the
/// class it redeems and the four fields the update reads and writes; a missing row, a class
/// that is not in the home domain, or a field the class does not carry is refused by name,
/// never generated with a default.
fn redeem_ops(store: &Store, name: &str, domains: &[Domain]) -> Result<Vec<RedeemOp>, ModelError> {
    let mut out = Vec::new();
    for o in select_iri(store, &format!(
        "SELECT ?o ?d ?seg ?cls ?code ?status ?binds ?grants WHERE {{ \
           c:{name} c:servesOperation ?o . ?o c:operationKind \"redeem\" ; c:homeDomain ?d ; c:operationPath ?seg . \
           OPTIONAL {{ ?o c:redeemsClass ?cls }} OPTIONAL {{ ?o c:redeemCode ?code }} OPTIONAL {{ ?o c:redeemStatus ?status }} \
           OPTIONAL {{ ?o c:redeemBinds ?binds }} OPTIONAL {{ ?o c:redeemGrants ?grants }} }} ORDER BY ?o"))? {
        let (oname, d) = (local_name(&o["o"]), local_name(&o["d"]));
        let Some(home) = domains.iter().find(|x| x.name == d) else {
            return Err(ModelError(format!("operation {oname} is homed in {d}, which {name} neither owns nor composes")));
        };
        let need = |k: &str, row: &str| o.get(k).cloned().filter(|v| !v.is_empty())
            .ok_or_else(|| ModelError(format!("redeem operation {oname} names no c:{row}")));
        let cls = need("cls", "redeemsClass")?;
        let class = home.classes.iter().find(|c| c.name == local_name(&cls)).ok_or_else(|| ModelError(format!(
            "redeem operation {oname} redeems {}, which is not a class of {d}", local_name(&cls))))?;
        let field = |k: &str, row: &str| -> Result<String, ModelError> {
            let iri = need(k, row)?;
            if class.fields.iter().any(|f| f.iris.contains(&iri)) { Ok(iri) } else {
                Err(ModelError(format!("redeem operation {oname}: c:{row} {} is not a field of {}", local_name(&iri), class.name)))
            }
        };
        if home.classes.iter().any(|c| c.segment == o["seg"]) {
            return Err(ModelError(format!("redeem operation {oname} uses segment {} in {d}, which a class there already serves", o["seg"])));
        }
        out.push(RedeemOp {
            name: oname.clone(), domain: d.clone(), segment: o["seg"].clone(), class: class.name.clone(), graph: class.graph.clone(),
            code_field: field("code", "redeemCode")?, status_field: field("status", "redeemStatus")?,
            binds_field: field("binds", "redeemBinds")?, grants_field: field("grants", "redeemGrants")?,
        });
    }
    Ok(out)
}

fn class(store: &Store, domain: &str, iri: &str, prefix: Option<&str>, product: &str) -> Result<Class, ModelError> {
    let name = local_name(iri);
    let graph = match select(store, &format!(
        "SELECT ?g WHERE {{ ?s sh:targetClass <{iri}> ; c:instancesGraph ?g }} ORDER BY ?g LIMIT 1"))?
        .into_iter().next() {
        Some(r) => r["g"].clone(),
        None => match prefix {
            Some(p) => format!("{p}{domain}"),
            None => return Err(ModelError(format!(
                "{name} names no instancesGraph and {product} declares no store.graph_prefix: add one or the other"))),
        },
    };
    // #4766 — the shape says where its rows live; unsaid is the graph, an unknown store is refused
    let row_store = match select(store, &format!(
        "SELECT ?st WHERE {{ ?s sh:targetClass <{iri}> ; c:instancesStore ?st }} ORDER BY ?st LIMIT 1"))?
        .into_iter().next() {
        None => "graph".to_string(),
        Some(r) if r["st"] == "spine" || r["st"] == "graph" => r["st"].clone(),
        Some(r) => return Err(ModelError(format!("{name}: instancesStore \"{}\" is not one of graph, spine", r["st"]))),
    };
    let props = select_iri(store, &format!(
        "SELECT ?path (SAMPLE(?dt) AS ?datatype) (SAMPLE(?cl) AS ?class) (SAMPLE(?nk) AS ?nodeKind) \
         (MAX(?mn) AS ?min) (MIN(?mx) AS ?max) (SAMPLE(?lo) AS ?minIncl) (SAMPLE(?hi) AS ?maxIncl) \
         (SAMPLE(?mnl) AS ?minLen) (SAMPLE(?mxl) AS ?maxLen) (SAMPLE(?pat) AS ?pattern) WHERE {{ \
           <{iri}> rdfs:subClassOf* ?anc . ?s sh:targetClass ?anc ; sh:property ?p . ?p sh:path ?path . \
           OPTIONAL {{ ?p sh:datatype ?dt }} OPTIONAL {{ ?p sh:class ?cl }} OPTIONAL {{ ?p sh:nodeKind ?nk }} \
           OPTIONAL {{ ?p sh:minCount ?mn }} OPTIONAL {{ ?p sh:maxCount ?mx }} \
           OPTIONAL {{ ?p sh:minInclusive ?lo }} OPTIONAL {{ ?p sh:maxInclusive ?hi }} \
           OPTIONAL {{ ?p sh:minLength ?mnl }} OPTIONAL {{ ?p sh:maxLength ?mxl }} OPTIONAL {{ ?p sh:pattern ?pat }} \
         }} GROUP BY ?path ORDER BY ?path"))?;
    let mut fields = Vec::new();
    for p in props {
        let path = p["path"].clone();
        // #5065 AC3 — a path that is not an IRI (a blank-node sh:inversePath, Wine Diary's
        // one-rating-per-tasting) names no field: it used to become a field called `_:<hash>`,
        // a random name in every row (tastings; chorus value-streams, domains, services)
        if !path.starts_with("http") {
            continue;
        }
        let fname = local_name(&path);
        // sh:in in model order: a member's position is how many list cells precede it
        // #5100 — ?isIri tells an IRI member from a literal that merely looks like one
        let members: Vec<(String, bool)> = select_iri(store, &format!(
            "SELECT ?v ?isIri (COUNT(?mid) AS ?pos) WHERE {{ <{iri}> rdfs:subClassOf* ?anc . ?s sh:targetClass ?anc ; sh:property ?p . \
             ?p sh:path <{path}> ; sh:in ?l . ?l rdf:rest* ?mid . ?mid rdf:rest* ?node . ?node rdf:first ?v BIND(isIRI(?v) AS ?isIri) }} \
             GROUP BY ?v ?isIri ?node ORDER BY ?pos"))?
            .into_iter().map(|r| (r["v"].clone(), r["isIri"] == "true")).collect();
        // #5100 — IRI members: the API speaks their local names and writes the IRIs
        let iri_enum = !members.is_empty() && members.iter().all(|(_, i)| *i);
        let allowed: Vec<String> = members.iter().map(|(m, _)| if iri_enum { local_name(m) } else { m.clone() }).collect();
        let allowed_iris: Vec<String> = if iri_enum { members.into_iter().map(|(m, _)| m).collect() } else { Vec::new() };
        let is_link = p.contains_key("class") || p.get("nodeKind").is_some_and(|k| k.ends_with("#IRI"));
        let kind = if is_link {
            Kind::Link { class: p.get("class").map(|c| local_name(c)) }
        } else {
            Kind::Literal { datatype: p.get("datatype").map_or_else(|| "string".into(), |d| local_name(d)) }
        };
        fields.push(Field {
            iris: vec![path.clone()],
            name: fname,
            kind,
            required: p.get("min").and_then(|m| m.parse::<u32>().ok()).unwrap_or(0) > 0,
            // v1's rule, kept for route parity: only a LINK with no cap is many-valued;
            // an uncapped literal is served as one value
            many: is_link && p.get("max").and_then(|m| m.parse::<u32>().ok()).is_none_or(|m| m > 1),
            allowed,
            allowed_iris,
            checks: Checks {
                min_inclusive: p.get("minIncl").cloned(),
                max_inclusive: p.get("maxIncl").cloned(),
                min_length: p.get("minLen").and_then(|v| v.parse().ok()),
                max_length: p.get("maxLen").and_then(|v| v.parse().ok()),
                pattern: p.get("pattern").cloned(),
            },
        });
    }
    // #4995 — one field per local name (rdfs:label and chorus:label are both `label`):
    // merge their IRIs, the unit's namespace first, as athena-make serves them
    let ns = iri.rsplit_once(['#', '/']).map(|(n, _)| &iri[..n.len() + 1]).unwrap_or("");
    let mut merged: Vec<Field> = Vec::new();
    for f in fields {
        match merged.iter_mut().find(|m| m.name == f.name) {
            Some(m) => {
                m.iris.extend(f.iris);
                m.required |= f.required;
                m.many |= f.many;
                if m.allowed.is_empty() { m.allowed = f.allowed; m.allowed_iris = f.allowed_iris; }
                m.checks = std::mem::take(&mut m.checks).or(f.checks);
            }
            None => merged.push(f),
        }
    }
    for m in &mut merged {
        // #3749/#4291 (athena-make's rule) — label and comment are read from chorus: then
        // rdfs: and written under both, whichever the shape declared: rows the door wrote
        // under <ns>label before a shape named rdfs:label must still read back
        if (m.name == "label" || m.name == "comment") && !m.iris.is_empty() {
            for i in [format!("{ns}{}", m.name), format!("http://www.w3.org/2000/01/rdf-schema#{}", m.name)] {
                if !m.iris.contains(&i) { m.iris.push(i); }
            }
        }
        m.iris.sort_by_key(|i| (!i.starts_with(ns), i.clone()));
        m.iris.dedup();
    }
    let fields = merged;
    // #5065 AC4 — the cross-row rules: sh:sparql SELECTs, and caps on rows pointing here
    let sparql_rules = select(store, &format!(
        "SELECT ?sel (SAMPLE(?m) AS ?msg) WHERE {{ <{iri}> rdfs:subClassOf* ?anc . ?s sh:targetClass ?anc ; sh:sparql ?r . \
         ?r sh:select ?sel . OPTIONAL {{ ?r sh:message ?m }} }} GROUP BY ?sel ORDER BY ?sel"))?
        .into_iter().map(|r| (r["sel"].clone(), r.get("msg").cloned().unwrap_or_else(|| format!("{name} breaks a rule of its shape")))).collect();
    let inverse_max = select_iri(store, &format!(
        "SELECT ?pred (MIN(?mx) AS ?max) WHERE {{ <{iri}> rdfs:subClassOf* ?anc . ?s sh:targetClass ?anc ; sh:property ?p . \
         ?p sh:path ?b ; sh:maxCount ?mx . ?b sh:inversePath ?pred }} GROUP BY ?pred ORDER BY ?pred"))?
        .into_iter().filter_map(|r| Some((r["pred"].clone(), r.get("max")?.parse().ok()?))).collect();
    let readable_by = select_iri(store, &format!(
        "SELECT DISTINCT ?r WHERE {{ <{iri}> rdfs:subClassOf* ?anc . ?s sh:targetClass ?anc ; c:readableByRole ?r }} ORDER BY ?r"))?
        .into_iter().map(|r| r["r"].clone()).collect();
    // #5069 AC8 — each search path's steps in list order: a member's position is how many cells precede it
    let mut search_paths: Vec<Vec<(String, bool)>> = Vec::new();
    let mut current: Option<String> = None;
    for r in select_iri(store, &format!(
        "SELECT ?path ?step ?inv (COUNT(?mid) AS ?pos) WHERE {{ <{iri}> rdfs:subClassOf* ?anc . ?s sh:targetClass ?anc ; c:searchPath ?path . \
           ?path rdf:rest* ?mid . ?mid rdf:rest* ?node . ?node rdf:first ?step . OPTIONAL {{ ?step sh:inversePath ?inv }} }} \
         GROUP BY ?path ?step ?inv ?node ORDER BY ?path ?pos"))? {
        if current.as_deref() != Some(r["path"].as_str()) {
            current = Some(r["path"].clone());
            search_paths.push(Vec::new());
        }
        let step = match r.get("inv") {
            Some(p) => (p.clone(), true),
            None if r["step"].starts_with("http") => (r["step"].clone(), false),
            None => return Err(ModelError(format!("{name}: a c:searchPath step is neither an IRI nor [ sh:inversePath p ]"))),
        };
        search_paths.last_mut().expect("a path").push(step);
    }
    // review 19:21 — in the order of their steps, never the list node's random id, so the same
    // model always generates the same table
    search_paths.sort();
    for p in &search_paths {
        if p.last().is_some_and(|(_, inv)| *inv) {
            return Err(ModelError(format!("{name}: a c:searchPath must end on a step forward (onto the text), not an inverse one")));
        }
    }
    Ok(Class { segment: segment(domain, &name), name, graph, store: row_store, fields, sparql_rules, inverse_max, readable_by, search_paths })
}

/// The model's version (designing/data/model-version.ttl), so every response can say
/// which model it was generated from. "unclassified" when the model declares none.
pub fn model_version(store: &Store) -> Result<String, ModelError> {
    Ok(select(store, "SELECT ?v WHERE { c:model c:vocabVersion ?v } LIMIT 1")?
        .into_iter().next().map(|r| r["v"].clone()).unwrap_or_else(|| "unclassified".into()))
}

/// The settings a product's API reads, from its Property rows (#3433/#3435):
/// `c:<product> c:hasProperty ?p . ?p c:propertyKey ?k ; c:propertyValue ?v`.
/// Sorted by key. The runtime reads exactly these; nothing else is a setting.
pub fn settings(store: &Store, product: &str) -> Result<Vec<(String, String)>, ModelError> {
    Ok(select(store, &format!(
        "SELECT ?k ?v WHERE {{ c:{product} c:hasProperty ?p . ?p c:propertyKey ?k ; c:propertyValue ?v }} ORDER BY ?k"))?
        .into_iter().map(|r| (r["k"].clone(), r.get("v").cloned().unwrap_or_default())).collect())
}

/// The keys the generated runtime reads. A product whose model declares fewer cannot
/// be generated: the refusal names the missing key instead of a default being invented.
/// #4519 — `model.namespace`, `model.prefix` and `store.graph_prefix` make the API the
/// product's own: its terms, the short prefix callers may write, and where its rows live.
pub const RUNTIME_SETTINGS: &[&str] = &[
    "events.command", "identity.graph_prefix", "identity.issuer", "model.namespace", "model.prefix", "server.bind",
    "store.endpoint", "store.graph_prefix", "store.kind", "store.password_var", "store.path", "store.user_var",
];

pub fn missing_settings(declared: &[(String, String)]) -> Vec<&'static str> {
    RUNTIME_SETTINGS.iter().copied().filter(|k| !declared.iter().any(|(d, _)| d == k)).collect()
}

/// #4576 — a product the generator builds runs its own server, so it declares
/// `server.bind`. `model.namespace` alone is not enough: Athena declares it (#4519)
/// and is served by athena-make v1, never generated.
pub fn runs_own_server(declared: &[(String, String)]) -> bool {
    declared.iter().any(|(k, _)| k == "server.bind")
}

/// #4513 — one argument of a tool, from a ToolInput shape's property.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolArg {
    /// The JSON name the tool takes it by (sh:name).
    pub name: String,
    /// #4514 — no sh:maxCount: a list of values, in order (an athena verb's args).
    pub many: bool,
    pub datatype: String,
    pub required: bool,
    pub allowed: Vec<String>,
    pub description: String,
    /// #4515 — `chorus:namesRole "agent"|"peer"`: the value must be a role the
    /// roles door lists (the runner checks; the old server did it per tool).
    pub names_role: Option<String>,
    /// #4515 — sh:pattern: the regex every value must match (the runner checks
    /// it; before this athena-gen dropped it, so a shape's pattern was never enforced).
    pub pattern: Option<String>,
}

/// #4513 — a tool's arguments: every `c:ToolInput` shape in the model (a SHACL
/// node shape with no target class, so it never becomes a door collection),
/// its properties in sh:order. Sorted by shape name so the output is stable.
pub fn tool_inputs(store: &Store) -> Result<Vec<(String, Vec<ToolArg>)>, ModelError> {
    let shapes = select(store, "SELECT ?s WHERE { ?s a c:ToolInput , sh:NodeShape } ORDER BY ?s")?;
    let mut out = Vec::new();
    for s in shapes {
        let shape = s["s"].clone();
        let props = select(store, &format!(
            "SELECT ?path (SAMPLE(?n) AS ?name) (SAMPLE(?dt) AS ?datatype) (SAMPLE(?mn) AS ?min) (SAMPLE(?mx) AS ?max) \
                    (SAMPLE(?d) AS ?desc) (SAMPLE(?o) AS ?order) (SAMPLE(?r) AS ?role) (SAMPLE(?pat) AS ?pattern) WHERE {{ \
               c:{shape} sh:property ?p . ?p sh:path ?path . \
               OPTIONAL {{ ?p sh:name ?n }} OPTIONAL {{ ?p sh:datatype ?dt }} OPTIONAL {{ ?p sh:minCount ?mn }} OPTIONAL {{ ?p sh:maxCount ?mx }} \
               OPTIONAL {{ ?p sh:description ?d }} OPTIONAL {{ ?p sh:order ?o }} OPTIONAL {{ ?p c:namesRole ?r }} OPTIONAL {{ ?p sh:pattern ?pat }} \
             }} GROUP BY ?path"))?;
        let mut args: Vec<(i64, ToolArg)> = Vec::new();
        for p in props {
            let path = p["path"].clone();
            let allowed: Vec<String> = select(store, &format!(
                "SELECT ?v (COUNT(?mid) AS ?pos) WHERE {{ c:{shape} sh:property ?p . ?p sh:path c:{path} ; sh:in ?l . \
                 ?l rdf:rest* ?mid . ?mid rdf:rest* ?node . ?node rdf:first ?v }} GROUP BY ?v ?node ORDER BY ?pos"))?
                .into_iter().map(|r| r["v"].clone()).collect();
            let order = p.get("order").and_then(|o| o.parse::<f64>().ok()).unwrap_or(f64::MAX) as i64;
            args.push((order, ToolArg {
                name: p.get("name").cloned().unwrap_or(path),
                many: !p.contains_key("max"),
                datatype: p.get("datatype").cloned().unwrap_or_else(|| "string".into()),
                required: p.get("min").and_then(|m| m.parse::<u32>().ok()).unwrap_or(0) > 0,
                allowed,
                description: p.get("desc").cloned().unwrap_or_default(),
                names_role: p.get("role").cloned(),
                pattern: p.get("pattern").cloned(),
            }));
        }
        args.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
        out.push((shape, args.into_iter().map(|(_, a)| a).collect()));
    }
    Ok(out)
}

/// #4444 reopen 2 — every AgentRuntime row, read generically: each literal
/// property by its local name, one value where the shape says sh:maxCount 1 and
/// a sorted list otherwise. A row missing a property the shape requires is
/// refused by name (nothing here knows which properties those are).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RuntimeTable {
    /// runtime name (the row's local name without "runtime-") → property → values
    pub runtimes: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    /// properties the shape allows at most once
    pub single: Vec<String>,
    /// principal name (without "principal-") → runtime name
    pub runs_on: BTreeMap<String, String>,
}

pub fn agent_runtimes(store: &Store) -> Result<RuntimeTable, ModelError> {
    let strip = |s: &str, p: &str| s.strip_prefix(p).unwrap_or(s).to_string();
    let mut t = RuntimeTable::default();
    let required: Vec<String> = select(store, "SELECT ?path WHERE { c:AgentRuntimeShape sh:property ?ps . ?ps sh:path ?path ; sh:minCount ?m FILTER(?m >= 1) }")?
        .into_iter().map(|r| r["path"].clone()).collect();
    t.single = select(store, "SELECT ?path WHERE { c:AgentRuntimeShape sh:property ?ps . ?ps sh:path ?path ; sh:maxCount 1 }")?
        .into_iter().map(|r| r["path"].clone()).collect();
    t.single.sort();
    // #4576 — a runtime's table is its configuration: the core attributes every
    // row carries (CoreShape's name and description, the DAL's dcterms stamps)
    // are about the row, not the program, and stay out of agent_runtimes.json.
    for r in select(store, "SELECT ?r ?p ?v WHERE { ?r a c:AgentRuntime ; ?p ?v FILTER(isLiteral(?v)) FILTER(!STRSTARTS(STR(?p), \"http://purl.org/dc/terms/\")) FILTER NOT EXISTS { c:CoreShape sh:property/sh:path ?p } }")? {
        let row = t.runtimes.entry(strip(&r["r"], "runtime-")).or_default();
        let key = if r["p"] == "label" { "label".to_string() } else { r["p"].clone() };
        row.entry(key).or_default().push(r["v"].clone());
    }
    for row in t.runtimes.values_mut() {
        for v in row.values_mut() { v.sort(); }
    }
    for (name, row) in &t.runtimes {
        let missing: Vec<&String> = required.iter().filter(|p| !row.contains_key(*p)).collect();
        if !missing.is_empty() {
            return Err(err(format!("AgentRuntime {name} is missing {}", missing.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "))));
        }
    }
    for r in select(store, "SELECT ?p ?r WHERE { ?p c:agentRuntime ?r }")? {
        let runtime = strip(&r["r"], "runtime-");
        if !t.runtimes.contains_key(&runtime) {
            return Err(err(format!("{} runs on {runtime}, which is not an AgentRuntime row", r["p"])));
        }
        t.runs_on.insert(strip(&r["p"], "principal-"), runtime);
    }
    Ok(t)
}
