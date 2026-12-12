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

use chorus_crawl::{log_domains, product_unit_rows, settle_log_replaces, LogAction, LogFile, LogInGraph, LogRow};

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
    let row = LogRow::from_file(&LogFile { path: LOG.into(), launchd_label: Some(LABEL.into()), size: 10, written_secs: 100 });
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
