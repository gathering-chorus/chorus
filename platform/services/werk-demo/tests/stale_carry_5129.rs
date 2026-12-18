// @test-type: unit — pure: which prior findings may carry into a new review round.
// @domain: cicd
// @card: #5129
// @owner: wren
//! #5129 (Jeff 12-18: "why cant we get rid of the bogus findings") — the stale carry. A review
//! round's old range swept in another card's landed files (#5125's AWS scripts) and the ledger then
//! carried those findings red until files this card never touches changed. A prior finding now
//! carries only when its file is one this branch changes.
use werk_demo::{apply_ledger, parse_findings, prior_in_branch, Finding, Kind, Source};

fn branch() -> Vec<String> { vec!["platform/services/chorus-go/src/lib.rs".into()] }

#[test]
fn a_finding_on_another_cards_file_is_dropped_and_one_on_this_branch_is_kept() {
    let prior = parse_findings(concat!(
        "src:code platform/services/chorus-go/src/lib.rs:12 — item 2 — the loop never ends",
        " | src:code-review platform/scripts/aws-wine-diary-share.sh:170 — start failure swallowed",
        " | src:arch carried (not yet fixed): 'run'"));
    let kept = prior_in_branch(prior, &branch());
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(kept[0].body.contains("chorus-go/src/lib.rs:12"), "{kept:?}");
}

#[test]
fn negative_proof_a_kept_finding_still_carries_red_until_its_file_changes() {
    // the filter must not turn the carry off: an unfixed finding on a branch file stays red
    let prior = prior_in_branch(parse_findings("src:code platform/services/chorus-go/src/lib.rs:12 — item 2 — the loop never ends"), &branch());
    let now: Vec<Finding> = vec![];
    let (verdict, out) = apply_ledger("pass", &now, Some(&prior), Some(&["README.md".to_string()]));
    assert_eq!(verdict, "fail", "{out:?}");
    assert!(out.iter().any(|f| f.kind == Kind::Carried && f.source == Source::Code), "{out:?}");
    // and with the file outside the branch, nothing carries
    let gone = prior_in_branch(parse_findings("src:code platform/scripts/aws-wine-diary-share.sh:170 — x"), &branch());
    assert_eq!(apply_ledger("pass", &now, Some(&gone), Some(&["README.md".to_string()])).0, "pass");
}
