// @test-type: unit — pure issuer comparison; no sign-in server is called
// @domain: builds
// @card: #5079
//! #5079 AC2 — the product's sign-in server must already serve the model's identity.issuer:
//! deploy reads the live discovery issuer and refuses a mismatch by name. Its base URL is set in
//! a LaunchAgent a deploy cannot write (a Jeff step), so the deploy checks, never edits.
//! NEGATIVE PROOF: a hand-set base URL on the old host, or no discovery answer, is refused.
use werk_deploy::product_release::signin_issuer_refused;

const MODEL: &str = "https://wine-diary-id.chorusconsulting.ai/";

#[test]
fn the_live_issuer_matching_the_model_passes_5079() {
    assert_eq!(signin_issuer_refused(MODEL, Some("https://wine-diary-id.chorusconsulting.ai/")), None);
    assert_eq!(signin_issuer_refused(MODEL, Some("https://wine-diary-id.chorusconsulting.ai")), None, "a trailing slash is the same issuer");
}

/// NEGATIVE PROOF: today's live base URL (the old host) and an unread discovery are refused by name.
#[test]
fn negative_proof_a_hand_set_or_unread_base_url_is_refused_5079() {
    let e = signin_issuer_refused(MODEL, Some("https://wine-diary-id.lightlifeurbangardens.com/")).expect("refused");
    assert!(e.contains("wine-diary-id.lightlifeurbangardens.com") && e.contains("identity.issuer") && e.contains("CSS_BASE_URL"), "{e}");
    let e = signin_issuer_refused(MODEL, None).expect("refused");
    assert!(e.contains("no discovery issuer"), "{e}");
}
