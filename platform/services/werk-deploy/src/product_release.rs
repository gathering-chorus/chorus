// @domain: builds
//! #4522 AC13 — deploy-prod of a target repo's product into the product's OWN account
//! (Jeff 2026-12-04 08:44: "the live diary runs under its own account, not Jeff's and not
//! Chorus's"). Chorus never installs into the account and never starts its process. The
//! handshake (Kade 10:36–10:38), under the account's root `/Users/<product>`:
//!
//!   inbox/     (product:chorus 2770) Chorus drops `<id>.bin` then `<id>.tsv`, each written
//!              under a dot-name and renamed in, so a half-written release is never read.
//!              launchd watches this folder and nothing else.
//!   receipts/  (product:chorus 0750) the installer's answer, `<id>.installed` or
//!              `<id>.refused`. Chorus can read it and never write it.
//!   bin/       (product 0700) the installed binary; its owner is the product account.
//!
//! `product-installer` (src/bin) is one-shot, started by launchd AS the product account
//! when inbox/ changes: for each release with no receipt it checks the binary's cdhash
//! against the release, swaps it into bin/ (the old one kept as `.prev`), restarts the API
//! through launchd (its restart command) and retries its health command; a failed health
//! swaps back and restarts again. launchd keeps the API alive; nothing here supervises a
//! process (Kade 10:37). Chorus is green only on an `installed` receipt naming the same
//! cdhash AND owned by the account that owns bin/: a receipt Chorus wrote is red.
//!
//! The release format is defined once, here; the installer reads it through these functions.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::thread::sleep;
use std::time::{Duration, Instant};

pub type R<T> = Result<T, String>;

pub const INBOX: &str = "inbox";
pub const RECEIPTS: &str = "receipts";
pub const BIN: &str = "bin";

/// The product account's root: `/Users/<product>`. CHORUS_PRODUCT_ROOT is the tests'
/// fixture account and nothing else sets it.
pub fn product_root(product: &str) -> String {
    std::env::var("CHORUS_PRODUCT_ROOT").ok().filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("/Users/{product}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub binary: String,
    pub cdhash: String,
    pub commit: String,
    pub card: u64,
}

/// `<id>.tsv`: one `key\tvalue` line each. Pure.
pub fn release_tsv(r: &Release) -> String {
    format!("binary\t{}\ncdhash\t{}\ncommit\t{}\ncard\t{}\n", r.binary, r.cdhash, r.commit, r.card)
}

fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|l| l.strip_prefix(key).and_then(|v| v.strip_prefix('\t'))).map(str::trim)
}

/// Read a release. A binary name that is a path, or any missing field, is refused. Pure.
pub fn parse_release(text: &str) -> R<Release> {
    let need = |k: &str| field(text, k).filter(|v| !v.is_empty()).ok_or_else(|| format!("the release names no {k}"));
    let binary = need("binary")?.to_string();
    if binary.contains('/') || binary.starts_with('.') {
        return Err(format!("the release's binary '{binary}' is not a plain file name"));
    }
    let card = need("card")?.parse().map_err(|_| "the release's card is not a number".to_string())?;
    Ok(Release { binary, cdhash: need("cdhash")?.to_string(), commit: need("commit")?.to_string(), card })
}

/// A release id that sorts by time and names its commit.
pub fn release_id(commit: &str) -> String {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    format!("{ms}-{}", commit.chars().take(12).collect::<String>())
}

fn dir(root: &str, sub: &str) -> PathBuf {
    Path::new(root).join(sub)
}

pub fn inbox_file(root: &str, id: &str, ext: &str) -> PathBuf {
    dir(root, INBOX).join(format!("{id}.{ext}"))
}

pub fn receipt_path(root: &str, id: &str, kind: &str) -> PathBuf {
    dir(root, RECEIPTS).join(format!("{id}.{kind}"))
}

fn has_receipt(root: &str, id: &str) -> bool {
    receipt_path(root, id, "installed").exists() || receipt_path(root, id, "refused").exists()
}

