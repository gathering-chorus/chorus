// @test-type: unit — the review ledger over recorded findings; no model, no git
// @domain: cicd
// @card: #4889
//! Jeff 11-05 10:06 ("isnt there just a new commit to review?"): a round reads only what
//! changed since the last reviewed commit, and settled findings stay settled. Kade 10:07:
//! an earlier round's open finding carries forward until a later diff fixes it, never
//! dropped. No waiver (Kade 10:24). Exercises werk-demo src/lib.rs apply_ledger, last_reviewed.
//! #5129 (Silas 2026-12-18) — apply_ledger now operates on typed Findings; inputs are built with
//! parse_findings (the recorded format) and the output is read back with serialize_findings, so the
//! carry preserves each finding's typed SOURCE (recovered losslessly, never re-derived).
use werk_demo::{apply_ledger, deterministic_breaks, finding_key, last_reviewed, parse_findings, serialize_findings, Finding, Kind};

// recorded format: each finding led by its `src:<name>` label; a carried finding keeps it.
const PRIOR: &str = "src:arch src/a.rs:10 — item 2 — a reaches into b | src:arch src/b.rs:4 — item 3 — two paths | src:arch note: src/c.rs:1 — item 6 — naming";

mod common;
use common::files;
fn p(s: &str) -> Vec<Finding> { parse_findings(s) }
fn prior() -> Vec<Finding> { parse_findings(PRIOR) }

#[test]
fn negative_proof_an_unfixed_old_finding_still_shows_red_on_a_delta_round() {
    // the delta touched neither file and raised nothing new
    let (r, out) = apply_ledger("pass", &[], Some(&prior()), Some(&files(&["src/z.rs"])));
    let f = serialize_findings(&out);
    assert_eq!(r, "fail", "{f}");
    assert!(f.contains("carried (not yet fixed): src/a.rs:10 — item 2") && f.contains("carried (not yet fixed): src/b.rs:4 — item 3"), "{f}");
    assert!(!f.contains("carried (not yet fixed): src/c.rs") && f.contains("note: src/c.rs:1"), "a note carries as a note, never a failure: {f}");
}

#[test]
fn a_finding_whose_file_changed_and_is_not_raised_again_is_fixed() {
    let (r, out) = apply_ledger("pass", &[], Some(&prior()), Some(&files(&["src/a.rs", "src/b.rs"])));
    let f = serialize_findings(&out);
    assert_eq!(r, "pass", "{f}");
    assert!(!f.contains("src/a.rs") && !f.contains("src/b.rs"), "fixed findings are gone: {f}");
}

#[test]
fn a_finding_raised_again_counts_once_not_twice() {
    let now = p("src:arch src/a.rs:12 — item 2 — a still reaches into b");
    let (r, out) = apply_ledger("fail", &now, Some(&prior()), Some(&files(&["src/a.rs"])));
    let f = serialize_findings(&out);
    assert_eq!(r, "fail");
    assert_eq!(f.matches("src/a.rs").count(), 1, "{f}");
    assert!(f.contains("carried (not yet fixed): src/b.rs:4"), "{f}");
}

#[test]
fn a_whole_branch_round_carries_nothing_and_an_error_stays_unmeasured() {
    assert_eq!(apply_ledger("pass", &[], Some(&prior()), None).0, "pass");
    assert_eq!(apply_ledger("error", &p("src:semgrep x is not on canonical"), Some(&prior()), Some(&files(&[]))).0, "error");
}

#[test]
fn the_last_reviewed_commit_is_the_newest_record_that_names_one() {
    let w = "{\"ts\":1,\"event\":\"demo.gate.result\",\"card_id\":4889,\"gate\":\"arch\",\"commit\":\"aaa\",\"findings\":\"x\"}\n\
             {\"ts\":2,\"event\":\"demo.gate.result\",\"card_id\":4889,\"gate\":\"arch\",\"commit\":\"\",\"findings\":\"error\"}\n\
             {\"ts\":3,\"event\":\"demo.gate.result\",\"card_id\":4889,\"gate\":\"code\",\"commit\":\"ccc\",\"findings\":\"y\"}\n\
             {\"ts\":4,\"event\":\"demo.gate.result\",\"card_id\":48890,\"gate\":\"arch\",\"commit\":\"zzz\",\"findings\":\"z\"}\n";
    assert_eq!(last_reviewed(w, 4889, "arch"), Some(("aaa".to_string(), "x".to_string())));
    assert_eq!(last_reviewed(w, 4889, "quality"), None);
}

#[test]
fn a_findings_key_is_its_item_and_file() {
    assert_eq!(finding_key("src/a.rs:10 — item 2 — x"), (2, "src/a.rs".to_string()));
    assert_eq!(finding_key("platform/x.ts:3 — /gate-quality item 2: swallowed"), (2, "platform/x.ts".to_string()));
    assert_eq!(finding_key("a.rs:1 — b is undefined"), (0, "a.rs".to_string()));
}

