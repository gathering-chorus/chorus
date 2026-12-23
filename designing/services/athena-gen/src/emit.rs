// @domain: domains
//! #4490 — write a product's API crate from its slice of the model.
//!
//! Everything here is a pure function of the model: the same model gives the same
//! bytes (tested), so a regenerated crate shows a diff only when the model changed.

use crate::model::{Kind, Product};
use std::collections::BTreeMap;

const MAIN: &str = include_str!("../templates/main.rs");
const STORE: &str = include_str!("../templates/store.rs");
const SPINE: &str = include_str!("../templates/spine.rs");
const SPINE_LOG: &str = include_str!("../templates/spine_log.rs");
const SPINE_TESTS: &str = include_str!("../templates/spine_tests.rs");
const SETTINGS: &str = include_str!("../templates/settings.rs");
const AUTH: &str = include_str!("../templates/auth.rs");
const BYTES: &str = include_str!("../templates/bytes.rs");
const BACKUP: &str = include_str!("../templates/backup.rs");
const DROPS: &str = include_str!("../templates/drops.rs");
// #5155 AC2 (Silas 12-23 04:53) — the binary proof that a failed put-back stops the API
const DROPS_BIN_TEST: &str = include_str!("../templates/drops_bin_test.rs");
const REDEEM: &str = include_str!("../templates/redeem.rs");
const STATIC_FILES: &str = include_str!("../templates/static_files.rs");
const REQLOG: &str = include_str!("../templates/reqlog.rs");
const RULES: &str = include_str!("../templates/rules.rs");
const CHECKS: &str = include_str!("../templates/checks.rs");
const REQUIREMENTS: &str = include_str!("../templates/requirements_tests.rs");
const MODEL_TEST: &str = include_str!("../templates/model_test.rs");
const EMBEDDED_TESTS: &str = include_str!("../templates/embedded_tests.rs");
const DOOR_TESTS: &str = include_str!("../templates/door_tests.rs");
const PEOPLE: &str = include_str!("../templates/people.rs");

/// #5079 AC3 — main.rs's two people lines: the module, and the load before the store opens.
const PEOPLE_MOD: &str = "//@@people-mod@@\n";
const PEOPLE_LOAD: &str = "    //@@people-load@@\n";

/// #5101 AC6 — main.rs's identity guard: in a product that models a redeem operation, its
/// Principals are the sign-in allow-set and come only from the people file and the redeem, so no
/// generic write touches them, refused before anything is read or written. A product with no
/// redeem gets neither marker line, so it generates byte-identical to before (pulse, principles).
const GUARD_FN_MARK: &str = "//@@identity-guard-fn@@\n";
const GUARD_MARK: &str = "    //@@identity-guard@@\n";
const GUARD_FN: &str = "/// #5101 AC6 — true for the identity class (Principal): this product redeems invites, so its\n\
/// Principals come only from the people file and the redeem.\n\
pub fn identity_write_refused(class: &ClassDef) -> bool {\n    class.name == \"Principal\"\n}\n\n";
const GUARD: &str = "    // #5101 AC6 — refused here, before anything is read or written (never written, then undone)\n    \
if identity_write_refused(class) {\n        \
rules::event(&ctx.events, &caller.principal, method, class, name.unwrap_or(\"\"), \"identity-class\");\n        \
return error(403, \"identity-class\", &format!(\"a {} is made by the people file or an invite's redeem, never by this route\", class.name));\n    }\n";

/// #5101 AC7 — generic routes never set a redeem's outcome: the bound field (becomes) is the
/// redeem's alone, nothing sets the status to accepted, nothing puts it back to pending once it
/// has left pending, and a decided invite is never replaced whole. Removed stays allowed.
const OUTCOME_MARK: &str = "    //@@redeem-outcome-guard@@\n";
const OUTCOME: &str = r#"    // #5101 AC7 — a redeem's outcome is the redeem's: refused here, before anything is written
    for o in model::REDEEM_OPS.iter().filter(|o| o.class == class.name) {
        let local = |iri: &str| iri.rsplit(['#', '/']).next().unwrap_or("").to_string();
        let (binds, status) = (local(o.binds_field), local(o.status_field));
        let was = prior.as_ref().and_then(|r| r.get(&status)).and_then(Value::as_str).map(String::from);
        // a row with no status yet is not decided (review 09:26); a decided one can't lose its status
        let decided = was.as_deref().is_some_and(|w| !w.is_empty() && w != "pending");
        let to = obj.get(&status).and_then(Value::as_str);
        let cleared = obj.get(&status).is_some_and(Value::is_null);
        let refusal = if op != "delete" && obj.contains_key(&binds) { Some(format!("{binds} is set only by the invite's redeem")) }
            else if to == Some("accepted") { Some("only the invite's redeem accepts it".to_string()) }
            else if to == Some("pending") && decided { Some("a used or removed invite never goes back to pending".to_string()) }
            else if op == "replace" && decided { Some("a used or removed invite is never replaced whole".to_string()) }
            else if cleared && decided { Some("a used or removed invite keeps its status".to_string()) }
            else { None };
        if let Some(m) = refusal { rules::event(&ctx.events, &caller.principal, op, class, &name, "redeem-outcome"); return error(403, "redeem-outcome", &m); }
    }
"#;

