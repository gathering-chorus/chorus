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
//!
//! #5129 (Silas 2026-12-18) — notability gates on the finding's TYPED SOURCE, never a substring. The
//! three exemption-soundness modes (carried loses its label; a batched clean first part drops the
//! label for the rest; a body that contains a label forges a segment) are all one bug, closed by
//! carrying Source as a field. Three fixtures below, each red against the specific mutant (#3734).
use werk_demo::{apply_breaks, apply_ledger, combine_verdicts, deterministic_breaks, findings_with_source,
    note_category, open_findings, parse_findings, serialize_findings, Finding, Kind, Source};

mod common;
use common::files;

// AC1 — the real record this card exists for: #5126's gate-code block (ops/logs/werk-demo.jsonl
// line 57292), 10/10 tests green, every open finding a wording/comment/test-housekeeping nit. In the
// recorded format each finding is led by its `src:code` label; the last is a carried fail.
const CARD_5126: &str = "src:code platform/services/werk-demo/src/lib.rs:702 — the demo badge wording still calls the combined count 'registered' \
| src:code platform/services/werk-test/src/main.rs:1304 — the comment block above the changed code still describes the old two-line behaviour \
| src:code platform/services/werk-test/src/main.rs:1318 — the card-coverage line changes shape, which breaks the stated guarantee the registered line is stable for readers \
| src:code platform/tests/4536-card-own-counts-covered.bats:31 — no test exercises the mixed case \
| src:code platform/tests/4536-card-own-counts-registry.bats:25 — the negative assertion was widened to any occurrence, making it brittle \
| src:code platform/services/werk-test/src/main.rs:1311 — two near-identical println! branches exist only to keep the old string verbatim \
| src:code carried (not yet fixed): platform/tests/lib/card-own-cov-5126.bash:86 — each fixture run records a demo test-result against the real card 5129";

#[test]
fn ac1_every_nit_category_is_a_note_and_the_gate_passes() {
    let now = parse_findings(CARD_5126);
    let breaks = deterministic_breaks(&now);
    assert!(breaks.iter().all(|b| !b), "every #5126 finding is a note, none blocks: {:?}", breaks);
    let (r, out) = apply_breaks("fail", &now, Some(&breaks));
    assert_eq!(r, "pass", "a card of pure nits reaches a go: {}", serialize_findings(&out));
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
    let behaviour = parse_findings("src:code src/pay.rs:42 — refunds the full amount where the partial was intended, so a partial refund overpays");
    assert_eq!(note_category(&open_findings(&behaviour)[0].body), None);
    assert_eq!(deterministic_breaks(&behaviour), vec![true], "a behaviour finding blocks");
    assert_eq!(apply_breaks("fail", &behaviour, Some(&deterministic_breaks(&behaviour))).0, "fail");
}

#[test]
fn ac2_negative_proof_a_named_mutant_blocks_even_on_a_test_file() {
    // #3734 preserved: a finding naming a concrete mutant the test still passes BLOCKS, even on a
    // test file (the mutant check runs before every note rule).
    let hollow = parse_findings("src:code platform/tests/pay.bats:10 — the assertion passes even if the balance is wrong");
    assert_eq!(note_category(&open_findings(&hollow)[0].body), None, "a hollow-test mutant is never a note");
    // deterministic_breaks must TRACK note_category per finding, not return a constant: on the SAME
    // test file the mutant blocks (true) while a plain housekeeping nit notes (false). A constant
    // mutant (always-true or always-false) dies on this [true, false].
    let mixed = parse_findings("src:code platform/tests/pay.bats:10 — the assertion passes even if the balance is wrong | src:code platform/tests/pay.bats:10 — no test exercises the refund path");
    assert_eq!(deterministic_breaks(&mixed), vec![true, false], "block tracks note_category, not a constant");
}

