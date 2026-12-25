// @test-type: unit — pure: AC check parsing over card text; no cards CLI.
// @domain: cicd
// @card: #4889
//! AC9: no two AC point to the same check file, and every AC names one (AC6: a card with
//! no checks fails). validate refuses before any review runs.
use werk_demo::ac_check_problems;

#[test]
fn every_ac_with_its_own_check_has_no_problem() {
    let v = "  - [x] a. check: test t/a.bats\n  - [ ] b. check: http /health 200\n";
    assert!(ac_check_problems(v).is_empty(), "{:?}", ac_check_problems(v));
}

#[test]
fn negative_proof_two_ac_on_one_check_file_are_refused() {
    let v = "  - [x] a. check: test t/x.bats\n  - [x] b. check: test t/x.bats\n";
    assert_eq!(ac_check_problems(v), vec!["AC 2 shares its check `test t/x.bats` with AC 1"]);
}

// #5128 AC2 — the check unit is file + CASE, not the file alone. Two AC may name
// DIFFERENT cases in one shared suite file (the whole point: extend an existing
// domain/test-type suite, one case per AC) and that is NOT a shared-check problem.
#[test]
fn two_ac_different_cases_one_file_pass() {
    let v = "  - [x] a. check: test t/x.bats case_a\n  - [x] b. check: test t/x.bats case_b\n";
    assert!(ac_check_problems(v).is_empty(), "{:?}", ac_check_problems(v));
}

// #5128 AC2 — BOTH states the file+case uniqueness rule must separate, in ONE case,
// so the card's AC2 check can name a single case that proves the negative AND the
// positive (the demo code review asked the AC's check to exercise more than the pass):
//   NEGATIVE — same file AND same case is one check for two AC, so it is refused;
//   POSITIVE — two AC naming DIFFERENT cases in that same file are distinct, no problem.
// If uniqueness truncated to the file, the positive line would red; if it ignored the
// case, the negative line would pass — the two must be told apart.
#[test]
fn negative_proof_two_ac_same_file_and_case_refused() {
    let same = "  - [x] a. check: test t/x.bats case_a\n  - [x] b. check: test t/x.bats case_a\n";
    assert_eq!(ac_check_problems(same), vec!["AC 2 shares its check `test t/x.bats case_a` with AC 1"]);
    let different = "  - [x] a. check: test t/x.bats case_a\n  - [x] b. check: test t/x.bats case_b\n";
    assert!(ac_check_problems(different).is_empty(), "{:?}", ac_check_problems(different));
}

#[test]
fn negative_proof_an_ac_with_no_check_is_refused() {
    let v = "  - [x] a. check: test t/a.bats\n  - [ ] b, after land, by hand\n";
    assert_eq!(ac_check_problems(v), vec!["AC 2 names no check"]);
}

#[test]
fn negative_proof_a_check_word_with_no_target_is_no_check() {
    // "check:" alone (or with a kind but no target) names nothing to run
    let v = "  - [x] a. check: test\n";
    assert_eq!(ac_check_problems(v), vec!["AC 1 names no check"]);
}

#[test]
fn negative_proof_two_deferred_checks_are_told_apart_by_their_inner_target() {
    let v = "  - [x] n. check: test t/n.bats\n  - [ ] a. check: after test t/a.bats\n  - [ ] b. check: after test t/b.bats\n";
    assert!(ac_check_problems(v).is_empty(), "{:?}", ac_check_problems(v));
    let same = "  - [ ] a. check: after test t/a.bats\n  - [ ] b. check: test t/a.bats\n";
    assert_eq!(ac_check_problems(same), vec!["AC 2 shares its check `test t/a.bats` with AC 1"]);
}

#[test]
fn this_cards_own_ac_pass() {
    let v = include_str!("fixtures/ac_4889.txt");
    assert!(ac_check_problems(v).is_empty(), "{:?}", ac_check_problems(v));
}

#[test]
fn negative_proof_a_card_whose_every_ac_is_after_is_refused_before_the_go() {
    let all_after = "  - [ ] a. check: after test t/a.bats\n  - [ ] b. check: after test t/b.bats\n";
    assert_eq!(ac_check_problems(all_after), vec!["every AC is `check: after`: nothing proves this card before the land, so it can never be Proven"]);
    let one_now = "  - [x] a. check: test t/x.bats\n  - [ ] b. check: after test t/b.bats\n";
    assert!(ac_check_problems(one_now).is_empty(), "{:?}", ac_check_problems(one_now));
}
