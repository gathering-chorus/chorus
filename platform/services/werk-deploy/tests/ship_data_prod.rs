// @test-type: integration — a fixture product account and the real product-installer binary, driven
// the way launchd runs it; launchd and the real account are never touched.
// @domain: builds
//! #5166 AC2 — a production deploy ships the product's data drop to its own inbox, so the test
//! bottles reach Library and AWS on the deploy (not by a hand load). `deploy_product_data` ships
//! only when the build made a drop (`target/release-data/data.trig`, see `product_data_drop`);
//! `ship_data` stages it and the installer loads it, as the account, into data-drops/.
//! NEGATIVE PROOF: with no drop present — the state a removed `ship_data` call would leave — nothing
//! reaches the prod inbox and the deploy ships none.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use werk_deploy::product_release::{deploy_product_data, DATA_DROPS};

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

/// A fixture product account whose installer loads any waiting drop (moves it to loaded/) and is
/// healthy at once — the Chorus side (deploy_product_data) is what this test exercises.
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

const DATA: &str = "<urn:wine-diary:domains:bottles> { <https://jeffbridwell.com/wine-diary#bottle-5166> a <https://jeffbridwell.com/wine-diary#Bottle> . }\n";

#[test]
fn a_present_data_drop_is_shipped_to_the_prod_inbox_and_loaded() {
    let t = tmp("ships");
    let root = account_loads(&t);
    // the seam: on a fixture root, check_account honours the runner as the product account
    std::env::set_var("CHORUS_PRODUCT_ACCOUNT", whoami());
    let drop = t.join("scale.trig");
    fs::write(&drop, DATA).unwrap();
    let root_s = root.to_string_lossy().into_owned();
    let drop_s = drop.to_string_lossy().into_owned();

    // ship_data stages the drop then waits for the installer's receipt; run the installer
    // concurrently (as launchd would, on the inbox changing) so the wait is answered.
    let (tt, rr) = (t.clone(), root.clone());
    let driver = std::thread::spawn(move || {
        for _ in 0..300 {
            if rr.join("receipts").read_dir().into_iter().flatten().flatten().next().is_some() {
                break;
            }
            let waiting = fs::read_dir(rr.join("inbox")).into_iter().flatten().flatten()
                .any(|e| e.file_name().to_string_lossy().ends_with(".tsv"));
            if waiting { run_installer(&tt, &rr); }
            std::thread::sleep(Duration::from_millis(50));
        }
    });

    let out = deploy_product_data(&root_s, "wine-diary", Some(&drop_s), 5166, Duration::from_secs(20));
    driver.join().unwrap();

    let (id, _receipt) = out.expect("deploy_product_data ran").expect("a drop was present, so it ships Some");
    // the drop reached the prod inbox and the account's installer loaded it
    assert!(root.join(DATA_DROPS).join(format!("loaded/{id}.trig")).exists(),
        "the drop was not shipped to the prod inbox and loaded: {:?}", fs::read_dir(root.join(DATA_DROPS)).into_iter().flatten().flatten().map(|e| e.file_name()).collect::<Vec<_>>());
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF: with no data drop present — the state a removed `ship_data` call leaves — the
/// deploy ships nothing and no drop reaches the prod inbox. (A build that emitted no drop, or the
/// wiring taken out, both show as Ok(None) and an empty inbox.)
#[test]
fn no_drop_present_ships_nothing_to_the_inbox() {
    let t = tmp("none");
    let root = account_loads(&t);
    let out = deploy_product_data(&root.to_string_lossy(), "wine-diary", None, 5166, Duration::from_secs(2))
        .expect("ok with no drop");
    assert!(out.is_none(), "it shipped a drop when the build made none");
    assert!(
        fs::read_dir(root.join("inbox")).into_iter().flatten().flatten()
            .all(|e| !e.file_name().to_string_lossy().ends_with(".data.trig")),
        "a data drop reached the inbox with no source",
    );
    let _ = fs::remove_dir_all(&t);
}
