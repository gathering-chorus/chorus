// @domain: domains
// @test-type: integration — main.rs read as text. handle()'s byte-route dispatch cannot be unit-tested
// (tiny_http::Request has no public constructor), so its wiring is proven at the source, exactly as
// #5134's public_base_serve_5134 proves handle()'s static-lookup call. The embedded base_1 test proves
// bytes::find ITSELF routes by base (it calls bytes::find directly); this proves handle() PASSES
// ctx.base_segment into bytes::find — the one thing base_1 cannot reach.
// @card: #5076
//! #5076 base-1 — the request handler dispatches byte routes on the configured base: handle() passes
//! ctx.base_segment into bytes::find. NEGATIVE PROOF: the base-less call bytes::find(path) fails the
//! check, so a handler that dropped the base (the #5134 regression, and the mutant the quality gate
//! names) could not ship.
use std::path::PathBuf;

fn main_rs() -> String {
    std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("templates").join("main.rs")).unwrap()
}

// the base-aware call handle() must make, and the base-less call it must NOT make
const WIRED: &str = "bytes::find(path, &ctx.base_segment)";
const BASELESS: &str = "bytes::find(path)";

fn handle_wires_base(t: &str) -> bool {
    t.contains(WIRED) && !t.contains(BASELESS)
}

#[test]
fn handle_passes_the_base_segment_into_bytes_find() {
    assert!(handle_wires_base(&main_rs()),
        "handle() does not pass ctx.base_segment into bytes::find — byte routes would ignore the configured base");
}

/// NEGATIVE PROOF: revert the handle() call to the base-less bytes::find(path) and the check fails —
/// WIRED and BASELESS are distinct strings (the real call carries `, &ctx.base_segment)`, never a bare
/// `)` after `path`), so the check genuinely separates the two states, not a tautology.
#[test]
fn negative_proof_a_base_less_bytes_find_is_caught() {
    let wired = main_rs();
    assert!(!wired.contains(BASELESS), "sanity: the real template must not already contain the base-less call");
    let reverted = wired.replace(WIRED, BASELESS);
    assert!(reverted.contains(BASELESS) && !reverted.contains(WIRED), "sanity: the revert produced the base-less call");
    assert!(!handle_wires_base(&reverted),
        "a base-less bytes::find(path) in handle() passed the wiring check");
}
