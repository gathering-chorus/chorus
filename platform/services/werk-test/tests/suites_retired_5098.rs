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
use target_werk::{card_of_werk, classify_werk, normalize_remote, repo_by_remote, repo_label, repository_names, werk_kind, WerkKind};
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

/// #5189 AC2 — a product's own nightly points werk-test at the product's own checkout
/// (WERK_TEST_TREE), which is no card's werk: the tree is that product when its git remote
/// is a Repository row's repoRemote (identity in the model, not a folder name), compared
/// the way git writes remotes. NEGATIVE PROOF: a remote no row holds names no repo.
#[test]
fn a_tree_is_the_repository_whose_remote_it_carries_5189() {
    let body = r#"{"data": [{"name": "chorus", "repoRemote": "https://github.com/gathering-chorus/chorus.git"}, {"name": "repo", "repoRemote": ""}, {"name": "wine-diary", "repoRemote": "https://github.com/WJeffBridwell/wine-diary.git"}]}"#;
    for r in ["https://github.com/WJeffBridwell/wine-diary.git", "git@github.com:WJeffBridwell/wine-diary.git",
              "https://github.com/wjeffbridwell/wine-diary/", "ssh://git@github.com/WJeffBridwell/wine-diary"] {
        assert_eq!(repo_by_remote(r, body).as_deref(), Some("wine-diary"), "{r} -> {}", normalize_remote(r));
    }
    assert_eq!(repo_by_remote("https://github.com/someone/else.git", body), None);
    assert_eq!(repo_by_remote("", body), None, "an empty remote never matches an empty repoRemote");
}

/// #5189 AC2 — end to end through the built binary: a tree named after no card, whose remote is
/// wine-diary's, is Target(wine-diary) when werk-test was pointed at it (WERK_TEST_TREE).
/// NEGATIVE PROOFS: the same tree without WERK_TEST_TREE still refuses (no other verb gains it);
/// a tree whose remote no row holds refuses by name.
#[test]
fn a_tree_werk_test_was_pointed_at_is_its_remote_s_repository_end_to_end_5189() {
    let t = std::env::temp_dir().join(format!("wt-5189-tree-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    let (home, tree) = (t.join("chorus"), t.join("wine-diary"));
    for d in [&home, &tree] {
        std::fs::create_dir_all(d).unwrap();
        assert!(std::process::Command::new("git").arg("-C").arg(d).args(["init", "-q"]).status().unwrap().success());
    }
    std::fs::write(t.join("repos.json"), r#"{"data": [{"name": "chorus", "repoRemote": "https://github.com/gathering-chorus/chorus.git"}, {"name": "wine-diary", "repoRemote": "https://github.com/WJeffBridwell/wine-diary.git"}]}"#).unwrap();
    let set_remote = |url: &str| {
        let _ = std::process::Command::new("git").arg("-C").arg(&tree).args(["remote", "remove", "origin"]).status();
        assert!(std::process::Command::new("git").arg("-C").arg(&tree).args(["remote", "add", "origin", url]).status().unwrap().success());
    };
    let run = |pointed: bool| {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_werk-test"));
        c.args(["werk-kind"]).arg(&tree).env("CHORUS_HOME", &home)
            .env("CHORUS_REPOSITORIES_URL", format!("file://{}", t.join("repos.json").display()))
            .env("CHORUS_CARDS_BIN", "/nonexistent");
        if pointed { c.env("WERK_TEST_TREE", &tree); } else { c.env_remove("WERK_TEST_TREE"); }
        let o = c.output().unwrap();
        (o.status.code(), String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    set_remote("git@github.com:WJeffBridwell/wine-diary.git");
    assert_eq!(run(true), (Some(0), "target wine-diary".to_string()));
    let (code, out) = run(false);
    assert_eq!(code, Some(2), "{out}");
    assert!(out.starts_with("refused"), "{out}");
    // NEGATIVE PROOF (the quality review's mutant): pointed at ANOTHER tree, this one is not told
    // by its remote; it goes the card way and refuses, so dropping the `== werk` test fails here
    let other = t.join("elsewhere");
    std::fs::create_dir_all(&other).unwrap();
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_werk-test")).args(["werk-kind"]).arg(&tree)
        .env("CHORUS_HOME", &home).env("WERK_TEST_TREE", &other)
        .env("CHORUS_REPOSITORIES_URL", format!("file://{}", t.join("repos.json").display()))
        .env("CHORUS_CARDS_BIN", "/nonexistent").output().unwrap();
    assert_eq!(o.status.code(), Some(2), "{}", String::from_utf8_lossy(&o.stdout));
    assert!(!String::from_utf8_lossy(&o.stdout).contains("target wine-diary"), "{}", String::from_utf8_lossy(&o.stdout));
    set_remote("https://github.com/someone/else.git");
    let (code, out) = run(true);
    assert_eq!(code, Some(2), "{out}");
    assert!(out.starts_with("refused tree-remote-no-row") && out.contains("someone/else"), "{out}");
    let _ = std::fs::remove_dir_all(&t);
}
