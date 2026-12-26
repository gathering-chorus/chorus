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
        pub fn open(path: &str) -> Result<Embedded, String> {
            fs::create_dir_all(path).map_err(|e| format!("open {path}: {e}"))?;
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
            let data = Path::new(&self.path).join("data");
            Ok(fs::read_to_string(&data).unwrap_or_default().lines().filter(|l| !l.trim().is_empty()).map(str::to_string).collect())
        }
    }
}

// the loader template, as it is generated into every product's api/src/drops.rs. Its own
// `#[cfg(test)] mod tests` run here too, against the stub above (extra coverage of the shared logic).
#[path = "../templates/drops.rs"]
mod drops;
use drops::{load_at_start, must_stop};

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
/// (a CLI build or an interrupted swap left it so) must NEVER delete `.prev` — the only real copy.
/// The old code deleted `.prev` at the top of the swap and lost the diary; the guard stops instead.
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
    assert!(must_stop(&out), "a drop onto an empty live over a real .prev did not stop: {out:?}");
    assert!(Path::new(&prev).exists(), "the previous store (the only real copy) was deleted");
    assert!(store::Embedded::open(&prev).unwrap().quads().unwrap().iter().any(|q| q.contains("kept")), "the previous store lost its rows");
    // the drop was neither applied nor consumed: it waits for the next start, after .prev is restored
    assert!(d.join("1-data.trig").exists(), "the drop was consumed though nothing loaded");
    let _ = fs::remove_dir_all(&t);
}
