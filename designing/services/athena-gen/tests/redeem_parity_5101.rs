// @domain: domains
// @test-type: unit — the generator's own emit functions; no service, no store
// @card: #5101
//! #5101 AC14 (Wren 09:19; review 09:26) — a product with no redeem operation generates without
//! any of this card's guards: no identity guard and no outcome guard in main.rs, today's
//! visibility filter in store.rs, no redeem forward in spine.rs. So pulse and principles change
//! only in src/redeem.rs, the one file every crate carries since #5101 (crates_4490 and
//! crate_principles_5034 hold each committed crate equal to a fresh generate). This holds the
//! emission itself, so it checks the same thing on main as on this card.
//! NEGATIVE PROOF: the same functions for a redeem product emit every one of them, so each
//! "absent" assertion is about text that exists when it should.
use athena_gen::emit::{embedded_rs, main_rs, spine_rs, store_rs};
const GUARD_TEST: &str = "fn a_member_cannot_write_the_identity_class()";

const GUARDS: [&str; 3] = ["identity_write_refused", "\"identity-class\"", "\"redeem-outcome\""];
const OWNED_GRANT: &str = "OPTIONAL {{ ?perm <{NS}ownedBy> ?pown }}";
const FORWARD: &str = "fn redeem_update(&self, u: &str) -> Result<(), String> { self.graph.redeem_update(u) }";

#[test]
fn ac14_no_redeem_product_emits_no_guard_filter_or_forward_5101() {
    for with_people in [false, true] {
        let m = main_rs("domains", with_people, false);
        for g in GUARDS { assert!(!m.contains(g), "main.rs without a redeem holds {g}"); }
        assert!(!m.contains("@@identity-guard") && !m.contains("@@redeem-outcome-guard"), "a marker line was left in main.rs");
    }
    assert!(!store_rs("domains", false).contains(OWNED_GRANT), "store.rs without a redeem has the grant-owner clause");
    assert!(!spine_rs("domains", false).contains(FORWARD), "spine.rs without a redeem forwards the redeem");
    // reopen AC19 (review 12:09) — no guard tests where there is no guard: never a test over nothing
    let e = embedded_rs(false);
    assert!(!e.contains(GUARD_TEST) && !e.contains("@@redeem-guard-tests"), "embedded_tests.rs without a redeem holds the guard tests or their marker");
}

#[test]
fn ac14_negative_proof_a_redeem_product_emits_all_of_them_5101() {
    let m = main_rs("domains", false, true);
    for g in GUARDS { assert!(m.contains(g), "main.rs with a redeem lacks {g}"); }
    assert!(store_rs("domains", true).contains(OWNED_GRANT), "store.rs with a redeem lacks the grant-owner clause");
    assert!(spine_rs("domains", true).contains(FORWARD), "spine.rs with a redeem lacks the forward (review 09:26: AC12's forward had no test)");
    assert!(embedded_rs(true).contains(GUARD_TEST), "embedded_tests.rs with a redeem lacks the guard tests");
}
