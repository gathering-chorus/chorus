// @test-type: integration — a fixture product account and the real product-installer binary, driven
// the way launchd runs it; launchd and the real account are never touched.
// @domain: builds
//! #5166 AC2 — a production deploy ships the product's data drop to its own inbox, so the test
//! bottles reach Library and AWS on the deploy (not by a hand load). The deploy calls
//! `ship_product_data`, which DISCOVERS the drop at the build location (`product_data_drop`,
//! `target/release-data/data.trig`) and ships it — the run-2 review caught the old test hand-passing
//! a path, so `product_data_drop` (the real discovery) was never exercised. This drives the real
//! seam with a multi-row drop staged at the build location and counts the rows in the prod inbox.
//! NEGATIVE PROOF: with no `data.trig` at the build location — the state when the build made no drop,
//! or when the ship step is removed from the deploy — nothing reaches the prod inbox and the deploy
//! ships none.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use werk_deploy::product_release::{product_data_drop, ship_product_data, DATA_DROPS};

/// The two tests set CHORUS_PRODUCT_ACCOUNT / PRODUCT_DATA_TIMEOUT_SECS (process-global) — serialize
/// them so the negative test never sees the positive test's account seam, and vice versa (run-2
/// review item 8: a parallel-test `set_var` race).
static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn tmp(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let p = std::env::temp_dir().join(format!("wd-5166-{tag}-{}-{n}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    p
}

fn exec(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

/// This test runner's account name — the seam honours it on a fixture root, so `check_account`
/// passes (the fixture's bin/ is owned by the runner), exactly as the #5155 installer tests' seam.
fn whoami() -> String {
    let o = Command::new("/usr/bin/id").args(["-un"]).output().unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// A werk whose build produced a data drop of `rows` bottles at `target/release-data/data.trig` —
/// the location `product_data_drop` discovers. `rows == 0` means the build made no drop (no file).
fn werk_with_drop(t: &Path, rows: usize) -> String {
    let w = t.join("werk");
    if rows > 0 {
        let dir = w.join("target/release-data");
        fs::create_dir_all(&dir).unwrap();
        let mut trig = String::from("<urn:wine-diary:domains:bottles> {\n");
        for i in 0..rows {
            trig.push_str(&format!("  <https://jeffbridwell.com/wine-diary#bottle-5166-{i}> a <https://jeffbridwell.com/wine-diary#Bottle> .\n"));
        }
        trig.push_str("}\n");
        fs::write(dir.join("data.trig"), trig).unwrap();
    } else {
        fs::create_dir_all(w.join("target")).unwrap();
    }
    w.to_string_lossy().into_owned()
}

/// A fixture product account whose installer loads any waiting drop (moves it to loaded/) and is
/// healthy at once — the Chorus side (ship_product_data) is what this test exercises.
fn account_loads(t: &Path) -> PathBuf {
    let root = t.join("acct");
    for d in ["inbox", "receipts", "bin", "logs"] {
        fs::create_dir_all(root.join(d)).unwrap();
    }
    let dd = format!("{}/data-drops", root.display());
    exec(&t.join("restart"), &format!("#!/bin/sh\nmkdir -p '{dd}/loaded'\nfor f in '{dd}'/*.trig; do [ -f \"$f\" ] && mv \"$f\" '{dd}/loaded/'; done\nexit 0\n"));
    exec(&t.join("health"), "#!/bin/sh\nexit 0\n");
    root
}

fn run_installer(t: &Path, root: &Path) {
    Command::new(env!("CARGO_BIN_EXE_product-installer"))
        .env("PRODUCT_ROOT", root)
        .env("PRODUCT_RESTART", t.join("restart"))
        .env("PRODUCT_HEALTH", t.join("health"))
        .env("PRODUCT_HEALTH_TIMEOUT_SECS", "4")
        .env("PRODUCT_DATA_TIMEOUT_SECS", "10")
        .output()
        .unwrap();
}

const ROWS: usize = 5;

#[test]
fn a_built_data_drop_is_shipped_to_the_prod_inbox_with_all_its_rows() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = tmp("ships");
    let root = account_loads(&t);
    let werk = werk_with_drop(&t, ROWS);
    // the real discovery path runs: product_data_drop finds the build's data.trig
    assert_eq!(product_data_drop(&werk).as_deref(), Some(format!("{werk}/target/release-data/data.trig").as_str()),
        "product_data_drop did not find the build's drop");
    // the seam: on a fixture root, check_account honours the runner as the product account
    std::env::set_var("CHORUS_PRODUCT_ACCOUNT", whoami());
    std::env::set_var("PRODUCT_DATA_TIMEOUT_SECS", "20");
    let rr = root.clone();

    // ship_product_data stages the drop then waits for the installer's receipt; run the installer
    // concurrently (as launchd would, on the inbox changing) so the wait is answered.
    let (tt, rc) = (t.clone(), root.clone());
    let driver = std::thread::spawn(move || {
        for _ in 0..300 {
            if rc.join("receipts").read_dir().into_iter().flatten().flatten().next().is_some() {
                break;
            }
            let waiting = fs::read_dir(rc.join("inbox")).into_iter().flatten().flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with(".tsv"));
            if waiting { run_installer(&tt, &rc); }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    });

    let out = ship_product_data(&werk, &rr.to_string_lossy(), "wine-diary", 5166);
    driver.join().unwrap();

    let (id, _receipt) = out.expect("ship_product_data ran").expect("a drop was built, so it ships Some");
    // the drop reached the prod inbox and the account's installer loaded it
    let loaded = root.join(DATA_DROPS).join(format!("loaded/{id}.trig"));
    assert!(loaded.exists(),
        "the drop was not shipped to the prod inbox and loaded: {:?}", fs::read_dir(root.join(DATA_DROPS)).into_iter().flatten().flatten().map(|e| e.file_name()).collect::<Vec<_>>());
    // the real-path row count: every bottle the build put in the drop reached the prod inbox, whole
    let rows = fs::read_to_string(&loaded).unwrap().matches("#bottle-5166-").count();
    assert_eq!(rows, ROWS, "the prod inbox holds {rows} bottle rows, not the {ROWS} the build shipped");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF: with no data drop at the build location — the state a removed ship step, or a
/// build that emitted no drop, leaves — `product_data_drop` finds nothing, the deploy ships none,
/// and no data drop reaches the prod inbox.
#[test]
fn no_built_drop_ships_nothing_to_the_inbox() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = tmp("none");
    let root = account_loads(&t);
    let werk = werk_with_drop(&t, 0); // the build made no drop
    assert_eq!(product_data_drop(&werk), None, "there must be no drop to discover");
    let out = ship_product_data(&werk, &root.to_string_lossy(), "wine-diary", 5166)
        .expect("ok with no drop");
    assert!(out.is_none(), "it shipped a drop when the build made none");
    assert!(
        fs::read_dir(root.join("inbox")).into_iter().flatten().flatten()
            .all(|e| !e.file_name().to_string_lossy().ends_with(".data.trig")),
        "a data drop reached the inbox with no source",
    );
    let _ = fs::remove_dir_all(&t);
}
