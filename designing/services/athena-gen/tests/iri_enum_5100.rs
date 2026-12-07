// @domain: domains
// @test-type: unit — the generator's model reader and emitted text over a small fixture; no product crate build
// @card: #5100
// @owner: silas
//! #5100 AC1, AC3 — a field whose shape allows a list of IRIs (sh:in over IRIs, like
//! Permission.mode in ( acl:Read )) is written by the generated API as the IRI. The API still
//! speaks the local name ("Read"); the emitted FieldDef carries the IRI for each name, and the
//! generated rules write `Cell::Link(<that IRI>)`. Before this the field was a string literal,
//! so the generated read filter (which matches acl:Read) never found an API-made share
//! (found 12-07 by #5088's tests).
//! NEGATIVE PROOF: a literal sh:in keeps no IRIs and stays a literal (AC3: nothing else changes
//! meaning). That the literal form opens nothing is iri_enum_share_5100.rs.
use athena_gen::emit::crate_files;
use athena_gen::model::{load, model_version, product, settings};

const ACL_READ: &str = "http://www.w3.org/ns/auth/acl#Read";

const FIXTURE: &str = r#"
@prefix c: <https://jeffbridwell.com/chorus#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
@prefix acl: <http://www.w3.org/ns/auth/acl#> .
@prefix wd: <https://wine.example/diary#> .
c:wine a c:Product ; c:hasDomain c:access ; c:hasProperty c:w1, c:w2, c:w3 .
c:w1 c:propertyKey "model.namespace" ; c:propertyValue "https://wine.example/diary#" .
c:w2 c:propertyKey "model.prefix" ; c:propertyValue "wine" .
c:w3 c:propertyKey "store.graph_prefix" ; c:propertyValue "urn:wine:" .
c:access c:definesVocabulary wd:Permission, wd:Invite .
wd:PermissionShape a sh:NodeShape ; sh:targetClass wd:Permission ;
  sh:property [ sh:path wd:accessTo ; sh:minCount 1 ; sh:maxCount 1 ; sh:datatype xsd:anyURI ] ;
  sh:property [ sh:path wd:mode ; sh:minCount 1 ; sh:maxCount 1 ; sh:in ( acl:Read acl:Append ) ] .
wd:InviteShape a sh:NodeShape ; sh:targetClass wd:Invite ;
  sh:property [ sh:path wd:inviteStatus ; sh:minCount 1 ; sh:maxCount 1 ; sh:in ( "pending" "accepted" "removed" ) ] .
"#;

fn generated() -> (athena_gen::model::Product, std::collections::BTreeMap<String, String>) {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("athena-gen-5100-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("m.ttl"), FIXTURE).unwrap();
    let (store, _) = load(&[dir.join("m.ttl")]).unwrap();
    let p = product(&store, "wine").unwrap();
    let files = crate_files(&p, &model_version(&store).unwrap(), &settings(&store, "wine").unwrap());
    let _ = std::fs::remove_dir_all(&dir);
    (p, files)
}

fn field<'a>(p: &'a athena_gen::model::Product, class: &str, name: &str) -> &'a athena_gen::model::Field {
    p.domains[0].classes.iter().find(|c| c.name == class).unwrap().fields.iter().find(|f| f.name == name).unwrap()
}

#[test]
fn an_enum_of_iris_keeps_its_iris_and_the_api_s_names_5100() {
    let (p, _) = generated();
    let mode = field(&p, "Permission", "mode");
    assert_eq!(mode.allowed, ["Read", "Append"], "the API speaks the local names, in model order");
    assert_eq!(mode.allowed_iris, [ACL_READ, "http://www.w3.org/ns/auth/acl#Append"], "each name's IRI, same order");
}

#[test]
fn negative_proof_a_literal_enum_holds_no_iris_5100() {
    let (p, _) = generated();
    let status = field(&p, "Invite", "inviteStatus");
    assert_eq!(status.allowed, ["pending", "accepted", "removed"]);
    assert!(status.allowed_iris.is_empty(), "a literal sh:in must stay a literal: {:?}", status.allowed_iris);
}

#[test]
fn the_generated_api_writes_the_iri_5100() {
    let (_, f) = generated();
    let model = &f["src/model.rs"];
        let mode_line = model.lines().find(|l| l.contains("name: \"mode\"")).unwrap();
    assert!(mode_line.contains(&format!("allowed: &[\"Read\", \"Append\"], allowed_iris: &[\"{ACL_READ}\"")),
        "the emitted FieldDef must carry the IRIs: {mode_line}");
    let status_line = model.lines().find(|l| l.contains("name: \"inviteStatus\"")).unwrap();
    assert!(status_line.contains("allowed_iris: &[] }"), "a literal enum carries none: {status_line}");
    // the write: a name in allowed whose IRI is known is written as that IRI (a link), else a literal
    let rules = &f["src/rules.rs"];
    assert!(rules.contains("f.allowed_iris.get(i)") && rules.contains("Cell::Link(iri.to_string())"), "{rules}");
}