/// #5101 reopen AC19 (Wren 11:59) — embedded_tests.rs in a product that redeems: the classes the
/// generated write tests leave out (freely_written) stay covered, each guard by its own test, by
/// name. A product with no redeem has neither guard, so it gets neither test (never a test that
/// loops over nothing and passes).
const REDEEM_TESTS_MARK: &str = "//@@redeem-guard-tests@@\n";
const REDEEM_TESTS: &str = r#"/// #5101 reopen AC19 — a generic write to the identity class is refused by name and writes nothing.
#[test]
fn a_member_cannot_write_the_identity_class() {
    let store = Sparql::over(Box::new(seeded()));
    let p = CLASSES.iter().find(|c| c.name == "Principal").expect("a redeem product models its Principal");
    let (code, out) = write(&ctx(&store), &caller("wren"), "POST", p, None, &json!({ "name": "mal" }).to_string());
    assert_eq!((code, out["error"].as_str()), (403, Some("identity-class")), "{out}");
    assert!(store.get(p, "mal").unwrap().is_none(), "a refused write wrote nothing");
}

/// #5101 reopen AC19 — a generic write setting a redeem's outcome (its status to accepted, with no
/// bound field, so only that branch can refuse it) is refused by name and writes nothing.
#[test]
fn a_member_cannot_set_a_redeem_outcome() {
    let store = Sparql::over(Box::new(seeded()));
    for o in crate::model::REDEEM_OPS {
        let local = |iri: &str| iri.rsplit(['#', '/']).next().unwrap_or("").to_string();
        let r = CLASSES.iter().find(|c| c.name == o.class).expect("the redeem's class");
        let mut b: serde_json::Map<String, Value> = serde_json::from_str(&body_for(r, "forged")).unwrap();
        b.remove(&local(o.binds_field));
        b.insert(local(o.status_field), json!("accepted"));
        let (code, out) = write(&ctx(&store), &caller("wren"), "POST", r, None, &Value::Object(b).to_string());
        assert_eq!((code, out["error"].as_str()), (403, Some("redeem-outcome")), "{out}");
        assert!(store.get(r, "forged").unwrap().is_none(), "a refused write wrote nothing");
    }
}

"#;

/// embedded_tests.rs, with the guard tests in a product that redeems.
pub fn embedded_rs(redeem: bool) -> String {
    assert_eq!(EMBEDDED_TESTS.matches(REDEEM_TESTS_MARK).count(), 1, "embedded_tests.rs: the guard-test marker moved");
    retag(&EMBEDDED_TESTS.replace(REDEEM_TESTS_MARK, if redeem { REDEEM_TESTS } else { "" }), UNPLACED)
}

/// #5101 AC10 — in a product that redeems invites, a grant opens a row (or a member's whole diary)
/// only while the grant's own owner owns it: a grant on your own row stops opening it when the row
/// is deleted and someone else makes one of the same name. The graph branch is unchanged (a note on
/// #5101). A product with no redeem keeps today's filter byte for byte.
const SEEN_GRANT: &str = "?perm a <{NS}Permission> ; <{NS}agent> <{viewer}> ; <{NS}accessTo> ?t ; <{NS}mode> ?m }} \\";
const SEEN_GRANT_OWNED: &str = "?perm a <{NS}Permission> ; <{NS}agent> <{viewer}> ; <{NS}accessTo> ?t ; <{NS}mode> ?m OPTIONAL {{ ?perm <{NS}ownedBy> ?pown }} }} \\";
const SEEN_BRANCHES: &str = "FILTER( (STR(?t) = STR(?s) || (BOUND(?own) && STR(?t) = STR(?own)) || STR(?t) = \\\"{graph}\\\")";
const SEEN_BRANCHES_OWNED: &str = "FILTER( ((BOUND(?own) && BOUND(?pown) && ?pown = ?own && (STR(?t) = STR(?s) || STR(?t) = STR(?own))) || STR(?t) = \\\"{graph}\\\")";

/// #5101 AC12 — spine::Routed forwards the redeem's one update to the graph store in a product that
/// redeems (else the trait default refuses every redeem there); others keep today's spine.rs.
const SPINE_RULE_HITS: &str = "    fn rule_hits(&self, q: &str) -> Result<usize, String> { self.graph.rule_hits(q) }\n";
const SPINE_REDEEM: &str = "    fn redeem_update(&self, u: &str) -> Result<(), String> { self.graph.redeem_update(u) }\n";

pub fn spine_rs(domain: &str, redeem: bool) -> String {
    if !redeem { return retag(SPINE, domain); }
    assert_eq!(SPINE.matches(SPINE_RULE_HITS).count(), 1, "spine.rs: Routed's rule_hits moved");
    retag(&SPINE.replace(SPINE_RULE_HITS, &format!("{SPINE_RULE_HITS}{SPINE_REDEEM}")), domain)
}

/// store.rs, with the grant-owner check in the visibility filter for a product that redeems.
pub fn store_rs(domain: &str, redeem: bool) -> String {
    if !redeem { return retag(STORE, domain); }
    assert_eq!(STORE.matches(SEEN_GRANT).count(), 1, "store.rs: the visibility grant pattern moved");
    assert_eq!(STORE.matches(SEEN_BRANCHES).count(), 1, "store.rs: the visibility branches moved");
    retag(&STORE.replace(SEEN_GRANT, SEEN_GRANT_OWNED).replace(SEEN_BRANCHES, SEEN_BRANCHES_OWNED), domain)
}

