// @test-type: unit — pure emission; nothing is built
// @domain: domains
// @card: #5079
//! #5079 AC3 — the people load is emitted only for a product with a people file. A product
//! without one (pulse, principles) generates main.rs exactly as before #5079: no marker line, no
//! people module. NEGATIVE PROOF: the committed pulse main.rs equals the no-people emission, so a
//! marker leaking into it fails here.
use athena_gen::emit::{main_rs, people_rs};

#[test]
fn without_people_no_marker_and_no_module_5079() {
    let m = main_rs("domains", false, false);
    assert!(!m.contains("@@people") && !m.contains("mod people;") && !m.contains("people::load_at_start"), "markers must go entirely");
    let w = main_rs("domains", true, false);
    assert!(w.contains("mod people;\n") && w.contains("match people::load_at_start(&s)") && !w.contains("@@people"), "{}", &w[..400.min(w.len())]);
    // the load comes before the store opens for serving
    assert!(w.find("people::load_at_start").unwrap() < w.find("let engine = store::open_engine(&s);").unwrap());
}

/// NEGATIVE PROOF: pulse's committed main.rs (a product with no people file) is the no-people emission.
#[test]
fn negative_proof_pulse_main_is_byte_identical_5079() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let committed = std::fs::read_to_string(root.join("directing/products/pulse/api/src/main.rs")).unwrap();
    let domain = committed.lines().next().and_then(|l| l.strip_prefix("// @domain: ")).unwrap_or("domains").to_string();
    assert_eq!(committed, main_rs(&domain, false, false), "pulse/api/src/main.rs differs from the no-people emission");
}

#[test]
fn negative_proof_a_file_the_constant_cannot_hold_is_refused_5079() {
    assert!(people_rs("domains", "<urn:g> { <urn:s> <urn:p> \"x\"#### . }").is_err());
    let ok = people_rs("domains", "<urn:g> { <urn:s> <urn:p> <urn:o> . }").unwrap();
    assert!(ok.contains("pub const PEOPLE: &str = r####\"<urn:g> { <urn:s> <urn:p> <urn:o> . }\"####;"), "{ok}");
}
