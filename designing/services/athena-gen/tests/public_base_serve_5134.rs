// @domain: domains
// @test-type: integration — the static_files + main templates read as text; the generated product's own
// embedded static_files test (served_at_a_configured_base_with_og_stamped + its negative proof) runs
// under every product's `cargo test`, proving the behaviour where it is generated.
// @card: #5134
//! #5134 AC2 — set the public base and the server serves the page from that path and stamps og:url /
//! og:image from it at serve time (so a shared AWS copy opens on the AWS copy, never Library). NEGATIVE
//! PROOF: a lookup with a baked `/<product>/` prefix, one that never stamps og:, or the old two-argument
//! call, each fails the check here; the generated product's own test catches a left-in Library URL.
use std::path::PathBuf;

fn template(name: &str) -> String {
    std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("templates").join(name)).unwrap()
}

// static_files.rs: lookup takes the base + public_base, and stamps og: on index.html
const LOOKUP_SIG: &str = "pub fn lookup(dir: &str, base: &str, public_base: &str, path: &str) -> Option<Served>";
const BASE_PREFIX: &str = "let prefix = format!(\"{base}/\");";
const OG_ON_INDEX: &str = "rel == \"index.html\" => match template_og(b, public_base)";
const OG_STAMP: &str = "replace_meta(&s, \"og:url\", public_base)";
// main.rs: the page fallback passes the NORMALISED base (route_segment, empty→PRODUCT; #5076) and
// public_base into lookup — so static serving finds files at the default base and any configured base.
const MAIN_CALL: &str = "static_files::lookup(&s.static_dir, &format!(\"/{}\", route_segment(&s.base_path)), &s.public_base, path)";

fn static_files_wired(t: &str) -> bool {
    t.contains(LOOKUP_SIG) && t.contains(BASE_PREFIX) && t.contains(OG_ON_INDEX) && t.contains(OG_STAMP)
        // the baked prefix is gone: no `/<product>/` literal decides the serve path any more
        && !t.contains("let prefix = format!(\"/{PRODUCT}/\");")
}

#[test]
fn ac2_static_files_serves_from_the_base_and_stamps_og() {
    assert!(static_files_wired(&template("static_files.rs")),
        "static_files lookup does not take the base/public_base or does not stamp og:");
    assert!(template("main.rs").contains(MAIN_CALL), "main does not pass the base/public_base to lookup");
}

/// NEGATIVE PROOF: a baked-prefix lookup, one that never stamps og:, or the old two-argument call each
/// fails the check — so none could ship.
#[test]
fn ac2_negative_proof_a_baked_prefix_or_old_call_is_caught() {
    let reverted = template("static_files.rs").replace(BASE_PREFIX, "let prefix = format!(\"/{PRODUCT}/\");");
    assert!(!static_files_wired(&reverted), "a baked /<product>/ prefix passed the wiring check");
    let no_og = template("static_files.rs").replace(OG_ON_INDEX, "b");
    assert!(!static_files_wired(&no_og), "a lookup that never stamps og: passed the wiring check");
    let old = template("main.rs").replace(MAIN_CALL, "static_files::lookup(&s.static_dir, path)");
    assert!(!old.contains(MAIN_CALL), "the old two-argument call still matched");
}
