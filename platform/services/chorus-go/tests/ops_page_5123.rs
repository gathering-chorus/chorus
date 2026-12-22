// @test-type: unit — pure: the Wine Diary operations page's side-by-side view. No AWS, no network.
// @domain: security
// @card: #5123, #5149
// @owner: wren
//! #5123 R5 (Jeff 17:37: "i need to see same behavior and data to prove all works") — Library and AWS
//! side by side from Library's live release and the pipeline's stored parity record; any difference,
//! and any stale or other-commit record, is a red flag by name. Each refusal is a negative proof.
use chorus_go::ops::{apply_box_release, ops_view, parse_probes, release_commit, PARITY_SCHEMA, STALE_SECS};
use serde_json::{json, Value};

const A: &str = "c21ca26b2f35a371f1056553452ca97dcec6f74f";
const B: &str = "0000000000000000000000000000000000000001";
const NOW: u64 = 1_800_000_000;
fn rel(c: &str) -> String { format!("id\t1-x\ncommit\t{c}\npage\tabc\n") }
const SAME: &str = "/\t200\t200\tsame\nwd/bottles\t401\t401\tsame\n# latency (s, max) library 0.1 · aws 0.2\n";
fn rec(lib: &str, aws: &str, lines: &str, age: u64) -> Value {
    json!({"schema": PARITY_SCHEMA, "library_commit": lib, "aws_commit": aws, "at": NOW - age, "lines": lines})
}

#[test]
fn same_version_and_same_behavior_is_green() {
    let v = ops_view(Some(&rel(A)), Some(&rec(A, A, SAME, 60)), Some(false), NOW);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["checks"]["same"], 2);
    assert_eq!((v["library"]["version"].as_str(), v["aws"]["version"].as_str()), (Some(A), Some(A)));
    assert_eq!(v["aws"]["box"], "stopped", "the page says the box is stopped; the last check still stands");
}

#[test]
fn negative_proof_an_aws_release_other_than_librarys_fires_red_by_name() {
    let v = ops_view(Some(&rel(A)), Some(&rec(A, B, SAME, 60)), Some(true), NOW);
    assert_eq!(v["ok"], false);
    assert!(v["flags"].to_string().contains("Library ran c21ca26b2f35, AWS ran 000000000000"), "{v}");
}

#[test]
fn negative_proof_one_behavior_difference_fires_red_naming_the_check() {
    let v = ops_view(Some(&rel(A)), Some(&rec(A, A, "wd/photos\t401\t404\tdrift\n/\t200\t200\tsame\n", 60)), Some(true), NOW);
    assert_eq!(v["ok"], false);
    assert!(v["flags"].to_string().contains("wd/photos — Library 401, AWS 404 (drift)"), "{v}");
}

#[test]
fn negative_proof_a_check_for_an_older_library_release_is_not_current_green() {
    // Silas 17:44: a stored green for another commit must never read as now
    let v = ops_view(Some(&rel(B)), Some(&rec(A, A, SAME, 60)), Some(true), NOW);
    assert_eq!(v["ok"], false);
    assert!(v["flags"].to_string().contains("re-check needed"), "{v}");
}

#[test]
fn negative_proof_a_stale_check_is_not_green() {
    let v = ops_view(Some(&rel(A)), Some(&rec(A, A, SAME, STALE_SECS + 3600)), Some(true), NOW);
    assert_eq!(v["ok"], false);
    assert!(v["flags"].to_string().contains("hours old"), "{v}");
}

#[test]
fn negative_proof_no_record_an_unknown_schema_or_an_empty_one_is_never_green() {
    for (p, why) in [(None, "no behavior check has run"),
                     (Some(json!({"schema": 99})), "unknown format"),
                     (Some(rec(A, A, "", 60)), "holds no results")] {
        let v = ops_view(Some(&rel(A)), p.as_ref(), Some(true), NOW);
        assert_eq!(v["ok"], false, "{why}");
        assert!(v["flags"].to_string().contains(why), "{why}: {v}");
    }
}

#[test]
fn negative_proof_an_unreadable_library_release_fires_red() {
    let v = ops_view(None, Some(&rec(A, A, SAME, 60)), Some(true), NOW);
    assert!(v["flags"].to_string().contains("Library's running release could not be read"), "{v}");
}

#[test]
fn release_and_probe_lines_parse_strictly() {
    assert_eq!(release_commit(Some(&rel(A))).as_deref(), Some(A));
    assert_eq!(release_commit(Some("commit\tabc\n")), None, "a short commit is no version");
    assert_eq!(parse_probes(SAME).len(), 2, "comment lines are not probes");
}

// #5149 AC2 — the box's own release, from its last good Start
fn started(c: &str) -> String { format!("{{\"commit\":\"{c}\",\"at\":{}}}", NOW - 30) }

#[test]
fn box_on_librarys_release_reads_same_as_library() {
    let mut v = ops_view(Some(&rel(A)), Some(&rec(A, B, SAME, 60)), Some(true), NOW);
    apply_box_release(&mut v, Some(&rel(A)), Some(&started(A)));
    assert_eq!(v["aws"]["version"].as_str(), Some(A), "the box's own release wins over an older check: {v}");
    assert_eq!(v["aws"]["same_as_library"], true, "{v}");
    assert!(!v["flags"].as_array().unwrap().iter().any(|f| f.as_str().unwrap().starts_with("version: AWS runs")), "{v}");
}

#[test]
fn negative_proof_a_box_on_an_older_release_fails_the_version_check() {
    let mut v = ops_view(Some(&rel(A)), Some(&rec(A, A, SAME, 60)), Some(true), NOW);
    assert_eq!(v["ok"], true, "precondition: green before the box record: {v}");
    apply_box_release(&mut v, Some(&rel(A)), Some(&started(B)));
    assert_eq!(v["ok"], false, "a box on an older release must not read green: {v}");
    assert_eq!(v["aws"]["same_as_library"], false);
    let want = format!("version: AWS runs {}, Library runs {}: the next Start installs Library's", &B[..12], &A[..12]);
    assert!(v["flags"].as_array().unwrap().iter().any(|f| f.as_str() == Some(want.as_str())), "{v}");
}

#[test]
fn an_unreadable_box_record_changes_nothing() {
    let base = ops_view(Some(&rel(A)), Some(&rec(A, A, SAME, 60)), Some(true), NOW);
    for bad in [None, Some("not json"), Some("{\"commit\":\"short\"}")] {
        let mut v = base.clone();
        apply_box_release(&mut v, Some(&rel(A)), bad);
        assert_eq!(v, base, "an unreadable record must leave the view as it was: {bad:?}");
    }
}
