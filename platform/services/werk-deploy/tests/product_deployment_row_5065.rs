// @test-type: integration — a fixture product account, the real product-installer binary, a real
// bundle and a stand-in door that records what it is sent; the live door is never touched
// @domain: builds
// @card: #5065
//! #5065 AC8 — a product deploy writes its Deployment row (binary, cdhash, commit) from the
//! installer's verified receipt, so borg-verify-in-prod can read the deployment manifest for a
//! product card (#5064's land stopped on "missing deployment manifest for wine-diary-api").
//! A row the door refuses fails the deploy, never a quiet green (Borg Queen 16:54). What the
//! product runs is read from its newest installed receipt, the one reader borg-prove shares.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use werk_deploy::product_release::{receipt_ms, running_from_receipts};
use werk_deploy::{bundle_commit, deploy, signed_cdhash, write_bundle, BuiltUnit};

static ENV: Mutex<()> = Mutex::new(());
const API: &str = "wine-diary-api";

fn tmp(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let p = std::env::temp_dir().join(format!("wd-5065-{tag}-{}-{n}", std::process::id()));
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

fn me() -> String {
    String::from_utf8(Command::new("/usr/bin/id").arg("-un").output().unwrap().stdout).unwrap().trim().to_string()
}

/// a stand-in door: GET answers no rows; POST answers `post_code` and keeps the body
fn door(post_code: u16) -> (String, Arc<Mutex<Vec<String>>>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let posts = Arc::new(Mutex::new(Vec::new()));
    let keep = posts.clone();
    std::thread::spawn(move || for mut c in l.incoming().flatten() {
        let mut b = [0u8; 65536];
        let n = c.read(&mut b).unwrap_or(0);
        let req = String::from_utf8_lossy(&b[..n]).into_owned();
        let (code, body) = if req.starts_with("POST") {
            keep.lock().unwrap().push(req.split("\r\n\r\n").nth(1).unwrap_or("").to_string());
            (post_code, "{}")
        } else { (200, "{\"data\":[]}") };
        let _ = write!(c, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    });
    (url, posts)
}

/// a target repo werk whose commit's bundle holds a signed product (a copy of /usr/bin/true),
/// a fixture account, and the installer run the way launchd's WatchPaths would run it
struct World { t: PathBuf, home: PathBuf, base: PathBuf, root: PathBuf, cdhash: String }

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

fn world(tag: &str, card: u64) -> World {
    let t = tmp(tag);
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
    let bin = t.join(API);
    fs::copy("/usr/bin/true", &bin).unwrap();
    let cdhash = signed_cdhash(&bin.to_string_lossy()).unwrap();
    let w = werk.to_str().unwrap();
    write_bundle(w, &bundle_commit(w).unwrap(), &[BuiltUnit { kind: "product".into(), name: API.into(),
        hash: cdhash.clone(), src: bin.to_string_lossy().into_owned(), file: API.into() }]).unwrap();
    let root = t.join("acct");
    for d in ["inbox", "receipts", "bin", "logs"] { fs::create_dir_all(root.join(d)).unwrap(); }
    exec(&t.join("restart"), "#!/bin/sh\nexit 0\n");
    exec(&t.join("health"), &format!("#!/bin/sh\nexec '{}/bin/{API}'\n", root.display()));
    World { t, home, base, root, cdhash }
}

/// deploy-prod of the world's card against `door_url`, with the installer watching inbox/
fn deploy_with(wd: &World, card: u64, door_url: &str) -> Result<String, String> {
    std::env::set_var("CHORUS_HOME", &wd.home);
    std::env::set_var("CHORUS_PRODUCT_ROOT", &wd.root);
    std::env::set_var("CHORUS_PRODUCT_ACCOUNT", me());
    std::env::set_var("CHORUS_PRODUCT_INSTALL_TIMEOUT_SECS", "20");
    std::env::set_var("CHORUS_DOOR", door_url);
    let stop = Arc::new(AtomicBool::new(false));
    let (s, t, root) = (stop.clone(), wd.t.clone(), wd.root.clone());
    let h = std::thread::spawn(move || while !s.load(Ordering::SeqCst) {
        let _ = Command::new(env!("CARGO_BIN_EXE_product-installer")).env("PRODUCT_ROOT", &root)
            .env("PRODUCT_RESTART", t.join("restart")).env("PRODUCT_HEALTH", t.join("health"))
            .env("PRODUCT_HEALTH_TIMEOUT_SECS", "1").output();
        std::thread::sleep(Duration::from_millis(100));
    });
    let out = deploy(card, "silas", "canonical", &wd.home, &wd.base);
    stop.store(true, Ordering::SeqCst);
    h.join().unwrap();
    for k in ["CHORUS_PRODUCT_ROOT", "CHORUS_PRODUCT_ACCOUNT", "CHORUS_DOOR"] { std::env::remove_var(k); }
    out
}

#[test]
fn a_product_deploy_writes_its_deployment_row_from_the_receipt_5065() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let wd = world("row", 95065);
    let (url, posts) = door(201);
    deploy_with(&wd, 95065, &url).expect("deploy-prod of the product");
    let posts = posts.lock().unwrap();
    assert_eq!(posts.len(), 1, "one Deployment row: {posts:?}");
    let row: serde_json::Value = serde_json::from_str(&posts[0]).unwrap();
    assert_eq!(row["deployedUnit"], API);
    assert_eq!(row["cdhash"], wd.cdhash.as_str(), "the receipt's cdhash, the bundled one");
    assert_eq!(row["cardId"], "95065");
    assert!(row["deployedCommit"].as_str().is_some_and(|c| c.len() == 40), "{row}");
    // the prover's reader: what the product runs, from its newest installed receipt
    std::env::set_var("CHORUS_PRODUCT_ACCOUNT", me());
    let running = running_from_receipts(wd.root.to_str().unwrap(), "wine-diary", API);
    std::env::remove_var("CHORUS_PRODUCT_ACCOUNT");
    assert_eq!(running.expect("a receipt").1, wd.cdhash);
    let _ = fs::remove_dir_all(&wd.t);
}

/// NEGATIVE PROOF (Borg Queen 16:54): a Deployment row the door refuses fails the deploy.
#[test]
fn negative_proof_a_refused_deployment_row_fails_the_deploy_5065() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let wd = world("refused", 95066);
    let (url, _) = door(500);
    let e = deploy_with(&wd, 95066, &url).unwrap_err();
    assert!(e.contains("Deployment row was not written"), "{e}");
    let _ = fs::remove_dir_all(&wd.t);
}