#[test]
fn negative_proof_security_and_semgrep_findings_never_become_notes() {
    // A /security-review or semgrep finding ALWAYS blocks, even when its text carries a note keyword
    // ("comment", "wording") — gated on the typed source, not the text (security review, run 6).
    let sec = parse_findings("src:security src/auth.rs:9 — the comment says the token is checked but the wording hides that it never is");
    assert_eq!(deterministic_breaks(&sec), vec![true], "a security finding blocks even with a note keyword");
    let sg = parse_findings("src:semgrep src/sql.rs:4 — a log message interpolates user input (sql injection)");
    assert_eq!(deterministic_breaks(&sg), vec![true], "a semgrep finding blocks even with a note keyword");
    // CONTROL: the SAME wording from gate-code IS a note — proving the typed source (not the text) is
    // what blocks the security/semgrep findings above.
    let code = parse_findings("src:code src/x.rs:9 — the comment wording is misleading");
    assert_eq!(deterministic_breaks(&code), vec![false], "the same wording from gate-code is a note");
}

// ───────────────────────── #5129 mode fixtures (Silas 2026-12-18) ─────────────────────────

#[test]
fn mode_a_a_carried_security_finding_still_blocks() {
    // MODE A: a security finding, unfixed, carries to the next round. The old carry stripped its
    // label → it re-derived as a note. Now the carry keeps Source::SecurityReview as a field, so it
    // still blocks. The round-trip is through the RECORDED string (serialize→parse), the real path.
    let prior_round = vec![Finding { source: Source::SecurityReview, kind: Kind::Fail,
        body: "src/auth.rs:9 — the wording of the comment hides that the token is never checked".to_string() }];
    let recorded = serialize_findings(&prior_round);
    let prior = parse_findings(&recorded);
    // next round: a delta that touched some OTHER file, raising nothing new → the security finding carries.
    let (r, out) = apply_ledger("pass", &[], Some(&prior), Some(&files(&["src/unrelated.rs"])));
    assert_eq!(r, "fail", "the carried security finding keeps the round red: {}", serialize_findings(&out));
    let breaks = deterministic_breaks(&out);
    assert!(breaks.iter().all(|b| *b), "the carried security finding still BLOCKS (never a note): {breaks:?}");
    // MUTANT: were the carried source lost (re-derived to Unknown-by-text or dropped), note_category
    // over this wording ("comment", "wording") would make it a note — this asserts it does not.
    assert_eq!(out[0].source, Source::SecurityReview, "carry preserved the typed source");
}

#[test]
fn mode_b_a_batched_clean_first_part_does_not_drop_the_security_label() {
    // MODE B: the gate's own model review passes (a clean FIRST part, "no findings"); /security-review
    // is a LATER part (part >= 2) that raises findings. The old per-part label sat on the first part
    // only, so a clean first part dropped the source for the rest. Build each part the way run_one_gate
    // does — findings_with_source assigns the source per part — and COMBINE them, so the carry goes
    // through the real combine → serialize → parse path. (Run 10: the old fixture set Source directly
    // and parsed an empty "no findings", so it proved nothing and the revert-the-carry mutant survived.)
    let clean_first = ("pass".to_string(), findings_with_source(Source::Code, "no findings"));
    let security_part = ("fail".to_string(), findings_with_source(
        Source::SecurityReview,
        "src/a.rs:1 — the comment is misleading | src/b.rs:2 — wording hides a missing auth check"));
    let (_r, combined) = combine_verdicts(&[clean_first, security_part], &[]);
    let reparsed = parse_findings(&serialize_findings(&combined));
    let breaks = deterministic_breaks(&reparsed);
    assert_eq!(breaks, vec![true, true], "every security finding blocks even behind a clean first part: {breaks:?}");
    // the revert-the-carry mutant dies here: if Source were not carried through combine, note_category's
    // "comment"/"wording" markers would downgrade these to notes → breaks != [true, true].
    assert!(reparsed.iter().filter(|f| f.is_fail()).all(|f| f.source == Source::SecurityReview),
        "the security source survived the clean-first-part batch: {reparsed:?}");
}

