// @test-type: unit — hermetic: the event a sensor run ends with, built from given inputs; no store.
// @domain: heralds
// @card: #4091
// @owner: kade
// Covers #5132 — AC4 case card_pipeline_age_red_when_pulls_without_runs (Kade)
//! #4091 AC8 — a sensor run that ends red or unmeasured reaches the sensor's
//! owner. The Grafana rule routes by the `owner` field of `sensor.run.ended`,
//! so the event carries the Sensor row's owner, never a hard-coded role.
use chorus_crawl::sensor_run::{event_owner, run_event_args};

#[test]
fn a_red_run_names_its_owner_on_the_event() {
    let ev = run_event_args("services", "services-20261021t085402z", "red", Some("silas"), false).unwrap();
    assert!(ev.contains(&"owner=silas".to_string()), "{ev:?}");
    assert!(ev.contains(&"outcome=red".to_string()), "{ev:?}");
}

// NEGATIVE PROOF: no owner → no owner field, so the alert records it unrouted
// instead of guessing a role (on the old code there was never an owner field).
#[test]
fn a_run_with_no_owner_carries_no_owner_field() {
    let ev = run_event_args("services", "x", "red", None, false).unwrap();
    assert!(ev.iter().all(|a| !a.starts_with("owner=")), "{ev:?}");
}

#[test]
fn a_dry_run_still_emits_nothing() {
    assert!(run_event_args("services", "x", "red", Some("silas"), true).is_none());
}

#[test]
fn the_owner_is_the_sensor_rows_owner_bare() {
    let row = r#"{ "links": { "ownedBy": "chorus:principal-silas" } }"#;
    assert_eq!(event_owner(Some(row), "kade").as_deref(), Some("silas"));
}

#[test]
fn a_first_run_with_no_row_is_owned_by_the_role_that_ran_it() {
    assert_eq!(event_owner(None, "kade").as_deref(), Some("kade"));
    assert_eq!(event_owner(None, "").as_deref(), None);
}

// NEGATIVE PROOF: a row whose ownedBy is empty names no one.
#[test]
fn a_row_with_an_empty_owner_names_no_one() {
    assert_eq!(event_owner(Some(r#"{ "links": { "ownedBy": "" } }"#), "kade"), None);
}

// #5132 AC4 — the card-flow drift sensor: two INDEPENDENT signals tell three states apart. A bypass (cards
// reached WIP with no card-pipeline run) reds; activity is green; a quiet window is green (no false red).
#[test]
fn card_flow_reds_only_on_a_bypass_and_the_signals_are_independent() {
    use chorus_crawl::sensor_run::{card_flow_counts, card_flow_outcome};
    // the REAL spine shape (Loki 12-23): JSON lines; the board writes the move-target and the pipeline
    // name as TOP-LEVEL json fields, so the signals are read from the json `event` field and `to`/`pipeline`.
    let wip = r#"{"event":"card.item.moved","role":"kade","card_id":5201,"to":"WIP","board":"chorus"}"#;
    let run = r#"{"event":"pipeline.run.started","role":"kade","card_id":5201,"pipeline":"card","run_id":"abc"}"#;
    let done = r#"{"event":"card.item.moved","role":"kade","card_id":5201,"to":"Done","board":"chorus"}"#;
    // RED: a move to WIP (a pull) with no card-pipeline run = a bypass
    let (p, r) = card_flow_counts([wip].into_iter());
    assert_eq!((p, r), (1, 0));
    assert_eq!(card_flow_outcome(p, r), "red");
    // GREEN: the pull went through the card pipeline (a run too)
    let (p, r) = card_flow_counts([wip, run].into_iter());
    assert_eq!(card_flow_outcome(p, r), "green");
    // GREEN: a quiet window (no WIP moves) is not a false red; a move to another column is not a pull
    let (p, r) = card_flow_counts([done].into_iter());
    assert_eq!((p, r), (0, 0));
    assert_eq!(card_flow_outcome(p, r), "green");
    // NEGATIVE PROOF the signals are read from the json `event` field, never matched as a substring (#3734).
    // Loki 12-23 showed a status nudge of mine — whose content QUOTED the event names and the WIP token —
    // would have counted as a pull under the old substring match. Its `event` is "nudge.emitted", so it must
    // NOT count; otherwise the RED state is unreachable and the sensor hollow.
    let nudge = r#"{"event":"nudge.emitted","role":"kade","payload":"kade: reads card.item.moved, a card moving to WIP, vs a pipeline card run"}"#;
    let (p, _) = card_flow_counts([nudge].into_iter());
    assert_eq!(p, 0, "a nudge quoting the event names in its content must not count, or the sensor is hollow");
}
