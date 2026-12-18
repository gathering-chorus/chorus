// @test-type: unit — pure: the land's review rule over stored verdicts and Jeff's signed waivers.
// @domain: security
// @card: #5129
// @owner: wren
//! #5129 AC3/AC3b — a land is clear of review only when every expected gate has a stored verdict,
//! all at THE patch being merged, and every red gate is waived by a digest equal to the stored
//! findings'. Each test below that expects a refusal is a negative proof (#3734).
use chorus_go::{findings_digest, go_action, review_clearance, Verdict};
use std::collections::BTreeMap;

const GATES: [&str; 3] = ["code", "arch", "quality"];
const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

fn v(gate: &str, result: &str, findings: &str, patch: &str) -> Verdict {
    Verdict { gate: gate.into(), result: result.into(), findings: findings.into(), patch_id: patch.into(), run_id: "run1".into() }
}
fn green() -> Vec<Verdict> { GATES.iter().map(|g| v(g, "pass", "no findings", "p1")).collect() }
fn red_code() -> Vec<Verdict> {
    let mut s = green();
    s[0] = v("code", "fail", "src:code a.rs:1 — item 2 — loop never ends", "p1");
    s
}
fn waive(gate: &str, findings: &str) -> BTreeMap<String, String> {
    BTreeMap::from([(gate.to_string(), findings_digest(&[(gate, findings)]))])
}
fn none() -> BTreeMap<String, String> { BTreeMap::new() }
fn clear(s: &[Verdict], w: &BTreeMap<String, String>) -> Result<(), String> { review_clearance(s, &GATES, w, "p1") }

#[test]
fn all_green_is_clear_with_no_waiver() {
    assert_eq!(clear(&green(), &none()), Ok(()));
}

#[test]
fn a_red_gate_waived_with_the_digest_of_what_jeff_saw_is_clear() {
    let s = red_code();
    assert_eq!(clear(&s, &waive("code", &s[0].findings)), Ok(()));
}

#[test]
fn an_unwaived_red_gate_blocks() {
    let e = clear(&red_code(), &none()).unwrap_err();
    assert!(e.contains("code"), "{e}");
}

#[test]
fn a_waiver_over_changed_findings_blocks() {
    // Jeff signed one finding set; the stored verdict now says something else.
    assert!(clear(&red_code(), &waive("code", "src:code a.rs:1 — item 2 — something milder")).is_err());
}

#[test]
fn a_waiver_for_another_gate_does_not_cover_this_one() {
    let s = red_code();
    let w = BTreeMap::from([("arch".to_string(), findings_digest(&[("code", &s[0].findings)]))]);
    assert!(clear(&s, &w).is_err());
}

#[test]
fn a_missing_gate_verdict_blocks_even_when_the_rest_pass() {
    // Silas 16:01: a red cannot be hidden by omission.
    let s: Vec<Verdict> = green().into_iter().filter(|x| x.gate != "quality").collect();
    let e = clear(&s, &none()).unwrap_err();
    assert!(e.contains("quality"), "{e}");
}

#[test]
fn verdicts_from_two_patches_block() {
    let mut s = green();
    s[2].patch_id = "p0".into();
    assert!(clear(&s, &none()).is_err());
}

#[test]
fn verdicts_at_one_patch_that_is_not_the_merged_one_block() {
    // Silas 16:03 — reviewed at P, merging P': the verdicts agree with each other, not with the land.
    assert!(review_clearance(&green(), &GATES, &none(), "p2").unwrap_err().contains("not the merged"));
    assert!(review_clearance(&green(), &GATES, &none(), "").is_err(), "an empty patch binds nothing");
}

#[test]
fn an_error_gate_is_unmeasured_and_cannot_be_waived() {
    let mut s = green();
    s[1] = v("arch", "error", "unmeasured: too big", "p1");
    assert!(clear(&s, &waive("arch", "unmeasured: too big")).is_err());
}

#[test]
fn waiving_land_or_any_non_gate_name_is_refused() {
    for k in ["land", "go", "", "CODE"] {
        let w = BTreeMap::from([(k.to_string(), "00".repeat(32))]);
        assert!(clear(&green(), &w).is_err(), "{k:?} must not be waivable");
    }
}

#[test]
fn two_verdicts_for_one_gate_block() {
    let mut s = green();
    s.push(v("code", "pass", "no findings", "p1"));
    assert!(clear(&s, &none()).is_err());
}

// ---- the waiver rides inside the signed go action ----

