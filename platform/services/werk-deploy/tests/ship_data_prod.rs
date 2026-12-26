// @test-type: integration — a fixture product account in a temp dir, the real product-installer
// binary and a real bundle, driving the real `deploy` the way a prod land does; launchd, the real
// account and the tunnel are never touched.
// @domain: builds
//! #5166 AC2 — a PRODUCTION deploy ships the product's data drop to its own inbox, so the test
//! bottles reach Library and AWS on the deploy (not by a hand load). This drives the real `deploy`
//! entry — which runs `deploy_product_prod` — with the build's data drop staged where the build
//! writes it (`target/release-data/data.trig`, discovered by `product_data_drop`), and counts the
//! rows that reach the prod inbox. The run-2 review caught the earlier test calling the ship helper
//! directly: deleting the ship call from `deploy_product_prod` left it green. Here the test runs
//! `deploy_product_prod`, so removing that call leaves no drop in the prod inbox and the test RED.
//! NEGATIVE PROOF: a deploy whose build made no `data.trig` ships the binary and no data drop —
//! nothing reaches the account's data-drops/.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use werk_deploy::product_release::{deploy_product_data, product_data_drop};
use werk_deploy::{bundle_commit, deploy, signed_cdhash, write_bundle, BuiltUnit};

static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());
const API: &str = "wine-diary-api";
const ROWS: usize = 5;

