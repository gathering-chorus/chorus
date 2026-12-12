// @test-type: unit
// @domain: logs
//! #5117 reopen AC3 (Wren 12-12 15:27) — the Wine Diary API writes ONE log that
//! serves five domains. The crawler's log leg wrote one LogSource row per file
//! with ONE hasDomain, so four of the five were lost. The authored
//! UnitDomainMapping row for `com.wine-diary.api` names all five; the log now
//! carries every one of them that is a real domain.
//! NEGATIVE PROOFS: a graph row holding only four of the five is still a Replace
//! (a dropped domain is a change, never "unchanged"); a mapped domain the model
//! lacks is dropped, never invented.

use chorus_crawl::{log_domains, log_on_box, plan_logs, product_unit_rows, settle_log_replaces, LogAction, LogFile, LogInGraph, LogRow};
use std::io::ErrorKind;

const LABEL: &str = "com.wine-diary.api";
const LOG: &str = "/Users/wine-diary/logs/api.log";

fn s(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|x| x.to_string()).collect()
}

fn five() -> Vec<String> {
    s(&["wine-diary-access", "wine-diary-bottles", "wine-diary-purchases", "wine-diary-tastings", "wine-diary-wines"])
}

/// The live store's Domain list, as far as these cases need it.
fn domains() -> Vec<String> {
    let mut d = s(&["cicd", "logs", "messages", "monitors", "spine"]);
    d.extend(five());
    d
}

fn mapping() -> Vec<(String, Vec<String>)> {
    vec![(LABEL.to_string(), five())]
}

#[test]
fn a_mapped_label_gives_the_log_all_five_domains_5117() {
    assert_eq!(log_domains(LABEL, LOG, &domains(), &[], &mapping()), five());
}

#[test]
fn negative_proof_a_graph_row_missing_one_domain_is_rewritten_and_all_five_is_unchanged_5117() {
    let row = LogRow::from_file(&LogFile { path: LOG.into(), launchd_label: Some(LABEL.into()), size: 10, written_secs: 100, observable: true });
    let doms = domains();
    let map = mapping();
    let domain_of = |r: &LogRow| log_domains(&r.launchd_label, &r.path, &doms, &[], &map);
    let stored = |ds: &[&str]| {
        let mut f = row.owned_fields("library", 1_000);
        f.extend(ds.iter().map(|d| ("hasDomain".to_string(), d.to_string())));
        vec![LogInGraph { name: "log-wd".into(), path: LOG.into(), fields: f }]
    };
    let plan = || vec![LogAction::Replace { name: "log-wd".into(), row: row.clone() }];

    // the guarded condition: purchases dropped from the stored row
    let four = stored(&["wine-diary-access", "wine-diary-bottles", "wine-diary-tastings", "wine-diary-wines"]);
    let out = settle_log_replaces(plan(), &four, "library", 1_050, &domain_of);
    assert!(matches!(&out[0], LogAction::Replace { .. }), "a dropped domain must be written back: {out:?}");

    // all five, in another order (and one served prefixed): nothing to write
    let all = stored(&["wine-diary-wines", "chorus:wine-diary-access", "wine-diary-tastings", "wine-diary-purchases", "wine-diary-bottles"]);
    let out = settle_log_replaces(plan(), &all, "library", 1_050, &domain_of);
    assert!(matches!(&out[0], LogAction::Unchanged { .. }), "{out:?}");
}

#[test]
fn a_label_with_no_mapping_row_keeps_the_single_domain_rule_5117() {
    assert_eq!(log_domains("com.chorus.werk-sweep", "/x/werk-sweep.log", &domains(), &[], &mapping()), s(&["cicd"]));
    assert!(log_domains("unmanaged", "/x/zzz-unknown.log", &domains(), &[], &mapping()).is_empty());
}

#[test]
fn negative_proof_a_mapped_domain_the_model_lacks_is_dropped_never_invented_5117() {
    let known: Vec<String> = domains().into_iter().filter(|d| d != "wine-diary-purchases").collect();
    let got = log_domains(LABEL, LOG, &known, &[], &mapping());
    assert_eq!(got, s(&["wine-diary-access", "wine-diary-bottles", "wine-diary-tastings", "wine-diary-wines"]));
    assert!(!got.iter().any(|d| d == "wine-diary-purchases"), "{got:?}");
    // control: with purchases known, it is there — the drop is about the model, not the mapping
    assert!(log_domains(LABEL, LOG, &domains(), &[], &mapping()).iter().any(|d| d == "wine-diary-purchases"));
}

