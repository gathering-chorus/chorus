// @test-type: unit — the data-drop loader template itself, on temp folders with a file-backed store
// stub; no real engine, no services (the real-engine half runs as drops.rs's own tests in every
// generated crate, and in directing/products/pulse/api).
// @domain: domains
//! #5166 AC1 — the loader never leaves the real diary empty or deletes its only copy. Two ways it
//! could, both verified on #5165 run 3 and fixed in the template here (designing/services/athena-gen/
//! templates/drops.rs, generated into api/src/drops.rs):
//!   (a) a swap that fails and then a put-back that fails must STOP the API (must_stop), not serve an
//!       empty store — and the previous store (`.prev`) is left intact.
//!   (b) a drop that arrives while the live store is empty must never delete `.prev` (the only copy).
//! The template depends only on std and `crate::store::Embedded`; this test provides a small
//! file-backed stub of that one type, so the real swap/put-back logic runs without an engine.

use std::fs;
use std::path::{Path, PathBuf};

/// The one store type the loader template uses, stubbed over a file: `open` is a directory, a store
/// with data has a `data` file in it, a drop appends to it, and a broken (unbalanced-brace) drop is
/// refused as the real TriG parser would. Enough to exercise the template's swap and put-back logic.
mod store {
    use std::fs;
    use std::path::Path;
    pub struct Embedded {
        path: String,
    }
    impl Embedded {
        /// A read-WRITE open: creates the store directory and, like oxigraph's create_if_missing,
        /// writes a `CURRENT` marker when the directory has none — so opening a damaged store (its
        /// CURRENT gone) read-write would silently re-make an empty store. The loader must NOT probe
        /// with this; it is used only to build the side copy the drops load into. The `unreadable`
        /// marker still makes even this open fail (#5166 run-4).
        pub fn open(path: &str) -> Result<Embedded, String> {
            if Path::new(path).join("unreadable").exists() {
                return Err(format!("open {path}: the store is unreadable"));
            }
            fs::create_dir_all(path).map_err(|e| format!("open {path}: {e}"))?;
            let current = Path::new(path).join("CURRENT");
            if !current.exists() { fs::write(&current, "1").map_err(|e| format!("open {path}: {e}"))?; }
            Ok(Embedded { path: path.to_string() })
        }
        /// A read-ONLY open: opens an existing store, creating and repairing NOTHING. It errors when
        /// the directory is not an openable store — no `CURRENT` (damaged), or the `unreadable`
        /// marker. The loader's `store_state` probe uses this, so a damaged store reads Unreadable,
        /// never Empty, and the probe never rewrites it (#5166 run-5, proven against oxigraph 0.5.11).
        pub fn open_read_only(path: &str) -> Result<Embedded, String> {
            if Path::new(path).join("unreadable").exists() {
                return Err(format!("open {path} (read-only): the store is unreadable"));
            }
            if !Path::new(path).join("CURRENT").exists() {
                return Err(format!("open {path} (read-only): no store here, nothing created"));
            }
            Ok(Embedded { path: path.to_string() })
        }
        pub fn load_trig(&self, bytes: &[u8]) -> Result<(), String> {
            let s = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
            if s.matches('{').count() != s.matches('}').count() {
                return Err("unbalanced TriG".to_string());
            }
            let data = Path::new(&self.path).join("data");
            let mut cur = fs::read_to_string(&data).unwrap_or_default();
            cur.push_str(s);
            fs::write(&data, cur).map_err(|e| e.to_string())
        }
        pub fn quads(&self) -> Result<Vec<String>, String> {
            // a store holding a `quads-fail` marker OPENS but fails on read — the stub's stand-in for
            // a store whose on-disk index is corrupt (oxigraph's iterator errors mid-read), the
            // distinct case from `unreadable` (which fails to open at all): #5166 run-4 review.
            if Path::new(&self.path).join("quads-fail").exists() {
                return Err("quads: the store opened but its contents cannot be read".to_string());
            }
            let data = Path::new(&self.path).join("data");
            Ok(fs::read_to_string(&data).unwrap_or_default().lines().filter(|l| !l.trim().is_empty()).map(str::to_string).collect())
        }
    }
}