fn tmp(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let p = std::env::temp_dir().join(format!("wd-5166-{tag}-{}-{n}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    p
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git").arg("-C").arg(dir)
        .args(["-c", "user.email=t@t", "-c", "user.name=t", "-c", "commit.gpgsign=false"])
        .args(args).status().unwrap().success();
    assert!(ok, "git {args:?}");
}

fn exec(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// The fixture account. Its restart command stands in for the real diary: it moves every waiting
/// data drop into data-drops/loaded/ (exactly what the diary's `load_at_start` does on a restart),
/// so `install_data` sees the drop loaded; and it counts restarts. The health command runs the
/// installed binary, so a copy of /usr/bin/true is a healthy product.
fn account(t: &Path) -> PathBuf {
    let root = t.join("acct");
    for d in ["inbox", "receipts", "bin", "logs"] { fs::create_dir_all(root.join(d)).unwrap(); }
    let dd = format!("{}/data-drops", root.display());
    exec(&t.join("restart"), &format!("#!/bin/sh\necho restart >> '{}/restarts'\nmkdir -p '{dd}/loaded'\nfor f in '{dd}'/*.trig; do [ -f \"$f\" ] && mv \"$f\" '{dd}/loaded/'; done\nexit 0\n", t.display()));
    exec(&t.join("health"), &format!("#!/bin/sh\nexec '{}/bin/{API}'\n", root.display()));
    root
}

/// A signed copy of `src` (true = healthy) and its cdhash.
fn product(t: &Path, src: &str, tag: &str) -> (String, String) {
    let p = t.join(format!("{tag}-{API}"));
    fs::copy(src, &p).unwrap();
    let s = p.to_string_lossy().into_owned();
    let h = signed_cdhash(&s).unwrap();
    (s, h)
}

fn installer(t: &Path, root: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_product-installer"));
    c.env("PRODUCT_ROOT", root).env("PRODUCT_RESTART", t.join("restart")).env("PRODUCT_HEALTH", t.join("health"))
        .env("PRODUCT_HEALTH_TIMEOUT_SECS", "2").env("PRODUCT_DATA_TIMEOUT_SECS", "20");
    c
}

/// Stands in for launchd's WatchPaths on inbox/: runs the installer until stopped.
fn watch(t: &Path, root: &Path) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let stop = Arc::new(AtomicBool::new(false));
    let (s, t, root) = (stop.clone(), t.to_path_buf(), root.to_path_buf());
    let h = std::thread::spawn(move || while !s.load(Ordering::SeqCst) {
        let _ = installer(&t, &root).output();
        std::thread::sleep(Duration::from_millis(100));
    });
    (stop, h)
}

fn me() -> String {
    String::from_utf8(Command::new("/usr/bin/id").arg("-un").output().unwrap().stdout).unwrap().trim().to_string()
}

fn live_cdhash(root: &Path) -> String {
    signed_cdhash(&root.join("bin").join(API).to_string_lossy()).unwrap()
}

/// A stand-in door: GET answers no rows, POST (the Deployment-row write) answers 201.
fn door_stub() -> String {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || for mut c in l.incoming().flatten() {
        let mut b = [0u8; 65536];
        let n = c.read(&mut b).unwrap_or(0);
        let (code, body) = if b[..n].starts_with(b"POST") { (201, "{}") } else { (200, "{\"data\":[]}") };
        let _ = write!(c, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    });
    url
}

/// The card-label and repository stand-ins deploy reads to resolve the target repo, set once per
/// process: `label(card)` makes that card repo:wine-diary.
fn seams() -> &'static std::path::Path {
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let d = std::env::temp_dir().join(format!("seams-5166-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("cards"), format!("#!/bin/sh\nif grep -qx \"$2\" '{}/labelled' 2>/dev/null; then echo '{{\"domains\": [\"repo:wine-diary\"]}}'; else echo '{{\"domains\": []}}'; fi\n", d.display())).unwrap();
        std::fs::write(d.join("repositories.json"), r#"{"data": [{"name": "chorus"}, {"name": "wine-diary"}]}"#).unwrap();
        std::env::set_var("CHORUS_CARDS_BIN", d.join("cards"));
        std::env::set_var("CHORUS_REPOSITORIES_URL", format!("file://{}", d.join("repositories.json").display()));
        d
    })
}
fn label(card: u64) {
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(seams().join("labelled")).unwrap();
    f.write_all(format!("{card}\n").as_bytes()).unwrap();
}

/// A deployable target world: the chorus home, the product's werk with a committed bundle, and —
/// when `rows > 0` — the build's data drop of that many bottles at `target/release-data/data.trig`.
fn world(t: &Path, card: u64, rows: usize) -> (PathBuf, PathBuf, String) {
    let home = t.join("chorus");
    fs::create_dir_all(&home).unwrap();
    git(&home, &["init", "-q", "-b", "main"]);
    git(&home, &["commit", "-q", "--allow-empty", "-m", "base"]);
    let src = t.join("wine-diary");
    fs::create_dir_all(&src).unwrap();
    label(card);
    fs::write(src.join(".gitignore"), "target/\n").unwrap();
    git(&src, &["init", "-q", "-b", "main"]);
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "-q", "-m", "base"]);
    let base = t.join("werks");
    let werk = base.join(format!("silas-{card}"));
    git(&src, &["worktree", "add", "-q", "-b", &format!("silas/{card}"), werk.to_str().unwrap()]);
    let good = product(t, "/usr/bin/true", "good");
    let w = werk.to_str().unwrap();
    write_bundle(w, &bundle_commit(w).unwrap(), &[BuiltUnit { kind: "product".into(), name: API.into(),
        hash: good.1.clone(), src: good.0.clone(), file: API.into() }]).unwrap();
    if rows > 0 {
        let dir = werk.join("target/release-data");
        fs::create_dir_all(&dir).unwrap();
        let mut trig = String::from("<urn:wine-diary:domains:bottles> {\n");
        for i in 0..rows {
            trig.push_str(&format!("  <https://jeffbridwell.com/wine-diary#bottle-5166-{i}> a <https://jeffbridwell.com/wine-diary#Bottle> .\n"));
        }
        trig.push_str("}\n");
        fs::write(dir.join("data.trig"), trig).unwrap();
    }
    (home, base, good.1)
}

fn set_deploy_env(home: &Path, root: &Path) {
    std::env::set_var("CHORUS_HOME", home);
    std::env::set_var("CHORUS_PRODUCT_ROOT", root);
    std::env::set_var("CHORUS_PRODUCT_INSTALL_TIMEOUT_SECS", "20");
    std::env::set_var("PRODUCT_DATA_TIMEOUT_SECS", "20");
    std::env::set_var("CHORUS_DOOR", door_stub());
    std::env::set_var("CHORUS_PRODUCT_ACCOUNT", me());
}
fn clear_deploy_env() {
    for v in ["CHORUS_HOME", "CHORUS_PRODUCT_ROOT", "CHORUS_PRODUCT_INSTALL_TIMEOUT_SECS",
              "PRODUCT_DATA_TIMEOUT_SECS", "CHORUS_DOOR", "CHORUS_PRODUCT_ACCOUNT"] {
        std::env::remove_var(v);
    }
}

/// The `.trig` files the account's installer moved into data-drops/loaded/ (the diary loaded them).
fn loaded_drops(root: &Path) -> Vec<PathBuf> {
    fs::read_dir(root.join("data-drops/loaded")).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "trig")).collect()
}

