// @test-type: unit — pure: the vouch decision over a witness string; no door, no network.
// @domain: decisions
// @card: #4875, #5129
//! #4875 AC2/AC3: the go reaches Jeff only when every gate passed for this round, the owner
//! vouched with what was shown, proven and not proven, and the navigator (a different role)
//! vouched too. Each missing piece is named; a negative proof for each.
//! #5129 AC7/r23: the go ask is keyed on run + round, so a new round — or a new run of the same
//! round — is asked again (the #5123 "nothing waiting" wedge).
use werk_demo::{may_post_go, owner_post_nudge, ac_checklist, ac_unfinished, borg_prove_beside, go_already_asked, jeff_go_message, reachable_link, vouch_line, vouch_missing};

const R: &str = "round-abc";
const P: &str = "patch-1";
const RUN: &str = "run";

fn gates(result: &str) -> String {
    werk_demo::REQUIRED_GATES.iter()
        .map(|g| format!("{{\"ts\":1,\"event\":\"demo.gate.result\",\"role\":\"wren\",\"card_id\":7,\"trace_id\":\"t\",\"gate\":\"{g}\",\"result\":\"{result}\",\"round\":\"{R}\",\"patch_id\":\"{P}\"}}\n"))
        .collect()
}
fn owner() -> String { vouch_line(7, "wren", "owner", R, P, "http://192.168.1.36:3503/shown/7", "AC1-3 by demo-order.bats", "AC5 moderator", "") }
fn nav() -> String { vouch_line(7, "kade", "navigator", R, P, "", "", "", "reviewed every slice") }

#[test]
fn all_gates_green_and_both_vouches_leave_nothing_missing() {
    let w = gates("pass") + &owner() + &nav();
    assert!(vouch_missing(&w, 7, R, P, "wren").is_empty(), "{:?}", vouch_missing(&w, 7, R, P, "wren"));
    let m = jeff_go_message(&w, 7, R, P, "wren", "https://x/go/approvals", "✓ AC1: the brief goes to the owner");
    for want in ["http://192.168.1.36:3503/shown/7", "AC1-3 by demo-order.bats", "AC5 moderator", "wren: I'd click go", "kade: I'd click go", "https://x/go/approvals", "✓ AC1: the brief goes to the owner"] {
        assert!(m.contains(want), "{want} missing from: {m}");
    }
}

// #5129 S2 — a red gate no longer blocks the go: it reaches Jeff marked RED. That proof, and the
// negative proof that an errored gate still blocks, live in tests/red_reaches_go_5129.rs.

#[test]
fn negative_proof_no_navigator_vouch_blocks_the_go() {
    let w = gates("pass") + &owner();
    assert!(vouch_missing(&w, 7, R, P, "wren").iter().any(|m| m.contains("navigator")));
}

#[test]
fn negative_proof_the_owner_cannot_vouch_as_their_own_navigator() {
    let self_nav = vouch_line(7, "wren", "navigator", R, P, "", "", "", "me again");
    let w = gates("pass") + &owner() + &self_nav;
    assert!(vouch_missing(&w, 7, R, P, "wren").iter().any(|m| m.contains("navigator")));
}

#[test]
fn negative_proof_an_owner_vouch_without_a_show_blocks_the_go() {
    let unshown = vouch_line(7, "wren", "owner", R, P, "", "tests", "none", "");
    let w = gates("pass") + &unshown + &nav();
    assert!(vouch_missing(&w, 7, R, P, "wren").iter().any(|m| m.contains("shown")));
}

#[test]
fn negative_proof_a_vouch_for_another_round_does_not_count() {
    let stale = vouch_line(7, "kade", "navigator", "old-round", "old-patch", "", "", "", "old");
    let w = gates("pass") + &owner() + &stale;
    assert!(vouch_missing(&w, 7, R, P, "wren").iter().any(|m| m.contains("navigator")));
}

#[test]
fn negative_proof_an_older_rounds_passing_gates_do_not_count() {
    // Kade b1c438aeb (2): gates passed for the old round; this round has no gate results.
    let old = gates("pass").replace(R, "old-round").replace(P, "old-patch");
    let w = old + &owner() + &nav();
    assert!(vouch_missing(&w, 7, R, P, "wren").iter().any(|m| m == "code -"), "{:?}", vouch_missing(&w, 7, R, P, "wren"));
}