/// main.rs with or without the people load and the identity guard. Without, the marker lines go
/// entirely, so a product with no people file (pulse, principles) generates byte-identical to before #5079.
pub fn main_rs(domain: &str, with_people: bool, with_guard: bool) -> String {
    let (m, l) = if with_people {
        ("mod people;\n", "    // #5079 AC3 — this product's people load before the store opens for serving (see people.rs)\n    \
          match people::load_at_start(&s) {\n        Ok(m) => reqlog::log(\"info\", \"api.people\", &format!(\"{PRODUCT}-api: {m}\")),\n        \
          Err(m) => { reqlog::log(\"error\", \"api.refused\", &format!(\"{PRODUCT}-api: {m}; refusing to start\")); std::process::exit(2) }\n    }\n")
    } else { ("", "") };
    let (gf, g, oc) = if with_guard { (GUARD_FN, GUARD, OUTCOME) } else { ("", "", "") };
    retag(&MAIN.replace(PEOPLE_MOD, m).replace(PEOPLE_LOAD, l).replace(GUARD_FN_MARK, gf).replace(GUARD_MARK, g).replace(OUTCOME_MARK, oc), domain)
}

/// #5079 AC3 — people.rs: the loader, with the product's people file as a constant. Err when the
/// file cannot be held in a raw string.
pub fn people_rs(domain: &str, trig: &str) -> Result<String, String> {
    if trig.contains("\"####") { return Err("designing/data/people.trig contains \"####, which the generated constant cannot hold".into()); }
    Ok(format!("{}\n/// designing/data/people.trig, as generated. Change the file and regenerate; never edit here.\npub const PEOPLE: &str = r####\"{trig}\"####;\n", retag(PEOPLE, domain)))
}

/// #5079 AC3 — add the people load to a crate's files when the product has a people file.
pub fn add_people(files: &mut BTreeMap<String, String>, p: &Product, trig: &str) -> Result<(), String> {
    let domain = p.domains.first().map(|d| d.name.as_str()).unwrap_or("domains");
    if trig.trim().is_empty() { return Err("designing/data/people.trig is empty".into()); }
    files.insert("src/main.rs".into(), main_rs(domain, true, !p.redeem_ops.is_empty()));
    files.insert("src/people.rs".into(), people_rs(people_domain(p), trig)?);
    Ok(())
}

/// The crate's own version. Step 1 starts every product at 1.0.0; the bump rule
/// (#4478 Versions: removed field = major, added = minor) arrives with the diff check.
pub const CRATE_VERSION: &str = "1.0.0";

/// The shared token verifier, by path from `<step>/products/<product>/api/` (the
/// ADR-041 place for a product crate). A crate shipped away from this repo vendors it
/// (the export step, a later card).
pub const OIDC_PATH: &str = "../../../../platform/services/chorus-oidc";

/// The verifier's path from wherever the crate is written, so a crate placed at any
/// depth in the repo still finds it (Kade's review, #4490 run 1). The out folder must
/// sit inside the repo.
pub fn oidc_path(root: &std::path::Path, out: &std::path::Path) -> Result<String, String> {
    let root = std::fs::canonicalize(root).map_err(|e| format!("root: {e}"))?;
    std::fs::create_dir_all(out).map_err(|e| format!("out: {e}"))?;
    let out = std::fs::canonicalize(out).map_err(|e| format!("out: {e}"))?;
    let rel = out.strip_prefix(&root).map_err(|_| format!("{} is not inside {}", out.display(), root.display()))?;
    Ok(format!("{}platform/services/chorus-oidc", "../".repeat(rel.components().count())))
}

/// #4519 — the verifier's path from a crate written outside the Chorus repo (a product
/// repo like the wine diary): `--verifier <dir>` names the checkout of the shared
/// verifier. Build time only; the running API reaches no Chorus service.
pub fn verifier_path(verifier: &std::path::Path, out: &std::path::Path) -> Result<String, String> {
    let verifier = std::fs::canonicalize(verifier).map_err(|e| format!("verifier {}: {e}", verifier.display()))?;
    if !verifier.join("Cargo.toml").is_file() {
        return Err(format!("{} holds no Cargo.toml: not a verifier crate", verifier.display()));
    }
    std::fs::create_dir_all(out).map_err(|e| format!("out: {e}"))?;
    let out = std::fs::canonicalize(out).map_err(|e| format!("out: {e}"))?;
    let (a, b): (Vec<_>, Vec<_>) = (out.components().collect(), verifier.components().collect());
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let up = "../".repeat(a.len() - common);
    let down: Vec<String> = b[common..].iter().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    Ok(format!("{up}{}", down.join("/")))
}

/// StreamEvent → stream-event: the kind that prefixes a row's IRI (v1's mint rule).
pub fn kebab(class: &str) -> String {
    let mut out = String::new();
    for (i, ch) in class.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if i > 0 {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn setting<'a>(settings: &'a [(String, String)], key: &str) -> &'a str {
    settings.iter().find(|(k, _)| k == key).map_or("", |(_, v)| v.as_str())
}

fn lit(s: &str) -> String {
    format!("{s:?}")
}

