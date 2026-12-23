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
    for e in fs::read_dir(from).map_err(|e| format!("read {}: {e}", from.display()))?.flatten() {
        let (src, dst) = (e.path(), to.join(e.file_name()));
        if src.is_dir() { copy_dir(&src, &dst)? } else { fs::copy(&src, &dst).map_err(|e| format!("copy {}: {e}", src.display()))?; }
    }
    Ok(())
}

fn move_into(file: &Path, sub: &Path) {
    let _ = fs::create_dir_all(sub);
    if let Some(name) = file.file_name() { let _ = fs::rename(file, sub.join(name)); }
}

/// Load every waiting drop into the store at `store_path` (embedded stores only), all or none.
/// Returns what it did, one line each; never stops the API from starting.
pub fn load_at_start(store_kind: &str, store_path: &str, dir: &Path) -> Vec<String> {
    let drops = waiting(dir);
    if drops.is_empty() { return Vec::new(); }
    if store_kind != "embedded" {
        return vec![format!("{} data drop(s) wait in {} but store.kind is '{store_kind}': only an embedded store loads them", drops.len(), dir.display())];
    }
    let live = Path::new(store_path);
    let side = PathBuf::from(format!("{store_path}.new"));
    let _ = fs::remove_dir_all(&side);
    let loaded = (|| -> Result<(), (PathBuf, String)> {
        if live.exists() { copy_dir(live, &side).map_err(|e| (PathBuf::new(), e))?; }
        let e = crate::store::Embedded::open(&side.to_string_lossy()).map_err(|m| (PathBuf::new(), m))?;
        for d in &drops {
            let bytes = fs::read(d).map_err(|x| (d.clone(), format!("read: {x}")))?;
            e.load_trig(&bytes).map_err(|m| (d.clone(), m))?;
        }
        Ok(())
    })();
    match loaded {
        Ok(()) => {
            let prev = PathBuf::from(format!("{store_path}.prev"));
            let _ = fs::remove_dir_all(&prev);
            let swapped = (!live.exists() || fs::rename(live, &prev).is_ok()) && fs::rename(&side, live).is_ok();
            if !swapped {
                if !live.exists() && prev.exists() { let _ = fs::rename(&prev, live); }
                let _ = fs::remove_dir_all(&side);
                return vec![format!("{} data drop(s) loaded into the side copy but the swap failed: the store is unchanged", drops.len())];
            }
            for d in &drops { move_into(d, &dir.join("loaded")); }
            vec![format!("{} data drop(s) loaded and swapped in whole: {}", drops.len(),
                drops.iter().filter_map(|d| d.file_name().map(|n| n.to_string_lossy().into_owned())).collect::<Vec<_>>().join(", "))]
        }
        Err((bad, why)) => {
            let _ = fs::remove_dir_all(&side);
            let refused = dir.join("refused");
            for d in &drops {
                if *d == bad { let _ = fs::create_dir_all(&refused); let _ = fs::write(refused.join(format!("{}.why", d.file_name().unwrap_or_default().to_string_lossy())), &why); }
                move_into(d, &refused);
            }
            vec![format!("data drops refused, the store is unchanged ({}): {why}", bad.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "the side copy".into()))]
        }
    }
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
        assert!(out[0].contains("swapped in whole"), "{out:?}");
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
        assert!(out[0].contains("refused, the store is unchanged"), "{out:?}");
        assert_eq!(quads(&s), before, "the store changed after a refused drop");
        assert!(d.join("refused/2-data.trig").exists() && d.join("refused/2-data.trig.why").exists());
        assert!(waiting(&d).is_empty(), "a refused drop is retried on every start");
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
        assert!(out[0].contains("only an embedded store"), "{out:?}");
        assert!(d.join("1-data.trig").exists(), "a drop a remote store cannot load is left waiting");
        let _ = fs::remove_dir_all(&t);
    }
}