#[test]
fn negative_proof_an_owner_vouch_with_nothing_proven_blocks_the_go() {
    // Kade b1c438aeb (3)
    let unproven = vouch_line(7, "wren", "owner", R, P, "http://192.168.1.36:3503/shown/7", "  ", "none", "");
    let w = gates("pass") + &unproven + &nav();
    assert!(vouch_missing(&w, 7, R, P, "wren").iter().any(|m| m.contains("nothing proven")));
}

#[test]
fn negative_proof_a_go_already_asked_this_round_is_not_asked_again() {
    // Kade b1c438aeb (1): a third vouch after both must not send Jeff a second row or message.
    let asked = format!("{{\"ts\":2,\"event\":\"demo.go.asked\",\"role\":\"wren\",\"card_id\":7,\"trace_id\":\"run\",\"round\":\"{R}\",\"patch_id\":\"{P}\"}}\n");
    let w = gates("pass") + &owner() + &nav();
    assert!(!go_already_asked(&w, 7, RUN, R), "not yet asked");
    assert!(go_already_asked(&(w.clone() + &asked), 7, RUN, R), "asked once");
    assert!(!go_already_asked(&(w + &asked.replace(R, "next")), 7, RUN, R), "another round's ask does not count");
}

// #5129 AC7 — the ask is ROUND-STRICT: a go asked in an EARLIER round must NOT suppress the row
// for a NEW round that shares the patch (a content-preserving rebase churns the round sha but
// keeps the patch). The go row Jeff signs is bound to the round, so the new round needs its own
// row. Under the old patch-first key this read "already asked" and #5123 showed Jeff "nothing
// waiting" while run 33 waited (12-20). Negative proof: same patch P, earlier round, not asked.
#[test]
fn ac7_a_new_round_is_asked_even_when_the_patch_is_unchanged_5129() {
    let base = gates("pass") + &owner() + &nav();
    // An ask recorded in an EARLIER round "r-old", at the SAME patch P as the current round R.
    let asked_earlier_round_same_patch =
        format!("{{\"ts\":2,\"event\":\"demo.go.asked\",\"role\":\"wren\",\"card_id\":7,\"trace_id\":\"run\",\"round\":\"r-old\",\"patch_id\":\"{P}\"}}\n");
    // Round-strict: the earlier round's ask does not count for round R, so a fresh row must post.
    // (Under the old `line_keyed` patch-first key this returned true and wedged the land.)
    assert!(!go_already_asked(&(base.clone() + &asked_earlier_round_same_patch), 7, RUN, R),
        "a new round (same patch {P}) must still be asked — the go signature is round-bound");
    // The SAME round is still deduped: one round never posts a second row.
    let asked_this_round =
        format!("{{\"ts\":3,\"event\":\"demo.go.asked\",\"role\":\"wren\",\"card_id\":7,\"trace_id\":\"run\",\"round\":\"{R}\",\"patch_id\":\"{P}\"}}\n");
    assert!(go_already_asked(&(base + &asked_this_round), 7, RUN, R), "the same round is asked only once");
}

// #5129 r23 — keyed on RUN + round: a later run of the SAME round (a re-run on the same HEAD) must
// still be asked, because the signed go is bound to card+run+round. Negative proof: an ask from
// run "run-1" does not count for run "run-2" at the same round R (round-only keying reddens here).
#[test]
fn r23_a_new_run_of_the_same_round_is_asked_again_5129() {
    let base = gates("pass") + &owner() + &nav();
    let asked_run_1 =
        format!("{{\"ts\":2,\"event\":\"demo.go.asked\",\"role\":\"wren\",\"card_id\":7,\"trace_id\":\"run-1\",\"round\":\"{R}\",\"patch_id\":\"{P}\"}}\n");
    assert!(!go_already_asked(&(base.clone() + &asked_run_1), 7, "run-2", R),
        "a new run of the same round must be asked again — the go is bound to card+run+round");
    assert!(go_already_asked(&(base + &asked_run_1), 7, "run-1", R), "the same run+round is asked only once");
}

