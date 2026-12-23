// @domain: domains
//! #5155 AC2 (Jeff 12-22 16:50 "so im the permanent copy paste monkey for data loads?"; design with
//! Silas 16:53-16:57, 19:02) — data drops at start. The product's own installer moves a verified data
//! file into `<home>/data-drops/` and restarts the API (werk-deploy product_release, AC1). Here, before
//! the store opens for serving, every waiting drop loads into a SIDE COPY of the embedded store; only
//! when all of them load is the side copy swapped in whole. A drop that fails to load leaves the store
//! exactly as it was and is moved to `data-drops/refused/` with its reason: never a half-loaded store.
//! Loaded drops move to `data-drops/loaded/`, so a restart never loads one twice.
use std::fs;
use std::path::{Path, PathBuf};

/// Where drops wait: DATA_DROPS_DIR, else `$HOME/data-drops` (the product account's home).
pub fn dir() -> Option<PathBuf> {
    std::env::var("DATA_DROPS_DIR").ok().filter(|v| !v.is_empty()).map(PathBuf::from)
        .or_else(|| std::env::var("HOME").ok().filter(|h| !h.is_empty()).map(|h| Path::new(&h).join("data-drops")))
}

/// The waiting drops, oldest first (names start with a time-ordered id).
fn waiting(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "trig")
            && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
        .collect();
    v.sort();
    v
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| format!("mkdir {}: {e}", to.display()))?;
    for e in fs::read_dir(from).map_err(|e| format!("read {}: {e}", from.display()))? {
        // an entry that cannot be read fails the copy: an incomplete side copy is never swapped in
        let e = e.map_err(|x| format!("read {}: {x}", from.display()))?;
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if src.is_dir() { copy_dir(&src, &dst)? } else { fs::copy(&src, &dst).map_err(|e| format!("copy {}: {e}", src.display()))?; }
    }
    Ok(())
}

/// Move a drop into `sub`; when the rename fails, copy it there and remove it, so a drop is never
/// left waiting after its outcome is known.
fn move_into(file: &Path, sub: &Path) -> bool {
    let _ = fs::create_dir_all(sub);
    let Some(name) = file.file_name() else { return false };
    let to = sub.join(name);
    fs::rename(file, &to).is_ok() || (fs::copy(file, &to).is_ok() && fs::remove_file(file).is_ok())
}

