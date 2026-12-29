// @test-type: unit
// @domain: tests
//! #4536 — a `test` check reads the test's latest result from Loki (the
//! runner's test.case.* events), not from TestResult rows, which the runner
//! no longer writes. Card runs and the nightly both log there, so the latest
//! answer is whichever ran last.

use borg_prove::{combine_test_seen, latest_case_result, test_logql, test_target_parts, test_targets, unquote};

#[test]
fn the_query_names_the_test_by_file_or_case_and_matches_the_event_exactly() {
    let q = test_logql("platform/tests/x.bats", 4530);
    assert!(q.starts_with(r#"{job="platform-chorus", appName="chorus-events"}"#), "{q}");
    assert!(q.contains(r#"| json | event=~"test.case.(passed|failed|skipped)""#), "{q}"); // #4889: skips are read too
    assert!(q.contains(r#"file="platform/tests/x.bats" or case="platform/tests/x.bats""#), "{q}");
}

#[test]
fn a_quote_in_the_target_cannot_break_out_of_the_query() {
    let q = test_logql(r#"a" or file=~".*"#, 1);
    assert!(!q.contains(r#"a" or file=~".*""#), "{q}");
}

#[test]
fn the_newest_event_wins() {
    let body = r#"{"data":{"result":[{"stream":{},"values":[
        ["200","{\"event\":\"test.case.failed\",\"file\":\"x.bats\",\"case\":\"c\"}"],
        ["100","{\"event\":\"test.case.passed\",\"file\":\"x.bats\",\"case\":\"c\"}"]]}]}}"#;
    assert_eq!(latest_case_result(body).as_deref(), Some("fail"));
}

#[test]
fn no_events_is_no_answer_never_a_pass() {
    assert_eq!(latest_case_result(r#"{"data":{"result":[]}}"#), None);
    assert_eq!(latest_case_result("not json"), None);
}

// NEGATIVE PROOF (Silas 08:11): another card's branch run never answers for
// this card — the query is bound to the card being proved.
#[test]
fn only_the_card_being_proved_can_answer() {
    let q = test_logql("platform/tests/3706-model-census.bats", 4536);
    assert!(q.contains(r#"| card_id="4536" |"#), "{q}");
    assert!(!q.contains("4530"), "{q}");
}

// #5175 — the AC groups a multi-word case in quotes (`check: test <file> "a b c"`); the quotes
// are the AC's grouping, not part of the test.case event's `case` label. test_target_parts strips
// one surrounding pair so the Loki `case="..."` filter matches the unquoted event — every AC on
// #5175's land read unmeasured because the quoted form built `case="\"...\""`, which matches nothing.
#[test]
fn a_quoted_case_matches_the_event_without_its_grouping_quotes() {
    assert_eq!(unquote(r#""a b c""#), "a b c");
    let (f, c) = test_target_parts(r#"platform/tests/3325-verb-story.bats "story: a card goes from pull to accepted""#);
    assert_eq!(f, "platform/tests/3325-verb-story.bats");
    assert_eq!(c.as_deref(), Some("story: a card goes from pull to accepted"));
    let q = test_logql(r#"platform/tests/3325-verb-story.bats "story: a card goes from pull to accepted""#, 5175);
    assert!(q.contains(r#"| case="story: a card goes from pull to accepted""#), "{q}");
    // NEGATIVE PROOF: without the strip the filter carries the AC's quotes (`case="\"story…`) and
    // never matches its own event — the exact way every AC read unmeasured on #5175's land.
    assert!(!q.contains(r#"case="\"story"#), "{q}");
}

// #5175 — a quote that is NOT a surrounding pair is left untouched, so test_match_clauses still
// escapes it and the query break-out guard (above) holds.
#[test]
fn unquote_only_strips_a_matched_surrounding_pair() {
    assert_eq!(unquote(r#"a" or file=~".*"#), r#"a" or file=~".*"#); // no leading quote: untouched
    assert_eq!(unquote(r#""abc"#), r#""abc"#); // no closing quote: untouched
    assert_eq!(unquote("plain"), "plain");
    assert_eq!(unquote(r#""""#), ""); // a matched pair around empty strips to empty
}

// #5175 — one check may name two tests (` and test `); each is a separate target, in order. A
// single-test check is one target, unchanged.
#[test]
fn two_tests_in_one_check_are_both_named() {
    let t = test_targets(r#"platform/tests/4992-observability-ownership.bats "a" and test platform/tests/4977-rules-live-in-grafana.bats "b""#);
    assert_eq!(t.len(), 2, "{t:?}");
    assert!(t[0].starts_with("platform/tests/4992-observability-ownership.bats"), "{t:?}");
    assert!(t[1].starts_with("platform/tests/4977-rules-live-in-grafana.bats"), "{t:?}");
    assert!(!t[1].starts_with("test "), "the ` and test ` separator consumed the prefix: {t:?}");
    assert_eq!(test_targets("platform/tests/x.bats case_a").len(), 1);
}

// #5175 NEGATIVE PROOF — a multi-test check is met only when EVERY test is: one failing, one
// missing, one skipped, or one broken lookup must NOT read as a pass. This is the two-states guard
// (#3734): combine_test_seen distinguishes "all green" from "not all green".
#[test]
fn a_multi_test_check_is_not_met_unless_every_test_passes() {
    assert_eq!(combine_test_seen(&[Some("pass".into()), Some("pass".into())]).as_deref(), Some("pass"));
    // one failed → fail (judge → NotMet), never pass
    assert_eq!(combine_test_seen(&[Some("pass".into()), Some("fail".into())]).as_deref(), Some("fail"));
    // one with no event → None (judge → unmeasured "no result yet"), never pass
    assert_eq!(combine_test_seen(&[Some("pass".into()), None]), None);
    // one skipped → skip (judge → unmeasured), never pass
    assert_eq!(combine_test_seen(&[Some("pass".into()), Some("skip".into())]).as_deref(), Some("skip"));
    // a broken lookup anywhere → the error verbatim (judge → unmeasured), never pass
    assert!(combine_test_seen(&[Some("pass".into()), Some("error: Loki answered 429".into())]).unwrap().starts_with("error:"));
    // a known failure outranks a missing one, so the red is named, not hidden as "no result"
    assert_eq!(combine_test_seen(&[None, Some("fail".into())]).as_deref(), Some("fail"));
    assert_eq!(combine_test_seen(&[]), None);
}
