// @test-type: unit — pure: the vouch decision, the go message and the step exit over a witness string.
// @domain: decisions
// @card: #5129
// @owner: wren
//! #5129 AC3a — a red review no longer stops the demo: its step exits 0, the go reaches Jeff with the
//! red gate named, and the land refuses it unless his signed go waives exactly its stored findings
//! (chorus-go). An ERROR review (one that could not run) still fails its step and never reaches the go.
use werk_demo::{jeff_go_message, red_reviews, step_outcome, vouch_line, vouch_missing};

const R: &str = "round-abc";
const P: &str = "patch-1";

fn gates(result: &str) -> String {
    werk_demo::REQUIRED_GATES.iter()
        .map(|g| format!("{{\"ts\":1,\"event\":\"demo.gate.result\",\"role\":\"wren\",\"card_id\":7,\"trace_id\":\"t\",\"gate\":\"{g}\",\"result\":\"{result}\",\"round\":\"{R}\",\"patch_id\":\"{P}\",\"findings\":\"src:code a.rs:1 — {g} finding\"}}\n"))
        .collect()
}
fn vouched() -> String {
    vouch_line(7, "wren", "owner", R, P, "http://192.168.1.36:3503/shown/7", "AC1-3", "AC5", "")
        + &vouch_line(7, "kade", "navigator", R, P, "", "", "", "reviewed every slice")
}

#[test]
fn a_red_review_exits_its_step_zero_and_an_errored_one_does_not() {
    assert_eq!(step_outcome("gate code", 7, Some(("fail".into(), "red".into()))).exit, 0, "red informs; Jeff's signed go decides");
    // NEGATIVE PROOF (Silas 16:10): a broken review never reaches the go
    assert_eq!(step_outcome("gate code", 7, Some(("error".into(), "timed out".into()))).exit, 1);
    assert_eq!(step_outcome("gate code", 7, None).exit, 1);
}

#[test]
fn a_red_gate_reaches_jeffs_go_named_red_and_an_errored_gate_never_does() {
    let w = gates("fail") + &vouched();
    assert!(vouch_missing(&w, 7, R, P, "wren").is_empty(), "{:?}", vouch_missing(&w, 7, R, P, "wren"));
    let m = jeff_go_message(&w, 7, R, P, "wren", "https://x/go/approvals", "✓ AC1");
    assert!(m.contains("RED reviews: code, arch, quality — your go overrules them"), "{m}");
    // NEGATIVE PROOF: a review that could not run holds the go back
    let errored = gates("error") + &vouched();
    assert!(vouch_missing(&errored, 7, R, P, "wren").iter().any(|m| m.contains("code error")));
    // and an all-green go names no RED
    assert!(!jeff_go_message(&(gates("pass") + &vouched()), 7, R, P, "wren", "https://x/go/approvals", "✓ AC1").contains("RED"));
}

#[test]
fn the_waived_findings_are_the_ones_recorded_for_this_round_only() {
    let w = gates("fail");
    let reds = red_reviews(&w, 7, R, P);
    assert_eq!(reds.len(), 3);
    assert_eq!(reds[0], ("code".to_string(), "src:code a.rs:1 — code finding".to_string()));
    // NEGATIVE PROOF: another round's reds, or green gates, give nothing to waive
    assert!(red_reviews(&w, 7, "other-round", "other-patch").is_empty());
    assert!(red_reviews(&gates("pass"), 7, R, P).is_empty());
}
