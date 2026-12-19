// @domain: domains
//! #5076 — shared fixture + harness for the base-1/base-2 generated-product tests. A buildable wine
//! product with a byte operation (base-1 reads a photo) and an OpenAPI class whose served document's
//! `paths` keys name the configured base (base-2). Both AC test files run the product's OWN embedded base_1 / base_2 tests
//! through redeem_common's one-build-per-variant harness: a GLOBAL build lock and a per-key cache, so the
//! several variant builds reuse one warm `target/gen-check` instead of racing or rebuilding from cold.
#![allow(dead_code)]

/// A product with the full buildable settings, a byte op (photos) and an owned class (Bottle, which gets
/// an OpenAPI document). Not domain-unit, so base_1/base_2 run (not early-return).
pub const MODEL: &str = r#"
@prefix c: <https://jeffbridwell.com/chorus#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix wd: <https://wine.example/diary#> .
c:wine a c:Product ; c:hasDomain c:bottles ; c:servesOperation c:photos ;
  c:hasProperty c:s1, c:s2, c:s3, c:s4, c:s5, c:s6, c:s7, c:s8, c:s9, c:s10, c:s11, c:s12, c:s13 .
c:s1 c:propertyKey "model.namespace" ; c:propertyValue "https://wine.example/diary#" .
c:s2 c:propertyKey "model.prefix" ; c:propertyValue "wine" .
c:s3 c:propertyKey "store.graph_prefix" ; c:propertyValue "urn:wine:" .
c:s4 c:propertyKey "identity.graph_prefix" ; c:propertyValue "urn:wine:" .
c:s5 c:propertyKey "events.command" ; c:propertyValue "" .
c:s6 c:propertyKey "identity.issuer" ; c:propertyValue "http://127.0.0.1:9" .
c:s7 c:propertyKey "server.bind" ; c:propertyValue "127.0.0.1:0" .
c:s8 c:propertyKey "store.endpoint" ; c:propertyValue "" .
c:s9 c:propertyKey "store.kind" ; c:propertyValue "embedded" .
c:s10 c:propertyKey "store.password_var" ; c:propertyValue "" .
c:s11 c:propertyKey "store.path" ; c:propertyValue "" .
c:s12 c:propertyKey "store.user_var" ; c:propertyValue "" .
c:s13 c:propertyKey "server.bytes_dir" ; c:propertyValue "/tmp/wine-5076-bytes" .
c:bottles c:definesVocabulary wd:Bottle .
wd:BottleShape a sh:NodeShape ; sh:targetClass wd:Bottle ;
  sh:property [ sh:path wd:label ; sh:datatype xsd:string ] ;
  sh:property [ sh:path wd:ownedBy ; sh:nodeKind sh:IRI ] .
c:photos a c:Operation ; c:operationKind "bytes" ; c:homeDomain c:bottles ; c:operationPath "photos" ;
  c:mediaType "image/jpeg", "image/png" ; c:maxBytes 20000000 .
"#;

/// Generate the fixture product (with `swaps` applied to its generated source, `(file, old, new)`),
/// build it, run only the embedded test matching `filter`, and return the cargo-test output. Reuses
/// redeem_common's global build lock + warm target so sibling variant builds never race.
pub fn run(tag: &str, filter: &str, swaps: &[(&str, &str, &str)]) -> String {
    crate::redeem_common::generate_and_test(&format!("base5076-{tag}"), MODEL, "", filter, swaps)
}

/// A libtest line `test <name> ... ok` — the named embedded test ran and passed.
pub fn passed(text: &str, name: &str) -> bool {
    text.lines().any(|l| l.contains(name) && l.trim_end().ends_with("ok"))
}

/// A libtest line `test <name> ... FAILED` — the SAME named embedded test ran and failed (not just any
/// FAILED in the output, so a build error or an unrelated failure is not mistaken for the negative proof).
pub fn failed(text: &str, name: &str) -> bool {
    text.lines().any(|l| l.contains(name) && l.trim_end().ends_with("FAILED"))
}
