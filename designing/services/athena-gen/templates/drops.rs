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

/// #5166 — put the previous store back when the live store is GONE or reads EMPTY, before anything
/// opens it: an interrupted swap left only `.prev`, or a `load`/`dump` or a bad swap left an empty
/// live over a `.prev` that still holds the data. This is the one recovery path, run at start and in
/// the CLI path, so `.prev` is never deleted while the live store is empty and the drop loads onto
/// the restored store the SAME start — no empty store is served, no crash loop, the only copy kept.
/// Every choice is driven by READING each store (`store_state`), and the LIVE store's state is
/// decided FIRST — never by guessing:
///   - live holds data: nothing to recover, open it as it is.
///   - live is present but cannot be READ (it opens then fails mid-read, or will not open at all):
///     STOP. A corrupt store is never served, and — the run-4 data-loss fix — `load_at_start` never
///     reaches the swap that would delete the good `.prev` while standing on an unreadable live.
///   - live is gone or reads empty: put `.prev` back when it holds the data (a warn), or STOP when
///     the only copy must be kept rather than an empty store served (`.prev` held data but could not
///     be renamed in, the empty live could not be cleared first, or `.prev` cannot be read); nothing
///     when `.prev` reads empty or there is no `.prev` (a first run).
/// Every error makes `must_stop` true, so the API does not start and no empty or corrupt store is
/// ever served.
fn ensure_live_present(live: &Path, prev: &Path, store_path: &str) -> Vec<Line> {
    match store_state(live) {
        // live holds data: nothing to recover, open it as it is
        StoreState::HasData => Vec::new(),
        // live is present but cannot be READ: never serve a corrupt store, and never let the swap in
        // `load_at_start` run over it — that swap deletes `.prev`, so standing on an unreadable live
        // would lose the only readable copy. Stop, leaving live and `.prev` exactly as they are.
        StoreState::Unreadable => vec![("error", format!("the live store at {store_path} is present but its contents cannot be read (corrupt or damaged): the API does not start, so no corrupt store is served and the live store is left untouched for a human to recover"))],
        // live is gone or reads empty: recover from `.prev` if it holds the data
        StoreState::Empty => {
            if !prev.exists() { return Vec::new(); }
            let gone = !live.exists();
            match store_state(prev) {
                // `.prev` holds nothing worth restoring: the absent or empty live is served as it is
                StoreState::Empty => Vec::new(),
                // `.prev` holds the data: clear the empty live (confirming it cleared) and put it back
                StoreState::HasData => {
                    if !gone {
                        if let Err(e) = fs::remove_dir_all(live) {
                            return vec![("error", format!("the live store is empty and could not be cleared to put the previous store back ({e}): the API does not start, so no empty store is served and the only copy is kept at {store_path}.prev"))];
                        }
                    }
                    match fs::rename(prev, live) {
                        Ok(()) => vec![("warn", "the live store was missing or empty and the previous store held the data: the previous store is put back before anything opens it".to_string())],
                        Err(e) => vec![("error", format!("the live store is missing or empty and the previous store could not be put back ({e}): the API does not start, so no empty store is served and the only copy is kept at {store_path}.prev"))],
                    }
                }
                // `.prev` is present but cannot be READ: we cannot confirm the empty live is safe to
                // serve, and must not guess — stop, keeping the only copy at `.prev` for recovery
                StoreState::Unreadable => vec![("error", format!("the live store is missing or empty and the previous store at {store_path}.prev cannot be read to recover it: the API does not start, so no empty store is served and the only copy is kept"))],
            }
        }
    }
}

/// #5166 — the interrupted-swap recovery on its own, so the `load`/`dump` CLI path can run it before
/// it opens the store and never build an empty one ahead of the put-back. Embedded stores only.
pub fn restore_if_interrupted(store_kind: &str, store_path: &str) -> Vec<Line> {
    if store_kind != "embedded" { return Vec::new(); }
    let store_path = match store_path.trim_end_matches('/') { "" => store_path, p => p };
    ensure_live_present(Path::new(store_path), Path::new(&format!("{store_path}.prev")), store_path)
}

/// #5166 — the readable state of an embedded store, for the one decision (put `.prev` back over a
/// missing or empty live store) that must never serve an empty store nor delete the only copy. One
/// function, one source of truth: the two helpers of opposite sense this replaces each collapsed a
/// store they could not open into a single bool, so a corrupt or locked store read as "empty" one
/// way and "has data" the other. Reading drives the choice — a store that will not open is
/// `Unreadable`, never silently `Empty`.
enum StoreState {
    /// absent, an empty directory, or opens with zero quads — nothing we would lose
    Empty,
    /// opens and reads one or more quads
    HasData,
    /// present, but its contents will not open or read (corrupt or damaged) — never guessed about.
    /// A read-only probe does not take the engine's write lock, so this is about unreadable DATA, not
    /// a store another process holds open.
    Unreadable,
}

