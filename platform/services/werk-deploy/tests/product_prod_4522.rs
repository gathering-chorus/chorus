// @test-type: integration — a fixture product account in a temp dir, the real product-installer
// binary and a real bundle; launchd and the real account are never touched
// @domain: builds
// @card: #4522
//! #4522 AC13 — deploy-prod of a target repo's product installs into the product's OWN
//! account: Chorus drops a release into inbox/, the product's installer (run here the way
//! launchd's WatchPaths would run it) checks the cdhash, swaps bin/, restarts and health-
//! checks the API, and answers with a receipt; Chorus is green only on that receipt.
//! The restart and health commands are fixtures: the health command runs the installed
//! binary, so a copy of /usr/bin/true is a healthy product and /usr/bin/false a broken one.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use werk_deploy::product_release::{ship_release, stage_release, Release};
use werk_deploy::{bundle_commit, deploy, signed_cdhash, write_bundle, BuiltUnit};

static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());
const API: &str = "wine-diary-api";

fn tmp(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let p = std::env::temp_dir().join(format!("wd-ac13-{tag}-{}-{n}", std::process::id()));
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

/// the fixture account: inbox/, receipts/, bin/, and the installer's two commands
fn account(t: &Path) -> PathBuf {
    let root = t.join("acct");
    for d in ["inbox", "receipts", "bin", "logs"] { fs::create_dir_all(root.join(d)).unwrap(); }
    exec(&t.join("restart"), &format!("#!/bin/sh\necho restart >> '{}/restarts'\n", t.display()));
    exec(&t.join("health"), &format!("#!/bin/sh\nexec '{}/bin/{API}'\n", root.display()));
    root
}

/// a signed copy of `src` (true = healthy, false = broken) and its cdhash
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
        .env("PRODUCT_HEALTH_TIMEOUT_SECS", "1");
    c
}

/// stands in for launchd's WatchPaths on inbox/: runs the installer until stopped
fn watch(t: &Path, root: &Path) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
    let stop = Arc::new(AtomicBool::new(false));
    let (s, t, root) = (stop.clone(), t.to_path_buf(), root.to_path_buf());
    let h = std::thread::spawn(move || while !s.load(Ordering::SeqCst) {
        let _ = installer(&t, &root).output();
        std::thread::sleep(Duration::from_millis(100));
    });
    (stop, h)
}

/// the test runner: the fixture account (the CHORUS_PRODUCT_ACCOUNT seam names it)
fn me() -> String {
    String::from_utf8(Command::new("/usr/bin/id").arg("-un").output().unwrap().stdout).unwrap().trim().to_string()
}

fn restarts(t: &Path) -> usize {
    fs::read_to_string(t.join("restarts")).map(|s| s.lines().count()).unwrap_or(0)
}

fn live_cdhash(root: &Path) -> String {
    signed_cdhash(&root.join("bin").join(API).to_string_lossy()).unwrap()
}