pub fn model_rs(p: &Product, model_version: &str, settings: &[(String, String)]) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "//! {name}'s slice of the model. Generated by athena-gen — DO NOT EDIT; change the model.\n\n\
         pub const PRODUCT: &str = {pn};\npub const CRATE_VERSION: &str = env!(\"CARGO_PKG_VERSION\");\n\
         pub const API_VERSION: &str = \"v1\";\npub const MODEL_VERSION: &str = {mv};\npub const NS: &str = {ns};\n\
         pub const PREFIX: &str = {px};\npub const GRAPH_PREFIX: &str = {gp};\n\
         /// #4995 — true: this crate is one domain's, served at /<domain>/<segment>.\n\
         pub const DOMAIN_UNIT: bool = {du};\n\n\
         /// #4995 — the route a class is served at: /<domain>/<segment> in a domain's crate,\n\
         /// /<product>/<domain>/<segment> in a product's.\n\
         pub fn route_of(c: &ClassDef) -> String {{\n    \
         if DOMAIN_UNIT {{ format!(\"/{{}}/{{}}\", c.domain, c.segment) }} else {{ format!(\"/{{}}/{{}}/{{}}\", PRODUCT, c.domain, c.segment) }}\n}}\n\n",
        name = p.name, pn = lit(&p.name), mv = lit(model_version),
        // #4519 — the product's own namespace, prefix and graphs (generate refuses a
        // product that declares none, so these are never a Chorus default)
        ns = lit(setting(settings, "model.namespace")), px = lit(setting(settings, "model.prefix")),
        gp = lit(setting(settings, "store.graph_prefix")), du = p.domain_unit
    ));
    s.push_str("/// Declared settings and their defaults, from the product's Property rows (see settings.rs for the lookup order).\npub const SETTINGS: &[(&str, &str)] = &[\n");
    for (k, v) in settings {
        s.push_str(&format!("    ({}, {}),\n", lit(k), lit(v)));
    }
    s.push_str("];\n\n");
    s.push_str(
        "#[derive(Clone, Copy)]\npub struct FieldDef {\n    pub name: &'static str,\n    /// #4995 — every predicate IRI with this name, the namespace's first (read: first with a value; write: all)\n    pub iris: &'static [&'static str],\n    pub link: bool,\n    pub datatype: &'static str,\n    pub required: bool,\n    pub many: bool,\n    pub allowed: &'static [&'static str],\n    /// #5100 — sh:in over IRIs: the IRI written for each allowed name, same order (empty otherwise)\n    pub allowed_iris: &'static [&'static str],\n}\n\n\
         pub struct ClassDef {\n    pub domain: &'static str,\n    pub name: &'static str,\n    pub kind: &'static str,\n    pub plural: &'static str,\n    pub segment: &'static str,\n    pub graph: &'static str,\n    /// #4766 — where the rows live: \"graph\" or \"spine\" (the spine log, read from its end)\n    pub store: &'static str,\n    /// #4742 — homed in another product and composed here: read-only\n    pub composed: bool,\n    /// #5042 — the class's own OpenAPI document (surfaces/<Class>.openapi.json), served at\n    /// <route>/openapi.json; a composed class has none here (its home product serves it)\n    pub openapi: Option<&'static str>,\n    pub fields: &'static [FieldDef],\n}\n\n\
         pub const CLASSES: &[ClassDef] = &[\n",
    );
    for d in &p.domains {
        for c in &d.classes {
            // #5042 — embedded, so the served document is the file the generator wrote, never a second copy
            let openapi = if d.composed { "None".to_string() } else { format!("Some(include_str!({}))", lit(&format!("../surfaces/{}.openapi.json", c.name))) };
            s.push_str(&class_def(&d.name, d.composed, c, &c.segment, &openapi));
        }
    }
    s.push_str("];\n");
    // #5069 AC6 — each POST operation's input class: the shape its request body is checked against
    s.push_str("\n/// #5069 AC6 — a POST operation's input, by the operation's (domain, segment).\npub const INPUTS: &[ClassDef] = &[\n");
    for o in &p.operations {
        if let Some(c) = &o.input {
            s.push_str(&class_def(&o.domain, false, c, &o.segment, "None"));
        }
    }
    s.push_str("];\n");
    s.push_str(&model_rs_rules(p));
    s
}

/// One ClassDef literal (a served class, or a POST operation's input).
fn class_def(domain: &str, composed: bool, c: &crate::model::Class, segment: &str, openapi: &str) -> String {
    let mut s = format!(
        "    ClassDef {{\n        domain: {}, name: {}, kind: {}, plural: {}, segment: {}, graph: {}, store: {}, composed: {},\n        openapi: {},\n        fields: &[\n",
        lit(domain), lit(&c.name), lit(&kebab(&c.name)), lit(&crate::model::pluralize(&c.name)), lit(segment), lit(&c.graph), lit(&c.store), composed, openapi);
    for f in &c.fields {
        let allowed: Vec<String> = f.allowed.iter().map(|a| lit(a)).collect();
        s.push_str(&format!(
            "            FieldDef {{ name: {}, iris: &[{}], link: {}, datatype: {}, required: {}, many: {}, allowed: &[{}], allowed_iris: &[{}] }},\n",
            lit(&f.name),
            f.iris.iter().map(|i| lit(i)).collect::<Vec<_>>().join(", "),
            matches!(f.kind, Kind::Link { .. }),
            lit(match &f.kind { Kind::Literal { datatype } => datatype.as_str(), Kind::Link { .. } => "" }),
            f.required,
            f.many,
            allowed.join(", "),
            f.allowed_iris.iter().map(|i| lit(i)).collect::<Vec<_>>().join(", "),
        ));
    }
    s.push_str("        ],\n    },\n");
    s
}