fn store_state(path: &Path) -> StoreState {
    if !path.exists() { return StoreState::Empty; }
    match fs::read_dir(path) {
        Ok(mut it) => if it.next().is_none() { return StoreState::Empty; },
        Err(_) => return StoreState::Unreadable,
    }
    // probe READ-ONLY: a read-write open would create a fresh store inside a damaged directory
    // (writing CURRENT/MANIFEST and letting the engine delete the old data files), so the probe
    // itself would destroy the diary and then report it Empty. `open_read_only` creates nothing —
    // a store that cannot be opened for reading is Unreadable, never silently Empty (#5166 run-5).
    match crate::store::Embedded::open_read_only(&path.to_string_lossy()).and_then(|e| e.quads()) {
        Ok(q) if q.is_empty() => StoreState::Empty,
        Ok(_) => StoreState::HasData,
        Err(_) => StoreState::Unreadable,
    }
}

/// #5191 (Jeff 12-30, the Chorus half of #5190) — a drop carries the files its rows name, so a row
/// never points at a file that never shipped (the Wine Diary's release drop had label photo rows and
/// no photos: 404 on Library and on the AWS copy). One TriG comment line per file, which TriG skips:
/// `# drop-file <domain>/<segment> <sha256> <media type> <owner> <hex of the bytes>` — the owner is
/// the principal (as `principal-<owner>` names it) recorded as the file's uploader, as an upload is.
pub const FILE_LINE: &str = "# drop-file ";

/// One file a drop carries, as its line names it (checked by the product's `FileStore::check`).
#[derive(Debug, PartialEq)]
pub struct DropFile { pub dir: String, pub sha: String, pub media_type: String, pub owner: String, pub body: Vec<u8> }

/// How the product checks and keeps a drop's files: `check` before any row loads, `put` once the
/// drop's rows load into the side copy and BEFORE the swap (Ok(false): already kept). A refusal from
/// either refuses the drop and the store is unchanged, so rows never go live without their files; a
/// file kept for a drop that is then refused stays as an unnamed file (files are kept by their sha).
pub struct FileStore<'a> {
    pub check: &'a dyn Fn(&DropFile) -> Result<(), String>,
    pub put: &'a dyn Fn(&DropFile) -> Result<bool, String>,
}

/// The file lines in a drop's text; a line that is not five fields ending in hex bytes refuses the drop.
pub fn files_of(trig: &[u8]) -> Result<Vec<DropFile>, String> {
    let mut out = Vec::new();
    for line in String::from_utf8_lossy(trig).lines().filter_map(|l| l.strip_prefix(FILE_LINE)) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        let [dir, sha, media_type, owner, hex] = parts[..] else { return Err(format!("a drop-file line needs 5 fields, got {}", parts.len())) };
        if owner.is_empty() || !owner.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            return Err(format!("drop-file {sha}: '{owner}' is not an owner name"));
        }
        let body = unhex(hex).ok_or_else(|| format!("drop-file {sha}: the bytes are not hex"))?;
        out.push(DropFile { dir: dir.into(), sha: sha.into(), media_type: media_type.into(), owner: owner.into(), body });
    }
    Ok(out)
}

fn unhex(h: &str) -> Option<Vec<u8>> {
    if h.len() % 2 != 0 { return None }
    (0..h.len()).step_by(2).map(|i| u8::from_str_radix(h.get(i..i + 2)?, 16).ok()).collect()
}

fn put_files(files: &FileStore, carried: &[DropFile]) -> Result<usize, String> {
    let mut new = 0;
    for f in carried {
        if (files.put)(f).map_err(|m| format!("drop-file {}: could not be kept: {m}", f.sha))? { new += 1 }
    }
    Ok(new)
}

/// Load every waiting drop into the store at `store_path` (embedded stores only), all or none.
/// A loaded drop moves to loaded/, a refused one to refused/ and then gets its `.why`. A drop whose
/// move fails, or that waits behind a store that is not embedded, stays waiting and is named in a
/// warn line. An "error" line (the previous store could not be put back) means the API must not
/// start: opening the store then would build an empty one at the live path.
pub fn load_at_start(store_kind: &str, store_path: &str, dir: &Path) -> Vec<Line> {
    load_at_start_with(store_kind, store_path, dir, None)
}

