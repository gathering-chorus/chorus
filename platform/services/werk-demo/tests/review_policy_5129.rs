// @test-type: unit — pure: the deterministic note/block split; no model, ever
// @domain: cicd
// @card: #5129
// @owner: kade
//! #5129 — a review blocks only on behaviour; comments/docs, report wording, test housekeeping and
//! test-only side effects are notes. The split is note_category/deterministic_breaks, a PURE
//! function of the finding text and its file — never a model, so the same finding cannot classify
//! two ways across runs (the #5125 doom-loop). The reversal rule was dropped (Jeff's signed go-
//! waiver covers flip-flops; auto-note-on-rewording was a laundering hole). A /security-review or
//! semgrep finding is NEVER a note. apply_breaks then renders the split (see breaks_4889.rs).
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
    let breaks = deterministic_breaks(CARD_5126);
    assert!(breaks.iter().all(|b| !b), "every #5126 finding is a note, none blocks: {:?}", breaks);
    let (r, f) = apply_breaks("fail", CARD_5126, Some(&breaks));
    assert_eq!(r, "pass", "a card of pure nits reaches a go: {f}");
}

#[test]
fn ac1_each_category_names_itself() {
    assert_eq!(note_category("docs/design.md:3 — reword the intro"), Some("comments-docs"));
    assert_eq!(note_category("src/main.rs:1304 — the comment block describes the old behaviour"), Some("comments-docs"));
    assert_eq!(note_category("src/lib.rs:702 — the badge wording is misleading"), Some("report-wording"));
    assert_eq!(note_category("platform/tests/x.bats:31 — no test exercises the mixed case"), Some("test-housekeeping"));
    assert_eq!(note_category("platform/tests/lib/cov.bash:86 — the fixture records a result against the real card"), Some("test-side-effect"));
}

#[test]
fn ac2_negative_proof_a_behaviour_finding_blocks() {
    // A finding that changes runtime behaviour names no note category → it BLOCKS.
    let behaviour = "gate-code: src/pay.rs:42 — refunds the full amount where the partial was intended, so a partial refund overpays";
    assert_eq!(note_category(&open_findings(behaviour)[0]), None);
    assert_eq!(deterministic_breaks(behaviour), vec![true], "a behaviour finding blocks");
    assert_eq!(apply_breaks("fail", behaviour, Some(&deterministic_breaks(behaviour))).0, "fail");
}

#[test]
fn ac2_negative_proof_a_named_mutant_blocks_even_on_a_test_file() {
    // #3734 preserved: a finding naming a concrete mutant the test still passes BLOCKS, even on a
    // test file (the mutant check runs before every note rule).
    let hollow = "gate-code: platform/tests/pay.bats:10 — the assertion passes even if the balance is wrong";
    assert_eq!(note_category(&open_findings(hollow)[0]), None, "a hollow-test mutant is never a note");
    // deterministic_breaks must TRACK note_category per finding, not return a constant: on the SAME
    // test file the mutant blocks (true) while a plain housekeeping nit notes (false). A constant
    // mutant (always-true or always-false) dies on this [true, false].
    let nit = "gate-code: platform/tests/pay.bats:10 — no test exercises the refund path";
    assert_eq!(deterministic_breaks(&format!("{hollow} | {nit}")), vec![true, false], "block tracks note_category, not a constant");
}

#[test]
fn negative_proof_security_and_semgrep_findings_never_become_notes() {
    // A /security-review or semgrep finding ALWAYS blocks, even when its text carries a note keyword
    // ("comment", "wording") — a note category must never silently downgrade a real security finding
    // (security review, run 6).
    let sec = "/security-review: src/auth.rs:9 — the comment says the token is checked but the wording hides that it never is";
    assert_eq!(deterministic_breaks(sec), vec![true], "a security finding blocks even with a note keyword");
    let sg = "semgrep: src/sql.rs:4 — a log message interpolates user input (sql injection)";
    assert_eq!(deterministic_breaks(sg), vec![true], "a semgrep finding blocks even with a note keyword");
    // run 7 — a review with MULTIPLE findings: only the first segment carries the label, the rest
    // inherit it. EVERY finding blocks — the bug exempted only the first-labelled one.
    let multi = "/security-review: src/a.rs:1 — the comment is misleading | src/b.rs:2 — wording hides a missing auth check";
    assert_eq!(deterministic_breaks(multi), vec![true, true], "every finding of a security review blocks, not just the first");
    // CONTROL: the SAME wording from gate-code IS a note — proving the exemption (not the text) is
    // what blocks the security/semgrep findings above.
    let code = "gate-code: src/x.rs:9 — the comment wording is misleading";
    assert_eq!(deterministic_breaks(code), vec![false], "the same wording from gate-code is a note");
}
