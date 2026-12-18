// @test-type: unit — pure: a go ask whose card is Done or whose run is gone leaves the list; a
// live go never does. No network, no store, no dagu — the two facts are injected.
// @domain: security
// @card: #5129
// @owner: kade
//! #5129 AC4 — a go ask whose card is Done (it landed another way) or whose dagu run is gone (its
//! id no longer exists) leaves the go page — the #4977 case. Measured 2026-12-17: the door held
//! 219 go rows and Loki shows go/approval-decision rows for long-closed cards, most of them
//! lingering. `offered` already drops superseded/answered gos; `drop_stale_gos` drops the ones
//! nothing points at. The two facts (is_done, run_gone) are injected so the filter is proven alone.
use chorus_go::{drop_stale_gos, is_closed_status, run_gone_verdict};
use serde_json::{json, Value};

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

fn go_row(card: u64, run: &str) -> Value {
    json!({"row": format!("go-{card}-{run}"), "kind": "go",
        "action": format!(r#"{{"card":{card},"run":"{run}","round":"{HEAD}"}}"#)})
}

#[test]
fn a_go_whose_card_is_done_or_run_is_gone_leaves_the_list() {
    let rows = vec![
        go_row(1, "live"),
        go_row(2, "donecard"),
        go_row(3, "gonerun"),
        json!({"row": "card-9", "kind": "card", "action": "[\"add\",\"T\"]"}),
    ];
    let out = drop_stale_gos(rows, |c| c == 2, |run| run == "gonerun");
    let kept: Vec<String> = out.iter().map(|r| r["row"].as_str().unwrap_or("").to_string()).collect();
    assert!(kept.contains(&"go-1-live".to_string()), "a live go stays: {kept:?}");
    assert!(!kept.contains(&"go-2-donecard".to_string()), "a Done card's go leaves");
    assert!(!kept.contains(&"go-3-gonerun".to_string()), "a gone run's go leaves");
    assert!(kept.contains(&"card-9".to_string()), "a non-go ask (a card) is never dropped");
}

#[test]
fn negative_proof_a_live_go_is_never_dropped() {
    // With neither signal true, every go stays — the filter cannot drop a valid go on a hiccup.
    let rows = vec![go_row(1, "a"), go_row(2, "b")];
    let out = drop_stale_gos(rows, |_| false, |_| false);
    assert_eq!(out.len(), 2, "nothing dropped when the card is live and the run is present");
}

#[test]
fn closed_card_statuses_are_done_and_wont_do() {
    // #5129 — the closed-column set card_is_done clears a stale go on (AC4). Pure.
    assert!(is_closed_status("Done"));
    assert!(is_closed_status("Won't Do"));
    assert!(!is_closed_status("WIP"));
    assert!(!is_closed_status("Next"));
}

#[test]
fn run_gone_verdict_is_gone_only_when_dagu_is_up_and_the_run_is_absent() {
    // #5129 run 8 — gone iff dagu+config work (the dag query ok) AND dagu affirmed the run not-found.
    assert!(run_gone_verdict(true, true), "dagu up + run not-found → gone");
    // MUTANT-KILLING: inverting the dag-up condition makes a DOWN dagu report gone (a false-drop).
    assert!(!run_gone_verdict(false, true), "dagu DOWN → never gone");
    // a transient run-id failure that is NOT a confirmed not-found → not gone (no false-drop).
    assert!(!run_gone_verdict(true, false), "run-id query not a confirmed not-found → not gone");
    assert!(!run_gone_verdict(false, false), "dagu down and no not-found → not gone");
}
