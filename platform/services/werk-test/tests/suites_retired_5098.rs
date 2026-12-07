// @domain: tests
// @test-type: unit — shared/target_werk.rs (compiled here as written): the one target-repo answer
// @card: #5098
// @owner: silas
//! #5098 AC2 — werk-test.suites is retired. Which werk is a target repo's is decided by the card's
//! `repo:<name>` label resolved through that repository's Repository row (Wren 12-07 15:00), the
//! one answer every verb and pipeline script asks; the file is never read as a marker.
//! NEGATIVE PROOFS (Kade 12-04, Wren 15:00): a label with no Repository row, an unreadable door,
//! an unreadable card, and a non-chorus werk with no label each refuse by name; none defaults to
//! chorus. A werk-test.suites file makes no werk a target.
#[path = "../../shared/target_werk.rs"]
#[allow(dead_code)]
mod target_werk;
use target_werk::{card_of_werk, classify_werk, repo_label, repository_names, werk_kind, WerkKind};
use std::path::Path;

fn repos() -> Result<Vec<String>, String> {
    Ok(vec!["chorus".into(), "wine-diary".into()])
}
fn label(n: &str) -> Result<Option<String>, String> {
    Ok(Some(n.into()))
}

#[test]
fn a_labelled_werk_of_a_known_repository_is_that_target_5098() {
    assert_eq!(classify_werk(Some(false), label("wine-diary"), repos), WerkKind::Target("wine-diary".into()));
}

#[test]
fn a_chorus_worktree_is_chorus_5098() {
    assert_eq!(classify_werk(Some(true), Ok(None), repos), WerkKind::Chorus);
}

#[test]
fn negative_proof_a_label_with_no_repository_row_refuses_by_name_5098() {
    let k = classify_werk(Some(false), label("atlas"), repos);
    assert!(matches!(&k, WerkKind::Refused(w) if w.starts_with("repo-label-no-row") && w.contains("atlas")), "{k:?}");
}

#[test]
fn negative_proof_an_unreadable_door_refuses_never_chorus_5098() {
    let k = classify_werk(Some(false), label("wine-diary"), || Err("curl exit Some(7)".into()));
    assert!(matches!(&k, WerkKind::Refused(w) if w.starts_with("door-unreadable")), "{k:?}");
}

#[test]
fn negative_proof_an_unreadable_card_or_no_label_refuses_never_chorus_5098() {
    let k = classify_werk(Some(false), Err("cards view 1: exit Some(1)".into()), repos);
    assert!(matches!(&k, WerkKind::Refused(w) if w.starts_with("card-unreadable")), "{k:?}");
    let k = classify_werk(Some(false), Ok(None), repos);
    assert!(matches!(&k, WerkKind::Refused(w) if w.starts_with("target-repo-no-label")), "{k:?}");
    let k = classify_werk(None, Ok(None), repos);
    assert!(matches!(&k, WerkKind::Refused(w) if w.starts_with("werk-unreadable")), "{k:?}");
}

