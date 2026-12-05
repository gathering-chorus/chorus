// @domain: domains
// @test-type: unit — model slice read from a TTL fixture; no store, no services
//! #5069 AC2 (Kade 11:29) — a page is a product's, served under /<product>/. A domain's own
//! crate has no product prefix, so a domain that declares server.static_dir is refused by name
//! rather than served from a guessed root; the same domain without it generates.
use athena_gen::model::{domain, load};

const FIXTURE: &str = r#"
@prefix c: <https://jeffbridwell.com/chorus#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
c:cellar a c:Domain ; c:definesVocabulary c:Bin ; c:hasProperty c:ns, c:gp STATIC .
c:ns c:propertyKey "model.namespace" ; c:propertyValue "https://jeffbridwell.com/chorus#" .
c:gp c:propertyKey "store.graph_prefix" ; c:propertyValue "urn:cellar:" .
c:sd c:propertyKey "server.static_dir" ; c:propertyValue "/var/cellar/site" .
c:BinShape a sh:NodeShape ; sh:targetClass c:Bin ; sh:property [ sh:path c:label ; sh:datatype xsd:string ] .
"#;

fn read(with_static: bool) -> Result<athena_gen::model::Product, String> {
    let d = std::env::temp_dir().join(format!("athena-gen-static-5069-{}-{with_static}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("m.ttl");
    std::fs::write(&f, FIXTURE.replace("STATIC", if with_static { ", c:sd" } else { "" })).unwrap();
    let (store, _) = load(&[f]).unwrap();
    domain(&store, "cellar").map_err(|e| e.0)
}

#[test]
fn a_domain_without_a_static_dir_generates() {
    assert!(read(false).unwrap().domain_unit);
}

/// NEGATIVE PROOF: the same domain declaring server.static_dir is refused by name.
#[test]
fn negative_proof_a_domain_with_a_static_dir_is_refused() {
    let err = read(true).unwrap_err();
    assert!(err.contains("cellar") && err.contains("server.static_dir") && err.contains("/<product>/"), "{err}");
}
