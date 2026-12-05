// @domain: domains
// @test-type: unit — the generator's model reader over a fixture model and the repo's own model
//! #5065 AC3 — no generated class carries a `_:<hash>` field. A blank-node sh:inversePath
//! (Wine Diary's one-rating-per-tasting, tastings.ttl:33; chorus ValueStream, Domain,
//! Service) became a field named by the blank node's random id, different on every load.
//! NEGATIVE PROOF: the Wine Diary tasting fixture, inverse path and all, shows none, and
//! its real fields are all still there.
use athena_gen::emit::crate_files;
use athena_gen::model::{load, model_files, model_version, product, settings};
use std::path::PathBuf;

const TASTINGS: &str = r#"
@prefix c: <https://jeffbridwell.com/chorus#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix wd: <https://wine.example/diary#> .
c:wine a c:Product ; c:hasDomain c:tastings ; c:hasProperty c:w1, c:w2, c:w3 .
c:w1 c:propertyKey "model.namespace" ; c:propertyValue "https://wine.example/diary#" .
c:w2 c:propertyKey "model.prefix" ; c:propertyValue "wine" .
c:w3 c:propertyKey "store.graph_prefix" ; c:propertyValue "urn:wine:" .
c:tastings c:definesVocabulary wd:Tasting .
wd:TastingShape a sh:NodeShape ; sh:targetClass wd:Tasting ;
  sh:property [ sh:path wd:ofBottle ; sh:minCount 1 ; sh:maxCount 1 ; sh:class wd:Bottle ] ;
  sh:property [ sh:path wd:openedOn ; sh:minCount 1 ; sh:maxCount 1 ; sh:datatype xsd:date ] ;
  sh:property [ sh:path [ sh:inversePath wd:ofTasting ] ; sh:maxCount 1 ] ;
  sh:property [ sh:path wd:ownedBy ; sh:minCount 1 ; sh:maxCount 1 ; sh:class wd:Principal ] .
"#;

fn fixture(ttl: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("athena-gen-5065-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("m.ttl");
    std::fs::write(&f, ttl).unwrap();
    f
}

#[test]
fn a_tasting_with_an_inverse_path_has_no_blank_field_5065() {
    let (store, _) = load(&[fixture(TASTINGS)]).unwrap();
    let p = product(&store, "wine").unwrap();
    let tasting = &p.domains[0].classes[0];
    let names: Vec<&str> = tasting.fields.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["ofBottle", "openedOn", "ownedBy"], "every real field, and no blank one");
    // and none reaches the generated code
    let files = crate_files(&p, &model_version(&store).unwrap(), &settings(&store, "wine").unwrap());
    assert!(!files["src/model.rs"].contains("name: \"_:"), "{}", files["src/model.rs"]);
}

/// The repo's own model: the classes with an inverse path (ValueStream, Domain, Service)
/// carry no blank field either.
#[test]
fn no_class_in_the_chorus_model_has_a_blank_field_5065() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../..");
    let (store, _) = load(&model_files(&root)).unwrap();
    let mut seen = 0;
    for unit in ["chorus", "athena"] {
        let Ok(p) = product(&store, unit) else { continue };
        for c in p.domains.iter().flat_map(|d| &d.classes) {
            seen += 1;
            let blank: Vec<&str> = c.fields.iter().map(|f| f.name.as_str()).filter(|n| n.starts_with("_:")).collect();
            assert!(blank.is_empty(), "{} has blank fields {blank:?}", c.name);
        }
    }
    assert!(seen > 0, "no class was read: the check would pass on nothing");
}
