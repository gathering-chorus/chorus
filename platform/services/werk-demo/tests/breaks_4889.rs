// @test-type: unit — pure: the breaks/notes split over recorded findings; no model
// @domain: cicd
// @card: #4889 (apply_breaks/open_findings) · #5129 (the model breaks-question removed)
//! Jeff 2026-11-05 16:05: a finding that blocks the land stays a fail; every other finding is
//! a note on his go page, and ships. #5129 removed the per-round model question that decided
//! which was which (breaks_prompt/breaks_answer/classify_breaks) — it flip-flopped on one
//! unchanged input (#5125 runs 18-20). apply_breaks stays: it renders the split from a
//! bool-vec, now computed deterministically (see review_policy_5129.rs). This still pins
//! apply_breaks + open_findings, the mechanism the deterministic vec feeds.
//! #5129 (Silas 2026-12-18) — apply_breaks/open_findings now operate on typed Findings; the flipped
//! note KEEPS its source. The old `[part i/n]` wrapper and per-blob label are gone.
use werk_demo::{apply_breaks, open_findings, parse_findings, serialize_findings, Finding};

// a /code-review fail, a note, and a carried /code-review fail — each led by its source label.
const RED: &str = "src:code-review a.rs:1 — loses Jeff's message | src:code-review note: b.rs:2 — style | src:code-review carried (not yet fixed): c.rs:3 — item 2 — slow";
fn red() -> Vec<Finding> { parse_findings(RED) }

#[test]
fn the_open_findings_are_the_fails_and_the_carried_never_the_notes() {
    let r = red();
    let bodies: Vec<&str> = open_findings(&r).into_iter().map(|f| f.body.as_str()).collect();
    assert_eq!(bodies, vec!["a.rs:1 — loses Jeff's message", "c.rs:3 — item 2 — slow"]);
}

#[test]
fn findings_that_break_nothing_become_notes_and_the_gate_passes() {
    let (r, out) = apply_breaks("fail", &red(), Some(&[false, false]));
    let f = serialize_findings(&out);
    assert_eq!(r, "pass", "{f}");
    assert!(f.contains("note: a.rs:1 — loses Jeff's message") && f.contains("note: c.rs:3 — item 2 — slow") && f.contains("note: b.rs:2"), "{f}");
}

#[test]
fn negative_proof_one_finding_that_blocks_keeps_the_gate_red() {
    let (r, out) = apply_breaks("fail", &red(), Some(&[true, false]));
    let f = serialize_findings(&out);
    assert_eq!(r, "fail");
    assert!(f.contains("src:code-review a.rs:1 — loses Jeff's message") && f.contains("note: c.rs:3"), "{f}");
}

#[test]
fn negative_proof_no_vec_or_a_mismatched_vec_leaves_the_red() {
    assert_eq!(apply_breaks("fail", &red(), None), ("fail".to_string(), red()));
    assert_eq!(apply_breaks("fail", &red(), Some(&[false])).0, "fail");
    assert_eq!(apply_breaks("error", &parse_findings("src:code x"), Some(&[])).0, "error");
}
