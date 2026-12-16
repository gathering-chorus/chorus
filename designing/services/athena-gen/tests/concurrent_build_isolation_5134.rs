// @domain: domains
// @test-type: integration — two fixture variants built concurrently through the shared harness; a
// mutation in one must not leak into the other. The real harness serialises variant builds with a
// global lock; the pre-#5134 per-tag lock does not, so the negative proof builds concurrently under
// it and one variant comes back carrying the other's mutation.
// @card: #5134
//! #5134 — fixture-build isolation. redeem_common's generate_and_test* share one CARGO_TARGET_DIR
//! (deps stay warm), so two variants built at the same moment race and one variant's binary serves
//! both — a mutation leaks and a NON-mutated fixture reports the mutated behaviour. That is the
//! handler_caller_5069 ac10 flake: the caller-drop negative proof and the plain caller test, two
//! variants of one test binary, built concurrently. The GLOBAL build lock (generate_and_test_with)
//! serialises the builds so each variant runs its own binary.
//! NEGATIVE PROOF: the pre-#5134 per-tag lock (generate_and_test_racy) lets the two race, and a
//! non-mutated variant comes back having dropped its caller — the leak this check exists to catch.
mod gen_5069;
mod redeem_common;

use std::thread;

/// A GET operation handler is told who asks. The plain variant passes it; the CALLER_OFF variant
/// (the router stops setting the caller) fails it. Appended to the generated fixture's embedded tests.
const PROBE: &str = r#"
#[cfg(test)]
mod iso_probe_5134 {
    use super::*;
    use super::gen_5069_helpers::*;
    #[test]
    fn iso_probe_5134_handler_is_told_who_asks() {
        let s = store();
        let (code, out) = crate::get_operation(&ctx(&s), Some(&caller("art")), "tastings", "counts", &[], "").unwrap();
        assert_eq!((code, out["caller"].clone()), (200, json!("art")), "the handler is told the caller: {out}");
    }
}
"#;

const PROBE_TEST: &str = "iso_probe_5134_handler_is_told_who_asks";

/// The router stops setting the caller (handler_caller_5069's CALLER_OFF mutation): the handler then
/// sees no one, so the probe fails. A build leak carries this into the plain variant, or the plain
/// binary into this one.
const CALLER_OFF: (&str, &str, &str) = (
    "src/main.rs",
    "reads_public: self.reads_public, caller: caller.map(String::from), base_segment: self.base_segment.clone() }",
    "reads_public: self.reads_public, caller: { let _ = caller; None }, base_segment: self.base_segment.clone() }",
);

/// Build the plain variant (no swap → probe passes) and the CALLER_OFF variant (caller dropped →
/// probe fails) CONCURRENTLY, through `build`. Returns (plain_ok, off_ok): plain_ok = the plain
/// variant ran and saw its caller; off_ok = the mutated variant ran and was caught NOT seeing it.
/// A build leak across the shared target flips exactly one of these.
fn build_pair(prefix: &str, build: fn(&str, &str, &str, &[(&str, &str, &str)]) -> String) -> (bool, bool) {
    redeem_common::clear_fixture(&format!("g5069-{prefix}-plain"));
    redeem_common::clear_fixture(&format!("g5069-{prefix}-off"));
    let (pp, po) = (format!("{prefix}-plain"), format!("{prefix}-off"));
    let plain = thread::spawn(move || build(&pp, PROBE, PROBE_TEST, &[]));
    let off = thread::spawn(move || build(&po, PROBE, PROBE_TEST, &[CALLER_OFF]));
    let (plain_out, off_out) = (plain.join().unwrap(), off.join().unwrap());
    let plain_ok = plain_out.contains("test result:") && redeem_common::passed_in(&plain_out, PROBE_TEST);
    let off_ok = off_out.contains("test result:") && !redeem_common::passed_in(&off_out, PROBE_TEST);
    (plain_ok, off_ok)
}

/// The GLOBAL build lock keeps two concurrent variant builds from leaking into each other, and the
/// NEGATIVE PROOF shows the pre-#5134 per-tag lock does not.
#[test]
fn concurrent_variant_builds_do_not_leak_5134() {
    // the fix: serialised builds — the plain variant sees its caller, the mutated one is caught.
    let (plain_ok, off_ok) = build_pair("iso", gen_5069::run_ops);
    assert!(
        plain_ok && off_ok,
        "a variant leaked under the GLOBAL build lock (plain_ok={plain_ok} off_ok={off_ok}) — two builds shared a binary"
    );

    // NEGATIVE PROOF: the per-tag lock lets the two race. The leak is reliable under concurrency
    // (every concurrent run observed leaked, in one direction or the other); a few tries removes doubt.
    let leaked = (0..6).any(|_| {
        let (p, o) = build_pair("isoracy", gen_5069::run_ops_racy);
        !(p && o)
    });
    assert!(
        leaked,
        "the per-tag lock did not leak in 6 concurrent tries — this isolation check cannot catch a real build leak"
    );
}
