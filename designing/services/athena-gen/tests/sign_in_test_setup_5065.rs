// @domain: domains
// @test-type: unit — the generator's output text for a fixture product; the generated crate's
// own test (embedded_tests::sign_in_reads_this_store_not_a_remote_one) runs in that crate
//! #5065 AC2 — a generated API's sign-in test does the identity setup its main() does, from
//! one generated function. Wine Diary's test skipped it, read Chorus's people and failed
//! (49/50). NEGATIVE PROOF: the generated test also proves an empty store invites no one, and
//! a crate with a second, hand-rolled identity setup is named here.
use athena_gen::emit::crate_files;
use athena_gen::model::{load, model_version, product, settings};
use std::collections::BTreeMap;

const WINE: &str = r#"
@prefix c: <https://jeffbridwell.com/chorus#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix wd: <https://wine.example/diary#> .
c:wine a c:Product ; c:hasDomain c:cellar ; c:hasProperty c:w1, c:w2, c:w3, c:w4 .
c:w1 c:propertyKey "model.namespace" ; c:propertyValue "https://wine.example/diary#" .
c:w2 c:propertyKey "model.prefix" ; c:propertyValue "wine" .
c:w3 c:propertyKey "store.graph_prefix" ; c:propertyValue "urn:wine:" .
c:w4 c:propertyKey "identity.graph_prefix" ; c:propertyValue "urn:wine:" .
c:cellar c:definesVocabulary wd:Bottle .
wd:BottleShape a sh:NodeShape ; sh:targetClass wd:Bottle ;
  sh:property [ sh:path wd:vintage ; sh:datatype xsd:integer ] .
"#;

fn files() -> BTreeMap<String, String> {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("athena-gen-5065-ac2-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("m.ttl"), WINE).unwrap();
    let (store, _) = load(&[dir.join("m.ttl")]).unwrap();
    let p = product(&store, "wine").unwrap();
    crate_files(&p, &model_version(&store).unwrap(), &settings(&store, "wine").unwrap())
}

/// Where a crate sets its identity model: every `identity_model::configure(` in its sources.
fn setups(files: &BTreeMap<String, String>) -> Vec<String> {
    files.iter().filter(|(p, _)| p.starts_with("src/"))
        .flat_map(|(p, t)| t.lines().enumerate().filter(|(_, l)| l.contains("identity_model::configure(")).map(move |(i, _)| format!("{p}:{}", i + 1)))
        .collect()
}

fn body_of<'a>(text: &'a str, func: &str) -> &'a str {
    let start = text.find(&format!("fn {func}(")).unwrap_or_else(|| panic!("no fn {func}"));
    let rest = &text[start..];
    &rest[..rest.find("\n}\n").map_or(rest.len(), |e| e + 2)]
}

#[test]
fn the_sign_in_test_and_main_share_one_identity_setup_5065() {
    let f = files();
    assert_eq!(setups(&f).len(), 1, "one place sets the identity model: {:?}", setups(&f));
    assert!(body_of(&f["src/main.rs"], "configure_identity").contains("identity_model::configure("));
    assert!(body_of(&f["src/main.rs"], "main").contains("configure_identity(&s.identity_graph_prefix)"), "main() goes through it");
    let test = body_of(&f["src/embedded_tests.rs"], "sign_in_reads_this_store_not_a_remote_one");
    assert!(test.contains("identity();"), "the sign-in test does main's setup: {test}");
    assert!(body_of(&f["src/embedded_tests.rs"], "identity").contains("crate::configure_identity(crate::declared_identity_prefix())"));
    // the generated NEGATIVE PROOF is in the test the crate runs
    assert!(test.contains("webids(false).is_empty()"), "{test}");
    // every verifier a test builds is on the product's model (Borg Queen 17:38: the model is
    // set once per process, so an unset first build would lock every later test to Chorus's)
    assert!(body_of(&f["src/auth.rs"], "build").contains("crate::configure_identity(crate::declared_identity_prefix())"));
    // and the prefix the test uses is the product's, read from the model
    assert!(f["src/model.rs"].contains("(\"identity.graph_prefix\", \"urn:wine:\")"), "{}", f["src/model.rs"]);
}

/// NEGATIVE PROOF: a crate that sets its identity model a second way is counted, so the
/// one-setup check above can go red.
#[test]
fn negative_proof_a_second_identity_setup_is_named_5065() {
    let mut f = files();
    let t = f["src/embedded_tests.rs"].replace("identity();", "let _ = chorus_oidc::identity_model::configure(x);");
    f.insert("src/embedded_tests.rs".into(), t);
    assert!(setups(&f).len() > 1, "{:?}", setups(&f));
}
