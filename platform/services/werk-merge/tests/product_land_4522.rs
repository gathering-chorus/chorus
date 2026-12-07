// @test-type: integration — real git on temp repos and a real bundle; no GitHub, no live service
// @domain: builds
//! #4522 — the land of a target repo's card. Its product is generated from the whole repo's
//! model, so ANY change main took since the fork means the bundle is not a build of main;
//! the generator that built it must be the one the land would use; a bundle kind the gate
//! cannot judge is red. After the merge, the repo's own checkout follows its main, and a
//! checkout that cannot fast-forward is refused, never forced (Kade 10:03/10:09/10:13).

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use werk_merge::{bundle_commit, ff_target_checkout, land_bundle_gate, signed_cdhash, tree_sha, write_bundle, BuiltUnit};

static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn tmp(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let p = std::env::temp_dir().join(format!("wm-4522-{tag}-{}-{n}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    p
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").arg("-C").arg(dir)
        .args(["-c", "user.email=t@t", "-c", "user.name=t", "-c", "commit.gpgsign=false"])
        .args(args).output().unwrap();
    assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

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

/// origin (bare) ← canonical checkout `wine-diary` (main) ; werk worktree on silas/<card>
fn world(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let t = tmp(tag);
    let origin = t.join("origin.git");
    git(&t, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
    let canon = t.join("wine-diary");
    git(&t, &["clone", "-q", origin.to_str().unwrap(), canon.to_str().unwrap()]);
    fs::create_dir_all(canon.join("designing")).unwrap();
    fs::write(canon.join("designing/model.ttl"), "# model\n").unwrap();
    fs::write(canon.join(".gitignore"), "target/\n").unwrap();
    label(94522);
    git(&canon, &["add", "-A"]);
    git(&canon, &["commit", "-q", "-m", "base"]);
    git(&canon, &["push", "-q", "origin", "main"]);
    let werk = t.join("silas-94522");
    git(&canon, &["worktree", "add", "-q", "-b", "silas/94522", werk.to_str().unwrap()]);
    (t, canon, werk)
}

/// a generator file whose sha is recorded, and the commit's bundle (product + generator)
fn bundle(t: &Path, werk: &Path) -> PathBuf {
    let gen = t.join("athena-gen");
    fs::write(&gen, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&gen, fs::Permissions::from_mode(0o755)).unwrap();
    let sha = String::from_utf8(Command::new("shasum").args(["-a", "256"]).arg(&gen).output().unwrap().stdout).unwrap();
    let sha = sha.split_whitespace().next().unwrap().to_string();
    let gdir = t.join("gen-rec");
    fs::create_dir_all(&gdir).unwrap();
    fs::write(gdir.join("generator.tsv"), format!("{}\t{}\n", gen.display(), sha)).unwrap();
    let bin = t.join("api");
    fs::copy("/usr/bin/true", &bin).unwrap();
    let w = werk.to_str().unwrap();
    let units = [
        BuiltUnit { kind: "product".into(), name: "wine-diary-api".into(), hash: signed_cdhash(bin.to_str().unwrap()).unwrap(),
                    src: bin.to_string_lossy().into_owned(), file: "wine-diary-api".into() },
        BuiltUnit { kind: "generator".into(), name: "athena-gen".into(), hash: tree_sha(gdir.to_str().unwrap()).unwrap(),
                    src: gdir.to_string_lossy().into_owned(), file: "athena-gen".into() },
    ];
    write_bundle(w, &bundle_commit(w).unwrap(), &units).unwrap();
    gen
}

#[test]
fn a_product_bundle_of_current_main_built_by_the_same_generator_may_land_4522() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let (t, _canon, werk) = world("ok");
    let gen = bundle(&t, &werk);
    std::env::set_var("ATHENA_GEN", &gen);
    assert_eq!(land_bundle_gate(werk.to_str().unwrap()), Ok(()));
    let _ = fs::remove_dir_all(&t);
}

#[test]
fn negative_proof_main_moved_under_the_model_refuses_the_land_4522() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let (t, canon, werk) = world("moved");
    let gen = bundle(&t, &werk);
    std::env::set_var("ATHENA_GEN", &gen);
    fs::write(canon.join("designing/other.ttl"), "# another card's model\n").unwrap();
    git(&canon, &["add", "-A"]);
    git(&canon, &["commit", "-q", "-m", "another card"]);
    git(&canon, &["push", "-q", "origin", "main"]);
    git(&werk, &["fetch", "-q", "origin", "main"]);
    let (reason, why) = land_bundle_gate(werk.to_str().unwrap()).unwrap_err();
    assert_eq!(reason, "main-moved");
    assert!(why.contains("designing/other.ttl"), "{why}");
    let _ = fs::remove_dir_all(&t);
}

#[test]
fn negative_proof_a_changed_generator_refuses_the_land_4522() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let (t, _canon, werk) = world("gen");
    let gen = bundle(&t, &werk);
    fs::write(&gen, "#!/bin/sh\necho newer\n").unwrap(); // the generator changed after the build
    std::env::set_var("ATHENA_GEN", &gen);
    let (reason, why) = land_bundle_gate(werk.to_str().unwrap()).unwrap_err();
    assert_eq!(reason, "main-moved");
    assert!(why.contains("generator: built by"), "{why}");
    let _ = fs::remove_dir_all(&t);
}

#[test]
fn the_target_checkout_follows_its_main_and_a_dirty_one_is_refused_4522() {
    let (t, canon, werk) = world("ff");
    // the card's commit lands on origin/main (what the squash merge does)
    fs::write(werk.join("designing/model.ttl"), "# model + rule\n").unwrap();
    git(&werk, &["commit", "-q", "-am", "card"]);
    git(&werk, &["push", "-q", "origin", "HEAD:main"]);
    assert_eq!(ff_target_checkout(werk.to_str().unwrap()).unwrap(), fs::canonicalize(&canon).unwrap().to_string_lossy());
    assert_eq!(git(&canon, &["rev-parse", "HEAD"]), git(&canon, &["rev-parse", "origin/main"]));
    // NEGATIVE PROOF: a checkout with an uncommitted edit is refused, never forced
    git(&werk, &["commit", "-q", "--allow-empty", "-m", "card 2"]);
    git(&werk, &["push", "-q", "origin", "HEAD:main"]);
    fs::write(canon.join("designing/model.ttl"), "# a hand edit\n").unwrap();
    let e = ff_target_checkout(werk.to_str().unwrap()).unwrap_err();
    assert!(e.contains("dirty=true"), "{e}");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF (Kade 10:45): a checkout not on main is refused, never fast-forwarded.
#[test]
fn negative_proof_a_checkout_off_main_is_refused_4522() {
    let (t, canon, werk) = world("offmain");
    git(&canon, &["checkout", "-q", "-b", "someone-elses-branch"]);
    let e = ff_target_checkout(werk.to_str().unwrap()).unwrap_err();
    assert!(e.contains("not main"), "{e}");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF (Kade 10:26): with no ATHENA_GEN and no CHORUS_BIN nothing is pinned, and
/// the land reads that as moved (red), never as a guess at some athena-gen on PATH.
#[test]
fn negative_proof_an_unpinned_generator_refuses_the_land_4522() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let (t, _canon, werk) = world("nopin");
    bundle(&t, &werk);
    std::env::remove_var("ATHENA_GEN");
    let saved = std::env::var("CHORUS_BIN").ok();
    std::env::remove_var("CHORUS_BIN");
    let r = land_bundle_gate(werk.to_str().unwrap());
    if let Some(b) = saved { std::env::set_var("CHORUS_BIN", b); }
    let (reason, why) = r.unwrap_err();
    assert_eq!(reason, "main-moved");
    assert!(why.contains("CHORUS_BIN is not set"), "{why}");
    let _ = fs::remove_dir_all(&t);
}
