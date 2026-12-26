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

/// Move a drop into `sub` by one rename, never a copy: the drop is in exactly one place, so an
/// outcome the installer reads is never beside a drop that still waits. False when it did not move.
fn move_into(file: &Path, sub: &Path) -> bool {
    let _ = fs::create_dir_all(sub);
    let Some(name) = file.file_name() else { return false };
    fs::rename(file, sub.join(name)).is_ok()
}

/// One line of what the loader did, with its log level: "info" when it went as meant, "warn"
/// otherwise, and "error" when the API must not start (see `must_stop`).
pub type Line = (&'static str, String);

/// True when a line says the API must not open its store: the caller exits instead of serving.
pub fn must_stop(lines: &[Line]) -> bool {
    lines.iter().any(|(level, _)| *level == "error")
}

/// #5166 — put the previous store back when the live store is GONE or has lost its data, before
/// anything opens it: either an interrupted swap left only `.prev`, or a `load`/`dump` or a bad swap
/// left an empty live over a `.prev` that still holds the data. Restoring here (the one recovery
/// path, run at start and in the CLI path) is what keeps `.prev` from being deleted while the live
/// store is empty, and lets the drop load onto the restored store the SAME start — no empty store is
/// ever served, no crash loop, and the only copy is never lost.
///   - A warn when `.prev` was put back.
///   - An error (then `must_stop` is true, the API does not start) when `.prev` holds data but could
///     not be renamed into place: the only copy is kept in `.prev` rather than an empty store served.
///   - Nothing when there is no loss to recover: live has data, or live is empty but `.prev` holds
///     nothing worth restoring, or there is no `.prev` at all (a first run).
/// A live store that cannot be READ is never treated as empty and never deleted (conservative):
/// `store_is_readably_empty` reports empty only after opening it and reading zero quads.
fn ensure_live_present(live: &Path, prev: &Path, store_path: &str) -> Vec<Line> {
    if !prev.exists() { return Vec::new(); }
    let gone = !live.exists();
    let empty = !gone && store_is_readably_empty(live);
    // live has data (or is unreadable, so we must not touch it): nothing to recover
    if !gone && !empty { return Vec::new(); }
    // `.prev` holds nothing worth restoring (conservative: an unreadable `.prev` counts as data, kept)
    if empty && store_is_empty(prev) { return Vec::new(); }
    // the empty live is as good as missing: remove it so the put-back renames into place
    if empty { let _ = fs::remove_dir_all(live); }
    match fs::rename(prev, live) {
        Ok(()) => vec![("warn", "the live store was missing or empty and the previous store held the data: the previous store is put back before anything opens it".to_string())],
        Err(e) => vec![("error", format!("the live store is missing or empty and the previous store could not be put back ({e}): the API does not start, so no empty store is served and the only copy is kept at {store_path}.prev"))],
    }
}

/// #5166 — the interrupted-swap recovery on its own, so the `load`/`dump` CLI path can run it before
/// it opens the store and never build an empty one ahead of the put-back. Embedded stores only.
pub fn restore_if_interrupted(store_kind: &str, store_path: &str) -> Vec<Line> {
    if store_kind != "embedded" { return Vec::new(); }
    let store_path = match store_path.trim_end_matches('/') { "" => store_path, p => p };
    ensure_live_present(Path::new(store_path), Path::new(&format!("{store_path}.prev")), store_path)
}

/// #5166 — true when the embedded store at `path` holds nothing we would lose by deleting `.prev`:
/// absent, an empty directory, or a store that opens with zero quads. Conservative — it reports
/// "has data" only after reading at least one quad, so a store it cannot read keeps `.prev` (safe).
fn store_is_empty(path: &Path) -> bool {
    if !path.exists() { return true; }
    match fs::read_dir(path) { Ok(mut it) => if it.next().is_none() { return true; }, Err(_) => return true }
    match crate::store::Embedded::open(&path.to_string_lossy()).and_then(|e| e.quads()) {
        Ok(q) => q.is_empty(),
        Err(_) => true,
    }
}

/// #5166 — true ONLY when the store at `path` opens and reads with zero quads: a store that is
/// present but genuinely empty. The opposite stance to `store_is_empty` for the one decision where
/// a false "empty" would DELETE the live store — an absent path or one that cannot be read is NOT
/// readably empty, so a live store we cannot read is never removed and replaced by `.prev`.
fn store_is_readably_empty(path: &Path) -> bool {
    if !path.exists() { return false; }
    match crate::store::Embedded::open(&path.to_string_lossy()).and_then(|e| e.quads()) {
        Ok(q) => q.is_empty(),
        Err(_) => false,
    }
}

/// Load every waiting drop into the store at `store_path` (embedded stores only), all or none.
/// A loaded drop moves to loaded/, a refused one to refused/ and then gets its `.why`. A drop whose
/// move fails, or that waits behind a store that is not embedded, stays waiting and is named in a
/// warn line. An "error" line (the previous store could not be put back) means the API must not
/// start: opening the store then would build an empty one at the live path.
pub fn load_at_start(store_kind: &str, store_path: &str, dir: &Path) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let store_path = match store_path.trim_end_matches('/') { "" => store_path, p => p };
    let live = Path::new(store_path);
    let side = PathBuf::from(format!("{store_path}.new"));
    let prev = PathBuf::from(format!("{store_path}.prev"));
    // a start that was stopped between the two renames of a swap left only the previous store:
    // put it back before anything opens the store, so the next open never builds an empty one (#5166)
    if store_kind == "embedded" {
        let rec = ensure_live_present(live, &prev, store_path);
        let stop = must_stop(&rec);
        out.extend(rec);
        if stop { return out; }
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
    // the move first, the reason after: a drop that could not move stays waiting with no `.why`
    // beside a refused/ copy that does not exist; returns the drops that stayed waiting
    let refuse_all = |why_of: &dyn Fn(&PathBuf) -> String| -> Vec<PathBuf> {
        let refused = dir.join("refused");
        let mut stuck = Vec::new();
        for d in &drops {
            let name = d.file_name().unwrap_or_default().to_string_lossy().into_owned();
            if move_into(d, &refused) { let _ = fs::write(refused.join(format!("{name}.why")), why_of(d)); } else { stuck.push(d.clone()); }
        }
        stuck
    };
    let still_waiting = |out: &mut Vec<Line>, stuck: Vec<PathBuf>| if !stuck.is_empty() {
        out.push(("warn", format!("data drops refused but could not be moved to refused/, so they wait for the next start: {}", names(&stuck))));
    };
    match loaded {
        Ok(()) => {
            // the empty-live-over-real-`.prev` recovery happens at the top (and the CLI path) in
            // `ensure_live_present`, before the side copy is built — so here live already holds the
            // restored data and this swap never deletes a `.prev` that is the only copy (#5166).
            let _ = fs::remove_dir_all(&prev);
            let swapped = (!live.exists() || fs::rename(live, &prev).is_ok()) && fs::rename(&side, live).is_ok();
            if !swapped {
                // #5166 — the swap failed; if it left the live store missing, put the previous one
                // back, and if that cannot be done, stop (the old bug here swallowed the put-back and
                // started anyway, serving an empty store).
                let rec = ensure_live_present(live, &prev, store_path);
                let stop = must_stop(&rec);
                out.extend(rec);
                let _ = fs::remove_dir_all(&side);
                if stop { return out; }
                let why = "the drops loaded into the side copy but the swap failed: the store is unchanged".to_string();
                let stuck = refuse_all(&|_| why.clone());
                out.push(("warn", format!("{} data drop(s) refused: {why}", drops.len())));
                still_waiting(&mut out, stuck);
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
            let stuck = refuse_all(&|_| why.clone());
            out.push(("warn", format!("{} data drop(s) refused: {why}", drops.len())));
            still_waiting(&mut out, stuck);
        }
        Err((Some(bad), why)) => {
            let _ = fs::remove_dir_all(&side);
            let bad_name = bad.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let stuck = refuse_all(&|d| if *d == bad { why.clone() } else { format!("refused with {bad_name}, which did not load: {why}") });
            out.push(("warn", format!("data drops refused, the store is unchanged ({bad_name}): {why}")));
            still_waiting(&mut out, stuck);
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

    /// NEGATIVE PROOF (Silas 03:56, drops.rs:66): when the previous store cannot be put back, the
    /// loader says the API must not start, and the previous store, the only copy, is untouched.
    #[test]
    fn negative_proof_a_failed_put_back_stops_the_api_and_keeps_the_previous_store() {
        use std::os::unix::fs::PermissionsExt;
        let t = tmp("putback");
        let s = store_with_old(&t);
        let prev = format!("{s}.prev");
        fs::rename(&s, &prev).unwrap();
        let d = t.join("data-drops"); fs::create_dir_all(&d).unwrap();
        fs::write(d.join("1-data.trig"), NEW).unwrap();
        // a folder that refuses the rename back
        fs::set_permissions(&t, fs::Permissions::from_mode(0o555)).unwrap();
        let out = load_at_start("embedded", &s, &d);
        fs::set_permissions(&t, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(must_stop(&out), "the API would open an empty store: {out:?}");
        assert!(out[0].1.contains("does not start"), "{out:?}");
        assert!(Path::new(&prev).exists() && !Path::new(&s).exists(), "the previous store moved or a live one was made");
        assert!(d.join("1-data.trig").exists(), "a drop was loaded or moved behind a missing store");
        // the check tells the states apart: a put-back that works does not stop the API
        let out = load_at_start("embedded", &s, &d);
        assert!(!must_stop(&out), "{out:?}");
        let _ = fs::remove_dir_all(&t);
    }

    /// NEGATIVE PROOF (Silas 03:56, drops.rs:45): a drop whose move to loaded/ fails stays in one
    /// place, still waiting, and is named; no copy of it appears where the installer reads outcomes.
    #[test]
    fn negative_proof_a_drop_that_cannot_move_is_never_in_two_places() {
        let t = tmp("move");
        let s = store_with_old(&t);
        let d = t.join("data-drops"); fs::create_dir_all(&d).unwrap();
        fs::write(d.join("1-data.trig"), NEW).unwrap();
        fs::write(d.join("loaded"), "a file where loaded/ would be").unwrap();
        let out = load_at_start("embedded", &s, &d);
        assert!(out.iter().any(|(l, m)| *l == "warn" && m.contains("could not be moved to loaded/") && m.contains("1-data.trig")), "{out:?}");
        assert!(d.join("1-data.trig").exists(), "the drop left data-drops/ without an outcome");
        assert!(d.join("loaded").is_file(), "a loaded/ copy appeared");
        assert!(!must_stop(&out), "{out:?}");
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