/// One line of what the loader did, with its log level: "info" when it went as meant, "warn" otherwise.
pub type Line = (&'static str, String);

/// Load every waiting drop into the store at `store_path` (embedded stores only), all or none.
/// Every waiting drop leaves the start answered: moved to loaded/ or to refused/ with a `.why`.
/// Returns what it did, one line each; never stops the API from starting.
pub fn load_at_start(store_kind: &str, store_path: &str, dir: &Path) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let store_path = match store_path.trim_end_matches('/') { "" => store_path, p => p };
    let live = Path::new(store_path);
    let side = PathBuf::from(format!("{store_path}.new"));
    let prev = PathBuf::from(format!("{store_path}.prev"));
    // a start that was stopped between the two renames of a swap left only the previous store:
    // put it back before anything opens the store, so the next open never builds an empty one
    if store_kind == "embedded" && !live.exists() && prev.exists() {
        if let Err(e) = fs::rename(&prev, live) {
            // the previous store is the only copy: touch nothing, load nothing
            out.push(("warn", format!("the store is missing after an interrupted swap and the previous store could not be put back ({e}): no data drop is loaded and {} is left as it is", prev.display())));
            return out;
        }
        out.push(("warn", "the store was missing after an interrupted swap: the previous store is put back".to_string()));
    }
    let drops = waiting(dir);
    if drops.is_empty() { return out; }
    if store_kind != "embedded" {
        out.push(("warn", format!("{} data drop(s) wait in {} but store.kind is '{store_kind}': only an embedded store loads them", drops.len(), dir.display())));
        return out;
    }
    let _ = fs::remove_dir_all(&side);
    let loaded = (|| -> Result<(), (Option<PathBuf>, String)> {
        if live.exists() { copy_dir(live, &side).map_err(|e| (None, e))?; }
        let e = crate::store::Embedded::open(&side.to_string_lossy()).map_err(|m| (None, m))?;
        for d in &drops {
            let bytes = fs::read(d).map_err(|x| (Some(d.clone()), format!("read: {x}")))?;
            e.load_trig(&bytes).map_err(|m| (Some(d.clone()), m))?;
        }
        Ok(())
    })();
    let names = |v: &[PathBuf]| v.iter().filter_map(|d| d.file_name().map(|n| n.to_string_lossy().into_owned())).collect::<Vec<_>>().join(", ");
    let refuse_all = |why_of: &dyn Fn(&PathBuf) -> String| {
        let refused = dir.join("refused");
        let _ = fs::create_dir_all(&refused);
        for d in &drops {
            let name = d.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let _ = fs::write(refused.join(format!("{name}.why")), why_of(d));
            move_into(d, &refused);
        }
    };
    match loaded {
        Ok(()) => {
            let _ = fs::remove_dir_all(&prev);
            let swapped = (!live.exists() || fs::rename(live, &prev).is_ok()) && fs::rename(&side, live).is_ok();
            if !swapped {
                if !live.exists() && prev.exists() { let _ = fs::rename(&prev, live); }
                let _ = fs::remove_dir_all(&side);
                let why = "the drops loaded into the side copy but the swap failed: the store is unchanged".to_string();
                refuse_all(&|_| why.clone());
                out.push(("warn", format!("{} data drop(s) refused: {why}", drops.len())));
                return out;
            }
            let stuck: Vec<PathBuf> = drops.iter().filter(|d| !move_into(d, &dir.join("loaded"))).cloned().collect();
            out.push(("info", format!("{} data drop(s) loaded and swapped in whole: {}", drops.len(), names(&drops))));
            if !stuck.is_empty() {
                out.push(("warn", format!("data drops loaded but could not be moved to loaded/ (loading them again adds nothing new): {}", names(&stuck))));
            }
        }
        // the side copy itself failed (not any drop): every drop is refused with that reason, so
        // nothing waits behind a store that cannot be copied; Chorus may send them again
        Err((None, why)) => {
            let _ = fs::remove_dir_all(&side);
            let why = format!("the side copy of the store could not be made, the store is unchanged: {why}");
            refuse_all(&|_| why.clone());
            out.push(("warn", format!("{} data drop(s) refused: {why}", drops.len())));
        }
        Err((Some(bad), why)) => {
            let _ = fs::remove_dir_all(&side);
            let bad_name = bad.file_name().unwrap_or_default().to_string_lossy().into_owned();
            refuse_all(&|d| if *d == bad { why.clone() } else { format!("refused with {bad_name}, which did not load: {why}") });
            out.push(("warn", format!("data drops refused, the store is unchanged ({bad_name}): {why}")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("drops-{tag}-{}-{n}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        p
    }
    const OLD: &str = "<urn:g> { <urn:x:old> <urn:x:p> \"kept\" . }\n";
    const NEW: &str = "<urn:g> { <urn:x:new> <urn:x:p> \"dropped\" . }\n";

    fn store_with_old(t: &Path) -> String {
        let s = t.join("store").to_string_lossy().into_owned();
        crate::store::Embedded::open(&s).unwrap().load_trig(OLD.as_bytes()).unwrap();
        s
    }
    fn quads(s: &str) -> String { crate::store::Embedded::open(s).unwrap().quads().unwrap().join("\n") }

    #[test]
    fn a_good_drop_is_swapped_in_whole_and_moved_to_loaded() {
        let t = tmp("ok");
        let s = store_with_old(&t);
        let d = t.join("data-drops"); fs::create_dir_all(&d).unwrap();
        fs::write(d.join("1-data.trig"), NEW).unwrap();
        let out = load_at_start("embedded", &s, &d);
        assert!(out[0].1.contains("swapped in whole") && out[0].0 == "info", "{out:?}");
        let q = quads(&s);
        assert!(q.contains("dropped") && q.contains("kept"), "both the old rows and the drop: {q}");
        assert!(d.join("loaded/1-data.trig").exists() && !d.join("1-data.trig").exists());
        // a restart loads nothing twice
        assert!(load_at_start("embedded", &s, &d).is_empty());
        let _ = fs::remove_dir_all(&t);
    }

    /// NEGATIVE PROOF: a drop that does not load (broken TriG after a good one) leaves the store
    /// exactly as it was: neither drop's rows, and both moved to refused/ with the reason.
    #[test]
    fn negative_proof_a_broken_drop_leaves_the_store_exactly_as_it_was() {
        let t = tmp("bad");
        let s = store_with_old(&t);
        let before = quads(&s);
        let d = t.join("data-drops"); fs::create_dir_all(&d).unwrap();
        fs::write(d.join("1-data.trig"), NEW).unwrap();
        fs::write(d.join("2-data.trig"), "<urn:g> { <urn:x:broken> ").unwrap();
        let out = load_at_start("embedded", &s, &d);
        assert!(out[0].1.contains("refused, the store is unchanged") && out[0].0 == "warn", "{out:?}");
        assert_eq!(quads(&s), before, "the store changed after a refused drop");
        assert!(d.join("refused/2-data.trig").exists() && d.join("refused/2-data.trig.why").exists());
        assert!(d.join("refused/1-data.trig.why").exists(), "every refused drop says why");
        assert!(waiting(&d).is_empty(), "a refused drop is retried on every start");
        let _ = fs::remove_dir_all(&t);
    }

    /// NEGATIVE PROOF: a swap stopped between its two renames (no live store, only .prev) is put
    /// back at the next start, and the old rows are still there.
    #[test]
    fn negative_proof_an_interrupted_swap_puts_the_previous_store_back() {
        let t = tmp("swap");
        let s = store_with_old(&t);
        fs::rename(&s, format!("{s}.prev")).unwrap();
        let d = t.join("data-drops"); fs::create_dir_all(&d).unwrap();
        let out = load_at_start("embedded", &format!("{s}/"), &d);
        assert!(out[0].1.contains("previous store is put back") && out[0].0 == "warn", "{out:?}");
        assert!(quads(&s).contains("kept"), "the old rows came back");
        let _ = fs::remove_dir_all(&t);
    }

    /// NEGATIVE PROOF: when the side copy cannot be made (here the store path is a file, not a
    /// folder), nothing is swapped, the store is untouched, and every drop is refused with a reason:
    /// none is left waiting.
    #[test]
    fn negative_proof_a_side_copy_that_fails_refuses_every_drop_and_touches_nothing() {
        let t = tmp("side");
        let s = t.join("store").to_string_lossy().into_owned();
        fs::write(&s, "not a store").unwrap();
        let d = t.join("data-drops"); fs::create_dir_all(&d).unwrap();
        fs::write(d.join("1-data.trig"), NEW).unwrap();
        let out = load_at_start("embedded", &s, &d);
        assert!(out[0].1.contains("side copy of the store could not be made") && out[0].0 == "warn", "{out:?}");
        assert_eq!(fs::read_to_string(&s).unwrap(), "not a store", "the store was touched");
        assert!(waiting(&d).is_empty(), "a drop was left waiting");
        assert!(d.join("refused/1-data.trig").exists() && d.join("refused/1-data.trig.why").exists());
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn no_drops_or_a_remote_store_changes_nothing() {
        let t = tmp("none");
        let s = store_with_old(&t);
        let d = t.join("data-drops"); fs::create_dir_all(&d).unwrap();
        assert!(load_at_start("embedded", &s, &d).is_empty());
        fs::write(d.join("1-data.trig"), NEW).unwrap();
        let out = load_at_start("fuseki", &s, &d);
        assert!(out[0].1.contains("only an embedded store"), "{out:?}");
        assert!(d.join("1-data.trig").exists(), "a drop a remote store cannot load is left waiting");
        let _ = fs::remove_dir_all(&t);
    }
}