/// model.rs after the classes: value rules, cross-row rules, and the operation tables.
fn model_rs_rules(p: &Product) -> String {
    let mut s = String::new();
    // #5065 AC6 — every field's value rules (bounds, lengths, pattern), as the model writes them
    s.push_str("\n/// #5065 AC6 — the value rules the model puts on fields (checks.rs applies them on every write).\npub const CHECKS: &[crate::checks::Check] = &[\n");
    // #5069 AC6 — a POST operation's input class carries its value rules too
    let inputs = p.operations.iter().filter_map(|o| o.input.as_ref());
    for c in p.domains.iter().filter(|d| !d.composed).flat_map(|d| d.classes.iter()).chain(inputs) {
        {
            for f in c.fields.iter().filter(|f| !f.checks.is_empty()) {
                let k = &f.checks;
                let opt = |v: &Option<String>| v.as_ref().map_or("None".to_string(), |x| format!("Some({})", lit(x)));
                let num = |v: Option<u32>| v.map_or("None".to_string(), |x| format!("Some({x})"));
                s.push_str(&format!(
                    "    crate::checks::Check {{ class: {}, field: {}, min_inclusive: {}, max_inclusive: {}, min_length: {}, max_length: {}, pattern: {} }},\n",
                    lit(&c.name), lit(&f.name), opt(&k.min_inclusive), opt(&k.max_inclusive), num(k.min_length), num(k.max_length), opt(&k.pattern)));
            }
        }
    }
    s.push_str("];\n");
    // #5065 AC4 — the cross-row rules: (class, sh:select, sh:message), and (class, predicate,
    // most rows that may point at one of its rows through it)
    s.push_str("\n/// #5065 AC4 — each class's sh:sparql rules: a write the SELECT answers for is refused and undone.\npub const SPARQL_RULES: &[(&str, &str, &str)] = &[\n");
    for c in p.domains.iter().filter(|d| !d.composed).flat_map(|d| &d.classes) {
        for (sel, msg) in &c.sparql_rules {
            s.push_str(&format!("    ({}, {}, {}),\n", lit(&c.name), lit(sel), lit(msg)));
        }
    }
    s.push_str("];\n\n/// #5069 AC11 — (class, role IRI): a caller holding the role reads every row of the class.\npub const ROLE_READS: &[(&str, &str)] = &[\n");
    for c in p.domains.iter().filter(|d| !d.composed).flat_map(|d| &d.classes) {
        for r in &c.readable_by {
            s.push_str(&format!("    ({}, {}),\n", lit(&c.name), lit(r)));
        }
    }
    s.push_str("];\n\n/// #5069 AC8 — (class, steps): a text search of the class also reads the text at each path's end; a step is (predicate, inverse).\npub const SEARCH_PATHS: &[(&str, &[(&str, bool)])] = &[\n");
    for c in p.domains.iter().filter(|d| !d.composed).flat_map(|d| &d.classes) {
        for path in &c.search_paths {
            let steps: Vec<String> = path.iter().map(|(p, inv)| format!("({}, {inv})", lit(p))).collect();
            s.push_str(&format!("    ({}, &[{}]),\n", lit(&c.name), steps.join(", ")));
        }
    }
    s.push_str("];\n\n/// #5065 AC4 — sh:inversePath caps: (class, predicate, most rows that may point at one row through it).\npub const INVERSE_MAX: &[(&str, &str, usize)] = &[\n");
    for c in p.domains.iter().filter(|d| !d.composed).flat_map(|d| &d.classes) {
        for (pred, max) in &c.inverse_max {
            s.push_str(&format!("    ({}, {}, {max}),\n", lit(&c.name), lit(pred)));
        }
    }
    s.push_str("];\n");
    // #5069 AC1 — the byte operations: (domain, segment, media types, max bytes)
    s.push_str("\n/// #5069 AC1 — a byte operation: POST/GET <route>/<sha256>, bytes under server.bytes_dir.\npub struct ByteOpDef {\n    pub domain: &'static str,\n    pub segment: &'static str,\n    pub media_types: &'static [&'static str],\n    pub max_bytes: u64,\n}\n\npub const BYTE_OPS: &[ByteOpDef] = &[\n");
    for o in &p.byte_ops {
        let types: Vec<String> = o.media_types.iter().map(|t| lit(t)).collect();
        s.push_str(&format!("    ByteOpDef {{ domain: {}, segment: {}, media_types: &[{}], max_bytes: {} }},\n",
            lit(&o.domain), lit(&o.segment), types.join(", "), o.max_bytes));
    }
    s.push_str("];\n");
    // #5101 — the redeem operations: (domain, segment, class, graph, the four field IRIs)
    s.push_str("\n/// #5101 — a redeem operation: POST <route>/check and <route>/redeem, the code in the body.\npub struct RedeemOpDef {\n    pub domain: &'static str,\n    pub segment: &'static str,\n    pub class: &'static str,\n    pub graph: &'static str,\n    pub code_field: &'static str,\n    pub status_field: &'static str,\n    pub binds_field: &'static str,\n    pub grants_field: &'static str,\n}\n\npub const REDEEM_OPS: &[RedeemOpDef] = &[\n");
    for o in &p.redeem_ops {
        s.push_str(&format!("    RedeemOpDef {{ domain: {}, segment: {}, class: {}, graph: {}, code_field: {}, status_field: {}, binds_field: {}, grants_field: {} }},\n",
            lit(&o.domain), lit(&o.segment), lit(&o.class), lit(&o.graph), lit(&o.code_field), lit(&o.status_field), lit(&o.binds_field), lit(&o.grants_field)));
    }
    s.push_str("];\n");
    s
}