/// Write `text` to `path` through a dot-named file renamed in whole.
fn write_whole(path: &Path, bytes: &[u8], mode: u32) -> R<()> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let part = path.with_file_name(format!(".{name}.part"));
    fs::write(&part, bytes).map_err(|e| format!("write {}: {e}", part.display()))?;
    fs::set_permissions(&part, fs::Permissions::from_mode(mode)).map_err(|e| e.to_string())?;
    fs::rename(&part, path).map_err(|e| format!("rename {} -> {}: {e}", part.display(), path.display()))
}

/// The releases in inbox/ with no receipt yet, oldest first: what the installer acts on.
/// A receipted release is never acted on twice, so a re-fire is a no-op.
pub fn pending(root: &str) -> Vec<String> {
    let mut ids: Vec<String> = fs::read_dir(dir(root, INBOX)).into_iter().flatten().flatten()
        .filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".tsv").map(str::to_string))
        .filter(|id| !id.starts_with('.') && !has_receipt(root, id))
        .collect();
    ids.sort();
    ids
}

/// Chorus's side, step 1 — drop the release: the binary, then the manifest that marks it
/// whole. Answered releases are cleared from inbox/ first (Chorus owns those files).
pub fn stage_release(root: &str, id: &str, src_binary: &str, r: &Release) -> R<()> {
    let inbox = dir(root, INBOX);
    if !inbox.is_dir() {
        return Err(format!("{} does not exist: the product's account is not set up (its one root step)", inbox.display()));
    }
    for e in fs::read_dir(&inbox).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if let Some(old) = name.strip_suffix(".tsv").or_else(|| name.strip_suffix(".bin")) {
            if has_receipt(root, old) { let _ = fs::remove_file(e.path()); }
        }
    }
    let bytes = fs::read(src_binary).map_err(|e| format!("read {src_binary}: {e}"))?;
    write_whole(&inbox_file(root, id, "bin"), &bytes, 0o755)?;
    write_whole(&inbox_file(root, id, "tsv"), release_tsv(r).as_bytes(), 0o644)
}

/// The account the product runs as at `root`: the product's name, or the tests' seam.
pub fn expected_account(root: &str, product: &str) -> String {
    account_seam(root, product).unwrap_or_else(|| product.to_string())
}

/// The tests' seam (CHORUS_PRODUCT_ACCOUNT: their fixture account is the test runner), honoured
/// only on a fixture root. On the real root `/Users/<product>` it is ignored, so a seam left in a
/// shell or set by `launchctl setenv` can never open the real diary (Kade/Wren 11:07).
fn account_seam(root: &str, product: &str) -> Option<String> {
    seam_applies(root, product, std::env::var("CHORUS_PRODUCT_ACCOUNT").ok())
}

/// Pure half of [`account_seam`]: the seam, unless `root` is the product's real root (as
/// written, or once symlinks are resolved).
pub fn seam_applies(root: &str, product: &str, seam: Option<String>) -> Option<String> {
    seam_applies_at(root, &format!("/Users/{product}"), seam)
}

/// [`seam_applies`] against an explicit real root (the tests make one they can symlink to).
pub fn seam_applies_at(root: &str, real: &str, seam: Option<String>) -> Option<String> {
    let seam = seam.filter(|s| !s.trim().is_empty())?;
    // the real root or anything under it (Kade 11:09: /Users/<product>/x is the real diary
    // too), component-wise, as written and once symlinks are resolved
    let under = |a: &Path, b: &Path| a.starts_with(b);
    let is_real = under(Path::new(root), Path::new(real))
        || matches!((fs::canonicalize(root), fs::canonicalize(real)), (Ok(a), Ok(b)) if under(&a, &b));
    (!is_real).then_some(seam)
}

