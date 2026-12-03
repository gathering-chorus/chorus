// @domain: builds
//! #5058 AC4 — two werks building at once into the account's one shared folder: the
//! build and the copy of its binaries into the werk run under one lock, so both builds
//! succeed and neither werk takes the other's binary; the wait is measured and returned.
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use werk_build::with_build_lock;

fn tmp() -> String {
    let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("wb-5058-lock-{n}"));
    std::fs::create_dir_all(&d).unwrap();
    d.display().to_string()
}

#[test]
fn two_builds_at_once_both_run_one_after_the_other_and_the_wait_is_measured() {
    let shared = tmp();
    let s2 = shared.clone();
    let first = std::thread::spawn(move || with_build_lock(&s2, || { std::thread::sleep(Duration::from_millis(400)); Ok::<_, String>("a") }));
    std::thread::sleep(Duration::from_millis(50));
    let t = Instant::now();
    let (b, waited) = with_build_lock(&shared, || Ok::<_, String>("b")).unwrap();
    let (a, _) = first.join().unwrap().unwrap();
    assert_eq!((a, b), ("a", "b"), "both builds succeed");
    assert!(waited >= 0.25, "the second waited for the first: {waited}s");
    assert!(t.elapsed().as_secs_f64() >= waited);
}

#[test]
fn negative_proof_two_different_folders_do_not_wait_on_each_other() {
    // the lock is the shared folder's: a build into another folder is not held up, so a
    // wait seen above is this lock, not the machine
    let (one, other) = (tmp(), tmp());
    let h = std::thread::spawn(move || with_build_lock(&one, || { std::thread::sleep(Duration::from_millis(400)); Ok::<_, String>(()) }));
    std::thread::sleep(Duration::from_millis(50));
    let (_, waited) = with_build_lock(&other, || Ok::<_, String>(())).unwrap();
    h.join().unwrap().unwrap();
    assert!(waited < 0.25, "{waited}s");
}

#[test]
fn a_failed_build_releases_the_lock() {
    let shared = tmp();
    assert!(with_build_lock(&shared, || Err::<(), _>("cargo failed".to_string())).is_err());
    let (_, waited) = with_build_lock(&shared, || Ok::<_, String>(())).unwrap();
    assert!(waited < 0.25, "{waited}s");
}