fn cargo_toml(p: &Product, oidc: &str) -> String {
    format!(
        "# Generated by athena-gen (#4490) — DO NOT EDIT; change the model or the generator.\n\
         [package]\nname = \"{n}-api\"\nversion = \"{CRATE_VERSION}\"\nedition = \"2021\"\n\
         description = \"The {n} product's API, generated from the Chorus model.\"\n\n\
         [dependencies]\nchorus-oidc = {{ path = \"{oidc}\" }}\nserde_json = \"1\"\ntiny_http = \"0.12\"\noxigraph = \"=0.5.11\"\nregex = \"1\"\nsha2 = \"0.10\"\nureq = {{ version = \"2\", features = [\"json\"] }}\n\n\
         [[bin]]\nname = \"{n}-api\"\npath = \"src/main.rs\"\n",
        n = p.name
    )
}

/// #5097 — the home of a generated test that proves no product domain: the tests domain,
/// the crawler's own home for the unplaced (chorus-crawl `cases::UNPLACED_HOME`). The
/// product's first domain is never a test's domain by default: that labelled every Wine
/// Diary template test "access" (17 of 30, 2026-12-06).
pub const UNPLACED: &str = "tests";

/// #5097 — the domain each generated test proves, read from the model: bytes.rs proves the
/// product's byte Operation, so it carries that Operation's home domain; people.rs proves who
/// may sign in, so it carries the domain that defines Principal. Every other test template
/// (requirements, door, embedded, spine, reqlog, static_files, the model test) proves the
/// generator's own behavior, no product domain, so it carries `UNPLACED`.
pub fn bytes_domain(p: &Product) -> &str {
    p.byte_ops.first().map(|o| o.domain.as_str()).unwrap_or(UNPLACED)
}

/// #5097 — see `bytes_domain`.
pub fn people_domain(p: &Product) -> &str {
    p.domains
        .iter()
        .find(|d| d.classes.iter().any(|c| c.name == "Principal"))
        .map(|d| d.name.as_str())
        .unwrap_or(UNPLACED)
}

/// A template is tagged with the generator's own domain; the copy in a product's crate
/// carries the domain given here instead, so the crawler places it (#4419, #5097).
fn retag(template: &str, domain: &str) -> String {
    let body = template.strip_prefix("// @domain: domains\n").unwrap_or(template);
    format!("// @domain: {domain}\n{body}")
}

/// Every file of the product's crate, keyed by path inside the crate, for a crate at
/// the ADR-041 product depth.
pub fn crate_files(p: &Product, model_version: &str, settings: &[(String, String)]) -> BTreeMap<String, String> {
    crate_files_with(p, model_version, settings, OIDC_PATH)
}

/// The same, with the verifier's path worked out from where the crate is written.
pub fn crate_files_with(p: &Product, model_version: &str, settings: &[(String, String)], oidc: &str) -> BTreeMap<String, String> {
    crate_files_ops(p, model_version, settings, oidc, &[])
}

/// The same, with each operation's handler path (from `handler_path`).
pub fn crate_files_ops(p: &Product, model_version: &str, settings: &[(String, String)], oidc: &str, handlers: &[(String, String)]) -> BTreeMap<String, String> {
    let domain = p.domains.first().map(|d| d.name.as_str()).unwrap_or("domains");
    let mut out = BTreeMap::new();
    out.insert("Cargo.toml".into(), cargo_toml(p, oidc));
    out.insert("src/auth.rs".into(), retag(AUTH, domain));
    out.insert("src/backup.rs".into(), retag(BACKUP, UNPLACED));
    out.insert("src/drops.rs".into(), retag(DROPS, UNPLACED));
    out.insert("src/bytes.rs".into(), retag(BYTES, bytes_domain(p)));
    out.insert("src/redeem.rs".into(), retag(REDEEM, UNPLACED));
    out.insert("src/static_files.rs".into(), retag(STATIC_FILES, UNPLACED));
    out.insert("src/reqlog.rs".into(), retag(REQLOG, UNPLACED));
    out.insert("src/main.rs".into(), main_rs(domain, false, !p.redeem_ops.is_empty()));
    out.insert("src/rules.rs".into(), retag(RULES, domain));
    out.insert("src/checks.rs".into(), retag(CHECKS, domain));
    out.insert("src/requirements_tests.rs".into(), retag(REQUIREMENTS, UNPLACED));
    out.insert("src/embedded_tests.rs".into(), embedded_rs(!p.redeem_ops.is_empty()));
    out.insert("src/door_tests.rs".into(), retag(DOOR_TESTS, UNPLACED));
    out.insert("tests/model.rs".into(), retag(MODEL_TEST, UNPLACED));
    out.insert("tests/drops_bin.rs".into(), retag(DROPS_BIN_TEST, UNPLACED).replace("@@PRODUCT@@", &p.name));
    out.insert("src/store.rs".into(), store_rs(domain, !p.redeem_ops.is_empty()));
    out.insert("src/spine.rs".into(), spine_rs(domain, !p.redeem_ops.is_empty()));
    out.insert("src/spine_log.rs".into(), retag(SPINE_LOG, domain));
    out.insert("src/spine_tests.rs".into(), retag(SPINE_TESTS, UNPLACED));
    out.insert("src/settings.rs".into(), retag(SETTINGS, domain));
    out.insert("src/model.rs".into(), format!("// @domain: {domain}\n{}", model_rs(p, model_version, settings)));
    out.insert("src/ops.rs".into(), format!("// @domain: {domain}\n{}", ops_rs(p, handlers)));
    out
}

