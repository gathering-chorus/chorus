// @test-type: unit — pure: the deterministic note/block split; no model, ever
// @domain: cicd
// @card: #5129 · owner: kade
//! #5129 — a review blocks only on behaviour; comments/docs, report wording, test housekeeping
//! and test-only side effects are notes; a reversal of a prior round's finding on the same line
//! is a note automatically; a concrete mutant that passes the test still BLOCKS (#3734). The
//! split is `note_category`/`deterministic_breaks`, a PURE function of the finding, its file and
//! the prior round — never a model. This is why #5125's doom-loop ends: the same finding cannot
//! classify two ways across runs. apply_breaks then renders the split (see breaks_4889.rs).
use werk_demo::{apply_breaks, deterministic_breaks, note_category, open_findings};

// AC1 — the real record this card exists for: #5126's gate-code block (ops/logs/werk-demo.jsonl
// line 57292), 10/10 tests green, every open finding a wording/comment/test-housekeeping nit.
const CARD_5126: &str = "gate-code: platform/services/werk-demo/src/lib.rs:702 — the demo badge wording still calls the combined count 'registered' \
| gate-code: platform/services/werk-test/src/main.rs:1304 — the comment block above the changed code still describes the old two-line behaviour \
| gate-code: platform/services/werk-test/src/main.rs:1318 — the card-coverage line changes shape, which breaks the stated guarantee the registered line is stable for readers \
| gate-code: platform/tests/4536-card-own-counts-covered.bats:31 — no test exercises the mixed case \
| gate-code: platform/tests/4536-card-own-counts-registry.bats:25 — the negative assertion was widened to any occurrence, making it brittle \
| gate-code: platform/services/werk-test/src/main.rs:1311 — two near-identical println! branches exist only to keep the old string verbatim \
| carried (not yet fixed): platform/tests/lib/card-own-cov-5126.bash:86 — each fixture run records a demo test-result against the real card 5129";

#[test]
fn ac1_every_nit_category_is_a_note_and_the_gate_passes() {
    let open = open_findings(CARD_5126);
    let breaks = deterministic_breaks(&open, &[]);
    assert!(breaks.iter().all(|b| !b), "every #5126 finding is a note, none blocks: {:?} {:?}", open, breaks);
    let (r, f) = apply_breaks("fail", CARD_5126, Some(&breaks));
    assert_eq!(r, "pass", "a card of pure nits reaches a go: {f}");
}

#[test]
fn ac1_each_category_names_itself() {
    // comments/docs: a .md file, and a finding about a comment
    assert_eq!(note_category("docs/design.md:3 — reword the intro", &[]), Some("comments-docs"));
    assert_eq!(note_category("src/main.rs:1304 — the comment block describes the old behaviour", &[]), Some("comments-docs"));
    // report wording
    assert_eq!(note_category("src/lib.rs:702 — the badge wording is misleading", &[]), Some("report-wording"));
    // test housekeeping
    assert_eq!(note_category("platform/tests/x.bats:31 — no test exercises the mixed case", &[]), Some("test-housekeeping"));
    // test-only side effect
    assert_eq!(note_category("platform/tests/lib/cov.bash:86 — the fixture records a result against the real card", &[]), Some("test-side-effect"));
}

#[test]
fn ac2_negative_proof_a_behaviour_finding_blocks() {
    // A finding that changes runtime behaviour names no note category → it BLOCKS.
    let behaviour = "gate-code: src/pay.rs:42 — refunds the full amount where the partial was intended, so a partial refund overpays";
    let open = open_findings(behaviour);
    let breaks = deterministic_breaks(&open, &[]);
    assert_eq!(breaks, vec![true], "a behaviour finding blocks: {:?}", open);
    assert_eq!(apply_breaks("fail", behaviour, Some(&breaks)).0, "fail");
    assert_eq!(note_category(&open[0], &[]), None);
}

#[test]
fn ac2_negative_proof_a_named_mutant_blocks_even_on_a_test_file() {
    // #3734 preserved: a finding naming a concrete mutant the test still passes BLOCKS, even
    // though it is on a test file (the mutant check runs before every note rule).
    let hollow = "gate-code: platform/tests/pay.bats:10 — the assertion passes even if the balance is wrong";
    let open = open_findings(hollow);
    assert_eq!(note_category(&open[0], &[]), None, "a hollow-test mutant is never a note");
    // deterministic_breaks must TRACK note_category per finding, not return a constant: on the SAME
    // test file, the mutant blocks (true) while a plain housekeeping nit notes (false). A constant
    // mutant (always-true or always-false) dies on this [true, false].
    let nit = "gate-code: platform/tests/pay.bats:10 — no test exercises the refund path";
    let mixed = open_findings(&format!("{hollow} | {nit}"));
    assert_eq!(deterministic_breaks(&mixed, &[]), vec![true, false], "block tracks note_category, not a constant");
}

#[test]
fn reversal_on_the_same_line_is_a_note_only_with_a_prior_finding() {
    // The #5125 flip-flop: a prior round flagged this line; this round flags it differently.
    // The reversal itself is the note — even when neither text is a known category.
    let prior = vec!["src/foo.rs:5 — returns the wrong value for empty input".to_string()];
    let now = open_findings("gate-code: src/foo.rs:5 — on a second look this path is correct; retracting");
    assert_eq!(note_category(&now[0], &prior), Some("reversal"), "a reversal on the same line is a note");
    // NEGATIVE PROOF / control: with no prior finding on that line, the same new finding BLOCKS.
    assert_eq!(note_category(&now[0], &[]), None, "no prior finding on that line → it blocks");
    // and an IDENTICAL prior finding is not a reversal — it carries as a fail (apply_ledger), so
    // note_category must not call it a reversal here.
    let same = open_findings("gate-code: src/foo.rs:5 — returns the wrong value for empty input");
    assert_eq!(note_category(&same[0], &prior), None, "an unchanged finding is carried, not a reversal");
}
