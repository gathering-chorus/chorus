// @domain: domains
// @test-type: unit — the generator's model reader and emitted text over a Wine Diary fixture,
// and the generated checks.rs template itself, compiled here as written (no product crate build)
//! #5065 AC6 (Abby's model audit, 12-04 16:25) — the generated API enforces sh:pattern,
//! sh:minInclusive / sh:maxInclusive (price >= 0, the vintage range), sh:minLength (a label's
//! too) and xsd:integer. Before this the generator dropped every one: `priceUsd: "-5.00"`
//! was written although purchases.ttl:29 says `sh:minInclusive 0` (Borg Queen, 17:03).
//! NEGATIVE PROOF per rule: a value that breaks it is refused, by name.
use athena_gen::emit::crate_files;
use athena_gen::model::{load, model_version, product, settings};

#[path = "../templates/checks.rs"]
mod checks;
use checks::{check_value, find, Check};

const WINE: &str = r#"
@prefix c: <https://jeffbridwell.com/chorus#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix wd: <https://wine.example/diary#> .
c:wine a c:Product ; c:hasDomain c:cellar ; c:hasProperty c:w1, c:w2, c:w3 .
c:w1 c:propertyKey "model.namespace" ; c:propertyValue "https://wine.example/diary#" .
c:w2 c:propertyKey "model.prefix" ; c:propertyValue "wine" .
c:w3 c:propertyKey "store.graph_prefix" ; c:propertyValue "urn:wine:" .
c:cellar c:definesVocabulary wd:Wine, wd:Purchase, wd:Invite .
wd:WineShape a sh:NodeShape ; sh:targetClass wd:Wine ;
  sh:property [ sh:path rdfs:label ; sh:minCount 1 ; sh:maxCount 1 ; sh:datatype xsd:string ; sh:minLength 1 ] ;
  sh:property [ sh:path wd:vintage ; sh:maxCount 1 ; sh:datatype xsd:integer ; sh:minInclusive 1900 ; sh:maxInclusive 2100 ] .
wd:PurchaseShape a sh:NodeShape ; sh:targetClass wd:Purchase ;
  sh:property [ sh:path wd:priceUsd ; sh:maxCount 1 ; sh:datatype xsd:decimal ; sh:minInclusive 0 ] .
wd:InviteShape a sh:NodeShape ; sh:targetClass wd:Invite ;
  sh:property [ sh:path wd:invitedEmail ; sh:minCount 1 ; sh:maxCount 1 ; sh:pattern "^[^@\\s]+@[^@\\s]+$" ] .
"#;

fn generated() -> (athena_gen::model::Product, std::collections::BTreeMap<String, String>) {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("athena-gen-5065-ac6-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("m.ttl"), WINE).unwrap();
    let (store, _) = load(&[dir.join("m.ttl")]).unwrap();
    let p = product(&store, "wine").unwrap();
    let files = crate_files(&p, &model_version(&store).unwrap(), &settings(&store, "wine").unwrap());
    (p, files)
}

#[test]
fn the_model_s_value_rules_reach_the_generated_api_5065() {
    let (p, f) = generated();
    let field = |class: &str, name: &str| p.domains[0].classes.iter().find(|c| c.name == class).unwrap()
        .fields.iter().find(|x| x.name == name).unwrap().checks.clone();
    assert_eq!(field("Purchase", "priceUsd").min_inclusive.as_deref(), Some("0"));
    assert_eq!(field("Wine", "vintage").max_inclusive.as_deref(), Some("2100"));
    assert_eq!(field("Wine", "label").min_length, Some(1), "rdfs:label's rule is the label field's");
    assert_eq!(field("Invite", "invitedEmail").pattern.as_deref(), Some("^[^@\\s]+@[^@\\s]+$"));
    let model = &f["src/model.rs"];
    for want in [
        "class: \"Purchase\", field: \"priceUsd\", min_inclusive: Some(\"0\")",
        "class: \"Wine\", field: \"vintage\", min_inclusive: Some(\"1900\"), max_inclusive: Some(\"2100\")",
        "class: \"Wine\", field: \"label\", min_inclusive: None, max_inclusive: None, min_length: Some(1)",
    ] {
        assert!(model.contains(want), "model.rs lacks {want}:\n{model}");
    }
    // every write path applies them: the label path too (rules.rs:58 used to skip it)
    let rules = &f["src/rules.rs"];
    assert_eq!(rules.matches("crate::checks::check_value(").count(), 2, "{rules}");
    assert!(f["src/main.rs"].contains("mod checks;") && f.contains_key("src/checks.rs"));
    assert!(f["Cargo.toml"].contains("regex = \"1\""));
}

fn wine() -> Vec<Check> {
    vec![
        Check { class: "Purchase", field: "priceUsd", min_inclusive: Some("0"), max_inclusive: None, min_length: None, max_length: None, pattern: None },
        Check { class: "Wine", field: "vintage", min_inclusive: Some("1900"), max_inclusive: Some("2100"), min_length: None, max_length: None, pattern: None },
        Check { class: "Wine", field: "label", min_inclusive: None, max_inclusive: None, min_length: Some(1), max_length: None, pattern: None },
        Check { class: "Invite", field: "invitedEmail", min_inclusive: None, max_inclusive: None, min_length: None, max_length: None, pattern: Some("^[^@\\s]+@[^@\\s]+$") },
    ]
}

fn kind(t: &[Check], class: &str, field: &str, datatype: &str, v: &str) -> Result<(), &'static str> {
    check_value(find(t, class, field), field, datatype, v).map_err(|(k, _)| k)
}