/// #4513 — the tool runner's input table: one JSON Schema per ToolInput shape,
/// keyed by the shape's name. The runner reads this file; nothing in it is
/// hand-written.
pub fn tool_inputs_json(inputs: &[(String, Vec<crate::model::ToolArg>)]) -> String {
    use serde_json::{json, Map, Value};
    let mut table = Map::new();
    for (shape, args) in inputs {
        let mut props = Map::new();
        let mut required = Vec::new();
        for a in args {
            let ty = match a.datatype.as_str() {
                "boolean" => "boolean",
                "integer" | "int" | "long" | "nonNegativeInteger" | "positiveInteger" => "integer",
                "decimal" | "double" | "float" => "number",
                _ => "string",
            };
            let mut item = Map::new();
            item.insert("type".into(), json!(ty));
            if !a.allowed.is_empty() {
                item.insert("enum".into(), json!(a.allowed));
            }
            if let Some(re) = &a.pattern {
                item.insert("pattern".into(), json!(re));
            }
            // #4514 — no sh:maxCount: an ordered list of that type
            let mut p = if a.many { let mut m = Map::new(); m.insert("type".into(), json!("array")); m.insert("items".into(), Value::Object(item)); m } else { item };
            if !a.description.is_empty() {
                p.insert("description".into(), json!(a.description));
            }
            if let Some(r) = &a.names_role {
                p.insert("namesRole".into(), json!(r));
            }
            props.insert(a.name.clone(), Value::Object(p));
            if a.required {
                required.push(json!(a.name));
            }
        }
        table.insert(shape.clone(), json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false }));
    }
    let mut s = serde_json::to_string_pretty(&Value::Object(table)).unwrap_or_default();
    s.push('\n');
    s
}

/// #4444 reopen 2 — the runtime table chorus-principal and chorus-hook-shim
/// read (platform/services/shared/agent_runtimes.json). Generated from the
/// AgentRuntime rows; nothing in it is hand-written.
pub fn agent_runtimes_json(t: &crate::model::RuntimeTable) -> String {
    use serde_json::{json, Map, Value};
    let mut runtimes = Map::new();
    for (name, row) in &t.runtimes {
        let mut m = Map::new();
        for (k, v) in row {
            let one = k == "label" || t.single.iter().any(|s| s == k);
            m.insert(k.clone(), if one && v.len() == 1 { json!(v[0]) } else { json!(v) });
        }
        runtimes.insert(name.clone(), Value::Object(m));
    }
    let mut s = serde_json::to_string_pretty(&json!({ "runtimes": runtimes, "runsOn": t.runs_on })).unwrap_or_default();
    s.push('\n');
    s
}

/// #4742 — every route the product serves: `/<product>/<domain>/<collection>`.
/// #4995 — a domain's own crate drops the product level: `/<domain>/<collection>`.
pub fn routes(p: &Product) -> Vec<String> {
    let base = |d: &str| if p.domain_unit { format!("/{d}") } else { format!("/{}/{d}", p.name) };
    // #4757 — no root header: pulse serves its header from its sources (:3475/pulse)
    p.domains.iter().flat_map(|d| d.classes.iter().map(move |c| format!("{}/{}", base(&d.name), c.segment)))
        .chain(p.operations.iter().map(|o| format!("{}/{}", base(&o.domain), o.segment)))
        .chain(p.byte_ops.iter().map(|o| format!("{}/{}", base(&o.domain), o.segment)))
        // #5134 reopen (R2) — redeem routes are served too; without them old_routes (which reads every
        // domain+segment line, RedeemOpDef included) sees the redeem route as dropped on an unchanged
        // regen (the 12-08 false flag that forced --drop on the live invite route).
        .chain(p.redeem_ops.iter().map(|o| format!("{}/{}", base(&o.domain), o.segment)))
        .collect()
}

/// #4744 — an operation's handler, as a path from the crate's `src/` (where `ops.rs` names
/// it). A handler that is not in the repo is refused by name: nothing is generated around it.
pub fn handler_path(root: &std::path::Path, out: &std::path::Path, op: &crate::model::Operation) -> Result<String, String> {
    // a handler is a repo file: a path that climbs out of the repo is refused (Silas's review)
    if op.handler.starts_with('/') || op.handler.split('/').any(|c| c == "..") {
        return Err(format!("operation {} names handler {}, which is not a path inside the repo", op.name, op.handler));
    }
    let h = root.join(&op.handler);
    if !h.is_file() {
        return Err(format!("operation {} names handler {}, which does not exist", op.name, op.handler));
    }
    let h = std::fs::canonicalize(&h).map_err(|e| format!("handler: {e}"))?;
    std::fs::create_dir_all(out.join("src")).map_err(|e| format!("out: {e}"))?;
    let src = std::fs::canonicalize(out.join("src")).map_err(|e| format!("out: {e}"))?;
    let (a, b): (Vec<_>, Vec<_>) = (src.components().collect(), h.components().collect());
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let down: Vec<String> = b[common..].iter().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    Ok(format!("{}{}", "../".repeat(a.len() - common), down.join("/")))
}