/// #4522 (Kade 10:46) — may bin/'s owner be taken as the product's account? Only the
/// expected account passes. Root never does. Jeff's own account and a chorus role account
/// (`chorus-*`, the deployer) only when `seam` names that exact account: the tests' fixture
/// account is the test runner, which is jeffbridwell in the pipeline (run 2, 11:04) and a
/// role account at a desk; no pipeline, launch file or config sets the seam (test below). Pure.
pub fn account_refusal(owner: &str, expected: &str, seam: bool) -> Option<String> {
    if owner == "root" {
        return Some("bin/ is owned by root: a product never runs as root".to_string());
    }
    let seamed = seam && owner == expected;
    if owner == "jeffbridwell" && !seamed {
        return Some("bin/ is owned by jeffbridwell: a product never runs as Jeff".to_string());
    }
    if owner.starts_with("chorus-") && !seamed {
        return Some(format!("bin/ is owned by {owner}: a product never runs as a chorus role account"));
    }
    (owner != expected).then(|| format!("bin/ is owned by {owner}, not the product's own account {expected}"))
}

/// bin/'s owner uid, once its owner is the product's account; Err otherwise.
pub fn check_account(root: &str, product: &str) -> R<u32> {
    let expected = expected_account(root, product);
    let uid = fs::metadata(dir(root, BIN)).map(|m| m.uid())
        .map_err(|e| format!("{root}/{BIN}: {e} — the product's account is not set up (its one root step)"))?;
    let name = std::process::Command::new("/usr/bin/id").args(["-nu", &uid.to_string()]).output().ok()
        .filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| uid.to_string());
    match account_refusal(&name, &expected, account_seam(root, product).is_some()) {
        Some(why) => Err(format!("{root}: {why}")),
        None => Ok(uid),
    }
}

/// Is an `installed` receipt a real install? Its cdhash must be the release's and the file
/// must be owned by the account that owns bin/ (Kade 10:36). Pure.
pub fn receipt_verdict(receipt: &str, receipt_uid: u32, account_uid: u32, want_cdhash: &str) -> R<()> {
    if receipt_uid != account_uid {
        return Err(format!("the receipt is owned by uid {receipt_uid}, not the product account (uid {account_uid}): not the installer's answer"));
    }
    match field(receipt, "cdhash") {
        Some(h) if h == want_cdhash => Ok(()),
        Some(h) => Err(format!("the installer installed cdhash {h}, the release was {want_cdhash}")),
        None => Err("the receipt names no cdhash".to_string()),
    }
}

/// Chorus's side, step 3 — wait for the installer's answer. Ok(receipt) only for a verified install.
pub fn wait_receipt(root: &str, id: &str, want_cdhash: &str, account_uid: u32, timeout: Duration) -> R<String> {
    let t = Instant::now();
    loop {
        if let Ok(why) = fs::read_to_string(receipt_path(root, id, "refused")) {
            return Err(format!("the product installer refused release {id}: {}", why.trim()));
        }
        let ok = receipt_path(root, id, "installed");
        if let (Ok(text), Ok(meta)) = (fs::read_to_string(&ok), fs::metadata(&ok)) {
            receipt_verdict(&text, meta.uid(), account_uid, want_cdhash)?;
            return Ok(text);
        }
        if t.elapsed() >= timeout {
            return Err(format!("no answer from the product installer for release {id} within {timeout:?}: is it set up and running as the product account?"));
        }
        sleep(Duration::from_millis(200));
    }
}

