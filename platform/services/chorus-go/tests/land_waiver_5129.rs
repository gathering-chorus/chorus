// @test-type: unit — pure: the land's gate-waiver check over the demo.gate.result witness; no door, no IO
// @domain: cicd
// @card: #5129
// @owner: kade
//! #5129 AC3 — Jeff overrules a red review on the go page. His ONE signed go carries `waives`, and the
//! LAND honours it: a RED recorded review gate is SATISFIED at the land HEAD iff this round's signed go
//! waives it, and the verdict must be AT `commit == HEAD` (the #4642 triple-bind: verdict.commit ==
//! go.signedRound == land HEAD), so a re-slice voids a stale waiver for free. Before this, `waives` was
//! dead UI — parsed and shown, never applied at the land (the run-4/run-9 witness finding). These prove
//! the PURE core `gate_satisfied_at`; the end-to-end signed-go path is land_go (serve.rs), which calls it
//! over every REVIEW_GATES gate after re-verifying Jeff's passkey.
use chorus_go::gate_satisfied_at;

const HEAD: &str = "1111111111111111111111111111111111111111";
const OTHER: &str = "2222222222222222222222222222222222222222";

/// one demo.gate.result witness line in the exact shape record_gate_at writes.
fn witness(gate: &str, result: &str, commit: &str) -> String {
    format!("{{\"event\":\"demo.gate.result\",\"card_id\":5129,\"gate\":\"{gate}\",\"result\":\"{result}\",\
             \"round\":\"r\",\"patch_id\":\"p\",\"commit\":\"{commit}\",\"findings\":\"x\"}}\n")
}
fn waive(gs: &[&str]) -> Vec<String> { gs.iter().map(|s| s.to_string()).collect() }

#[test]
fn ac3_a_red_gate_this_go_waives_is_satisfied_so_the_land_proceeds() {
    let w = witness("code", "fail", HEAD);
    assert!(gate_satisfied_at(&w, 5129, "code", HEAD, &waive(&["code"])),
        "a RED gate the signed go waives is satisfied → the land proceeds");
    // NEGATIVE PROOF (the guarded state): the SAME red gate, waived for a DIFFERENT gate, is NOT
    // satisfied → the land blocks. A blanket pass would wrongly pass here.
    assert!(!gate_satisfied_at(&w, 5129, "code", HEAD, &waive(&["arch"])),
        "a waiver naming another gate does not satisfy this red gate");
}

#[test]
fn ac3_a_waiver_is_void_once_head_moves() {
    // the verdict was recorded at OTHER; the land is at HEAD (work was re-sliced). The go waives "code",
    // but a verdict from another commit does not count → the land blocks. This is the triple-bind.
    let stale = witness("code", "fail", OTHER);
    assert!(!gate_satisfied_at(&stale, 5129, "code", HEAD, &waive(&["code"])),
        "a waiver does not carry past a HEAD move (commit != HEAD)");
    // CONTROL: at its OWN commit that same waived red IS satisfied — proving the bind is on the commit,
    // not a blanket block that would also refuse a legitimate same-HEAD waiver.
    assert!(gate_satisfied_at(&stale, 5129, "code", OTHER, &waive(&["code"])),
        "at the commit it was recorded against, the waived red is satisfied");
}

#[test]
fn ac3_red_without_a_waiver_blocks_green_needs_none_error_cannot_be_waived() {
    // NEGATIVE PROOF: a RED gate with NO waiver blocks the land — the whole reason the check exists.
    let red = witness("code", "fail", HEAD);
    assert!(!gate_satisfied_at(&red, 5129, "code", HEAD, &[]),
        "a RED gate the go does not waive blocks the land");
    // a PASS at HEAD is satisfied with or without a waiver (the waiver only matters for a red).
    let green = witness("code", "pass", HEAD);
    assert!(gate_satisfied_at(&green, 5129, "code", HEAD, &[]), "a green gate needs no waiver");
    assert!(gate_satisfied_at(&green, 5129, "code", HEAD, &waive(&["code"])), "waiving a green gate is harmless");
    // an ERROR verdict (the review never produced a result at this tree) is NEVER satisfied, even when
    // waived — you cannot waive a review that did not run.
    let errored = witness("code", "error", HEAD);
    assert!(!gate_satisfied_at(&errored, 5129, "code", HEAD, &waive(&["code"])),
        "an unrun/error gate cannot be waived");
    // and no recorded verdict at all blocks (the land never passes on an absent verdict).
    assert!(!gate_satisfied_at("", 5129, "code", HEAD, &waive(&["code"])), "no verdict → blocks");
}
