// @test-type: unit — pure: Loki answers and the card's window; no Loki, no board
// @domain: cicd
// @card: #4889
//! Land 11-05: borg-verify read Loki's 429 ("too many outstanding requests") as "no result
//! yet" for all 19 now-checks, twice, and asked 30 days per check. Now the window starts at
//! the card's creation and an answer that is not 200 is an error.
//! Exercises borg-prove src/lib.rs loki_seen, test_seen, card_created, judge.
use borg_prove::{card_created, checks_from_card, judge, loki_seen, test_seen, test_logql, test_logql_main, test_target_parts, Outcome};

const ANSWER: &str = r#"{"data":{"result":[{"values":[["1793922046412681000","{\"event\":\"test.case.passed\",\"trace\":\"t1\"}"]]}]}}"#;

#[test]
fn a_200_answer_is_read_for_its_newest_case() {
    assert_eq!(loki_seen("200", ANSWER).unwrap().map(|(_, r)| r).as_deref(), Some("pass"));
    assert_eq!(loki_seen("200", r#"{"data":{"result":[]}}"#), Ok(None));
}

#[test]
fn negative_proof_a_429_is_an_error_never_no_result() {
    let e = loki_seen("429", "too many outstanding requests").unwrap_err();
    assert!(e.starts_with("error: Loki answered 429"), "{e}");
    let c = checks_from_card(4889, "## AC\n- [x] a check: test platform/tests/x.bats\n").remove(0);
    let seen = test_seen(Err(e), Ok(None));
    match judge(&c, &seen) {
        Outcome::Unmeasured(why) => assert!(why.contains("Loki answered 429") && !why.contains("no result yet"), "{why}"),
        o => panic!("a refused lookup must be an unmeasured error, got {o:?}"),
    }
    // and with no error and no events it is still "no result yet"
    match judge(&c, &test_seen(Ok(None), Ok(None))) {
        Outcome::Unmeasured(why) => assert!(why.contains("no result yet"), "{why}"),
        o => panic!("{o:?}"),
    }
}

// #5128 AC2 — a `test` target is `<file> [case]`. The query must match the NAMED CASE in the
// NAMED FILE and never truncate to (or collapse) the whole string into one token.
#[test]
fn test_target_parts_splits_file_and_case() {
    assert_eq!(test_target_parts("t/x.bats case_a"), ("t/x.bats".into(), Some("case_a".into())));
    assert_eq!(test_target_parts("t/x.bats"), ("t/x.bats".into(), None));
    assert_eq!(test_target_parts("  t/x.bats  "), ("t/x.bats".into(), None));
}

#[test]
fn a_file_and_case_target_queries_both_file_and_case() {
    let q = test_logql("platform/tests/4419-domain-tag-gate.bats new_per_card_suite_rejected", 5128);
    // the file is matched AND the case is required as its own label stage
    assert!(q.contains("file=~\".*platform/tests/4419-domain-tag-gate.bats\""), "{q}");
    assert!(q.contains("| case=\"new_per_card_suite_rejected\""), "{q}");
    assert!(q.contains("| card_id=\"5128\""), "{q}");
    // NEGATIVE PROOF: the case is NOT swallowed into the file match, and the whole "file case"
    // string is never one token (the pre-#5128 truncation bug would make it so).
    assert!(!q.contains("file=~\".*platform/tests/4419-domain-tag-gate.bats new_per_card_suite_rejected\""), "{q}");
    assert!(!q.contains("case=\"platform/tests/4419-domain-tag-gate.bats new_per_card_suite_rejected\""), "{q}");
}

#[test]
fn a_file_only_target_keeps_the_pre_5128_file_or_case_match() {
    let q = test_logql("platform/tests/x.bats", 4889);
    // file-only (or a bare case name): the single token matched as file OR case, as before
    assert!(q.contains("file=~\".*platform/tests/x.bats\" or file=\"platform/tests/x.bats\" or case=\"platform/tests/x.bats\""), "{q}");
    // and main's nightly query carries the same clauses, without card_id
    let m = test_logql_main("platform/tests/x.bats");
    assert!(m.contains("role=\"nightly\"") && m.contains("or case=\"platform/tests/x.bats\""), "{m}");
    assert!(!m.contains("card_id"), "{m}");
}

// #5128 AC2 NEGATIVE PROOF — a named case that does not exist yields no events → Unmeasured
// (refused), never a silent pass. (With the query fixed, "no events" is loki_seen Ok(None),
// which judge turns into "no result yet"; the broken pre-#5128 query matched nothing for the
// same reason, but then NO file+case check could ever be met — this proves the met path works
// below while the absent case stays unmeasured.)
#[test]
fn a_named_case_with_no_events_is_unmeasured_not_a_pass() {
    let c = checks_from_card(5128, "## AC\n- [x] a check: test platform/tests/x.bats missing_case\n").remove(0);
    assert_eq!(c.target, "platform/tests/x.bats missing_case");
    match judge(&c, &test_seen(Ok(None), Ok(None))) {
        Outcome::Unmeasured(why) => assert!(why.contains("no result yet"), "{why}"),
        o => panic!("a missing case must be unmeasured, got {o:?}"),
    }
    // the same check MET when its case's latest event is a pass (the met path is reachable)
    assert_eq!(judge(&c, &Some("pass".into())).word(), "met");
}

#[test]
fn the_window_starts_at_the_cards_creation() {
    let view = "#4889 one proof path\n  Status:   WIP\n  Created:  2026-11-04T22:51:49Z\n  Updated:  2026-11-05T19:21:25Z\n";
    assert_eq!(card_created(view).as_deref(), Some("2026-11-04T22:51:49Z"));
    assert_eq!(card_created("no header"), None, "NEGATIVE PROOF: no Created line, no window");
}

#[test]
fn an_old_card_is_asked_for_29_days_at_most() {
    use borg_prove::{rfc3339_epoch, window_start};
    // 2026-11-04T22:51:49Z, checked against `date -u -j -f`
    assert_eq!(rfc3339_epoch("2026-11-04T22:51:49Z"), Some(1793832709));
    assert_eq!(rfc3339_epoch("1970-01-01T00:00:00Z"), Some(0));
    let now = 1793930000;
    let fresh = now - 86400;
    assert_eq!(window_start(fresh, now), fresh, "a new card: from its creation");
    // NEGATIVE PROOF (code review, run 20): a card from August is not asked for 70+ days
    let august = rfc3339_epoch("2026-08-24T12:00:00Z").unwrap();
    assert_eq!(window_start(august, now), now - 29 * 86400);
}