#[test]
fn a_go_action_carries_gate_waivers_inside_what_is_signed() {
    let d = findings_digest(&[("code", "x")]);
    let g = go_action(&format!(r#"{{"card":5129,"run":"r1","round":"{HEAD}","waives":{{"code":"{d}"}}}}"#)).unwrap();
    assert_eq!(g.waives.get("code"), Some(&d));
    assert!(go_action(&format!(r#"{{"card":5129,"run":"r1","round":"{HEAD}"}}"#)).unwrap().waives.is_empty());
}

#[test]
fn a_go_action_refuses_a_land_waiver_or_a_malformed_digest() {
    let d = "a".repeat(64);
    for w in [format!(r#"{{"land":"{d}"}}"#), r#"{"code":"short"}"#.to_string(),
              format!(r#"{{"code":"{}"}}"#, "A".repeat(64)), r#"["code"]"#.to_string()] {
        let a = format!(r#"{{"card":5129,"run":"r1","round":"{HEAD}","waives":{w}}}"#);
        assert!(go_action(&a).is_err(), "{a}");
    }
}

// ---- land_reviews over a real store: the no-passkey hole and replay onto another run ----

mod store_side {
    use super::*;
    use chorus_go::{land_reviews, GoAction, Store};
    mod writer { include!("../../shared/verdict_store.rs"); }

    fn store_with(verdicts: &[(&str, &str, &str)]) -> Store {
        let d = std::env::temp_dir().join(format!("chorus-go-land-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        for (gate, result, findings) in verdicts {
            writer::write_verdict(&d, 5129, gate, result, findings, "p1", "run1").unwrap();
        }
        Store { dir: d }
    }
    fn go(run: &str, waives: BTreeMap<String, String>) -> GoAction {
        GoAction { card: 5129, run: run.into(), round: HEAD.into(), waives }
    }
    const RED: &str = "src:code a.rs:1 — item 2 — loop never ends";

    #[test]
    fn no_passkey_on_a_red_gate_blocks_and_on_all_green_lands() {
        // NEGATIVE PROOF (hole #1): with no passkey there is no signed waiver, so red blocks.
        let red = store_with(&[("code", "fail", RED), ("arch", "pass", ""), ("quality", "pass", "")]);
        assert!(land_reviews(&red, 5129, "p1", None).unwrap_err().contains("code: red, not waived"));
        let green = store_with(&[("code", "pass", ""), ("arch", "pass", ""), ("quality", "pass", "")]);
        assert_eq!(land_reviews(&green, 5129, "p1", None), Ok(()));
    }

    #[test]
    fn a_signed_waiver_lands_its_patch_and_blocks_when_replayed_onto_another_patch() {
        let s = store_with(&[("code", "fail", RED), ("arch", "pass", ""), ("quality", "pass", "")]);
        let w = waive("code", RED);
        assert_eq!(land_reviews(&s, 5129, "p1", Some(&go("run1", w.clone()))), Ok(()));
        // NEGATIVE PROOF: the same waiver on a land of other content finds no verdict at that patch
        assert!(land_reviews(&s, 5129, "p2", Some(&go("run1", w))).unwrap_err().contains("no stored verdict"));
    }

    #[test]
    fn a_rerun_that_skipped_gates_already_passed_at_the_patch_still_lands() {
        // code review, run 3 — werk-demo skips a gate that passed at this patch, so a rerun's go owns
        // only some of the files; the land keys on the patch, never the run
        let d = std::env::temp_dir().join(format!("chorus-go-rerun-{}", std::process::id()));
        writer::write_verdict(&d, 5129, "arch", "pass", "", "p1", "run1").unwrap();
        writer::write_verdict(&d, 5129, "quality", "pass", "", "p1", "run1").unwrap();
        writer::write_verdict(&d, 5129, "code", "fail", RED, "p1", "run2").unwrap();
        let s = Store { dir: d };
        assert_eq!(land_reviews(&s, 5129, "p1", Some(&go("run2", waive("code", RED)))), Ok(()));
        assert_eq!(s.verdicts_for_run(5129, "run2").len(), 3, "the go page sees the whole patch's set");
    }
}

// ---- S2: what the go page shows and allows ----

mod page_side {
    use super::*;
    use chorus_go::overrule_view;

    #[test]
    fn the_page_shows_each_red_gate_with_the_stored_findings_it_digests() {
        let s = red_code();
        let (reds, refusal) = overrule_view(&s, &waive("code", &s[0].findings));
        assert_eq!(reds.len(), 1);
        assert_eq!(reds[0]["gate"], "code");
        assert_eq!(reds[0]["findings"], s[0].findings.as_str(), "shown bytes == stored bytes");
        assert_eq!(reds[0]["waived"], true);
        assert_eq!(refusal, None, "a covered red may be signed");
    }

    #[test]
    fn a_go_whose_waiver_does_not_match_what_is_shown_cannot_be_signed() {
        // NEGATIVE PROOF (guardrail 1): the row's waiver digests other findings than the page shows
        let (reds, refusal) = overrule_view(&red_code(), &waive("code", "something Jeff never saw"));
        assert_eq!(reds[0]["waived"], false);
        assert!(refusal.unwrap().contains("code"));
        // and a red with no waiver at all
        assert!(overrule_view(&red_code(), &none()).1.is_some());
    }

    #[test]
    fn an_all_green_go_shows_no_reds_and_signs() {
        assert_eq!(overrule_view(&green(), &none()), (vec![], None));
    }
}