/// NEGATIVE PROOF (Silas 08:01): a Chorus unit's log domain cannot move because a
/// mapping row names it. The com.chorus.* row is dropped before log_domains sees
/// it, so werk-sweep keeps `cicd`; the product row is kept and still gives five.
#[test]
fn negative_proof_a_chorus_unit_row_is_dropped_and_its_log_keeps_its_domain_5117() {
    let rows = vec![
        ("com.chorus.werk-sweep".to_string(), s(&["spine"])),
        ("com.gathering.loki".to_string(), s(&["logs"])),
        (LABEL.to_string(), five()),
    ];
    // the guarded condition: unfiltered, the Chorus row WOULD move the log to spine
    assert_eq!(log_domains("com.chorus.werk-sweep", "/x/werk-sweep.log", &domains(), &[], &rows), s(&["spine"]));
    let kept = product_unit_rows(rows);
    assert_eq!(kept, vec![(LABEL.to_string(), five())]);
    assert_eq!(log_domains("com.chorus.werk-sweep", "/x/werk-sweep.log", &domains(), &[], &kept), s(&["cicd"]));
    assert_eq!(log_domains(LABEL, LOG, &domains(), &[], &kept), five());
}

// ── #5117 reopen AC3 (Wren 12-12 15:34) — the Wine Diary log is owned by another
// macOS account; the crawler may be refused its stat. Refused is not gone.

fn diary_row() -> Vec<LogInGraph> {
    vec![LogInGraph { name: "log-wd".into(), path: LOG.into(), fields: vec![] }]
}

fn deletes(plan: &[LogAction]) -> usize {
    plan.iter().filter(|a| matches!(a, LogAction::Delete { path, .. } if path == LOG)).count()
}

#[test]
fn an_unreadable_product_log_is_unobservable_with_no_size_or_write_time_5117() {
    let row = LogRow::from_file(&LogFile { path: LOG.into(), launchd_label: Some(LABEL.into()), size: 0, written_secs: 0, observable: false });
    assert_eq!(row.status_at(1_000_000_000), "unobservable");
    let f = row.owned_fields("library", 1_000_000_000);
    assert!(!f.iter().any(|(k, _)| k == "lastWrittenAt" || k == "sizeBytes"), "{f:?}");
    for k in ["label", "logPath", "launchdLabel", "logStatus", "lastObserved", "onMachine"] {
        assert!(f.iter().any(|(fk, _)| fk == k), "{k} missing: {f:?}");
    }
    assert!(f.contains(&("logStatus".to_string(), "unobservable".to_string())));
    // control: the same file, observable, carries both and is judged by its write time
    let seen = LogRow::from_file(&LogFile { path: LOG.into(), launchd_label: Some(LABEL.into()), size: 10, written_secs: 100, observable: true });
    assert_eq!(seen.status_at(1_000_000_000), "silent");
    let f = seen.owned_fields("library", 1_000_000_000);
    assert!(f.iter().any(|(k, _)| k == "lastWrittenAt") && f.iter().any(|(k, _)| k == "sizeBytes"), "{f:?}");
}

#[test]
fn negative_proof_a_permission_denied_log_is_never_deleted_5117() {
    let denied = |_: &str| log_on_box(Err(ErrorKind::PermissionDenied));
    let plan = plan_logs(&[], &diary_row(), true, &denied);
    assert_eq!(deletes(&plan), 0, "a log the OS refused to stat must not be deleted: {plan:?}");
    // the proof can go red: the same row, its file truly gone, IS deleted
    let gone = |_: &str| log_on_box(Err(ErrorKind::NotFound));
    let plan = plan_logs(&[], &diary_row(), true, &gone);
    assert_eq!(deletes(&plan), 1, "control: a missing file's row is deleted: {plan:?}");
}

#[test]
fn negative_proof_with_the_mapping_unread_the_diary_row_is_kept_not_deleted_5117() {
    // the mapping read failed, so the product daemon was not walked: no files
    let present = |_: &str| log_on_box(Ok(true));
    let plan = plan_logs(&[], &diary_row(), true, &present);
    assert_eq!(deletes(&plan), 0, "{plan:?}");
    assert!(!plan.iter().any(|a| matches!(a, LogAction::Replace { name, .. } if name == "log-wd")), "{plan:?}");
}