/// #4744 — `src/ops.rs`: one module per operation, from its handler's path, and the
/// dispatch the product's routes call. Each handler is `pub fn run(ctx, rest, query)`.
pub fn ops_rs(p: &Product, handler_paths: &[(String, String)]) -> String {
    let mut s = String::from("//! The product's operations. Generated by athena-gen — DO NOT EDIT; change the model.\n\nuse serde_json::Value;\n\n");
    for (name, path) in handler_paths {
        s.push_str(&format!("#[path = {}]\npub mod {};\n", lit(path), name.replace('-', "_")));
    }
    // an operation generated with no handler path fails the crate's build by name, never routes to nothing
    for o in p.operations.iter().filter(|o| !handler_paths.iter().any(|(n, _)| *n == o.name.replace('-', "_"))) {
        s.push_str(&format!("compile_error!({});\n", lit(&format!("operation {} has no handler: generate with its handlerPath", o.name))));
    }
    let (gets, posts): (Vec<_>, Vec<_>) = p.operations.iter().partition(|o| o.method != "POST");
    let pairs = |ops: &[&crate::model::Operation]| ops.iter().map(|o| format!("({}, {})", lit(&o.domain), lit(&o.segment))).collect::<Vec<_>>().join(", ");
    s.push_str(&format!("\n/// Is `/<product>/<domain>/<segment>` a GET operation?\npub fn has(domain: &str, segment: &str) -> bool {{\n    let ops: &[(&str, &str)] = &[{}];\n    ops.contains(&(domain, segment))\n}}\n", pairs(&gets)));
    s.push_str(&format!("\n/// #5069 AC6 — is `/<product>/<domain>/<segment>` a POST operation?\npub fn has_post(domain: &str, segment: &str) -> bool {{\n    let ops: &[(&str, &str)] = &[{}];\n    ops.contains(&(domain, segment))\n}}\n", pairs(&posts)));
    s.push_str("\n/// The GET operation served at `/<product>/<domain>/<segment>[/<rest>…]`, if any.\npub fn route(ctx: &crate::Ctx, domain: &str, segment: &str, rest: &[&str], query: &str) -> Option<(u16, Value)> {\n    match (domain, segment) {\n");
    for o in &gets {
        s.push_str(&format!("        ({}, {}) => Some({}::run(ctx, rest, query)),\n", lit(&o.domain), lit(&o.segment), o.name.replace('-', "_")));
    }
    s.push_str("        _ => { let _ = (ctx, rest, query); None }\n    }\n}\n");
    // #5069 AC6 — a POST operation: its handler turns the checked input into the rows to create
    s.push_str("\n/// #5069 AC6 — the POST operation at `/<product>/<domain>/<segment>`: its handler's `post(ctx, caller, input)`\n/// answers the rows to create (written all or none through the batch), or a refusal.\npub fn route_post(ctx: &crate::Ctx, caller: &str, domain: &str, segment: &str, input: &serde_json::Map<String, Value>) -> Option<Result<Vec<Value>, (u16, String)>> {\n    match (domain, segment) {\n");
    for o in &posts {
        s.push_str(&format!("        ({}, {}) => Some({}::post(ctx, caller, input)),\n", lit(&o.domain), lit(&o.segment), o.name.replace('-', "_")));
    }
    s.push_str("        _ => { let _ = (ctx, caller, input); None }\n    }\n}\n");
    s
}

/// #4742 gap 8 (#4708) — the routes an already generated crate serves (read from its
/// model.rs) that `p` would no longer serve. A class that falls out of the model is named,
/// never dropped silently.
pub fn dropped_routes(old_model_rs: &str, p: &Product) -> Vec<String> {
    let now = routes(p);
    old_routes(old_model_rs, &p.name).into_iter().filter(|r| !now.contains(r)).collect()
}

/// The routes a generated model.rs serves, read from its ClassDef lines. Empty when the text
/// holds none it can read; generate treats that as a refusal, never as "nothing dropped".
pub fn old_routes(model_rs: &str, product: &str) -> Vec<String> {
    let quoted = |line: &str, key: &str| {
        let rest = &line[line.find(&format!("{key}: \""))? + key.len() + 3..];
        Some(rest[..rest.find('"')?].to_string())
    };
    // #4995 — a domain's crate served /<domain>/<segment>; read the shape the old crate had
    let domain_unit = model_rs.contains("pub const DOMAIN_UNIT: bool = true");
    model_rs
        .lines()
        .filter_map(|l| {
            let (d, seg) = (quoted(l, "domain")?, quoted(l, "segment")?);
            Some(if domain_unit { format!("/{d}/{seg}") } else { format!("/{product}/{d}/{seg}") })
        })
        .collect()
}
