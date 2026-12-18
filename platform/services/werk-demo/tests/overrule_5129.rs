// @test-type: unit — pure: a failed review is waivable on the go; a not-run/errored gate or a
// missing vouch still blocks. No model, no network.
// @domain: cicd
// @card: #5129
// @owner: kade
//! #5129 AC3 — Jeff overrules a FAILED review by signing the go (the go carries `waives`, the gate
//! stays red in its record, scoped to the round). A role only SURFACES the waiver — werk-demo
//! pre-fills the failed review gates into the posted go; only Jeff's signature applies it. These
//! pin the werk-demo half: which misses are waivable, and that the go action carries the waiver.
use werk_demo::{go_approval_body, go_approval_body_waiving, partition_waivable};

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

#[test]
fn a_failed_review_is_waivable_everything_else_still_blocks() {
    let missing = vec![
        "code fail".to_string(),          // a failed review → waivable (Jeff overrules)
        "arch -".to_string(),             // a review that never ran → blocks
        "quality error".to_string(),      // a review that errored → blocks
        "owner vouch (kade)".to_string(), // a missing vouch → blocks
    ];
    let (blocking, waivable) = partition_waivable(&missing);
    assert_eq!(waivable, vec!["code".to_string()], "only a failed review is waivable");
    for b in ["arch -", "quality error", "owner vouch (kade)"] {
        assert!(blocking.contains(&b.to_string()), "{b} must still block: {blocking:?}");
    }
}

#[test]
fn negative_proof_a_not_run_gate_and_a_vouch_are_never_waivable() {
    // You cannot waive a review that never ran, and a vouch is never waived — only a FAIL is.
    let (blocking, waivable) = partition_waivable(&[
        "navigator vouch (a role other than the owner)".to_string(),
        "quality -".to_string(),
    ]);
    assert!(waivable.is_empty(), "nothing here is a failed review: {waivable:?}");
    assert_eq!(blocking.len(), 2);
    assert!(partition_waivable(&[]).1.is_empty());
}

#[test]
fn the_go_carries_the_waiver_and_an_ordinary_go_is_unchanged() {
    let waived = go_approval_body_waiving(5129, "r1", HEAD, "overrule demo", &["code".to_string(), "quality".to_string()]).unwrap();
    // the action is embedded JSON-escaped inside the row body
    assert!(waived.contains(r#"\"waives\":[\"code\",\"quality\"]"#), "the go action carries the waiver: {waived}");
    // the ordinary go (the delegating wrapper) is byte-identical to the empty-waiver form, so a
    // no-waiver go and its signature are unchanged by #5129
    assert_eq!(
        go_approval_body(5129, "r1", HEAD, "overrule demo").unwrap(),
        go_approval_body_waiving(5129, "r1", HEAD, "overrule demo", &[]).unwrap()
    );
    assert!(!go_approval_body(5129, "r1", HEAD, "overrule demo").unwrap().contains("waives"), "a no-waiver go has no waives key");
}

#[test]
fn the_waived_branch_posts_a_go_waiving_only_the_failed_reviews() {
    // run_demo's vouch branch routes through vouch_go_plan, then go_approval_body_waiving. This
    // exercises that waived branch from the "missing" list to the posted go action: a lone failed
    // review is waivable (the go carries it), while a missing vouch or a not-run gate still blocks.
    let waivable = werk_demo::vouch_go_plan(&["quality fail".to_string()]).expect("a lone failed review is waivable, not blocking");
    assert_eq!(waivable, vec!["quality".to_string()]);
    let body = go_approval_body_waiving(5129, "r1", HEAD, "overrule demo", &waivable).unwrap();
    assert!(body.contains(r#"\"waives\":[\"quality\"]"#), "the posted go waives the failed review: {body}");
    // NEGATIVE PROOF: a missing vouch and a not-run gate BLOCK (Err), and the failed review is not
    // among the blockers — it is the only thing waivable.
    let blocking = werk_demo::vouch_go_plan(&[
        "quality fail".to_string(), "owner vouch (kade)".to_string(), "arch -".to_string(),
    ]).unwrap_err();
    assert!(blocking.contains(&"owner vouch (kade)".to_string()) && blocking.contains(&"arch -".to_string()), "a missing vouch and a not-run gate block: {blocking:?}");
    assert!(!blocking.contains(&"quality fail".to_string()), "the failed review is waivable, never a blocker");
}