#[test]
fn negative_proof_a_localhost_show_link_blocks_the_go() {
    // AC8 (Jeff 08:53): "all links must be wifi not localhost"
    for bad in ["http://localhost:3503/x", "http://127.0.0.1:3345/api", "https://0.0.0.0/", "file:///tmp/x.png", "see the terminal", "http://[::1]:3503/x", "http://[::]/"] {
        assert!(!reachable_link(bad), "{bad}");
        let o = vouch_line(7, "wren", "owner", R, P, bad, "AC1-3", "", "");
        let w = gates("pass") + &o + &nav();
        assert!(vouch_missing(&w, 7, R, P, "wren").iter().any(|m| m.contains("not reachable")), "{bad}");
    }
    for ok in ["http://192.168.1.36:3503/rooms", "https://lightlifeurbangardens.com/clearing/rooms"] {
        assert!(reachable_link(ok), "{ok}");
    }
}

#[test]
fn the_go_message_lists_each_ac_checked_or_not() {
    // Jeff 09:17 "yes add the ac": one phone-sized line per AC, the check: receipt cut off.
    let view = "✓\tAC1: the announce goes to the owner.\ttest\n☐\tAC2: the go reaches Jeff only via the vouch.\ttest\nborg-prove: noise line";
    let c = ac_checklist(view);
    assert_eq!(c, "✓ AC1: the announce goes to the owner.\n☐ AC2: the go reaches Jeff only via the vouch.", "{c}");
    // negative proof: a view with no AC lines yields nothing, never a made-up list
    assert_eq!(ac_checklist("Status: WIP\nno boxes here"), "");
}

#[test]
fn negative_proof_one_unchecked_ac_blocks_the_go() {
    // Kade ba6102a8f / Jeff 09-09: "i NEVER want to be asked for go on a card with unfinished ac"
    let done = "✓\tAC1: a.\ttest\n✓\tAC2: b.\ttest";
    assert!(ac_unfinished(done).is_empty());
    let one_open = "✓\tAC1: a.\ttest\n☐\tAC2: b.\ttest";
    assert_eq!(ac_unfinished(one_open), vec!["unfinished AC2: b.".to_string()]);
}

#[test]
fn negative_proof_an_unreadable_card_blocks_the_go() {
    // Kade 47ef7e508: `cards view` failing gives "", which must refuse, not read as all-done.
    assert_eq!(ac_unfinished(""), vec!["card AC unreadable".to_string()]);
    assert_eq!(ac_unfinished("Status: WIP\nno boxes"), vec!["card AC unreadable".to_string()]);
}

#[test]
fn the_ac_is_read_by_the_borg_prove_beside_this_werk_demo() {
    // Kade 26af1b142: a slot's werk-demo must use its own borg-prove, not prod's (no `ac` yet).
    let d = std::env::temp_dir().join(format!("bp-4875-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("borg-prove"), "#!/bin/sh\n").unwrap();
    assert_eq!(borg_prove_beside(Some(&d), "wrapper".into()), d.join("borg-prove").to_string_lossy());
    // negative proof: with no sibling binary it falls back to the wrapper, never a missing path
    let empty = d.join("empty"); std::fs::create_dir_all(&empty).unwrap();
    assert_eq!(borg_prove_beside(Some(&empty), "wrapper".into()), "wrapper");
    assert_eq!(borg_prove_beside(None, "wrapper".into()), "wrapper");
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_vouch_row_carries_a_real_time() {
    // Kade 09:37: vouch rows stamped "ts":0
    let l = vouch_line(7, "wren", "owner", R, P, "http://192.168.1.36:3503/x", "p", "", "");
    assert!(!l.starts_with("{\"ts\":0,"), "{l}");
}

#[test]
fn negative_proof_only_the_owners_call_posts_the_go() {
    assert!(may_post_go("wren", "wren"));
    assert!(!may_post_go("kade", "wren"), "a navigator vouching last records, never posts as the owner");
    assert!(!may_post_go("", ""), "no owner, no post");
}

#[test]
fn a_navigator_vouching_last_tells_the_owner_to_post() {
    // Kade 09:40: the go must not sit until the owner happens to re-run
    let n = owner_post_nudge(4875);
    assert!(n.contains("both vouched") && n.contains("werk-demo vouch 4875 owner"), "{n}");
    // negative proof: the nudge is not itself a go ask — no link, no go page
    assert!(!n.contains("/go/") && !n.contains("http"), "{n}");
}