/// #5065 — a stand-in door: GET answers no rows, POST answers `post_code`
fn door_stub(post_code: u16) -> String {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || for mut c in l.incoming().flatten() {
        let mut b = [0u8; 65536];
        let n = c.read(&mut b).unwrap_or(0);
        let (code, body) = if b[..n].starts_with(b"POST") { (post_code, "{}") } else { (200, "{\"data\":[]}") };
        let _ = write!(c, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    });
    url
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

fn release(bin: &(String, String)) -> Release {
    Release { binary: API.into(), cdhash: bin.1.clone(), commit: "0123456789abcdef".into(), card: 94530, page: None }
}

#[test]
fn deploy_prod_ships_the_bundled_product_and_its_own_account_installs_it_4522() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = tmp("ok");
    // home (chorus) and the target repo's werk, its commit's bundle holding the product
    let home = t.join("chorus");
    fs::create_dir_all(&home).unwrap();
    git(&home, &["init", "-q", "-b", "main"]);
    git(&home, &["commit", "-q", "--allow-empty", "-m", "base"]);
    let src = t.join("wine-diary");
    fs::create_dir_all(&src).unwrap();
    label(94530);
    fs::write(src.join(".gitignore"), "target/\n").unwrap();
    git(&src, &["init", "-q", "-b", "main"]);
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "-q", "-m", "base"]);
    let base = t.join("werks");
    let werk = base.join("silas-94530");
    git(&src, &["worktree", "add", "-q", "-b", "silas/94530", werk.to_str().unwrap()]);
    let good = product(&t, "/usr/bin/true", "good");
    let w = werk.to_str().unwrap();
    write_bundle(w, &bundle_commit(w).unwrap(), &[BuiltUnit { kind: "product".into(), name: API.into(),
        hash: good.1.clone(), src: good.0.clone(), file: API.into() }]).unwrap();

    let root = account(&t);
    std::env::set_var("CHORUS_HOME", &home);
    std::env::set_var("CHORUS_PRODUCT_ROOT", &root);
    std::env::set_var("CHORUS_PRODUCT_INSTALL_TIMEOUT_SECS", "20");
    // #5065 AC8 — the deploy writes a Deployment row: a stand-in door, never the live one
    std::env::set_var("CHORUS_DOOR", door_stub(201));

    // NEGATIVE PROOF (Kade 10:46): a root not owned by the product's own account is refused
    // before anything is dropped into it
    std::env::remove_var("CHORUS_PRODUCT_ACCOUNT");
    let e = deploy(94530, "silas", "canonical", &home, &base).unwrap_err();
    assert!(e.contains("a product never runs as"), "the runner (Jeff or a role) is refused without the seam: {e}");
    assert_eq!(fs::read_dir(root.join("inbox")).unwrap().count(), 0, "nothing dropped");

    std::env::set_var("CHORUS_PRODUCT_ACCOUNT", me());
    let (stop, h) = watch(&t, &root);
    let out = deploy(94530, "silas", "canonical", &home, &base);
    stop.store(true, Ordering::SeqCst);
    h.join().unwrap();
    std::env::remove_var("CHORUS_PRODUCT_ROOT");
    std::env::remove_var("CHORUS_PRODUCT_ACCOUNT");
    let out = out.expect("deploy-prod of the product");
    assert!(out.starts_with(&format!("{API}={} target=canonical (product wine-diary, release ", good.1)), "{out}");
    assert_eq!(live_cdhash(&root), good.1, "the account's bin/ holds the bundled binary");
    assert_eq!(restarts(&t), 1, "the API was restarted once, through its restart command");
    let rec = fs::read_to_string(home.join("ops/logs/werk-deploy.jsonl")).unwrap();
    assert!(rec.contains("\"product\":\"wine-diary\"") && rec.contains("\"event\":\"deploy.completed\""), "{rec}");
    assert!(rec.contains(&format!("\"seam\":\"{}\"", me())), "a deploy under the seam says so: {rec}");

    // NEGATIVE PROOF: a re-fire with nothing new acts on nothing (a receipted release is never redone)
    let again = installer(&t, &root).output().unwrap();
    assert!(again.status.success() && again.stdout.is_empty(), "{}", String::from_utf8_lossy(&again.stdout));
    assert_eq!(restarts(&t), 1);
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF: a release that fails its health check is refused and the previous
/// binary is back in bin/, restarted.
#[test]
fn a_release_that_fails_health_is_rolled_back_and_refused_4522() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = tmp("health");
    let root = account(&t);
    let good = product(&t, "/usr/bin/true", "good");
    let bad = product(&t, "/usr/bin/false", "bad");
    std::env::set_var("CHORUS_PRODUCT_ACCOUNT", me());
    let (stop, h) = watch(&t, &root);
    let first = ship_release(root.to_str().unwrap(), "wine-diary", &good.0, &release(&good), Duration::from_secs(20));
    let second = ship_release(root.to_str().unwrap(), "wine-diary", &bad.0, &release(&bad), Duration::from_secs(20));
    stop.store(true, Ordering::SeqCst);
    h.join().unwrap();
    first.expect("the healthy release installs");
    let e = second.unwrap_err();
    assert!(e.contains("did not pass its health check") && e.contains("rolled back to the previous binary (healthy)"), "{e}");
    assert_eq!(live_cdhash(&root), good.1, "the previous binary is live again");
    assert_eq!(restarts(&t), 3, "install, failed install, roll back");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF: a release whose binary is not the one it names is refused before bin/ is touched.