#[test]
fn the_label_and_the_rows_are_read_as_the_board_and_door_serve_them_5098() {
    assert_eq!(repo_label(r#"{"id": 5088, "domains": ["domain:chorus", "repo:wine-diary"]}"#).unwrap(), Some("wine-diary".into()));
    assert_eq!(repo_label(r#"{"domains": ["domain:chorus"]}"#).unwrap(), None);
    assert!(repo_label(r#"{"domains": ["repo:../etc"]}"#).is_err());
    assert_eq!(repository_names(r#"{"data": [{"name": "chorus", "label": "x"}, {"name": "repository-wine-diary"}]}"#), ["chorus", "wine-diary"]);
    assert_eq!(card_of_werk(Path::new("/w/silas-5098")).as_deref(), Some("5098"));
    assert_eq!(card_of_werk(Path::new("/w/wine-diary")), None);
}

#[test]
fn negative_proof_a_suites_file_makes_no_werk_a_target_5098() {
    // a repo with werk-test.suites, outside chorus, whose werk name names no card: refused, not Target
    let t = std::env::temp_dir().join(format!("wt-5098-retired-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    let (home, other) = (t.join("chorus"), t.join("wine-diary"));
    for d in [&home, &other] {
        std::fs::create_dir_all(d).unwrap();
        assert!(std::process::Command::new("git").arg("-C").arg(d).args(["init", "-q"]).status().unwrap().success());
    }
    std::fs::write(other.join("werk-test.suites"), "designing/tests/test-shapes.sh\n").unwrap();
    let k = werk_kind(&other, &home);
    assert!(matches!(&k, WerkKind::Refused(w) if w.starts_with("card-unreadable")), "{k:?}");
    let _ = std::fs::remove_dir_all(&t);
}

#[test]
fn negative_proof_a_run_with_no_chorus_home_refuses_never_plans_as_chorus_5098() {
    // Wren 15:23: the built binary, a werk of another repo whose card carries repo:wine-diary,
    // CHORUS_HOME unset and no fixture seam: refused by name, never planned as chorus
    let t = std::env::temp_dir().join(format!("wt-5098-nohome-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    let werk = t.join("werks/silas-94531");
    std::fs::create_dir_all(werk.join("designing/tests")).unwrap();
    std::fs::write(werk.join("designing/tests/test-shapes.sh"), "#!/bin/sh\necho 'ok   x'\n").unwrap();
    let git = |a: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(&werk)
        .args(["-c", "user.email=t@t", "-c", "user.name=t"]).args(a).status().unwrap().success());
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "base"]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    std::fs::write(werk.join("designing/tests/test-shapes.sh"), "#!/bin/sh\necho 'ok   y'\n").unwrap();
    git(&["commit", "-qam", "card"]);
    // the card carries repo:wine-diary, and the board says so: still refused without a home
    std::fs::write(t.join("cards"), "#!/bin/sh\necho '{\"domains\": [\"repo:wine-diary\"]}'\n").unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_werk-test"))
        .args(["94531", "silas"])
        .env("CHORUS_WERK_BASE", t.join("werks"))
        .env("CHORUS_CARDS_BIN", t.join("cards"))
        .env_remove("CHORUS_HOME").env_remove("WERK_TEST_KIND")
        .env("OWL_API_TESTS", "http://127.0.0.1:9/tests")
        .output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert_eq!(out.status.code(), Some(2), "{text}");
    assert!(text.contains("home-unset"), "{text}");
    let _ = std::fs::remove_dir_all(&t);
}

/// Wren 17:20 — the label-with-no-row refusal through the real path the bash callers use:
/// the built `werk-test werk-kind`, a werk of another repo whose card says repo:atlas, a door
/// that knows chorus and wine-diary only. A mutant that answers Target would print `target`.
#[test]
fn negative_proof_werk_kind_refuses_a_label_with_no_repository_row_end_to_end_5098() {
    let t = std::env::temp_dir().join(format!("wt-5098-norow-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    let (home, werk) = (t.join("chorus"), t.join("werks/silas-94532"));
    for d in [&home, &werk] {
        std::fs::create_dir_all(d).unwrap();
        assert!(std::process::Command::new("git").arg("-C").arg(d).args(["init", "-q"]).status().unwrap().success());
    }
    let run = |label: &str| {
        std::fs::write(t.join("cards"), format!("#!/bin/sh\necho '{{\"domains\": [\"repo:{label}\"]}}'\n")).unwrap();
        std::fs::write(t.join("repos.json"), r#"{"data": [{"name": "chorus"}, {"name": "wine-diary"}]}"#).unwrap();
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_werk-test")).args(["werk-kind"]).arg(&werk)
            .env("CHORUS_HOME", &home).env("CHORUS_CARDS_BIN", t.join("cards"))
            .env("CHORUS_REPOSITORIES_URL", format!("file://{}", t.join("repos.json").display()))
            .output().unwrap();
        (o.status.code(), String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let (code, out) = run("atlas");
    assert_eq!(code, Some(2), "{out}");
    assert!(out.starts_with("refused repo-label-no-row") && out.contains("atlas"), "{out}");
    // and the same werk with a label the door knows is that target: the refusal is the row's
    assert_eq!(run("wine-diary"), (Some(0), "target wine-diary".to_string()));
    let _ = std::fs::remove_dir_all(&t);
}
