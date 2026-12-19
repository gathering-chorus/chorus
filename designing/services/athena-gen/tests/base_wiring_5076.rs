// @domain: domains
// @test-type: integration — the main.rs template reads as text; the generated product's request handler
// passes ctx.base_segment into bytes::find, so the REAL request path (handle(), not only the embedded
// base_1 unit test which calls bytes::find directly) routes byte requests by the base. #5134 proves its
// caller wiring the same text-level way (public_base_serve_5134).
// @card: #5076
//! #5076 — handle() routes byte requests by the configured base: it calls `bytes::find(path, &ctx.base_segment)`.
//! NEGATIVE PROOF: a handler calling the old base-less `bytes::find(path)` fails the check.
use std::path::PathBuf;

fn template(name: &str) -> String {
    std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("templates").join(name)).unwrap()
}

const CALLER: &str = "bytes::find(path, &ctx.base_segment)";

fn wired(t: &str) -> bool {
    // the base-aware caller is present, and the old base-less call `bytes::find(path)` is gone
    t.contains(CALLER) && !t.contains("bytes::find(path)")
}

#[test]
fn handle_routes_byte_requests_by_the_configured_base_5076() {
    assert!(wired(&template("main.rs")),
        "handle() does not pass ctx.base_segment into bytes::find (the real request path would route bytes by PRODUCT)");
}

/// NEGATIVE PROOF: a handler reverted to the base-less `bytes::find(path)` fails the check.
#[test]
fn negative_proof_a_base_less_bytes_find_caller_is_caught_5076() {
    let reverted = template("main.rs").replace(CALLER, "bytes::find(path)");
    assert!(!wired(&reverted), "a base-less bytes::find caller passed the wiring check");
}
