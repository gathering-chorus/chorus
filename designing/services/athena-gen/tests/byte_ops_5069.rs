// @domain: domains
// @test-type: unit — model slice read from a TTL fixture; no store, no services
//! #5069 AC1 — a byte Operation (`c:operationKind "bytes"`) is read from the model with its
//! media types and max size, becomes a route and a BYTE_OPS row in model.rs, and anything
//! short of a whole declaration is refused by name, never generated with a default.
use athena_gen::emit::{crate_files, model_rs, routes};
use athena_gen::model::{load, product, settings};
use std::path::PathBuf;

const FIXTURE: &str = r#"
@prefix c: <https://jeffbridwell.com/chorus#> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix xsd: <http://www.w3.org/2001/XMLSchema#> .
c:wine a c:Product ; c:hasDomain c:bottles ; c:hasProperty c:gp, c:ns, c:bd ; c:servesOperation c:photos .
c:gp c:propertyKey "store.graph_prefix" ; c:propertyValue "urn:wine:" .
c:ns c:propertyKey "model.namespace" ; c:propertyValue "https://jeffbridwell.com/chorus#" .
c:bd c:propertyKey "server.bytes_dir" ; c:propertyValue "/var/wine/bytes" .
c:bottles c:definesVocabulary c:Bottle .
c:BottleShape a sh:NodeShape ; sh:targetClass c:Bottle ;
  sh:property [ sh:path c:label ; sh:datatype xsd:string ] .
c:photos a c:Operation ; c:operationKind "bytes" ; c:homeDomain c:bottles ; c:operationPath "photos" ;
  c:mediaType "image/jpeg", "image/png" ; c:maxBytes 20000000 .
"#;

fn read(ttl: &str, name: &str) -> Result<athena_gen::model::Product, String> {
    let d = std::env::temp_dir().join(format!("athena-gen-bytes-5069-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let f: PathBuf = d.join("m.ttl");
    std::fs::write(&f, ttl).unwrap();
    let (store, _) = load(&[f]).unwrap();
    product(&store, "wine").map_err(|e| e.0)
}

#[test]
fn a_byte_operation_is_a_route_and_a_model_row() {
    let p = read(FIXTURE, "ok").unwrap();
    assert_eq!(p.byte_ops.len(), 1);
    let o = &p.byte_ops[0];
    assert_eq!((o.domain.as_str(), o.segment.as_str(), o.max_bytes), ("bottles", "photos", 20_000_000));
    assert_eq!(o.media_types, ["image/jpeg", "image/png"]);
    assert!(routes(&p).contains(&"/wine/bottles/photos".to_string()), "{:?}", routes(&p));
    let m = model_rs(&p, "1", &[]);
    assert!(m.contains("ByteOpDef { domain: \"bottles\", segment: \"photos\", media_types: &[\"image/jpeg\", \"image/png\"], max_bytes: 20000000 }"), "{m}");
    assert!(crate_files(&p, "1", &[]).contains_key("src/bytes.rs"));
}

/// A product with no byte operation still gets an empty BYTE_OPS (bytes.rs compiles, routes nothing).
#[test]
fn no_byte_operation_is_an_empty_table() {
    let p = read(&FIXTURE.replace(" ; c:servesOperation c:photos", ""), "none").unwrap();
    assert!(p.byte_ops.is_empty());
    assert!(model_rs(&p, "1", &[]).contains("pub const BYTE_OPS: &[ByteOpDef] = &[\n];"));
}

/// NEGATIVE PROOFS: each missing part is refused by name.
#[test]
fn negative_proof_a_partial_byte_operation_is_refused_by_name() {
    let cases = [
        ("nomax", FIXTURE.replace(" ; c:maxBytes 20000000", ""), "names no positive c:maxBytes"),
        ("zero", FIXTURE.replace("c:maxBytes 20000000", "c:maxBytes 0"), "names no positive c:maxBytes"),
        ("notype", FIXTURE.replace("c:mediaType \"image/jpeg\", \"image/png\" ; ", ""), "names no c:mediaType"),
        ("nodir", FIXTURE.replace(", c:bd ;", " ;"), "declares no server.bytes_dir"),
        ("outside", FIXTURE.replace("c:homeDomain c:bottles", "c:homeDomain c:cards"), "neither owns nor composes"),
        ("clash", FIXTURE.replace("c:operationPath \"photos\"", "c:operationPath \"bottles\""), "which a class there already serves"),
    ];
    for (name, ttl, want) in cases {
        let err = read(&ttl, name).unwrap_err();
        assert!(err.contains(want), "{name}: {err}");
    }
}

/// The settings reader still returns the declared bytes dir (the runtime's one source).
#[test]
fn the_bytes_dir_is_a_declared_setting() {
    let d = std::env::temp_dir().join(format!("athena-gen-bytes-5069-{}-set", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("m.ttl");
    std::fs::write(&f, FIXTURE).unwrap();
    let (store, _) = load(&[f]).unwrap();
    assert!(settings(&store, "wine").unwrap().contains(&("server.bytes_dir".to_string(), "/var/wine/bytes".to_string())));
}
