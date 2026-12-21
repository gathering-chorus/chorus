// @test-type: unit — pure: the ops page's report of the last box start or stop. No AWS, no network.
// @domain: security
// @card: #5143
// @owner: wren
//! #5143 — Jeff tapped Start on 12-20, the page said "The box is starting", and nothing happened: the
//! script failed (no `aws` on chorus-go's PATH) and its output went to /dev/null. The page now reads
//! the op's kept exit code and output. Each case below is a state the page must tell apart.
use chorus_go::ops::{box_op_busy, box_op_view, cost_view, OP_STUCK_SECS};

const NOW: u64 = 1_800_000_000;
fn rec(op: &str, started: u64) -> String { format!(r#"{{"op":"{op}","started":{started}}}"#) }

#[test]
fn a_failed_start_says_failed_with_the_reason_not_starting() {
    // The 12-20 failure exactly: share.sh up exited 1 printing why.
    let v = box_op_view(Some(&rec("up", NOW - 20)), Some("1\n"), Some("no wine-diary-test box found\n"), NOW).unwrap();
    assert_eq!(v["state"], "failed");
    assert_eq!(v["detail"], "no wine-diary-test box found");
    assert_eq!(box_op_busy(Some(&v)), None, "a failed op does not block the next one");
}

#[test]
fn a_running_start_holds_the_lock_and_a_finished_one_does_not() {
    let running = box_op_view(Some(&rec("up", NOW - 60)), None, Some("share: waiting\n"), NOW).unwrap();
    assert_eq!(running["state"], "running");
    assert!(box_op_busy(Some(&running)).unwrap().contains("box up is still running"));
    // Negative proof: the same op once its exit code is written is no longer running.
    let done = box_op_view(Some(&rec("up", NOW - 60)), Some("0"), Some("public URL: x\n"), NOW).unwrap();
    assert_eq!(done["state"], "ok");
    assert_eq!(box_op_busy(Some(&done)), None);
}

#[test]
fn an_op_that_never_finishes_is_stuck_and_frees_the_lock() {
    let v = box_op_view(Some(&rec("down", NOW - OP_STUCK_SECS - 1)), None, None, NOW).unwrap();
    assert_eq!(v["state"], "stuck");
    assert_eq!(box_op_busy(Some(&v)), None, "a stuck op must not lock Jeff out for good");
    // Negative proof: one second inside the limit is still running.
    let v = box_op_view(Some(&rec("down", NOW - OP_STUCK_SECS)), None, None, NOW).unwrap();
    assert_eq!(v["state"], "running");
}

#[test]
fn no_record_or_a_broken_one_shows_no_op() {
    assert_eq!(box_op_view(None, Some("1"), Some("x"), NOW), None);
    assert_eq!(box_op_view(Some("not json"), None, None, NOW), None);
    assert_eq!(box_op_busy(None), None);
}

// #5143 AC2 — the cost, estimated from list price and how long this start has run.
#[test]
fn a_running_box_shows_its_hourly_price_and_this_starts_cost() {
    // t4g.small at $0.0168 an hour, up 2 h 30 min: 0.042, rounded up to $0.05
    let v = cost_view(Some("t4g.small\t1799991000\n"), Some(true), 1_800_000_000);
    let t = v["text"].as_str().unwrap();
    assert!(t.contains("running 2 h 30 min"), "{t}");
    assert!(t.contains("about $0.05 so far"), "{t}");
    assert!(t.contains("$0.02 an hour"), "{t}");
    assert_eq!(v["estimate"], true, "it is labelled an estimate, never the bill");
}

#[test]
fn a_stopped_box_costs_no_compute() {
    let t = cost_view(None, Some(false), NOW)["text"].as_str().unwrap().to_string();
    assert!(t.starts_with("stopped: no compute cost"), "{t}");
}

#[test]
fn negative_proof_an_unreadable_or_unpriced_box_is_unknown_never_zero() {
    for (tsv, why) in [(None, "no answer"), (Some("t4g.small\tnot-a-time"), "bad time"),
                       (Some("m7i.48xlarge\t1799991000"), "unlisted type"), (Some("t4g.small\t1800000999"), "start in the future")] {
        let t = cost_view(tsv, Some(true), NOW)["text"].as_str().unwrap().to_string();
        assert!(t.starts_with("unknown"), "{why}: {t}");
        assert!(!t.contains("$0.00"), "{why}: {t}");
    }
    // a box whose state is unknown is not priced as stopped
    let t = cost_view(None, None, NOW)["text"].as_str().unwrap().to_string();
    assert!(t.starts_with("unknown"), "{t}");
}