/// `load_at_start` for a product that keeps files: each drop's file lines are checked and kept by `files`.
pub fn load_at_start_with(store_kind: &str, store_path: &str, dir: &Path, files: Option<&FileStore>) -> Vec<Line> {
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
    let mut kept = 0;
    let loaded = (|| -> Result<Vec<DropFile>, (Option<PathBuf>, String)> {
        if live.exists() { copy_dir(live, &side).map_err(|e| (None, e))?; }
        let e = crate::store::Embedded::open(&side.to_string_lossy()).map_err(|m| (None, m))?;
        let mut carried = Vec::new();
        for d in &drops {
            let before = carried.len();
            let bytes = fs::read(d).map_err(|x| (Some(d.clone()), format!("read: {x}")))?;
            // #5191 — a file line that fails its check refuses its drop before any row of it loads
            for f in files_of(&bytes).map_err(|m| (Some(d.clone()), m))? {
                match files { Some(fs_) => (fs_.check)(&f), None => Err("this product keeps no files, so a drop may not carry one".into()) }
                    .map_err(|m| (Some(d.clone()), format!("drop-file {}: {m}", f.sha)))?;
                carried.push(f);
            }
            e.load_trig(&bytes).map_err(|m| (Some(d.clone()), m))?;
            // #5191 — this drop's files are kept before the swap: a failure refuses it, store unchanged
            if let Some(fs_) = files { kept += put_files(fs_, &carried[before..]).map_err(|m| (Some(d.clone()), m))?; }
        }
        Ok(carried)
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
        Ok(carried) => {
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
            // the swap is complete and live holds the new data, so `.prev` is now a FINISHED backup,
            // not an interrupted swap — remove it. This keeps the invariant the recovery keys on: a
            // present `.prev` means an unfinished swap whose only copy is `.prev` (restore it), never
            // an old backup that would be put back over a store someone emptied on purpose (run-6
            // review drops.rs:220). With `.prev` gone after each swap, the pre-swap remove above is a
            // no-op in steady state, so it is never a standing failure point (run-6 review drops.rs:203).
            let _ = fs::remove_dir_all(&prev);
            let stuck: Vec<PathBuf> = drops.iter().filter(|d| !move_into(d, &dir.join("loaded"))).cloned().collect();
            out.push(("info", format!("{} data drop(s) loaded and swapped in whole: {}", drops.len(), names(&drops))));
            if !carried.is_empty() { out.push(("info", format!("the drops' {} file(s) are kept ({kept} new)", carried.len()))); }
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
        // a finished swap removes `.prev`, so a present `.prev` always means an interrupted swap to
        // recover — never a stale backup the empty-live recovery would spuriously restore (review 220)
        assert!(!Path::new(&format!("{s}.prev")).exists(), "a finished swap left .prev behind");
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
        let s = store_with_old(&t);                            // a valid, readable live store with data
        let before = quads(&s);
        // the side-copy path is a plain file, so the side copy cannot be made — a side-copy failure
        // over a perfectly readable live store: the live is untouched and every drop is refused
        fs::write(format!("{s}.new"), "blocks the side copy").unwrap();
        let d = t.join("data-drops"); fs::create_dir_all(&d).unwrap();
        fs::write(d.join("1-data.trig"), NEW).unwrap();
        let out = load_at_start("embedded", &s, &d);
        assert!(out[0].1.contains("side copy of the store could not be made") && out[0].0 == "warn", "{out:?}");
        assert_eq!(quads(&s), before, "the store was touched");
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

    /// NEGATIVE PROOF on the REAL engine (#5166 run-6 review drops.rs:43): a store whose CURRENT is
    /// gone reads Unreadable and the API STOPS across restarts, and the read-only probe creates
    /// nothing. This runs against the real oxigraph store in every generated crate (not only the
    /// hand-written stub), so the "proven against oxigraph 0.5.11" claim is checked in the repo.
    #[test]
    fn a_damaged_real_store_stays_unreadable_and_is_never_rewritten() {
        let t = tmp("real-damaged");
        let s = store_with_old(&t); // a real store with data
        let prev = format!("{s}.prev");
        crate::store::Embedded::open(&prev).unwrap().load_trig(OLD.as_bytes()).unwrap(); // .prev holds data
        fs::remove_file(Path::new(&s).join("CURRENT")).unwrap(); // damage: the manifest pointer is gone
        let d = t.join("data-drops");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("1-data.trig"), NEW).unwrap();
        for _ in 0..2 {
            let out = load_at_start("embedded", &s, &d);
            assert!(must_stop(&out), "a damaged real store must stop, not be rewritten: {out:?}");
            assert!(!Path::new(&s).join("CURRENT").exists(), "the read-only probe re-created CURRENT on the real store");
            assert!(Path::new(&prev).exists(), ".prev was deleted over a damaged live store");
        }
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