/// How long deploy-prod waits for the installer: CHORUS_PRODUCT_INSTALL_TIMEOUT_SECS, default 120.
pub fn install_timeout() -> Duration {
    Duration::from_secs(std::env::var("CHORUS_PRODUCT_INSTALL_TIMEOUT_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(120))
}

/// The whole of Chorus's side: check the root is the product's own account, drop the
/// bundled binary as a release, wait for the verified receipt. Returns (release id, receipt).
pub fn ship_release(root: &str, product: &str, src_binary: &str, r: &Release, timeout: Duration) -> R<(String, String)> {
    let account_uid = check_account(root, product)?;
    let id = release_id(&r.commit);
    stage_release(root, &id, src_binary, r)?;
    let receipt = wait_receipt(root, &id, &r.cdhash, account_uid, timeout)?;
    Ok((id, receipt))
}

/// #4522 AC13 — deploy-prod for a target repo's card: the commit's bundled product, shipped
/// as a release into the product's account, green only on the installer's verified receipt.
/// The commit recorded is the land's (`--landedCommit`); passed empty is red (#3517).
pub(crate) fn deploy_product_prod(home: &Path, werk_s: &str, role: &str, card: u64, trace: &str,
                                  product: &str, landed: Option<&str>) -> R<String> {
    let die = |reason: &str, msg: String| crate::died(home, role, card, trace, reason, msg);
    let (binary, cdhash) = crate::product_env::bundled_product(werk_s).map_err(|e| die("no-product-in-bundle", e))?;
    let name = Path::new(&binary).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let commit = match landed {
        Some("") => return Err(die("landed-commit-missing", "the land passed an empty landedCommit: nothing shipped".into())),
        Some(c) => c.to_string(),
        None => crate::run_env(Some(werk_s), &[], "git", &["-C", werk_s, "rev-parse", "HEAD"])
            .map(|h| h.trim().to_string()).map_err(|e| die("no-commit", e))?,
    };
    let root = product_root(product);
    let r = Release { binary: name.clone(), cdhash: cdhash.clone(), commit: commit.clone(), card };
    let (id, _) = ship_release(&root, product, &binary, &r, install_timeout()).map_err(|e| die("product-install-refused", e))?;
    // Kade 10:47 — a deploy under the tests' seam is never mistaken for a real one
    let seam = account_seam(&root, product).map(|a| format!(",\"seam\":\"{a}\"")).unwrap_or_default();
    crate::jsonl(home, role, card, trace, "deploy.completed", &format!(
        ",\"target\":\"canonical\",\"deployed\":\"{name}={cdhash}\",\"product\":\"{product}\",\"release\":\"{id}\",\"commit\":\"{commit}\"{seam}"));
    Ok(format!("{name}={cdhash} target=canonical (product {product}, release {id}, installed by its own account at {root})"))
}

// ---- the installer's side (src/bin/product-installer.rs is its thin shell) ----

/// The installer's settings, from its launchd plist: the restart and health commands
/// (whitespace-split argv), and how long health is retried.
pub struct Installer {
    pub root: String,
    pub restart: Vec<String>,
    pub health: Vec<String>,
    pub health_timeout: Duration,
}

fn run_ok(argv: &[String]) -> bool {
    argv.split_first().map(|(p, a)| std::process::Command::new(p).args(a).status().map(|s| s.success()).unwrap_or(false)).unwrap_or(false)
}

fn healthy(inst: &Installer) -> bool {
    let t = Instant::now();
    loop {
        if run_ok(&inst.health) { return true; }
        if t.elapsed() >= inst.health_timeout { return false; }
        sleep(Duration::from_millis(500));
    }
}

/// Act on one release; Ok(installed receipt text) or Err(why refused). The binary is
/// swapped back on any failure after the swap.
fn install_one(inst: &Installer, id: &str) -> R<String> {
    let root = inst.root.as_str();
    let r = parse_release(&fs::read_to_string(inbox_file(root, id, "tsv")).map_err(|e| format!("read release: {e}"))?)?;
    let src = inbox_file(root, id, "bin");
    // the same reader the bundle's hash was taken with
    let got = crate::signed_cdhash(&src.to_string_lossy()).map_err(|e| format!("{}: {e}", src.display()))?;
    if got != r.cdhash {
        return Err(format!("cdhash mismatch: the release names {}, its binary is {got}", r.cdhash));
    }
    let bin = dir(root, BIN);
    let live = bin.join(&r.binary);
    let prev = bin.join(format!("{}.prev", r.binary));
    let bytes = fs::read(&src).map_err(|e| format!("read {}: {e}", src.display()))?;
    let had_prev = live.exists();
    if had_prev { fs::rename(&live, &prev).map_err(|e| format!("keep previous: {e}"))?; }
    if let Err(e) = write_whole(&live, &bytes, 0o755) {
        if had_prev { let _ = fs::rename(&prev, &live); }
        return Err(e);
    }
    if run_ok(&inst.restart) && healthy(inst) {
        return Ok(format!("cdhash\t{}\nbinary\t{}\ncommit\t{}\ncard\t{}\n", r.cdhash, r.binary, r.commit, r.card));
    }
    let back = if had_prev {
        let _ = fs::rename(&prev, &live);
        let up = run_ok(&inst.restart) && healthy(inst);
        format!("rolled back to the previous binary ({})", if up { "healthy" } else { "NOT healthy" })
    } else {
        let _ = fs::remove_file(&live);
        "no previous binary to roll back to".to_string()
    };
    Err(format!("{} after restart did not pass its health check within {:?}; {back}", r.binary, inst.health_timeout))
}

/// One run of the installer: every pending release in order, each answered with a receipt.
/// Returns one line per release acted on.
pub fn install_pending(inst: &Installer) -> Vec<String> {
    let mut out = Vec::new();
    for id in pending(&inst.root) {
        let (kind, text) = match install_one(inst, &id) {
            Ok(t) => ("installed", t),
            Err(why) => ("refused", format!("{why}\n")),
        };
        let line = match write_whole(&receipt_path(&inst.root, &id, kind), text.as_bytes(), 0o640) {
            Ok(()) => format!("{id} {kind}: {}", text.lines().next().unwrap_or("")),
            Err(e) => format!("{id} {kind}, but the receipt could not be written: {e}"),
        };
        out.push(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rel() -> Release {
        Release { binary: "wine-diary-api".into(), cdhash: "abc".into(), commit: "0123456789abcdef".into(), card: 4522 }
    }

    /// The files under `d` (recursively).
    fn files_in(d: &Path, out: &mut Vec<PathBuf>) {
        for e in fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() { files_in(&p, out) } else { out.push(p) }
        }
    }

    /// NEGATIVE PROOF (Kade 10:47): the seams are the tests' only. No pipeline workflow,
    /// no chorus launch file (chorus-runner's env) and no platform config (dagu.yaml) sets them.
    #[test]
    fn no_pipeline_runner_or_config_sets_the_product_seams() {
        // #4030 — read at run time (cargo sets it for tests), never baked in at compile time
        let platform = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR")).join("../..");
        for sub in ["pipelines", "scripts/launchagents-canonical", "config"] {
            let mut files = Vec::new();
            files_in(&platform.join(sub), &mut files);
            assert!(!files.is_empty(), "nothing read under platform/{sub}: the check would pass on nothing");
            for f in files {
                let text = String::from_utf8_lossy(&fs::read(&f).unwrap_or_default()).into_owned();
                for seam in ["CHORUS_PRODUCT_ROOT", "CHORUS_PRODUCT_ACCOUNT"] {
                    assert!(!text.contains(seam), "{} sets {seam}", f.display());
                }
            }
        }
        // the check sees a seam where one is set
        let t = std::env::temp_dir().join(format!("seam-np-{}", std::process::id()));
        fs::create_dir_all(&t).unwrap();
        fs::write(t.join("x.yaml"), "env:\n  - CHORUS_PRODUCT_ACCOUNT=chorus-silas\n").unwrap();
        let mut files = Vec::new();
        files_in(&t, &mut files);
        assert!(files.iter().any(|f| fs::read_to_string(f).unwrap().contains("CHORUS_PRODUCT_ACCOUNT")));
        let _ = fs::remove_dir_all(&t);
    }

    #[test]
    fn a_release_reads_back_as_written() {
        assert_eq!(parse_release(&release_tsv(&rel())).unwrap(), rel());
    }

    /// NEGATIVE PROOF: a binary named as a path, or a missing field, is refused.
    #[test]
    fn a_path_for_a_binary_or_a_missing_field_is_refused() {
        let bad = release_tsv(&rel()).replace("wine-diary-api", "../../bin/sh");
        assert!(parse_release(&bad).unwrap_err().contains("plain file name"));
        assert!(parse_release("binary\tx\ncdhash\tabc\ncard\t1\n").unwrap_err().contains("no commit"));
    }

    #[test]
    fn a_receipt_is_green_only_from_the_account_and_for_the_same_cdhash() {
        let r = "cdhash\tabc\nbinary\twine-diary-api\n";
        assert_eq!(receipt_verdict(r, 501, 501, "abc"), Ok(()));
        // NEGATIVE PROOF: Chorus wrote it (another uid), or another binary was installed
        assert!(receipt_verdict(r, 502, 501, "abc").unwrap_err().contains("not the product account"));
        assert!(receipt_verdict(r, 501, 501, "zzz").unwrap_err().contains("installed cdhash abc"));
        assert!(receipt_verdict("binary\tx\n", 501, 501, "abc").is_err());
    }

    /// NEGATIVE PROOF (Kade/Wren 11:07): a seam on the real root is ignored, however written.
    #[test]
    fn the_seam_never_applies_to_the_real_root() {
        let seam = || Some("jeffbridwell".to_string());
        assert_eq!(seam_applies("/tmp/fixture/acct", "wine-diary", seam()).as_deref(), Some("jeffbridwell"));
        assert_eq!(seam_applies("/Users/wine-diary", "wine-diary", seam()), None);
        assert_eq!(seam_applies("/Users/wine-diary/", "wine-diary", seam()), None);
        assert_eq!(seam_applies("/Users/wine-diary/x", "wine-diary", seam()), None, "under the real root");
        assert!(seam_applies("/Users/wine-diary-fixture", "wine-diary", seam()).is_some(), "a sibling name is not under it");
        assert_eq!(seam_applies("/tmp/fixture/acct", "wine-diary", Some(" ".into())), None, "blank is no seam");
        // a symlink to the real root is the real root
        let real = std::env::temp_dir().join(format!("seam-real-{}", std::process::id()));
        fs::create_dir_all(&real).unwrap();
        let link = real.with_extension("link");
        let _ = fs::remove_file(&link);
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let r = real.to_str().unwrap();
        assert_eq!(seam_applies_at(link.to_str().unwrap(), r, seam()), None, "a symlink to the real root");
        fs::create_dir_all(real.join("x")).unwrap();
        assert_eq!(seam_applies_at(link.join("x").to_str().unwrap(), r, seam()), None, "under it, through the symlink");
        assert!(seam_applies_at("/tmp/elsewhere", r, seam()).is_some(), "control: another root keeps the seam");
        let _ = fs::remove_file(&link);
        let _ = fs::remove_dir_all(&real);
    }

    /// NEGATIVE PROOF (Kade 10:46): only the product's own account owns its bin/; root and
    /// Jeff are refused even when named as the expected account.
    #[test]
    fn only_the_products_own_account_may_own_bin() {
        assert_eq!(account_refusal("wine-diary", "wine-diary", false), None);
        assert!(account_refusal("someone", "wine-diary", false).unwrap().contains("not the product's own account"));
        assert!(account_refusal("root", "root", true).unwrap().contains("never runs as root"));
        assert!(account_refusal("jeffbridwell", "wine-diary", false).unwrap().contains("never runs as Jeff"));
        assert!(account_refusal("jeffbridwell", "jeffbridwell", false).unwrap().contains("never runs as Jeff"));
        assert_eq!(account_refusal("jeffbridwell", "jeffbridwell", true), None, "the tests' runner in the pipeline");
        // a chorus role account: refused unless the seam names exactly it
        assert!(account_refusal("chorus-silas", "wine-diary", false).unwrap().contains("chorus role account"));
        assert!(account_refusal("chorus-silas", "chorus-silas", false).unwrap().contains("chorus role account"));
        assert!(account_refusal("chorus-kade", "chorus-silas", true).unwrap().contains("chorus role account"));
        assert_eq!(account_refusal("chorus-silas", "chorus-silas", true), None);
    }
}