#[test]
fn a_release_whose_binary_is_not_its_cdhash_is_refused_untouched_4522() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = tmp("cdhash");
    let root = account(&t);
    let good = product(&t, "/usr/bin/true", "good");
    let bad = product(&t, "/usr/bin/false", "bad");
    std::env::set_var("CHORUS_PRODUCT_ACCOUNT", me());
    let (stop, h) = watch(&t, &root);
    let e = ship_release(root.to_str().unwrap(), "wine-diary", &bad.0, &release(&good), Duration::from_secs(20)).unwrap_err();
    stop.store(true, Ordering::SeqCst);
    h.join().unwrap();
    assert!(e.contains("cdhash mismatch"), "{e}");
    assert!(!root.join("bin").join(API).exists(), "bin/ untouched");
    assert_eq!(restarts(&t), 0);
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF: with no installer answering, deploy-prod is red on its timeout, never green.
#[test]
fn no_installer_answer_is_red_4522() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = tmp("silent");
    let root = account(&t);
    let good = product(&t, "/usr/bin/true", "good");
    std::env::set_var("CHORUS_PRODUCT_ACCOUNT", me());
    let e = ship_release(root.to_str().unwrap(), "wine-diary", &good.0, &release(&good), Duration::from_millis(600)).unwrap_err();
    assert!(e.contains("no answer from the product installer"), "{e}");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF: an installer with no restart or health command refuses to run (exit 2).
#[test]
fn an_installer_without_its_commands_refuses_to_run_4522() {
    let t = tmp("cfg");
    let out = Command::new(env!("CARGO_BIN_EXE_product-installer")).env("PRODUCT_ROOT", &t)
        .env_remove("PRODUCT_RESTART").env_remove("PRODUCT_HEALTH").output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("PRODUCT_RESTART is not set"));
    let _ = fs::remove_dir_all(&t);
}

/// Every name seen at inbox/'s top level while `f` runs, polled as fast as the loop goes.
/// inbox/ changing is what wakes the installer (launchd WatchPaths on inbox/).
fn inbox_names_during(inbox: &Path, f: impl FnOnce()) -> std::collections::BTreeSet<String> {
    let stop = Arc::new(AtomicBool::new(false));
    let (s2, dir) = (stop.clone(), inbox.to_path_buf());
    let started = Arc::new(AtomicBool::new(false));
    let st2 = started.clone();
    let h = std::thread::spawn(move || {
        let mut seen = std::collections::BTreeSet::new();
        loop {
            for e in fs::read_dir(&dir).into_iter().flatten().flatten() { seen.insert(e.file_name().to_string_lossy().into_owned()); }
            st2.store(true, Ordering::SeqCst);
            if s2.load(Ordering::SeqCst) { break; }
        }
        seen
    });
    while !started.load(Ordering::SeqCst) { std::thread::yield_now(); }   // the poll is running before the write starts
    f();
    stop.store(true, Ordering::SeqCst);
    h.join().unwrap()
}


