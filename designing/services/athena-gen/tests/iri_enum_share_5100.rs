// @domain: domains
// @test-type: unit — the generated read filter (templates/store.rs seen_by, as written) run in an
// in-memory oxigraph store; no product crate build
// @card: #5100
// @owner: silas
//! #5100 AC2 — a Read Permission written the way the generated API now writes it (mode as the
//! acl:Read IRI) opens the shared row for the grantee under the generated read filter.
//! NEGATIVE PROOF: the same Permission with mode written the old way, as the literal "Read",
//! opens nothing: the grantee is shown no row (the 12-07 #5088 failure, reproduced).
use oxigraph::sparql::{QueryResults, SparqlEvaluator};
use oxigraph::store::Store;

const NS: &str = "https://wine.example/diary#";
const G: &str = "urn:wine:wines";

/// templates/store.rs `seen_by`, read from the template and rendered as format! would.
fn seen_by(viewer: &str, graph: &str) -> String {
    let t = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/templates/store.rs")).unwrap();
    let start = t.find("pub fn seen_by").expect("templates/store.rs has no seen_by: the guard's target moved");
    let body = &t[start..];
    let lit = &body[body.find("format!(").unwrap() + 8..];
    let lit = &lit[lit.find('"').unwrap() + 1..];
    let end = lit.find("\"\n    )").expect("seen_by's format! literal");
    let mut s = String::new();
    let mut lines = lit[..end].split("\\\n");
    s.push_str(lines.next().unwrap());
    for l in lines { s.push_str(l.trim_start()); }
    s.replace("\\\"", "\"").replace("{{", "\u{1}").replace("}}", "\u{2}")
        .replace("{NS}", NS).replace("{viewer}", viewer).replace("{graph}", graph)
        .replace('\u{1}', "{").replace('\u{2}', "}")
}

fn seen(mode_term: &str) -> Vec<String> {
    let store = Store::new().unwrap();
    let data = format!(
        "GRAPH <{G}> {{ <{NS}wine-r1> a <{NS}Wine> ; <{NS}ownedBy> <{NS}principal-art> . }} \
         GRAPH <urn:wine:access> {{ <{NS}permission-p1> a <{NS}Permission> ; <{NS}agent> <{NS}principal-jen> ; \
           <{NS}accessTo> \"{NS}principal-art\"^^<http://www.w3.org/2001/XMLSchema#anyURI> ; <{NS}mode> {mode_term} ; \
           <{NS}ownedBy> <{NS}principal-art> . }}");
    store.update(&format!("INSERT DATA {{ {data} }}")).unwrap();
    let q = format!("SELECT ?s WHERE {{ GRAPH <{G}> {{ ?s a <{NS}Wine> }} {} }}", seen_by(&format!("{NS}principal-jen"), G));
    let QueryResults::Solutions(sol) = SparqlEvaluator::new().parse_query(&q).unwrap().on_store(&store).execute().unwrap() else { panic!() };
    sol.map(|s| s.unwrap().get("s").unwrap().to_string()).collect()
}

#[test]
fn a_share_written_as_the_acl_read_iri_opens_the_wine_5100() {
    assert_eq!(seen("<http://www.w3.org/ns/auth/acl#Read>"), [format!("<{NS}wine-r1>")]);
}

#[test]
fn negative_proof_a_share_written_as_the_literal_read_opens_nothing_5100() {
    assert!(seen("\"Read\"").is_empty(), "the old literal form must not open the wine");
}
