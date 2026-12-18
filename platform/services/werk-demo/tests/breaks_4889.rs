// @test-type: unit — pure: the breaks/notes split over recorded findings; no model
// @domain: cicd
// @card: #4889 (apply_breaks/open_findings) · #5129 (the model breaks-question removed)
//! Jeff 2026-11-05 16:05: a finding that blocks the land stays a fail; every other finding is
//! a note on his go page, and ships. #5129 removed the per-round model question that decided
//! which was which (breaks_prompt/breaks_answer/classify_breaks) — it flip-flopped on one
//! unchanged input (#5125 runs 18-20). apply_breaks stays: it renders the split from a
//! bool-vec, now computed deterministically (see review_policy_5129.rs). This still pins
//! apply_breaks + open_findings, the mechanism the deterministic vec feeds.
use werk_demo::{apply_breaks, open_findings};

const RED: &str = "[part 1/2 fail] /code-review: a.rs:1 — loses Jeff's message | note: b.rs:2 — style | carried (not yet fixed): c.rs:3 — item 2 — slow";

#[test]
fn the_open_findings_are_the_fails_and_the_carried_never_the_notes() {
    assert_eq!(open_findings(RED), vec!["a.rs:1 — loses Jeff's message", "c.rs:3 — item 2 — slow"]);
}

#[test]
fn findings_that_break_nothing_become_notes_and_the_gate_passes() {
    let (r, f) = apply_breaks("fail", RED, Some(&[false, false]));
    assert_eq!(r, "pass", "{f}");
    assert!(f.contains("note: a.rs:1 — loses Jeff's message") && f.contains("note: c.rs:3 — item 2 — slow") && f.contains("note: b.rs:2"), "{f}");
}

#[test]
fn negative_proof_one_finding_that_blocks_keeps_the_gate_red() {
    let (r, f) = apply_breaks("fail", RED, Some(&[true, false]));
    assert_eq!(r, "fail");
    assert!(f.contains("/code-review: a.rs:1 — loses Jeff's message") && f.contains("note: c.rs:3"), "{f}");
}

#[test]
fn negative_proof_no_vec_or_a_mismatched_vec_leaves_the_red() {
    assert_eq!(apply_breaks("fail", RED, None), ("fail".to_string(), RED.to_string()));
    assert_eq!(apply_breaks("fail", RED, Some(&[false])).0, "fail");
    assert_eq!(apply_breaks("error", "x", Some(&[])).0, "error");
}