#[test]
fn negative_proof_a_carried_finding_carries_again_until_its_file_changes() {
    // round N carried src/b.rs:4; round N+1 touched neither file and raised nothing
    let n = apply_ledger("pass", &[], Some(&prior()), Some(&files(&["src/a.rs"]))).1;
    let ns = serialize_findings(&n);
    assert!(ns.contains("carried (not yet fixed): src/b.rs:4"), "{ns}");
    // round N+1 reads the RECORDED string back (parse), proving source round-trips through carry.
    let (r, out) = apply_ledger("pass", &[], Some(&parse_findings(&ns)), Some(&files(&["src/z.rs"])));
    let f = serialize_findings(&out);
    assert_eq!(r, "fail", "{f}");
    assert!(f.contains("carried (not yet fixed): src/b.rs:4 — item 3") && !f.contains("carried (not yet fixed): carried"), "{f}");
    // fixed once its file changes and it is not raised again
    assert_eq!(apply_ledger("pass", &[], Some(&parse_findings(&ns)), Some(&files(&["src/b.rs"]))).0, "pass");
}

#[test]
fn a_note_stays_on_the_go_page_until_its_file_changes() {
    let prior = p("src:arch note: src/c.rs:1 — item 6 — naming | src:arch note: src/d.rs:2 — item 7 — slow");
    let (r, out) = apply_ledger("pass", &[], Some(&prior), Some(&files(&["src/d.rs"])));
    let f = serialize_findings(&out);
    assert_eq!(r, "pass", "a note never fails the round: {f}");
    assert!(f.contains("note: src/c.rs:1 — item 6 — naming"), "{f}");
    assert!(!f.contains("src/d.rs"), "NEGATIVE PROOF: a note whose file changed is gone: {f}");
}

#[test]
fn run15_a_carried_unknown_source_finding_is_legacy_cruft_and_drops() {
    // #5129 run 15 — a CARRIED finding with an Unknown source is legacy cruft from the mid-card typed-
    // format change; it DROPS, never carried as a blocking fail (else it carries red forever — no file
    // to clear). The REAL stale carry from this card's witness, verbatim:
    // (1) the file-less legacy cruft line (depcruise ran-clean note) → a VISIBLE note, not dropped.
    let legacy = parse_findings("src:unknown carried (not yet fixed): [part 2/2 pass] dependency-cruiser: note: ran clean — no dependency violations found");
    let (r, out) = apply_ledger("pass", &[], Some(&legacy), Some(&files(&["src/unrelated.rs"])));
    assert_eq!(r, "pass", "a carried Unknown does not hold the round red: {}", serialize_findings(&out));
    assert!(out.iter().any(|f| matches!(f.kind, Kind::Note) && f.body.contains("dependency-cruiser")), "the legacy Unknown carry is a VISIBLE note: {out:?}");
    assert!(!out.iter().any(|f| f.is_fail() && f.body.contains("dependency-cruiser")), "it never carries as a blocking fail: {out:?}");
    // (2) SECURITY-NEVER-NOTED (review, run 17): a legacy Unknown carry that is NOT a benign pass —
    // here a semgrep security fail in the pre-typed format — keeps BLOCKING, never demoted to a note.
    // Unknown is never_notable; only a mis-carried "[part N/N pass]" segment is demotable.
    let legacy_sec = parse_findings("src:unknown carried (not yet fixed): [part 1/2 fail] semgrep: hardcoded AWS secret in src/pay.rs:9");
    let (r3, out3) = apply_ledger("pass", &[], Some(&legacy_sec), Some(&files(&["src/unrelated.rs"])));
    assert_eq!(r3, "fail", "a legacy Unknown fail (not a pass) keeps the round RED: {}", serialize_findings(&out3));
    assert!(out3.iter().any(|f| f.is_fail() && f.body.contains("hardcoded AWS secret")), "it stays a blocking carry: {out3:?}");
    assert!(!out3.iter().any(|f| matches!(f.kind, Kind::Note) && f.body.contains("hardcoded AWS secret")), "NEGATIVE PROOF: security never becomes a note: {out3:?}");
    // (3) NEGATIVE PROOF: a REAL-source carried finding still carries RED — the #4889 carry is intact.
    let real = parse_findings("src:arch src/a.rs:10 — item 2 — a reaches into b");
    let (r2, out2) = apply_ledger("pass", &[], Some(&real), Some(&files(&["src/z.rs"])));
    assert_eq!(r2, "fail", "a real-source carry still blocks: {}", serialize_findings(&out2));
    assert!(serialize_findings(&out2).contains("carried (not yet fixed): src/a.rs:10"), "{}", serialize_findings(&out2));
    // (4) a CURRENT-round Unknown still BLOCKS — through apply_ledger, not only deterministic_breaks
    // (review, run 16): the shown-not-blocked rule is CARRY-path only.
    let current_unknown = parse_findings("src:unknown src/x.rs:1 — a forged or unparseable finding");
    assert_eq!(apply_ledger("fail", &current_unknown, None, None).0, "fail", "a current-round Unknown blocks at the ledger");
    assert_eq!(deterministic_breaks(&current_unknown), vec![true], "and at the breaks split");
}
