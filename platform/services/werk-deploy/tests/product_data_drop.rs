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

/// What the fixture diary does at its restart, the way drops::load_at_start answers each drop:
/// load it (moved to loaded/), load it slowly (after the health wait has run out), refuse it
/// (moved to refused/ with a .why), lose it (gone, no outcome), ignore it (an old diary, serving),
/// or never come back at all.
#[derive(Clone, Copy, PartialEq)]
enum Diary { Loads, Slow, Refuses, Loses, Ignores, Sick }

/// the fixture account and the installer's restart (counted) and health
fn account(t: &Path, diary: Diary) -> PathBuf {
    let root = t.join("acct");
    for d in ["inbox", "receipts", "bin", "logs"] { fs::create_dir_all(root.join(d)).unwrap(); }
    let dd = format!("{}/data-drops", root.display());
    let each = |act: &str| format!("for f in '{dd}'/*.trig; do [ -f \"$f\" ] && {act}; done\n");
    let act = match diary {
        Diary::Loads => format!("mkdir -p '{dd}/loaded'\n{}", each(&format!("mv \"$f\" '{dd}/loaded/'"))),
        // loads after the first health wait has run out, and serves half a second after it loaded
        Diary::Slow => format!("( sleep 4; mkdir -p '{dd}/loaded'; {}; sleep 0.5; touch '{}/serving' ) >/dev/null 2>&1 &\n", each(&format!("mv \"$f\" '{dd}/loaded/'")).replace('\n', " "), t.display()),
        Diary::Refuses => format!("mkdir -p '{dd}/refused'\n{}", each(&format!("echo 'broken TriG at line 1' > \"$f.why\" && mv \"$f\" \"$f.why\" '{dd}/refused/'"))),
        Diary::Loses => each("rm \"$f\""),
        Diary::Ignores | Diary::Sick => String::new(),
    };
    exec(&t.join("restart"), &format!("#!/bin/sh\necho restart >> '{}/restarts'\n{act}exit 0\n", t.display()));
    let health = match diary {
        Diary::Sick => "#!/bin/sh\nexit 1\n".to_string(),
        // a slow diary serves only after it has loaded (the loader runs before the API serves)
        Diary::Slow => format!("#!/bin/sh\n[ -f '{}/serving' ]\n", t.display()),
        _ => "#!/bin/sh\nexit 0\n".to_string(),
    };
    exec(&t.join("health"), &health);
    root
}

fn run_installer(t: &Path, root: &Path) -> String { run_installer_with(t, root, "1", "4") }

/// the installer with its health wait and its wait for the diary's answer, in seconds
fn run_installer_with(t: &Path, root: &Path, health_secs: &str, data_secs: &str) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_product-installer"))
        .env("PRODUCT_ROOT", root).env("PRODUCT_RESTART", t.join("restart")).env("PRODUCT_HEALTH", t.join("health"))
        .env("PRODUCT_HEALTH_TIMEOUT_SECS", health_secs).env("PRODUCT_DATA_TIMEOUT_SECS", data_secs).output().unwrap();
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