#[test]
fn a_value_inside_every_rule_is_written_5065() {
    let t = wine();
    assert_eq!(kind(&t, "Purchase", "priceUsd", "decimal", "0"), Ok(()));
    assert_eq!(kind(&t, "Purchase", "priceUsd", "decimal", "18.50"), Ok(()));
    assert_eq!(kind(&t, "Wine", "vintage", "integer", "2019"), Ok(()));
    assert_eq!(kind(&t, "Wine", "label", "string", "Barolo"), Ok(()));
    assert_eq!(kind(&t, "Invite", "invitedEmail", "string", "art@example.com"), Ok(()));
}

/// NEGATIVE PROOF per rule: each value that breaks one is refused, by the rule's name.
#[test]
fn negative_proof_a_value_breaking_each_rule_is_refused_5065() {
    let t = wine();
    assert_eq!(kind(&t, "Purchase", "priceUsd", "decimal", "-5.00"), Err("out-of-range"), "price >= 0");
    assert_eq!(kind(&t, "Wine", "vintage", "integer", "1899"), Err("out-of-range"));
    assert_eq!(kind(&t, "Wine", "vintage", "integer", "2101"), Err("out-of-range"));
    assert_eq!(kind(&t, "Wine", "vintage", "integer", "nv"), Err("bad-value"), "an integer must parse");
    assert_eq!(kind(&t, "Wine", "label", "string", ""), Err("too-short"), "the label's minLength");
    assert_eq!(kind(&t, "Invite", "invitedEmail", "string", "not-an-email"), Err("no-match"));
    // bounds compare as numbers, never as text ("950" > "1900" as text)
    assert_eq!(kind(&t, "Wine", "vintage", "integer", "950"), Err("out-of-range"));
    // a field with no rules is not checked, and a class's rule does not reach another class
    assert_eq!(kind(&t, "Wine", "priceUsd", "decimal", "-5.00"), Ok(()));
}

/// Borg Queen 17:53 — the generated tests' rows obey the rules too: the sample a test writes
/// fits each field. NEGATIVE PROOF: the old fixed sample breaks the email, sha and order rules.
#[test]
fn the_generated_tests_write_values_the_rules_accept_5065() {
    let mut t = wine();
    t.push(Check { class: "LabelRead", field: "fileSha256", min_inclusive: None, max_inclusive: None, min_length: None, max_length: None, pattern: Some("^[0-9a-f]{64}$") });
    t.push(Check { class: "LabelRead", field: "readBarcode", min_inclusive: None, max_inclusive: None, min_length: None, max_length: None, pattern: Some("^[0-9]{8,14}$") });
    t.push(Check { class: "Principle", field: "order", min_inclusive: Some("1"), max_inclusive: Some("14"), min_length: None, max_length: None, pattern: None });
    t.push(Check { class: "Principle", field: "source", min_inclusive: None, max_inclusive: None, min_length: None, max_length: None, pattern: Some("^Hemenway, T\\. Gaia's Garden, 2nd ed\\., p\\. [0-9]+\\.$") });
    t.push(Check { class: "Principle", field: "jeffReading", min_inclusive: None, max_inclusive: None, min_length: Some(20), max_length: None, pattern: None });
    for (class, field, dt) in [("Invite", "invitedEmail", "string"), ("LabelRead", "fileSha256", "string"), ("LabelRead", "readBarcode", "string"),
                                ("Principle", "order", "integer"), ("Principle", "source", "string"), ("Principle", "jeffReading", "string"),
                                ("Wine", "vintage", "integer"), ("Purchase", "priceUsd", "decimal")] {
        let v = checks::sample(&t, class, field, dt);
        assert_eq!(kind(&t, class, field, dt, &v), Ok(()), "{class}.{field} = {v:?}");
    }
    for (class, field, dt) in [("Invite", "invitedEmail", "string"), ("LabelRead", "fileSha256", "string"), ("Principle", "order", "integer")] {
        assert!(kind(&t, class, field, dt, "2026-10-10T00:00:00Z").is_err(), "{class}.{field} accepted the old sample");
    }
}
