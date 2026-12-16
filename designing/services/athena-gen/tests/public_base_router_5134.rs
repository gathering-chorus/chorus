// @domain: domains
// @test-type: integration — the main.rs + redeem.rs templates read as text; the generated product's own
// router runs base-relative at build, so a product regenerated at a configured base answers its API there.
// @card: #5134
//! #5134 reopen (R1) — the generated API router AND redeem routes answer under the configured base path,
//! not the hardcoded PRODUCT. With the base set to /wine-diary-aws/, /wine-diary-aws/<domain>/<class> and
//! /wine-diary-aws/wine-diary-access/invite-codes resolve; unset, the route prefix IS PRODUCT, so routing
//! is byte-identical. NEGATIVE PROOF: a router/redeem still matching PRODUCT fails the check here.
use std::path::PathBuf;

fn template(name: &str) -> String {
    std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("templates").join(name)).unwrap()
}

// main.rs: Ctx carries the base segment; route() matches it (not PRODUCT); the fallback IS PRODUCT.
const CTX_FIELD: &str = "pub base_segment: String,";
const ROUTE_LOCAL: &str = "let product = ctx.base_segment.as_str();";
const ROUTE_MATCH: &str = "parts[0] == product";
const ROUTE_FALLBACK: &str = "unwrap_or(PRODUCT).to_string()"; // route_segment: empty/unset base → PRODUCT
const CTX_BUILD: &str = "base_segment: route_segment(&s.base_path)";
// redeem.rs: find takes the base segment and matches on it, not PRODUCT.
const REDEEM_SIG: &str = "pub fn find(path: &str, base_segment: &str)";
const REDEEM_MATCH: &str = "parts[0] != base_segment";

fn main_wired(t: &str) -> bool {
    t.contains(CTX_FIELD) && t.contains(ROUTE_LOCAL) && t.contains(ROUTE_MATCH) && t.contains(ROUTE_FALLBACK)
        && t.contains(CTX_BUILD)
        // no route-match still keys on the hardcoded PRODUCT (only the health/discovery identity uses remain)
        && !t.contains("parts[0] == PRODUCT") && !t.contains("parts[0] != PRODUCT")
}

fn redeem_wired(t: &str) -> bool {
    t.contains(REDEEM_SIG) && t.contains(REDEEM_MATCH) && !t.contains("parts[0] != PRODUCT")
}

#[test]
fn ac_r1_router_and_redeem_follow_the_base_segment() {
    assert!(main_wired(&template("main.rs")), "the router does not match the base segment, or still keys on PRODUCT");
    assert!(redeem_wired(&template("redeem.rs")), "redeem::find does not take/match the base segment");
    // the fallback keeps unset byte-identical: route_segment returns PRODUCT for an empty base
    assert!(template("main.rs").contains("pub fn route_segment(base_path: &str) -> String"), "no route_segment helper");
}

/// NEGATIVE PROOF: a router or redeem still matching the hardcoded PRODUCT fails — that is the gap the AWS
/// copy hit (base-relative API calls 404ing because the router only accepted /wine-diary/).
#[test]
fn ac_r1_negative_proof_a_product_matched_router_is_caught() {
    let reverted = template("main.rs").replace(ROUTE_MATCH, "parts[0] == PRODUCT");
    assert!(!main_wired(&reverted), "a PRODUCT-matched router passed the check");
    let no_ctx = template("main.rs").replace(CTX_BUILD, "events: s.events_command.clone()");
    assert!(!main_wired(&no_ctx), "a Ctx without the derived base_segment passed the check");
    let redeem_old = template("redeem.rs").replace("parts[0] != base_segment", "parts[0] != PRODUCT");
    assert!(!redeem_wired(&redeem_old), "a PRODUCT-matched redeem passed the check");
}