/// NEGATIVE PROOF: an API that never comes back gives no answer, so the installer writes no
/// receipt at all (neither installed nor refused): Chorus is never told something untrue.
#[test]
fn negative_proof_an_api_that_does_not_come_back_gets_no_receipt() {
    let t = tmp("sick");
    let root = account(&t, Diary::Sick);
    fs::write(t.join("d.trig"), DATA).unwrap();
    stage_data(&root.to_string_lossy(), "4-data", &t.join("d.trig").to_string_lossy(), 5155).unwrap();
    let out = run_installer(&t, &root);
    assert!(!root.join("receipts/4-data.installed").exists() && !root.join("receipts/4-data.refused").exists(), "an unanswered drop got a receipt: {out}");
    assert!(out.contains("has not answered"), "{out}");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF: a diary that loads after the health wait has run out, and serves only after
/// it has loaded, is still answered installed AND healthy (Silas 03:56, release:776: one look at the
/// instant of the load said not healthy), and the drop is never moved to refused/ under the loader.
/// The answer wait (30 s) is far beyond the load (4 s), so the proof does not hang on the clock.
#[test]
fn negative_proof_a_load_slower_than_the_health_wait_is_installed_not_refused() {
    let t = tmp("slow");
    let root = account(&t, Diary::Slow);
    fs::write(t.join("d.trig"), DATA).unwrap();
    let sha = stage_data(&root.to_string_lossy(), "6-data", &t.join("d.trig").to_string_lossy(), 5155).unwrap();
    let out = run_installer_with(&t, &root, "2", "30");
    let receipt = fs::read_to_string(root.join("receipts/6-data.installed")).unwrap_or_else(|_| panic!("not installed: {out}"));
    assert!(receipt.contains(&format!("data\t{sha}")) && receipt.contains("api\thealthy"), "{receipt}");
    assert!(!root.join(DATA_DROPS).join("refused/6-data.trig").exists(), "moved to refused/ under the loader");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF (Silas 03:57, option b; release:796): asked again about a drop it already
/// placed and the diary has not answered, the installer neither restarts nor waits, so releases
/// queued behind it are not held up, and the drop stays waiting in data-drops/, never refused.
#[test]
fn negative_proof_a_re_ask_neither_restarts_nor_waits() {
    let t = tmp("reask");
    let root = account(&t, Diary::Sick);
    fs::write(t.join("d.trig"), DATA).unwrap();
    stage_data(&root.to_string_lossy(), "9-data", &t.join("d.trig").to_string_lossy(), 5155).unwrap();
    run_installer(&t, &root);
    assert_eq!(restarts(&t), 1, "the first ask restarts once");
    let began = std::time::Instant::now();
    let out = run_installer(&t, &root);
    // a run that waited would take the health wait plus the answer wait, 5 s here
    assert!(began.elapsed() < std::time::Duration::from_secs(3), "the re-ask waited {:?}: {out}", began.elapsed());
    assert_eq!(restarts(&t), 1, "the re-ask restarted the API");
    assert!(out.contains("has not answered"), "{out}");
    assert_eq!(waiting(&root), vec!["9-data.trig".to_string()], "the drop left data-drops/");
    assert!(!root.join("receipts/9-data.refused").exists() && !root.join("receipts/9-data.installed").exists());
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF: the diary's own refusal is the answer, with its reason.
#[test]
fn negative_proof_a_drop_the_diary_refuses_is_answered_refused_with_its_reason() {
    let t = tmp("refuses");
    let root = account(&t, Diary::Refuses);
    fs::write(t.join("d.trig"), DATA).unwrap();
    stage_data(&root.to_string_lossy(), "7-data", &t.join("d.trig").to_string_lossy(), 5155).unwrap();
    run_installer(&t, &root);
    assert!(!root.join("receipts/7-data.installed").exists());
    let why = fs::read_to_string(root.join("receipts/7-data.refused")).expect("refused");
    assert!(why.contains("diary refused") && why.contains("broken TriG"), "{why}");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF: a drop that leaves data-drops/ without going to loaded/ is not answered
/// installed: gone is not loaded.
#[test]
fn negative_proof_a_drop_that_vanishes_is_not_installed() {
    let t = tmp("loses");
    let root = account(&t, Diary::Loses);
    fs::write(t.join("d.trig"), DATA).unwrap();
    stage_data(&root.to_string_lossy(), "8-data", &t.join("d.trig").to_string_lossy(), 5155).unwrap();
    run_installer(&t, &root);
    assert!(!root.join("receipts/8-data.installed").exists(), "a vanished drop was answered installed");
    let why = fs::read_to_string(root.join("receipts/8-data.refused")).expect("refused");
    assert!(why.contains("not loaded"), "{why}");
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