/// #5197 AC1 (12-31: drop 15:00:17, installed 15:03:42, deploy-prod gave up at 15:02) — a drop's
/// files are written whole outside inbox/ and only then moved into inbox/, so inbox/ never
/// shows a half-written file. A `.bin.part` written straight into inbox/ woke the installer
/// before the manifest existed; it found nothing whole and exited, and the drop sat for minutes.
#[test]
fn inbox_watch_wakes_on_a_whole_drop_only_5197() {
    let t = tmp("5197");
    let root = t.join("acct");
    let inbox = root.join("inbox");
    fs::create_dir_all(&inbox).unwrap();
    let big = t.join("api");
    fs::write(&big, vec![7u8; 64 << 20]).unwrap();   // 64 MB: a write long enough for the poll to see
    let r = Release { binary: API.into(), cdhash: "abc".into(), commit: "0123456789abcdef".into(), card: 5197, page: None };

    // NEGATIVE PROOF: the poll does see a half-written file written straight into inbox/ (the old drop)
    let seen = inbox_names_during(&inbox, || {
        fs::write(inbox.join(".old.bin.part"), fs::read(&big).unwrap()).unwrap();
        fs::rename(inbox.join(".old.bin.part"), inbox.join("old.bin")).unwrap();
    });
    assert!(seen.iter().any(|n| n.ends_with(".part")), "the check cannot see a .part in inbox/: it would pass on anything ({seen:?})");
    fs::remove_file(inbox.join("old.bin")).unwrap();

    // the drop: inbox/ shows only whole files, the manifest among them, and nothing is left staged
    let seen = inbox_names_during(&inbox, || stage_release(root.to_str().unwrap(), "1-abc", big.to_str().unwrap(), &r).unwrap());
    let parts: Vec<&String> = seen.iter().filter(|n| n.ends_with(".part")).collect();
    assert!(parts.is_empty(), "a half-written file reached inbox/ and would wake the installer early: {parts:?}");
    for f in ["1-abc.bin", "1-abc.tsv"] { assert!(inbox.join(f).is_file(), "{f} placed in inbox/"); }
    assert_eq!(fs::read(inbox.join("1-abc.bin")).unwrap().len(), 64 << 20, "the binary arrives whole");
    // the manifest is moved in LAST (#5197 review mutant: .tsv first): a rename stamps the file's
    // change time, so the manifest's is never older than the binary's
    use std::os::unix::fs::MetadataExt;
    let ct = |f: &str| { let m = fs::metadata(inbox.join(f)).unwrap(); (m.ctime(), m.ctime_nsec()) };
    assert!(ct("1-abc.tsv") >= ct("1-abc.bin"), "the manifest reached inbox/ before the binary: an installer woken then finds no binary");
    let names: Vec<String> = fs::read_dir(&inbox).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names.len(), 2, "inbox/ holds only the drop's whole files, no staging folder: {names:?}");
    assert!(seen.iter().all(|n| n.starts_with("1-abc.")), "nothing but the drop's own files ever showed in inbox/: {seen:?}");

    // #5197 review: the next drop, with this one answered (receipted). inbox/ must not change until the new
    // drop is whole, so the answered files are cleared only AFTER it is placed. Deterministic proof: a drop
    // that fails before it is placed (its binary cannot be read) leaves inbox/ exactly as it was; clearing
    // first (the original bug) would already have removed the answered files and woken the installer.
    fs::create_dir_all(root.join("receipts")).unwrap();
    fs::write(root.join("receipts/1-abc.installed"), "installed\n").unwrap();
    let names = |d: &Path| -> std::collections::BTreeSet<String> { fs::read_dir(d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect() };
    let before = names(&inbox);
    assert!(stage_release(root.to_str().unwrap(), "2-abc", t.join("no-such-binary").to_str().unwrap(), &r).is_err());
    assert_eq!(names(&inbox), before, "a drop that never reached inbox/ still changed it (cleared the answered drop first): an early wake");
    stage_release(root.to_str().unwrap(), "2-abc", big.to_str().unwrap(), &r).unwrap();
    let after = names(&inbox);
    assert!(after.iter().all(|n| n.starts_with("2-abc.")) && after.len() == 2, "the answered drop is cleared once the new one is placed: {after:?}");
    let _ = fs::remove_dir_all(&t);
}
