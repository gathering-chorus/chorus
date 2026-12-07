// @test-type: integration — real git on temp repos and a real bundle; launchd is never touched
// @domain: builds
//! #4522 AC12 — deploy-demo and env-up for a target repo's card (#3842 repo:<name>).
//! deploy-demo needs the product in the commit's bundle and records it; a bundle without
//! one is red (Kade 10:08: the diff used to read model-only and go green with nothing).
//! A werk that is neither chorus nor a target with its manifest is refused by both.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use werk_deploy::{deploy, write_bundle, bundle_commit, signed_cdhash, BuiltUnit};

fn tmp(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let p = std::env::temp_dir().join(format!("wd-4522-{tag}-{}-{n}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    p
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git").arg("-C").arg(dir)
        .args(["-c", "user.email=t@t", "-c", "user.name=t", "-c", "commit.gpgsign=false"])
        .args(args).status().unwrap().success();
    assert!(ok, "git {args:?} in {}", dir.display());
}

/// home (chorus-like repo) and a target repo `wine-diary` whose worktree is the werk
/// #5098 AC2 — a target werk is told by its card's repo:<name> label and that repository's
/// row. One board and one door stand-in per test process (process env): `label(card)` gives a
/// card repo:wine-diary; every other card has no repo label.
fn label(card: u64) {
    let d = seams();
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(d.join("labelled")).unwrap();
    // one write per line: writeln! may split it, and parallel tests append to the same file
    f.write_all(format!("{card}\n").as_bytes()).unwrap();
}

/// The stand-ins, set once per process: every target-repo world calls this, labelled or not.
fn seams() -> &'static std::path::Path {
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let d = std::env::temp_dir().join(format!("seams-5098-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("cards"), format!("#!/bin/sh\nif grep -qx \"$2\" '{}/labelled' 2>/dev/null; then echo '{{\"domains\": [\"repo:wine-diary\"]}}'; else echo '{{\"domains\": []}}'; fi\n", d.display())).unwrap();
        std::fs::write(d.join("repositories.json"), r#"{"data": [{"name": "chorus"}, {"name": "wine-diary"}]}"#).unwrap();
        std::env::set_var("CHORUS_CARDS_BIN", d.join("cards"));
        std::env::set_var("CHORUS_REPOSITORIES_URL", format!("file://{}", d.join("repositories.json").display()));
        d
    })
}

/// silas-<card> on branch silas/<card>; `manifest` labels the card repo:wine-diary (#5098).
fn world(tag: &str, card: u64, manifest: bool) -> (PathBuf, PathBuf, PathBuf) {
    let t = tmp(tag);
    let home = t.join("chorus");
    fs::create_dir_all(&home).unwrap();
    git(&home, &["init", "-q", "-b", "main"]);
    git(&home, &["commit", "-q", "--allow-empty", "-m", "base"]);
    let src = t.join("wine-diary");
    fs::create_dir_all(src.join("designing")).unwrap();
    fs::write(src.join("designing/model.ttl"), "# model\n").unwrap();
    fs::write(src.join(".gitignore"), "target/\n").unwrap();
    if manifest {
        label(card);
    } else {
        seams();
    }
    git(&src, &["init", "-q", "-b", "main"]);
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "-q", "-m", "base"]);
    let base = t.join("werks");
    fs::create_dir_all(&base).unwrap();
    git(&src, &["worktree", "add", "-q", "-b", &format!("silas/{card}"), base.join(format!("silas-{card}")).to_str().unwrap()]);
    (home, base, t)
}

/// the commit's bundle holding a signed binary as `kind` (a copy of /usr/bin/true)
fn bundle(werk: &Path, kind: &str) -> String {
    let w = werk.to_str().unwrap();
    let bin = werk.join("target/fixture-api");
    fs::create_dir_all(bin.parent().unwrap()).unwrap();
    fs::copy("/usr/bin/true", &bin).unwrap();
    let src = bin.to_string_lossy().into_owned();
    let hash = signed_cdhash(&src).unwrap();
    write_bundle(w, &bundle_commit(w).unwrap(), &[BuiltUnit { kind: kind.into(), name: "wine-diary-api".into(), hash: hash.clone(), src, file: "wine-diary-api".into() }]).unwrap();
    hash
}

#[test]
fn deploy_demo_of_a_target_repo_records_its_bundled_product_4522() {
    let (home, base, t) = world("ok", 94522, true);
    std::env::set_var("CHORUS_HOME", &home);
    let hash = bundle(&base.join("silas-94522"), "product");
    let out = deploy(94522, "silas", "werk", &home, &base).expect("deploy-demo of the product");
    assert!(out.starts_with(&format!("wine-diary-api={hash} target=werk")), "{out}");
    let rec = fs::read_to_string(home.join("ops/logs/werk-deploy.jsonl")).unwrap();
    assert!(rec.contains(&format!("\"bins\":\"wine-diary/wine-diary-api={hash}\"")), "{rec}");
    let _ = fs::remove_dir_all(&t);
}

#[test]
fn negative_proof_a_bundle_without_the_product_is_red_never_nothing_to_deploy_4522() {
    let (home, base, t) = world("noprod", 94523, true);
    std::env::set_var("CHORUS_HOME", &home);
    bundle(&base.join("silas-94523"), "rust"); // a chorus-kind unit, not a product
    let e = deploy(94523, "silas", "werk", &home, &base).unwrap_err();
    assert!(e.contains("holds no product unit"), "{e}");
    let _ = fs::remove_dir_all(&t);
}

#[test]
fn negative_proof_a_target_repo_without_its_label_is_refused_by_deploy_and_env_up_4522() {
    let (home, base, t) = world("nomanifest", 94524, false);
    std::env::set_var("CHORUS_HOME", &home);
    let e = deploy(94524, "silas", "werk", &home, &base).unwrap_err();
    assert!(e.contains("target-repo-no-label"), "{e}");
    let werk = base.join("silas-94524");
    let e = werk_deploy::demo_env::env_up("silas", werk.to_str().unwrap(), home.to_str().unwrap(), 94524, "t").unwrap_err();
    assert!(e.contains("target-repo-no-label"), "env-up never builds chorus services there: {e}");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF (#4522 AC13): deploy-prod of a target repo whose account is not set up
/// is refused by name; it never falls through to a chorus deploy.
#[test]
fn deploy_prod_into_an_account_not_set_up_is_refused_never_a_chorus_deploy_4522() {
    let (home, base, t) = world("prod", 94525, true);
    std::env::set_var("CHORUS_HOME", &home);
    std::env::set_var("CHORUS_PRODUCT_ROOT", t.join("no-account"));
    bundle(&base.join("silas-94525"), "product");
    let e = deploy(94525, "silas", "canonical", &home, &base).unwrap_err();
    std::env::remove_var("CHORUS_PRODUCT_ROOT");
    assert!(e.contains("is not set up"), "{e}");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF: the leak check sees each live surface it exists to refuse (moved out of
/// src/ so its live addresses are test data, not code that calls them).
#[test]
fn the_leak_check_catches_the_live_diary_and_chorus_stores_4522() {
    for v in ["/Users/x/.wine-diary/data/store", "/Users/wine-diary/data", "/Users/x/.chorus/chorus.log",
              "http://localhost:3030/wine-diary", "http://127.0.0.1:3360"] {
        let env = vec![("WINE_DIARY_STORE_PATH".to_string(), v.to_string())];
        assert!(werk_deploy::product_env::product_env_leak(&env, "wine-diary").is_some(), "{v} not caught");
    }
}
