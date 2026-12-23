// @test-type: integration — a fixture product account in a temp dir and the real product-installer
// binary, run the way launchd's WatchPaths runs it; launchd and the real account are never touched
// @domain: builds
// @card: #5155
//! #5155 AC1 (Jeff 12-22 16:50 "so im the permanent copy paste monkey for data loads?"; design with
//! Silas 16:53-16:57, 19:02) — the product's own installer takes a DATA drop: Chorus drops a file and a
//! manifest naming its sha256 into inbox/; the installer, as the product account, checks the digest,
//! moves the file into data-drops/ and restarts the API with its existing restart command; the diary
//! loads it at start. NEGATIVE PROOF: a file whose digest does not match, or a manifest naming no
//! digest, is refused, never reaches data-drops/, and nothing is restarted.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use werk_deploy::product_release::{data_drop_digest, data_tsv, release_tsv, stage_data, Release, DATA_DROPS};

fn tmp(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let p = std::env::temp_dir().join(format!("wd-5155-{tag}-{}-{n}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    p
}

fn exec(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// What the fixture diary does at its restart: load the waiting drops (moves them to loaded/, as
/// drops::load_at_start does), ignore them (an old diary), or not come back at all.
#[derive(Clone, Copy, PartialEq)]
enum Diary { Loads, Ignores, Sick }

/// the fixture account and the installer's restart (counted) and health
fn account(t: &Path, diary: Diary) -> PathBuf {
    let root = t.join("acct");
    for d in ["inbox", "receipts", "bin", "logs"] { fs::create_dir_all(root.join(d)).unwrap(); }
    let load = if diary == Diary::Loads {
        format!("mkdir -p '{0}/data-drops/loaded' && for f in '{0}'/data-drops/*.trig; do [ -f \"$f\" ] && mv \"$f\" '{0}/data-drops/loaded/'; done\n", root.display())
    } else { String::new() };
    exec(&t.join("restart"), &format!("#!/bin/sh\necho restart >> '{}/restarts'\n{load}exit 0\n", t.display()));
    exec(&t.join("health"), if diary == Diary::Sick { "#!/bin/sh\nexit 1\n" } else { "#!/bin/sh\nexit 0\n" });
    root
}

fn run_installer(t: &Path, root: &Path) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_product-installer"))
        .env("PRODUCT_ROOT", root).env("PRODUCT_RESTART", t.join("restart")).env("PRODUCT_HEALTH", t.join("health"))
        .env("PRODUCT_HEALTH_TIMEOUT_SECS", "1").output().unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}

fn restarts(t: &Path) -> usize {
    fs::read_to_string(t.join("restarts")).map(|s| s.lines().count()).unwrap_or(0)
}

/// the drops still waiting at the top of data-drops/ (files only; loaded/ and refused/ are folders)
fn waiting(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(root.join(DATA_DROPS)).into_iter().flatten().flatten()
        .filter(|e| e.path().is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

const DATA: &str = "<urn:wine-diary:domains:bottles> { <https://jeffbridwell.com/wine-diary#bottle-speed-0001> a <https://jeffbridwell.com/wine-diary#Bottle> . }\n";

#[test]
fn a_whole_drop_lands_in_data_drops_and_the_api_restarts() {
    let t = tmp("ok");
    let root = account(&t, Diary::Loads);
    fs::write(t.join("d.trig"), DATA).unwrap();
    let sha = stage_data(&root.to_string_lossy(), "1-data", &t.join("d.trig").to_string_lossy(), 5155).unwrap();
    let out = run_installer(&t, &root);
    let receipt = fs::read_to_string(root.join("receipts/1-data.installed")).unwrap_or_else(|_| panic!("no installed receipt: {out}"));
    assert!(receipt.contains(&format!("data\t{sha}")), "the receipt names the digest: {receipt}");
    assert!(waiting(&root).is_empty(), "nothing left waiting: {:?}", waiting(&root));
    assert_eq!(fs::read_to_string(root.join(DATA_DROPS).join("loaded/1-data.trig")).unwrap(), DATA, "the diary loaded the same bytes");
    assert!(!root.join("inbox/1-data.data.trig").exists(), "the file was moved out of the inbox");
    assert_eq!(restarts(&t), 1, "the API restarted once to load it");
    // a re-fire answers nothing twice
    run_installer(&t, &root);
    assert_eq!(restarts(&t), 1);
    let _ = fs::remove_dir_all(&t);
}

#[test]
fn negative_proof_a_drop_whose_digest_does_not_match_never_reaches_data_drops() {
    let t = tmp("bad");
    let root = account(&t, Diary::Loads);
    fs::write(t.join("d.trig"), DATA).unwrap();
    stage_data(&root.to_string_lossy(), "2-data", &t.join("d.trig").to_string_lossy(), 5155).unwrap();
    // the file changes after the manifest named its digest (a partial or tampered drop)
    fs::write(root.join("inbox/2-data.data.trig"), &DATA[..DATA.len() / 2]).unwrap();
    let out = run_installer(&t, &root);
    let why = fs::read_to_string(root.join("receipts/2-data.refused")).unwrap_or_else(|_| panic!("no refused receipt: {out}"));
    assert!(why.contains("digest mismatch"), "{why}");
    assert!(!root.join(DATA_DROPS).join("2-data.trig").exists() && waiting(&root).is_empty(), "a bad drop reached data-drops/: {:?}", waiting(&root));
    assert_eq!(restarts(&t), 0, "nothing restarts for a refused drop");
    let _ = fs::remove_dir_all(&t);
}

#[test]
fn negative_proof_a_manifest_naming_no_digest_is_refused() {
    let t = tmp("nosha");
    let root = account(&t, Diary::Loads);
    fs::write(root.join("inbox/3-data.data.trig"), DATA).unwrap();
    fs::write(root.join("inbox/3-data.tsv"), "kind\tdata\ncard\t5155\n").unwrap();
    run_installer(&t, &root);
    let why = fs::read_to_string(root.join("receipts/3-data.refused")).expect("refused");
    assert!(why.contains("names no sha256"), "{why}");
    assert!(waiting(&root).is_empty());
    let _ = fs::remove_dir_all(&t);
}

#[test]
fn negative_proof_an_api_that_does_not_come_back_is_refused_not_installed() {
    let t = tmp("sick");
    let root = account(&t, Diary::Sick);
    fs::write(t.join("d.trig"), DATA).unwrap();
    stage_data(&root.to_string_lossy(), "4-data", &t.join("d.trig").to_string_lossy(), 5155).unwrap();
    run_installer(&t, &root);
    assert!(!root.join("receipts/4-data.installed").exists(), "a sick API was answered installed");
    let why = fs::read_to_string(root.join("receipts/4-data.refused")).expect("refused");
    assert!(why.contains("did not come back healthy"), "{why}");
    // a refused drop never waits to load at the next start behind its refused receipt
    assert!(waiting(&root).is_empty(), "a refused drop is still waiting: {:?}", waiting(&root));
    assert!(root.join(DATA_DROPS).join("refused/4-data.trig").exists());
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF: an API that comes back healthy but never loaded the drop (an old diary) is
/// refused, not installed: healthy is not loaded.
#[test]
fn negative_proof_healthy_but_not_loaded_is_refused_not_installed() {
    let t = tmp("old");
    let root = account(&t, Diary::Ignores);
    fs::write(t.join("d.trig"), DATA).unwrap();
    stage_data(&root.to_string_lossy(), "5-data", &t.join("d.trig").to_string_lossy(), 5155).unwrap();
    run_installer(&t, &root);
    assert!(!root.join("receipts/5-data.installed").exists(), "healthy was answered as loaded");
    let why = fs::read_to_string(root.join("receipts/5-data.refused")).expect("refused");
    assert!(why.contains("did not load the drop"), "{why}");
    assert!(waiting(&root).is_empty() && root.join(DATA_DROPS).join("refused/5-data.trig").exists());
    let _ = fs::remove_dir_all(&t);
}

#[test]
fn a_release_manifest_is_never_read_as_a_data_drop() {
    let rel = Release { binary: "wine-diary-api".into(), cdhash: "abc".into(), commit: "0123456789ab".into(), card: 1, page: None };
    assert_eq!(data_drop_digest(&release_tsv(&rel)), None);
    assert_eq!(data_drop_digest(&data_tsv(&"a".repeat(64), 5155)).as_deref(), Some("a".repeat(64).as_str()));
}
