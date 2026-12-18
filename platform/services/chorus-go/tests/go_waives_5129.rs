// @test-type: unit — pure: a go may waive named review gates; a forged or garbage waiver is refused. No network, no store.
// @domain: security
// @card: #5129
// @owner: kade
//! #5129 AC3 — Jeff overrules a red review by signing ONE go that carries `waives:[gate]`
//! (DEC-048, one authority — never a separate overrule row). The waiver rides the go, whose
//! `round` is already bound to the land HEAD, so it cannot replay onto a different HEAD. A role
//! may surface the request (pre-fill waives); only Jeff's signature over the go applies it. Here
//! we pin the pure parse+guard: a waiver may name only a real review gate.
use chorus_go::{go_action, is_closed_status};

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567"; // 40 hex

#[test]
fn a_go_may_waive_named_review_gates_for_this_round() {
    let a = format!(r#"{{"card":5129,"run":"r1","round":"{HEAD}","waives":["quality","code"]}}"#);
    let g = go_action(&a).expect("a go with a valid waiver parses");
    assert_eq!(g.waives, vec!["quality".to_string(), "code".to_string()]);
    assert_eq!(g.card, 5129);
    assert_eq!(g.round, HEAD);
}

#[test]
fn an_ordinary_go_waives_nothing() {
    let a = format!(r#"{{"card":5129,"run":"r1","round":"{HEAD}"}}"#);
    assert!(go_action(&a).unwrap().waives.is_empty(), "no waives key → waives nothing");
}

#[test]
fn negative_proof_a_malformed_waiver_is_refused() {
    // #5129 run 6 — a waiver may name only a REAL review gate, validated against the shared
    // REVIEW_GATES (one source of truth with werk-demo's REQUIRED_GATES). A non-gate name, a
    // non-array, or a non-string is refused.
    let land = format!(r#"{{"card":5129,"run":"r1","round":"{HEAD}","waives":["land"]}}"#);
    assert!(go_action(&land).unwrap_err().contains("not a review gate"), "a non-gate waiver ('land') is refused");
    let a2 = format!(r#"{{"card":5129,"run":"r1","round":"{HEAD}","waives":"code"}}"#);
    assert!(go_action(&a2).unwrap_err().contains("array of gate names"), "waives must be an array");
    let a3 = format!(r#"{{"card":5129,"run":"r1","round":"{HEAD}","waives":[7]}}"#);
    assert!(go_action(&a3).unwrap_err().contains("each waived gate is a string"), "a non-string gate is refused");
}

#[test]
fn negative_proof_an_unknown_key_is_still_not_a_go_action() {
    // The optional waives must not open the door to arbitrary extra keys.
    let a = format!(r#"{{"card":5129,"run":"r1","round":"{HEAD}","sneak":1}}"#);
    assert!(go_action(&a).unwrap_err().contains("not a go action"), "an unknown key is refused");
}

#[test]
fn a_gate_waived_twice_is_refused() {
    // #5129 run 7 — the waives list is bounded: a gate may appear at most once.
    let a = format!(r#"{{"card":5129,"run":"r1","round":"{HEAD}","waives":["code","code"]}}"#);
    assert!(go_action(&a).unwrap_err().contains("waived twice"), "a duplicate waive is refused");
}

#[test]
fn closed_card_statuses_are_done_and_wont_do() {
    // #5129 run 7 — the closed-column set that clears a stale go (card_is_done reads this). Pure.
    assert!(is_closed_status("Done"));
    assert!(is_closed_status("Won't Do"));
    assert!(!is_closed_status("WIP"));
    assert!(!is_closed_status("Next"));
}