// the loader template, as it is generated into every product's api/src/drops.rs. Its own
// `#[cfg(test)] mod tests` run here too, against the stub above (extra coverage of the shared logic).
#[path = "../templates/drops.rs"]
mod drops;
use drops::{load_at_start, must_stop, restore_if_interrupted};

const OLD: &str = "<urn:g> { <urn:x:old> <urn:x:p> \"kept\" . }\n";
const NEW: &str = "<urn:g> { <urn:x:new> <urn:x:p> \"dropped\" . }\n";

fn tmp(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let p = std::env::temp_dir().join(format!("drops-template-{tag}-{}-{n}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    p
}

fn store_with_old(path: &str) {
    store::Embedded::open(path).unwrap().load_trig(OLD.as_bytes()).unwrap();
}

/// The file names in a store directory, sorted — to prove a read-only probe writes nothing into it.
fn dir_files(dir: &str) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir).into_iter().flatten().flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

/// NEGATIVE PROOF (a): a swap that leaves the live store missing and then a put-back that fails must
/// STOP the API (the old code pushed only a warn and started on an empty store), and `.prev` — the
/// only copy — is left intact. Modelled as the interrupted-swap state (live gone, only `.prev`) with
/// the parent folder refusing the rename back.
#[test]
fn a_failed_put_back_stops_the_api_and_keeps_the_previous_store() {
    use std::os::unix::fs::PermissionsExt;
    let t = tmp("putback");
    let s = t.join("store").to_string_lossy().into_owned();
    store_with_old(&s);
    let prev = format!("{s}.prev");
    fs::rename(&s, &prev).unwrap();
    let d = t.join("data-drops");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("1-data.trig"), NEW).unwrap();
    // the parent folder refuses the rename back, so the put-back fails
    fs::set_permissions(&t, fs::Permissions::from_mode(0o555)).unwrap();
    let out = load_at_start("embedded", &s, &d);
    fs::set_permissions(&t, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(must_stop(&out), "the API would open an empty store instead of stopping: {out:?}");
    assert!(out.iter().any(|(l, m)| *l == "error" && m.contains("does not start")), "{out:?}");
    assert!(Path::new(&prev).exists() && !Path::new(&s).exists(), "the only copy (.prev) was moved or a live store was built");
    // the check tells the two states apart: once the put-back can work, the API is not stopped
    let out = load_at_start("embedded", &s, &d);
    assert!(!must_stop(&out), "a store that was put back still stops the API: {out:?}");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF (b): a data drop that arrives while the live store is empty but `.prev` holds data
/// (a CLI build or a bad swap left it so) must NEVER delete `.prev` — the only real copy. The old
/// code deleted `.prev` at the top of the swap and lost the diary; the recovery puts `.prev` back
/// over the empty live BEFORE the side copy is built, so the drop then loads onto the restored store
/// the SAME start — the real rows survive and the drop is consumed, not left waiting.
#[test]
fn a_drop_never_deletes_prev_while_the_live_store_is_empty() {
    let t = tmp("emptylive");
    let s = t.join("store").to_string_lossy().into_owned();
    let prev = format!("{s}.prev");
    store_with_old(&prev); // .prev holds the real data
    store::Embedded::open(&s).unwrap(); // the live store exists but is empty
    let d = t.join("data-drops");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("1-data.trig"), NEW).unwrap();
    let out = load_at_start("embedded", &s, &d);
    assert!(!must_stop(&out), "the API must come up on the restored store, not crash: {out:?}");
    assert!(out.iter().any(|(l, m)| *l == "warn" && m.contains("put back")), "{out:?}");
    // the real data is preserved — restored into the live store, never deleted. Removing the recovery
    // would `remove_dir_all(.prev)` and swap the drop-only side copy in, losing "kept" entirely.
    let q = store::Embedded::open(&s).unwrap().quads().unwrap();
    assert!(q.iter().any(|r| r.contains("kept")), "the previous store's rows were lost instead of restored: {q:?}");
    // and the drop loads onto the restored store the same start (not left waiting, which the
    // installer would read as a refusal on a healthy API)
    assert!(q.iter().any(|r| r.contains("dropped")), "the drop did not load onto the restored store: {q:?}");
    assert!(d.join("loaded/1-data.trig").exists() && !d.join("1-data.trig").exists(), "the drop was left waiting instead of loaded");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF (c, #5166 run-2 review): an empty live with NO data in `.prev` (an empty `.prev`
/// a prior swap left behind) is not data to protect — the guard must NOT fire, the drop loads
/// normally and the API is never stopped. Guards the crash-loop the run-2 review flagged: a guard
/// keyed only on `.prev` existing would `exit(2)` forever on this benign, reachable state, because
/// `.prev` exists after every successful swap.
#[test]
fn an_empty_live_with_no_data_in_prev_loads_normally_and_never_stops() {
    let t = tmp("bothempty");
    let s = t.join("store").to_string_lossy().into_owned();
    let prev = format!("{s}.prev");
    store::Embedded::open(&s).unwrap();    // live exists, empty
    store::Embedded::open(&prev).unwrap(); // .prev exists but empty — no data to protect
    let d = t.join("data-drops");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("1-data.trig"), NEW).unwrap();
    let out = load_at_start("embedded", &s, &d);
    assert!(!must_stop(&out), "a benign empty-over-empty state must not stop the API: {out:?}");
    assert!(store::Embedded::open(&s).unwrap().quads().unwrap().iter().any(|q| q.contains("dropped")), "the drop did not load onto the empty store: {out:?}");
    assert!(d.join("loaded/1-data.trig").exists(), "the drop was not consumed");
    let _ = fs::remove_dir_all(&t);
}

/// #5166 AC1 sub-claim — the load/dump CLI path runs the SAME put-back before it opens the store
/// (main.rs calls `restore_if_interrupted`). Run-2 review: `drops_template` never invoked it, so the
/// CLI safety fix was unverified. Without it a `load`/`dump` after an interrupted swap opens an empty
/// store ahead of the recovery, and a later data drop then deletes `.prev` — the #5165 bug.
#[test]
fn the_cli_path_puts_the_previous_store_back_before_opening_it() {
    let t = tmp("cli");
    let s = t.join("store").to_string_lossy().into_owned();
    let prev = format!("{s}.prev");
    store_with_old(&prev);                     // only .prev survived an interrupted swap
    assert!(!Path::new(&s).exists(), "precondition: the live store is missing");
    let out = restore_if_interrupted("embedded", &s);
    assert!(!must_stop(&out), "the recovery must not stop a put-back that can work: {out:?}");
    assert!(out.iter().any(|(l, m)| *l == "warn" && m.contains("put back")), "{out:?}");
    assert!(store::Embedded::open(&s).unwrap().quads().unwrap().iter().any(|q| q.contains("kept")), "the CLI path opened an empty store instead of restoring .prev");
    // NEGATIVE PROOF: a non-embedded store has no such recovery and reports nothing to act on
    assert!(restore_if_interrupted("fuseki", &s).is_empty(), "a remote store must not be touched");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF (#5166 run-4 review, drops.rs:72): a live store that is PRESENT but cannot be READ
/// is never treated as empty and never deleted — not even when `.prev` holds data. The run-3 code
/// folded an unopenable store into "empty"; `ensure_live_present` then removed the live store and
/// renamed `.prev` over it, destroying the only copy with no error. Here the live store will not open
/// (its `unreadable` marker), so the loader must leave both it and `.prev` exactly where they are.
#[test]
fn an_unreadable_live_store_is_never_deleted_or_replaced() {
    let t = tmp("unreadable-live");
    let s = t.join("store").to_string_lossy().into_owned();
    let prev = format!("{s}.prev");
    store_with_old(&prev);                                             // .prev holds the real data
    fs::create_dir_all(&s).unwrap();
    fs::write(Path::new(&s).join("unreadable"), "corrupt").unwrap();   // live present but will not open
    let d = t.join("data-drops");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("1-data.trig"), NEW).unwrap();
    let out = load_at_start("embedded", &s, &d);
    // an unopenable live store STOPS the API (never served, never swapped), so the swap that would
    // delete `.prev` is never reached. Asserting must_stop pins the stop-on-unreadable-live guard
    // directly: the mutant `Unreadable => Vec::new()` (no stop) fails here, not only by a coincidental
    // ENOTEMPTY on the later swap over a non-empty `.prev`.
    assert!(must_stop(&out), "an unopenable live store must stop the API: {out:?}");
    assert!(out.iter().any(|(l, m)| *l == "error" && m.contains("cannot be read")), "{out:?}");
    // live is untouched — still present, still the unreadable store — and `.prev` was not consumed
    assert!(Path::new(&s).join("unreadable").exists(), "the unreadable live store was deleted or replaced: {out:?}");
    assert!(Path::new(&prev).exists(), ".prev was consumed over an unreadable live store: {out:?}");
    assert!(d.join("1-data.trig").exists(), "a drop was consumed behind a stopped API: {out:?}");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF (#5166 run-4 review, drops.rs:76): when the live store reads EMPTY and `.prev` is
/// PRESENT but cannot be READ, the loader cannot confirm the empty store is safe to serve, so it must
/// STOP — never serve empty, never discard the only copy. The run-3 code treated an unreadable `.prev`
/// as empty and started on the empty live store, the #5165 loss.
#[test]
fn an_unreadable_prev_over_an_empty_live_stops_and_keeps_the_copy() {
    let t = tmp("unreadable-prev");
    let s = t.join("store").to_string_lossy().into_owned();
    let prev = format!("{s}.prev");
    store::Embedded::open(&s).unwrap();                               // live present, empty
    fs::create_dir_all(&prev).unwrap();
    fs::write(Path::new(&prev).join("unreadable"), "corrupt").unwrap(); // .prev present but will not open
    let d = t.join("data-drops");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("1-data.trig"), NEW).unwrap();
    let out = load_at_start("embedded", &s, &d);
    assert!(must_stop(&out), "an unreadable .prev over an empty live must stop the API: {out:?}");
    assert!(out.iter().any(|(l, m)| *l == "error" && m.contains("cannot be read")), "{out:?}");
    assert!(Path::new(&prev).join("unreadable").exists(), ".prev was consumed or altered: {out:?}");
    assert!(d.join("1-data.trig").exists(), "a drop loaded behind a stopped API: {out:?}");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF (#5166 run-5, Wren ruling 09:19, proven against oxigraph 0.5.11): the loader probes
/// a store's state READ-ONLY, so the probe creates and repairs NOTHING. A damaged store — present,
/// its data files on disk, but its CURRENT gone — must read Unreadable and STOP on repeated starts,
/// and the probe must never write a fresh store into it. A read-WRITE probe (the bug) would re-create
/// CURRENT on the first start, let the engine delete the old data, and serve an empty store on the
/// second — the measured data loss. The guard must hold on the SECOND start too.
#[test]
fn a_damaged_store_whose_current_is_gone_stays_unreadable_and_is_never_rewritten() {
    let t = tmp("current-gone");
    let s = t.join("store").to_string_lossy().into_owned();
    let prev = format!("{s}.prev");
    store_with_old(&prev);                                     // .prev holds the real data
    store_with_old(&s);                                        // live is a valid store with data...
    fs::remove_file(Path::new(&s).join("CURRENT")).unwrap();   // ...then its CURRENT is lost (damaged)
    let before = dir_files(&s);                                // the store's files before any probe
    let d = t.join("data-drops");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("1-data.trig"), NEW).unwrap();
    for start in 1..=2 {
        let out = load_at_start("embedded", &s, &d);
        assert!(must_stop(&out), "start {start}: a damaged store must stop, not be rewritten: {out:?}");
        assert!(out.iter().any(|(l, m)| *l == "error" && m.contains("cannot be read")), "start {start}: {out:?}");
        // the probe created nothing: CURRENT is not written back and the store's files are unchanged —
        // a read-write probe would have re-created CURRENT here (the data-loss path)
        assert!(!Path::new(&s).join("CURRENT").exists(), "start {start}: the probe re-created CURRENT (a read-write open)");
        assert_eq!(dir_files(&s), before, "start {start}: the probe changed the damaged store's files");
        assert!(Path::new(&prev).exists(), "start {start}: .prev was deleted");
        assert!(d.join("1-data.trig").exists(), "start {start}: a drop loaded behind a stopped API");
    }
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF (#5166 run-4, Wren ruling 08:22): a live store that OPENS but then FAILS ON READ
/// (its contents are corrupt — `quads()` errors mid-read, not a missing directory) is Unreadable.
/// `load_at_start` must NOT copy it, load the drop onto the copy and swap it in, because the swap's
/// pre-step deletes the good `.prev` — the only readable copy of the diary. It must STOP first,
/// leaving live and `.prev` exactly as they are. This is the path `unreadable` (fails to open) did
/// not cover: there `open(side)` also failed, so the swap was never reached; here it is.
#[test]
fn a_live_store_that_opens_but_fails_to_read_stops_and_never_deletes_prev() {
    let t = tmp("quads-fail");
    let s = t.join("store").to_string_lossy().into_owned();
    let prev = format!("{s}.prev");
    store_with_old(&prev);                                             // .prev holds the real data
    store::Embedded::open(&s).unwrap();                               // live opens...
    fs::write(Path::new(&s).join("quads-fail"), "corrupt").unwrap();  // ...but its contents will not read
    let d = t.join("data-drops");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("1-data.trig"), NEW).unwrap();
    let out = load_at_start("embedded", &s, &d);
    assert!(must_stop(&out), "a live store that opens but cannot be read must stop, not swap: {out:?}");
    assert!(out.iter().any(|(l, m)| *l == "error" && m.contains("cannot be read")), "{out:?}");
    // the good `.prev` is intact — the swap that would delete it is never reached
    assert!(Path::new(&prev).exists(), ".prev was deleted over a live store that cannot be read: {out:?}");
    assert!(store::Embedded::open(&prev).unwrap().quads().unwrap().iter().any(|r| r.contains("kept")), ".prev lost its data: {out:?}");
    // the drop stayed waiting, not consumed behind a stopped API
    assert!(d.join("1-data.trig").exists(), "a drop was consumed behind a stopped API: {out:?}");
    let _ = fs::remove_dir_all(&t);
}

/// #5191 AC1 — a drop's `# drop-file` lines are checked before any row loads and kept once the store
/// is swapped in. NEGATIVE PROOF: a line the product's check refuses (here: bytes that do not match
/// the sha it names) refuses the WHOLE drop — no file kept, the store exactly as it was.
#[test]
fn a_drop_stores_the_files_it_carries_and_a_bad_file_refuses_the_drop() {
    use std::cell::RefCell;
    // a stand-in for the product's check (bytes::check_drop_file): the sha must be the bytes' hex
    // a stand-in for the product's check (bytes::check_drop_file, tested in bytes.rs): the one
    // declared operation is bottles/photos, and the sha must be the bytes' hex
    let check = |f: &drops::DropFile| -> Result<(), String> {
        if f.dir != "bottles/photos" { return Err(format!("'{}' is not a byte operation the model declares", f.dir)) }
        if f.sha == f.body.iter().map(|b| format!("{b:02x}")).collect::<String>() { Ok(()) } else { Err("the bytes do not hash to the sha".into()) }
    };
    let kept: RefCell<Vec<(String, String, Vec<u8>)>> = RefCell::new(Vec::new());
    let put = |f: &drops::DropFile| -> Result<bool, String> { kept.borrow_mut().push((f.dir.clone(), f.sha.clone(), f.body.clone())); Ok(true) };
    let files = drops::FileStore { check: &check, put: &put };

    let t = tmp("files");
    let s = t.join("store").to_string_lossy().into_owned();
    store_with_old(&s);
    let d = t.join("data-drops");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("1-photos.trig"), format!("# drop-file bottles/photos cafe image/jpeg diary-test cafe\n{NEW}")).unwrap();
    let out = drops::load_at_start_with("embedded", &s, &d, Some(&files));
    assert!(d.join("loaded/1-photos.trig").exists(), "the drop did not load: {out:?}");
    assert_eq!(*kept.borrow(), vec![("bottles/photos".to_string(), "cafe".to_string(), vec![0xca, 0xfe])], "{out:?}");
    assert!(out.iter().any(|(l, m)| *l == "info" && m.contains("1 file(s) are kept")), "{out:?}");

    // NEGATIVE PROOF: one line whose bytes are not its sha refuses the drop; nothing kept, store unchanged
    kept.borrow_mut().clear();
    let before = store::Embedded::open(&s).unwrap().quads().unwrap();
    fs::write(d.join("2-bad.trig"), "# drop-file bottles/photos beef image/jpeg diary-test cafe\n<urn:g> { <urn:x:bad> <urn:x:p> \"no\" . }\n").unwrap();
    let out = drops::load_at_start_with("embedded", &s, &d, Some(&files));
    assert!(d.join("refused/2-bad.trig").exists(), "a drop with a bad file was not refused: {out:?}");
    assert!(kept.borrow().is_empty(), "a refused drop's file was kept");
    assert_eq!(store::Embedded::open(&s).unwrap().quads().unwrap(), before, "a refused drop changed the store");

    // NEGATIVE PROOF: a file that cannot be kept refuses its drop BEFORE the swap — the store is
    // unchanged, so its rows never go live without the file
    let failing = |_: &drops::DropFile| -> Result<bool, String> { Err("disk full".into()) };
    let failing_files = drops::FileStore { check: &check, put: &failing };
    fs::write(d.join("4-cannot-keep.trig"), format!("# drop-file bottles/photos cafe image/jpeg diary-test cafe\n<urn:g> {{ <urn:x:late> <urn:x:p> \"no\" . }}\n")).unwrap();
    let before = store::Embedded::open(&s).unwrap().quads().unwrap();
    let out = drops::load_at_start_with("embedded", &s, &d, Some(&failing_files));
    assert!(d.join("refused/4-cannot-keep.trig").exists(), "a drop whose file could not be kept loaded: {out:?}");
    assert!(out.iter().any(|(_, m)| m.contains("could not be kept")), "{out:?}");
    assert_eq!(store::Embedded::open(&s).unwrap().quads().unwrap(), before, "rows went live without their file");

    // NEGATIVE PROOF: a line naming an operation the model does not declare refuses the drop, store unchanged
    kept.borrow_mut().clear();
    let before = store::Embedded::open(&s).unwrap().quads().unwrap();
    fs::write(d.join("5-undeclared.trig"), format!("# drop-file bottles/secrets cafe image/jpeg diary-test cafe\n<urn:g> {{ <urn:x:sneak> <urn:x:p> \"no\" . }}\n")).unwrap();
    let out = drops::load_at_start_with("embedded", &s, &d, Some(&files));
    assert!(d.join("refused/5-undeclared.trig").exists(), "a drop naming an undeclared operation loaded: {out:?}");
    assert!(kept.borrow().is_empty(), "an undeclared operation's file was kept");
    assert_eq!(store::Embedded::open(&s).unwrap().quads().unwrap(), before, "a refused drop changed the store");

    // two drops waiting at once: each file is kept exactly once (the per-drop slice), never twice
    kept.borrow_mut().clear();
    fs::write(d.join("6-a.trig"), format!("# drop-file bottles/photos 0a image/jpeg diary-test 0a\n<urn:g> {{ <urn:x:a> <urn:x:p> \"a\" . }}\n")).unwrap();
    fs::write(d.join("7-b.trig"), format!("# drop-file bottles/photos 0b image/jpeg diary-test 0b\n<urn:g> {{ <urn:x:b> <urn:x:p> \"b\" . }}\n")).unwrap();
    let out = drops::load_at_start_with("embedded", &s, &d, Some(&files));
    let shas: Vec<String> = kept.borrow().iter().map(|(_, sha, _)| sha.clone()).collect();
    assert_eq!(shas, vec!["0a".to_string(), "0b".to_string()], "each drop's file kept once: {out:?}");

    // a product that keeps no files refuses a drop that carries one
    fs::write(d.join("3-nofiles.trig"), format!("# drop-file bottles/photos cafe image/jpeg diary-test cafe\n{NEW}")).unwrap();
    let out = load_at_start("embedded", &s, &d);
    assert!(d.join("refused/3-nofiles.trig").exists(), "{out:?}");
    let _ = fs::remove_dir_all(&t);
}