#[test]
fn mode_c_a_body_that_literally_starts_with_a_source_label_is_not_forged() {
    // MODE C: a gate-code finding whose BODY literally begins with "src:security …". The old scan read
    // a segment's leading text as its source, so this body could forge a security (or, worse, a note)
    // classification. Now the FIRST token is the real source label (consumed exactly once); the body's
    // leading "src:security" is never re-interpreted.
    let planted = vec![Finding { source: Source::Code, kind: Kind::Fail,
        body: "src:security src/x.rs:9 — the comment wording is misleading".to_string() }];
    let reparsed = parse_findings(&serialize_findings(&planted));
    assert_eq!(reparsed.len(), 1, "the body did not fragment into a forged segment");
    assert_eq!(reparsed[0].source, Source::Code, "the real source survives; the body's label is not read as source");
    assert_eq!(reparsed[0].body, "src:security src/x.rs:9 — the comment wording is misleading", "the body is intact");
    // and it classifies by its REAL source (Code + wording) → a note, NOT a forced security block and
    // NOT an escape: the control proves the text alone never decides.
    assert_eq!(deterministic_breaks(&reparsed), vec![false], "classified by its real source, a wording nit → note");

    // the dangerous direction, proven dead: a body carrying " | src:security …" cannot split off a
    // forged note-able segment, because serialize escapes the delimiter inside a body.
    let injection = vec![Finding { source: Source::SecurityReview, kind: Kind::Fail,
        body: "src/auth.rs:1 — bypass | src:code wording nit".to_string() }];
    let reparsed = parse_findings(&serialize_findings(&injection));
    assert_eq!(reparsed.len(), 1, "an embedded ' | src:code' did not forge a second segment");
    assert_eq!(reparsed[0].source, Source::SecurityReview);
    assert_eq!(deterministic_breaks(&reparsed), vec![true], "the real security finding still blocks");
}

#[test]
fn run13_a_finding_mentioning_a_meta_phrase_midtext_keeps_its_source_and_blocks() {
    // #5129 run 13 — is_meta_body must match ONLY a bare sentinel, and findings_with_source tags the
    // source before meta-detect. A /security-review finding that merely STARTS with the word
    // "unmeasured" (no colon — NOT the "unmeasured:" sentinel) was swallowed as Meta by the old path
    // (is_meta_body ran first and matched starts_with("unmeasured")), losing its source and never
    // blocking. RED on the old code (Meta/Unknown), GREEN on the fix (a blocking Fail that keeps its
    // source) — a real negative proof, not one that passes both ways.
    let f = findings_with_source(Source::SecurityReview, "unmeasured auth path lets the token be reused");
    assert_eq!(f.len(), 1);
    assert_eq!((f[0].kind, f[0].source), (Kind::Fail, Source::SecurityReview),
        "a finding starting with 'unmeasured' (no colon) keeps its source and is not Meta: {f:?}");
    assert_eq!(deterministic_breaks(&f), vec![true], "and the security finding still blocks");
    // label-first guard (NON-hollow): a LABELLED finding whose body ENDS WITH the strict-marker phrase.
    // With label-first it is a Fail(Code); if is_meta_body ran first (the guard removed) it would match
    // the anchored strict marker and become Meta — so this is RED when the guard is removed.
    let p = parse_findings("src:code platform/tests/x.bats:1 — the skill names no fail-items: every finding fails");
    assert_eq!((p[0].kind, p[0].source), (Kind::Fail, Source::Code), "a labelled finding ending with the strict-marker phrase stays a Fail, not Meta: {p:?}");
    assert_eq!(deterministic_breaks(&p), vec![true], "and it blocks");
    // CONTROL: the real bare sentinel "unmeasured: …" (WITH the colon) is STILL Meta, and "no findings"
    // too — the check distinguishes the two states, never a blanket "never Meta".
    assert_eq!(findings_with_source(Source::Code, "unmeasured: too big to read whole: a/x.lock")[0].kind,
        Kind::Meta, "the bare 'unmeasured:' sentinel is still Meta");
    assert_eq!(findings_with_source(Source::Code, "no findings")[0].kind, Kind::Meta, "bare 'no findings' is Meta");
}