#[test]
fn a_production_deploy_ships_the_build_data_drop_to_the_prod_inbox_with_all_its_rows() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = tmp("ships");
    let card = 51660;
    let (home, base, cdhash) = world(&t, card, ROWS);
    let root = account(&t);
    set_deploy_env(&home, &root);
    let (stop, h) = watch(&t, &root);
    let out = deploy(card, "silas", "canonical", &home, &base);
    stop.store(true, Ordering::SeqCst);
    h.join().unwrap();
    clear_deploy_env();

    out.expect("deploy-prod of the product and its data drop");
    // the binary deployed
    assert_eq!(live_cdhash(&root), cdhash, "the account's bin/ holds the bundled binary");
    // and deploy_product_prod shipped the build's data drop: it reached the prod inbox and the
    // account's installer loaded it (moved it to data-drops/loaded/). This drives the real
    // deploy_product_prod end to end, so it exercises the ship call at its position AFTER the binary
    // release, the route apply and the Deployment-row write — not just the discovery helper. Deleting
    // the ship call from deploy_product_prod — the exact AC2 mutant — leaves this empty and the test red.
    let loaded = loaded_drops(&root);
    assert_eq!(loaded.len(), 1, "the build's data drop did not reach the prod inbox and load: {loaded:?}");
    // the real-path row count: every bottle the build put in the drop reached the prod inbox, whole
    let rows = fs::read_to_string(&loaded[0]).unwrap().matches("#bottle-5166-").count();
    assert_eq!(rows, ROWS, "the prod inbox loaded {rows} bottle rows, not the {ROWS} the build shipped");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF: a deploy whose build made no data drop ships the binary and nothing else — no
/// data drop reaches the account's data-drops/. The state a removed ship call, or a build with no
/// data, both leave.
#[test]
fn a_deploy_with_no_built_drop_ships_no_data_drop() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = tmp("none");
    let card = 51661;
    let (home, base, cdhash) = world(&t, card, 0); // the build made no data.trig
    let root = account(&t);
    set_deploy_env(&home, &root);
    let (stop, h) = watch(&t, &root);
    let out = deploy(card, "silas", "canonical", &home, &base);
    stop.store(true, Ordering::SeqCst);
    h.join().unwrap();
    clear_deploy_env();

    out.expect("deploy-prod of the product (no data drop)");
    assert_eq!(live_cdhash(&root), cdhash, "the binary still deploys");
    // the real distinguisher is data-drops/loaded/: with no built drop, nothing ships and nothing
    // loads. The inbox is deliberately NOT asserted on — the watching installer consumes any shipped
    // drop, so the inbox is empty whether or not one shipped; that check could not tell the two states
    // apart (the #3734 hollow shape the run-4 review caught here).
    assert!(loaded_drops(&root).is_empty(), "a data drop loaded though the build made none: {:?}", loaded_drops(&root));
    let _ = fs::remove_dir_all(&t);
}

/// Direct coverage of the two helpers `deploy_product_prod` composes — the run-4 review noted the
/// rewrite left only the end-to-end path. `product_data_drop` discovers the build's drop only when
/// the build wrote one; `deploy_product_data` ships only when handed a file that exists, and reports
/// Ok(None) otherwise (its shipping branch is proven whole by the deploy test above).
#[test]
fn the_data_drop_helpers_fire_only_on_a_real_built_drop() {
    let t = tmp("helpers");
    let werk = t.join("werk");
    fs::create_dir_all(&werk).unwrap();
    let w = werk.to_string_lossy().into_owned();
    // no build output: nothing to discover, nothing to ship
    assert!(product_data_drop(&w).is_none(), "a drop was discovered with no build output");
    assert!(deploy_product_data("unused", API, None, 51662, Duration::from_secs(1)).unwrap().is_none(),
        "deploy_product_data shipped with no drop source");
    assert!(deploy_product_data("unused", API, Some(&format!("{w}/target/release-data/data.trig")), 51662, Duration::from_secs(1)).unwrap().is_none(),
        "deploy_product_data shipped a drop whose file does not exist");
    // the build writes its data drop where product_data_drop looks
    let dir = werk.join("target/release-data");
    fs::create_dir_all(&dir).unwrap();
    let drop = dir.join("data.trig");
    fs::write(&drop, "<g> { <s> <p> <o> . }\n").unwrap();
    assert_eq!(product_data_drop(&w).as_deref(), Some(drop.to_string_lossy().as_ref()),
        "the build's data.trig was not discovered");
    let _ = fs::remove_dir_all(&t);
}
