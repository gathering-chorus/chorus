// @test-type: unit — pure: the owner's demo brief; no door, no network.
// @domain: decisions
// @card: #4875
//! #4875 AC1/AC3: the automated announce goes to the owner, not Jeff. It never carries a go
//! link, and a red gate is named. Log evidence (Loki, platform-chorus, 2026-11-03 06:58:45):
//! "#4873 · gates ✗ · AC 0/2 · decide: …/go/approvals" was sent with two reds.
use werk_demo::{approvals_link, owner_brief};

const LINE: &str = "#4875 round abc1234 ready · gates ✓ · reviews 3/3 · tests 9 ok · AC 4/4";

#[test]
fn a_green_brief_tells_the_owner_to_show_then_vouch_and_carries_no_go_link() {
    let b = owner_brief(4875, LINE, true, &[]);
    assert!(!b.contains(&approvals_link()), "no go link in the automated announce: {b}");
    assert!(!b.contains("/go/"), "no go page of any kind: {b}");
    assert!(b.contains("werk-demo vouch 4875"), "tells the owner the one next step: {b}");
}

#[test]
fn negative_proof_a_red_brief_names_each_red_gate_and_offers_no_vouch() {
    let reds = vec!["gate-product fail".to_string(), "gate-ops fail".to_string()];
    let b = owner_brief(4873, LINE, false, &reds);
    assert!(b.contains("gate-product") && b.contains("gate-ops"), "names the reds: {b}");
    assert!(!b.contains("werk-demo vouch"), "a red demo is not vouchable: {b}");
    assert!(!b.contains("/go/"), "{b}");
}

#[test]
fn negative_proof_a_gate_that_did_not_run_is_not_green() {
    // gates_green can be true while a gate never reported ("-"): that is still not vouchable.
    let b = owner_brief(4875, LINE, true, &["gate-arch -".to_string()]);
    assert!(!b.contains("werk-demo vouch"), "an unrun gate blocks the vouch: {b}");
    assert!(b.contains("gate-arch"), "{b}");
}

#[test]
fn negative_proof_not_green_with_no_named_red_still_says_why() {
    // Kade 0408f4f7e: gates_green false with empty reds printed "red — " naming nothing.
    let b = owner_brief(4875, LINE, false, &[]);
    assert!(b.contains("red — gates not green"), "{b}");
    assert!(!b.contains("werk-demo vouch"), "{b}");
}

#[test]
fn the_announce_line_offers_no_decision() {
    // The owner's brief is not a decision point for Jeff: no "go / no / more".
    let l = werk_demo::announce_line(4875, "abc", "gates ✓", "http://v", "http://c");
    assert!(!l.contains("go / no"), "{l}");
}

#[test]
fn the_owner_brief_does_not_read_as_demo_ready_to_the_clearing_router() {
    // AC1 (Kade): directing/clearing/src/router.ts files any text with "demo ready" as a visible
    // demo-ready message in Jeff's room. The owner's brief must not match it.
    let l = werk_demo::announce_line(4875, "abc", "gates ✓", "http://v", "http://c");
    let b = owner_brief(4875, &l, true, &[]);
    assert!(!b.to_lowercase().contains("demo ready") && !b.contains("[demo]"), "{b}");
}

/// #5070 AC2 — the owner vouch for a Wine Diary demo accepts the LAN link and still refuses localhost.
#[test]
fn the_wine_diary_owner_vouch_accepts_lan_link_and_refuses_localhost_5070() {
    let mut witness = String::new();
    for g in werk_demo::REQUIRED_GATES {
        witness.push_str(&format!(
            "{{\"event\":\"demo.gate.result\",\"card_id\":5067,\"round\":\"r1\",\"patch\":\"p1\",\"gate\":\"{g}\",\"result\":\"pass\"}}\n"
        ));
    }
    witness.push_str(&werk_demo::vouch_line(5067, "borg-queen", "navigator", "r1", "p1", "", "", "", "verified"));
    witness.push('\n');

    let with_url = |url: &str| {
        let mut w = witness.clone();
        w.push_str(&werk_demo::vouch_line(5067, "silas", "owner", "r1", "p1", url, "401 on LAN tastings", "", ""));
        w.push('\n');
        werk_demo::vouch_missing(&w, 5067, "r1", "p1", "silas")
    };

    assert!(with_url("http://192.168.86.36:3511/v1/wine-diary-tastings/tastings").is_empty(), "LAN API link must be accepted");
    assert!(with_url("http://192.168.86.36:3521/").is_empty(), "LAN page link must be accepted");
    // NEGATIVE PROOF: localhost and 127.0.0.1 are refused
    let local = with_url("http://localhost:3511/v1/wine-diary-tastings/tastings");
    assert!(local.iter().any(|m| m.contains("not reachable from Jeff's phone")), "localhost must be refused: {local:?}");
    let loopback = with_url("http://127.0.0.1:3511/v1/wine-diary-tastings/tastings");
    assert!(loopback.iter().any(|m| m.contains("not reachable from Jeff's phone")), "127.0.0.1 must be refused: {loopback:?}");
}