/// NEGATIVE PROOFS for the shared reader: no receipt is an error, another binary's receipt
/// is not this one's, and the newest is chosen by number, never as text ("9-" < "10-").
#[test]
fn the_receipt_reader_picks_the_newest_install_of_this_binary_by_number_5065() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = tmp("reader");
    let root = t.join("acct");
    for d in ["receipts", "bin"] { fs::create_dir_all(root.join(d)).unwrap(); }
    let r = root.to_str().unwrap();
    std::env::set_var("CHORUS_PRODUCT_ACCOUNT", me());
    assert!(running_from_receipts(r, "wine-diary", API).unwrap_err().contains("no installed receipt"));
    let rec = |id: &str, bin: &str, h: &str| fs::write(root.join("receipts").join(format!("{id}.installed")),
        format!("cdhash\t{h}\nbinary\t{bin}\ncommit\tc\ncard\t1\n")).unwrap();
    rec("9-aaaaaaaaaaaa", API, "older");
    rec("10-bbbbbbbbbbbb", API, "newer");
    rec("11-cccccccccccc", "another-api", "not-this-one");
    fs::write(root.join("receipts/12-dddddddddddd.refused"), "refused\n").unwrap();
    assert_eq!(running_from_receipts(r, "wine-diary", API).unwrap(), ("10-bbbbbbbbbbbb".to_string(), "newer".to_string()));
    std::env::remove_var("CHORUS_PRODUCT_ACCOUNT");
    // without the seam the fixture's owner (the runner) is refused as the product account
    assert!(running_from_receipts(r, "wine-diary", API).unwrap_err().contains("never runs as"));
    assert_eq!(receipt_ms("10-bbbbbbbbbbbb"), Some(10));
    assert_eq!(receipt_ms("not-an-id"), None);
    let _ = fs::remove_dir_all(&t);
}
