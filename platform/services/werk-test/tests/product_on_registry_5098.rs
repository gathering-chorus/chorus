// @test-type: integration — drives the built werk-test against temp git repos, a stand-in board and a fixture registry served on a local port; no live service
// @domain: tests
// @card: #5098
//! #4522 AC11, #5098 AC1/AC2 — werk-test runs a target repo's own suites, picked from the test
//! registry. A card whose werk is another repo (its repo:<name> label, resolved through that
//! repository's row) plans the suites the registry holds for that repo, runs them, and judges
//! the card by them. A leftover werk-test.suites is reported and not read.
//! NEGATIVE PROOFS: a red suite makes the card red; a suite the registry does not know is
//! refused by name and nothing runs; a card with no repo label is refused, never planned as
//! chorus's suites.

mod common;
use common::*;

const SUITE: &str = "designing/tests/test-shapes.sh";

#[test]
fn werk_test_runs_a_target_repo_s_registered_suites_5098() {
    // #5098 AC8 — the card changes the suite itself, so it is selected and runs (its registered row
    // + the diff both name it). tastings.ttl stays a registered non-suite in base, named "not a suite".
    let (code, out, events) = run_werk_test("e2e-green", "94522", OK_SUITE, true, &[SUITE, "designing/ontology/tastings.ttl"], true, SUITE);
    assert!(out.contains("scope(registry):   not a suite: designing/ontology/tastings.ttl"), "a registered non-suite is named: {out}");
    assert!(out.contains("scope(registry): 1 suite(s) of wine-diary from the test registry"), "{out}");
    assert!(out.contains("werk-test.suites is retired and was NOT read"), "the leftover list is reported: {out}");
    // NEGATIVE PROOF (Wren 17:20): the suite only the leftover list names never runs
    assert!(!out.contains("check-legacy.sh") && !out.contains("the retired list was read"), "{out}");
    assert!(case_events(&events, "94522", "designing/tests/check-legacy.sh").is_empty(), "{events}");
    assert!(!out.contains("doc-coherence-ratchet"), "chorus's doc ratchet is not a target repo's lane: {out}");
    assert_eq!(code, 0, "{out}");
    // the suite's cases reach the spine under this card and the suite's repo path
    let cases = case_events(&events, "94522", SUITE);
    assert!(!cases.is_empty() && cases.iter().all(|l| l.starts_with("test.case.passed")), "{events}");
}

#[test]
fn negative_proof_a_red_target_suite_makes_the_card_red_5098() {
    let (code, out, events) = run_werk_test("e2e-red", "94523", RED_SUITE, true, &[SUITE], false, "designing/ontology/tastings.ttl");
    assert_eq!(code, 1, "a failing registry suite is red, never clean: {out}");
    assert!(events.lines().any(|l| l.starts_with("test.failed") && l.contains(SUITE)), "{events}");
}

#[test]
fn negative_proof_an_unregistered_suite_is_refused_and_nothing_runs_5098() {
    let (code, out, events) = run_werk_test("e2e-unreg", "94525", OK_SUITE, true, &[], false, "designing/ontology/tastings.ttl");
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("suite-not-registered") && out.contains(SUITE), "{out}");
    assert!(case_events(&events, "94525", SUITE).is_empty(), "nothing ran: {events}");
}

#[test]
fn negative_proof_a_target_repo_card_without_its_label_runs_nothing_5098() {
    let (code, out, events) = run_werk_test("e2e-none", "94524", OK_SUITE, false, &[SUITE], true, "designing/ontology/tastings.ttl");
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("target-repo-no-label"), "{out}");
    assert!(case_events(&events, "94524", SUITE).is_empty(), "nothing ran: {events}");
}
