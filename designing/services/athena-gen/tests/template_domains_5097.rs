// @domain: domains
// @test-type: unit — model slice read from a TTL fixture; pure emission, nothing is built
// @card: #5097
//! #5097 — a generated test carries the domain it proves, never the product's first domain.
//! Wine Diary's first domain is access, and athena-gen stamped every template test with it:
//! 17 of 30 Wine Diary test files read "access" (2026-12-06), so the covers-share gate refused
//! the crawl. bytes.rs proves the byte Operation (its home domain), people.rs proves sign-in
//! (the domain defining Principal), and the rest prove the generator itself: the tests domain.
use athena_gen::emit::{add_people, crate_files, UNPLACED};
use athena_gen::model::{load, product};
use std::path::PathBuf;

/// First domain `access`, as Wine Diary's is; Principal lives in `members`, so a people.rs
/// tagged access would be the first-domain default, not the model.
const FIXTURE: &str = r#"
@prefix c: <https://jeffbridwell.com/chorus#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
c:wine a c:Product ; c:hasDomain c:access, c:members, c:bottles ; c:hasProperty c:gp, c:ns, c:bd ; c:servesOperation c:photos .
c:gp c:propertyKey "store.graph_prefix" ; c:propertyValue "urn:wine:" .
c:ns c:propertyKey "model.namespace" ; c:propertyValue "https://jeffbridwell.com/chorus#" .
c:bd c:propertyKey "server.bytes_dir" ; c:propertyValue "/var/wine/bytes" .
c:access c:definesVocabulary c:Invite .
c:members c:definesVocabulary c:Principal .
c:bottles c:definesVocabulary c:Bottle .
c:InviteShape a sh:NodeShape ; sh:targetClass c:Invite ; sh:property [ sh:path c:label ; sh:datatype xsd:string ] .
c:PrincipalShape a sh:NodeShape ; sh:targetClass c:Principal ; sh:property [ sh:path c:label ; sh:datatype xsd:string ] .
c:BottleShape a sh:NodeShape ; sh:targetClass c:Bottle ; sh:property [ sh:path c:label ; sh:datatype xsd:string ] .
c:photos a c:Operation ; c:operationKind "bytes" ; c:homeDomain c:bottles ; c:operationPath "photos" ;
  c:mediaType "image/jpeg" ; c:maxBytes 20000000 .
"#;

/// The generated files that hold tests, and the domain each proves.
const TESTS_PROVE_THE_GENERATOR: &[&str] = &[
    "src/requirements_tests.rs",
    "src/embedded_tests.rs",
    "src/door_tests.rs",
    "src/spine_tests.rs",
    "src/reqlog.rs",
    "src/static_files.rs",
    "tests/model.rs",
    "tests/drops_bin.rs",
];

fn read(ttl: &str, name: &str) -> athena_gen::model::Product {
    // one directory per call: the tests run in parallel and several read the same fixture
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("athena-gen-5097-{}-{name}-{n}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let f: PathBuf = d.join("m.ttl");
    std::fs::write(&f, ttl).unwrap();
    let (store, _) = load(&[f]).unwrap();
    product(&store, "wine").map_err(|e| e.0).unwrap()
}

fn tag(file: &str) -> &str {
    file.lines().next().and_then(|l| l.strip_prefix("// @domain: ")).unwrap_or("(none)")
}

fn files() -> std::collections::BTreeMap<String, String> {
    let p = read(FIXTURE, "files");
    assert_eq!(p.domains.first().map(|d| d.name.as_str()), Some("access"), "the fixture must put access first");
    let mut f = crate_files(&p, "1", &[]);
    add_people(&mut f, &p, "<urn:g> { <urn:s> <urn:p> <urn:o> . }").unwrap();
    f
}

#[test]
fn each_generated_test_carries_the_domain_it_proves_5097() {
    let f = files();
    for path in TESTS_PROVE_THE_GENERATOR {
        assert_eq!(tag(&f[*path]), UNPLACED, "{path}");
    }
    assert_eq!(tag(&f["src/bytes.rs"]), "bottles", "bytes.rs proves the byte Operation homed in bottles");
    assert_eq!(tag(&f["src/people.rs"]), "members", "people.rs proves sign-in: the domain defining Principal");
}

/// NEGATIVE PROOF: the first domain (access) is on no generated test. Before #5097 every one of
/// these read access (emit.rs `domain = p.domains.first()`).
#[test]
fn negative_proof_no_generated_test_takes_the_first_domain_5097() {
    let f = files();
    let mut tests: Vec<&str> = TESTS_PROVE_THE_GENERATOR.to_vec();
    tests.extend(["src/bytes.rs", "src/people.rs"]);
    let first: Vec<&str> = tests.into_iter().filter(|p| tag(&f[*p]) == "access").collect();
    assert!(first.is_empty(), "first-domain tag on: {first:?}");
}

/// With no byte Operation and no Principal, bytes.rs and people.rs fall to the tests domain,
/// never to the first domain.
#[test]
fn no_operation_and_no_principal_fall_to_tests_5097() {
    let ttl = FIXTURE
        .replace(" ; c:servesOperation c:photos", "")
        .replace("c:members c:definesVocabulary c:Principal .", "c:members c:definesVocabulary c:Member .")
        .replace("sh:targetClass c:Principal", "sh:targetClass c:Member");
    let p = read(&ttl, "bare");
    let mut f = crate_files(&p, "1", &[]);
    add_people(&mut f, &p, "<urn:g> { <urn:s> <urn:p> <urn:o> . }").unwrap();
    assert_eq!(tag(&f["src/bytes.rs"]), UNPLACED);
    assert_eq!(tag(&f["src/people.rs"]), UNPLACED);
}
