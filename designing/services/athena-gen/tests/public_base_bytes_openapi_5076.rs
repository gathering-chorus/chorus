// @domain: domains
// @test-type: integration — the main.rs + bytes.rs templates read as text; the generated product's own
// router runs base-relative at build, so a product regenerated at a configured base serves photo bytes,
// OpenAPI documents and discovery links there. The behavioural 200/404 proof (a grantee reads a photo at
// the AWS base) is wine-diary's #5133 bats, which regenerates with this generator; here we prove the
// template wiring, the same text-level shape as public_base_router_5134.
// @card: #5076
//! #5076 base-1/base-2 — the generated API matches photo BYTES, OpenAPI documents and discovery links on
//! ctx.base_segment, not the hardcoded PRODUCT, and the served OpenAPI documents + discovery links name the
//! base the API is served under. #5134 fixed the router dispatch + redeem the same way, in the generator;
//! this covers the three sites it missed (bytes::find, the openapi match + served doc, the discovery links).
//! NEGATIVE PROOF: a template still matching/serving the hardcoded PRODUCT at any of these sites fails here.
use std::path::PathBuf;

fn template(name: &str) -> String {
    std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("templates").join(name)).unwrap()
}

// bytes.rs: find takes the base segment and matches on it, not PRODUCT (mirrors redeem::find).
const BYTES_SIG: &str = "pub fn find(path: &str, base_segment: &str)";
const BYTES_MATCH: &str = "parts[0] != base_segment";
// main.rs: the byte caller passes the base; discovery + openapi rebase route_of to the base; the served doc is rebased.
const BYTES_CALL: &str = "bytes::find(path, &ctx.base_segment)";
const REBASE_SEG_FN: &str = "fn rebase_seg(s: &str, product: &str) -> String";
const REBASE_DOC_FN: &str = "fn rebase_doc(v: Value, product: &str) -> Value";
const DISCOVERY_REBASE: &str = "\"collection\": rebase_seg(&model::route_of(c), product)";
const OPENAPI_LINK_REBASE: &str = "format!(\"{}/openapi.json\", rebase_seg(&model::route_of(c), product))";
const OPENAPI_MATCH_REBASE: &str = "find(|c| rebase_seg(&model::route_of(c), product) == base)";
const DOC_REBASE: &str = "(200, rebase_doc(v, product))";

fn bytes_wired(t: &str) -> bool {
    t.contains(BYTES_SIG) && t.contains(BYTES_MATCH) && !t.contains("parts[0] != PRODUCT")
}

fn main_wired(t: &str) -> bool {
    t.contains(BYTES_CALL) && t.contains(REBASE_SEG_FN) && t.contains(REBASE_DOC_FN)
        && t.contains(DISCOVERY_REBASE) && t.contains(OPENAPI_LINK_REBASE)
        && t.contains(OPENAPI_MATCH_REBASE) && t.contains(DOC_REBASE)
        // no site still bakes the hardcoded product base
        && !t.contains("bytes::find(path)")
        && !t.contains("model::route_of(c) == base")
        && !t.contains("\"collection\": model::route_of(c)")
}

#[test]
fn base_1_and_2_bytes_openapi_discovery_follow_the_base_segment() {
    assert!(bytes_wired(&template("bytes.rs")),
        "bytes::find does not take/match the base segment, or still keys on PRODUCT");
    assert!(main_wired(&template("main.rs")),
        "the byte caller / discovery links / openapi match + served doc do not rebase to the base segment");
}

/// NEGATIVE PROOF: a template still matching or serving the hardcoded PRODUCT at any of the three sites
/// fails — that is the gap the AWS copy hit (photo bytes 404ing, OpenAPI documents 401ing, discovery
/// links naming /wine-diary/ under /wine-diary-aws/).
#[test]
fn base_negative_proof_product_baked_sites_are_caught() {
    // bytes.rs reverted to the old signature + PRODUCT match
    let bytes_old = template("bytes.rs")
        .replace(BYTES_SIG, "pub fn find(path: &str)")
        .replace(BYTES_MATCH, "parts[0] != PRODUCT");
    assert!(!bytes_wired(&bytes_old), "a PRODUCT-matched bytes::find passed the check");

    // each main.rs site reverted, one at a time, fails the wiring check
    let no_call = template("main.rs").replace(BYTES_CALL, "bytes::find(path)");
    assert!(!main_wired(&no_call), "a PRODUCT byte caller passed the check");

    let no_disc = template("main.rs").replace(DISCOVERY_REBASE, "\"collection\": model::route_of(c)");
    assert!(!main_wired(&no_disc), "an unrebased discovery collection passed the check");

    let no_match = template("main.rs").replace(OPENAPI_MATCH_REBASE, "find(|c| model::route_of(c) == base)");
    assert!(!main_wired(&no_match), "an unrebased openapi match passed the check");

    let no_doc = template("main.rs").replace(DOC_REBASE, "(200, v)");
    assert!(!main_wired(&no_doc), "an unrebased served openapi document passed the check");
}
