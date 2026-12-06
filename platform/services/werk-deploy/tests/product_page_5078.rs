// @test-type: integration — a fixture product account in a temp dir and the real product-installer
// binary; launchd, the real account and the tunnel are never touched
// @domain: builds
// @card: #5078
//! #5078 AC2 — a product with a page ships its built web/dist beside the binary: the release
//! names the page tar's sha256, the account's installer checks it, unpacks it to `<root>/web`
//! (the model's server.static_dir) and names the digest in its receipt; Chorus is green only on
//! a receipt naming the same page. An installer that predates pages answers without a page
//! digest, and the deploy refuses by name with Jeff's one command (Kade 16:45).
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use werk_deploy::product_release::{page_tarball, page_verdict, ship_release_with_page, Release};
use werk_deploy::signed_cdhash;

static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());
const API: &str = "wine-diary-api";

fn tmp(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let p = std::env::temp_dir().join(format!("wd-5078-{tag}-{}-{n}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    p
}
fn exec(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}
fn account(t: &Path) -> PathBuf {
    let root = t.join("acct");
    for d in ["inbox", "receipts", "bin", "logs"] { fs::create_dir_all(root.join(d)).unwrap(); }
    exec(&t.join("restart"), "#!/bin/sh\nexit 0\n");
    exec(&t.join("health"), &format!("#!/bin/sh\nexec '{}/bin/{API}'\n", root.display()));
    root
}
fn product(t: &Path, src: &str, tag: &str) -> (String, String) {
    let p = t.join(format!("{tag}-{API}"));
    fs::copy(src, &p).unwrap();
    let s = p.to_string_lossy().into_owned();
    let h = signed_cdhash(&s).unwrap();
    (s, h)
}
/// a werk with a built page: web/package.json and web/dist/index.html saying `text`
fn werk_with_page(t: &Path, text: &str) -> String {
    let w = t.join(format!("werk-{}", text.len()));
    fs::create_dir_all(w.join("web/dist")).unwrap();
    fs::write(w.join("web/package.json"), "{}").unwrap();
    fs::write(w.join("web/dist/index.html"), text).unwrap();
    w.to_string_lossy().into_owned()
}
fn watch(t: &Path, root: &Path) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let stop = Arc::new(AtomicBool::new(false));
    let (s, t, root) = (stop.clone(), t.to_path_buf(), root.to_path_buf());
    let h = std::thread::spawn(move || while !s.load(Ordering::SeqCst) {
        let _ = Command::new(env!("CARGO_BIN_EXE_product-installer")).env("PRODUCT_ROOT", &root)
            .env("PRODUCT_RESTART", t.join("restart")).env("PRODUCT_HEALTH", t.join("health"))
            .env("PRODUCT_HEALTH_TIMEOUT_SECS", "1").output();
        std::thread::sleep(Duration::from_millis(100));
    });
    (stop, h)
}
fn me() -> String {
    String::from_utf8(Command::new("/usr/bin/id").arg("-un").output().unwrap().stdout).unwrap().trim().to_string()
}
fn ship(t: &Path, root: &Path, bin: &(String, String), werk: &str, tamper: bool) -> Result<(String, String), String> {
    let (tar, digest) = page_tarball(werk, &t.join("out").to_string_lossy()).unwrap().expect("a page");
    let page = if tamper { "0".repeat(64) } else { digest };
    let r = Release { binary: API.into(), cdhash: bin.1.clone(), commit: "0123456789abcdef".into(), card: 5078, page: Some(page) };
    ship_release_with_page(root.to_str().unwrap(), "wine-diary", &bin.0, Some(&tar), &r, Duration::from_secs(20))
}

/// #5078 AC2 — the page rides the release and is live under <root>/web, named in the receipt.
#[test]
fn a_release_with_a_page_installs_it_and_names_its_digest_5078() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = tmp("page");
    let root = account(&t);
    let good = product(&t, "/usr/bin/true", "good");
    std::env::set_var("CHORUS_PRODUCT_ACCOUNT", me());
    let (stop, h) = watch(&t, &root);
    let first = ship(&t, &root, &good, &werk_with_page(&t, "<h1>v1</h1>"), false);
    let second = ship(&t, &root, &good, &werk_with_page(&t, "<h1>version two</h1>"), false);
    stop.store(true, Ordering::SeqCst);
    h.join().unwrap();
    let (_, receipt) = first.expect("the first page installs");
    assert!(receipt.contains("page\t"), "the receipt names the page: {receipt}");
    second.expect("a second page replaces the first");
    assert_eq!(fs::read_to_string(root.join("web/index.html")).unwrap(), "<h1>version two</h1>", "the new page is live");
    assert_eq!(fs::read_to_string(root.join("web.prev/index.html")).unwrap(), "<h1>v1</h1>", "the previous page is kept");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF (#5078 AC2): a page tar that is not the digest the release names is refused
/// before anything live is touched; a broken binary rolls the page back with it.
#[test]
fn negative_proof_a_wrong_page_digest_is_refused_and_a_failed_health_rolls_the_page_back_5078() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = tmp("np");
    let root = account(&t);
    let good = product(&t, "/usr/bin/true", "good");
    let bad = product(&t, "/usr/bin/false", "bad");
    std::env::set_var("CHORUS_PRODUCT_ACCOUNT", me());
    let (stop, h) = watch(&t, &root);
    let ok = ship(&t, &root, &good, &werk_with_page(&t, "<h1>v1</h1>"), false);
    let tampered = ship(&t, &root, &good, &werk_with_page(&t, "<h1>tampered</h1>"), true);
    let broken = ship(&t, &root, &bad, &werk_with_page(&t, "<h1>with a broken api</h1>"), false);
    stop.store(true, Ordering::SeqCst);
    h.join().unwrap();
    ok.expect("the first page installs");
    assert!(tampered.unwrap_err().contains("page digest mismatch"));
    assert!(broken.unwrap_err().contains("did not pass its health check"));
    assert_eq!(fs::read_to_string(root.join("web/index.html")).unwrap(), "<h1>v1</h1>", "the good page is live after both refusals");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF (Kade 16:49): a page tar holding a symlink to ../data is refused before
/// web.new is made, and nothing live changes.
#[test]
fn negative_proof_a_page_with_a_link_is_refused_before_unpacking_5078() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = tmp("link");
    let root = account(&t);
    let good = product(&t, "/usr/bin/true", "good");
    let w = werk_with_page(&t, "<h1>linked</h1>");
    std::os::unix::fs::symlink("../data", Path::new(&w).join("web/dist/escape")).unwrap();
    std::env::set_var("CHORUS_PRODUCT_ACCOUNT", me());
    let (stop, h) = watch(&t, &root);
    let e = ship(&t, &root, &good, &w, false);
    stop.store(true, Ordering::SeqCst);
    h.join().unwrap();
    let e = e.unwrap_err();
    assert!(e.contains("not a plain file or folder") && e.contains("escape"), "{e}");
    assert!(!root.join("web.new").exists() && !root.join("web").exists(), "nothing unpacked, nothing live");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF (Kade 16:45): an installer older than pages answers with no page digest; the
/// deploy refuses by name, with Jeff's one command, instead of reading it green or waiting.
#[test]
fn negative_proof_a_receipt_without_the_page_names_the_upgrade_command_5078() {
    let old = "cdhash\tabc\nbinary\twine-diary-api\ncommit\tx\ncard\t1\n";
    let e = page_verdict(old, Some("feed"), "wine-diary").unwrap_err();
    assert!(e.contains("predates pages") && e.contains("install-product-installer wine-diary"), "{e}");
    assert!(page_verdict(&format!("{old}page\tbeef\n"), Some("feed"), "wine-diary").unwrap_err().contains("shipped feed"));
    assert_eq!(page_verdict(&format!("{old}page\tfeed\n"), Some("feed"), "wine-diary"), Ok(()));
    assert_eq!(page_verdict(old, None, "wine-diary"), Ok(()), "a page-less product needs no page digest");
}
