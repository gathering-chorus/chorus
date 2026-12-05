// #5065 AC8 — the product account and its installer's receipts, read ONE way by every verb:
// werk-deploy ships a release and waits for its receipt (product_release.rs), and borg-prove
// reads what a product is running from the newest installed receipt. The product's bin/ is
// 0700 to its own account, so a chorus account can never codesign the running binary: the
// receipt, owned by that account and naming the cdhash it installed after a health check, is
// the reading. Source-included (like target_werk.rs); std only, every path fully qualified.
//
// Layout under the account's root `/Users/<product>` (#4522 AC13):
//   bin/       (product 0700) the installed binary; its owner is the product account
//   receipts/  (product:chorus 0750) `<ms>-<commit12>.installed` | `.refused`

/// The product account's root: `/Users/<product>`. CHORUS_PRODUCT_ROOT is the tests'
/// fixture account and nothing else sets it.
pub fn product_root(product: &str) -> String {
    std::env::var("CHORUS_PRODUCT_ROOT").ok().filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("/Users/{product}"))
}

/// One `key\tvalue` field of a release or receipt. Pure.
pub fn receipt_field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().find_map(|l| l.strip_prefix(key).and_then(|v| v.strip_prefix('\t'))).map(str::trim)
}

/// The account the product runs as at `root`: the product's name, or the tests' seam.
pub fn expected_account(root: &str, product: &str) -> String {
    account_seam(root, product).unwrap_or_else(|| product.to_string())
}

/// The tests' seam (CHORUS_PRODUCT_ACCOUNT: their fixture account is the test runner), honoured
/// only on a fixture root. On the real root `/Users/<product>` it is ignored, so a seam left in a
/// shell or set by `launchctl setenv` can never open the real diary (Kade/Wren 11:07).
pub fn account_seam(root: &str, product: &str) -> Option<String> {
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
    let under = |a: &std::path::Path, b: &std::path::Path| a.starts_with(b);
    let is_real = under(std::path::Path::new(root), std::path::Path::new(real))
        || matches!((std::fs::canonicalize(root), std::fs::canonicalize(real)), (Ok(a), Ok(b)) if under(&a, &b));
    (!is_real).then_some(seam)
}

/// #4522 (Kade 10:46) — may bin/'s owner be taken as the product's account? Only the
/// expected account passes. Root never does. Jeff's own account and a chorus role account
/// (`chorus-*`, the deployer) only when `seam` names that exact account: the tests' fixture
/// account is the test runner; no pipeline, launch file or config sets the seam. Pure.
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
pub fn check_account(root: &str, product: &str) -> Result<u32, String> {
    use std::os::unix::fs::MetadataExt;
    let expected = expected_account(root, product);
    let uid = std::fs::metadata(std::path::Path::new(root).join("bin")).map(|m| m.uid())
        .map_err(|e| format!("{root}/bin: {e} — the product's account is not set up (its one root step)"))?;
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
pub fn receipt_verdict(receipt: &str, receipt_uid: u32, account_uid: u32, want_cdhash: &str) -> Result<(), String> {
    if receipt_uid != account_uid {
        return Err(format!("the receipt is owned by uid {receipt_uid}, not the product account (uid {account_uid}): not the installer's answer"));
    }
    match receipt_field(receipt, "cdhash") {
        Some(h) if h == want_cdhash => Ok(()),
        Some(h) => Err(format!("the installer installed cdhash {h}, the release was {want_cdhash}")),
        None => Err("the receipt names no cdhash".to_string()),
    }
}

/// The release time of a receipt id `<ms>-<commit12>`, as a number (Borg Queen 16:54: sorted
/// numerically, never as text). None for a name that is not a receipt id. Pure.
pub fn receipt_ms(id: &str) -> Option<u128> {
    id.split_once('-').and_then(|(ms, rest)| (!rest.is_empty()).then_some(ms)).and_then(|ms| ms.parse().ok())
}

/// #5065 AC8 — what the product is running: the newest `installed` receipt for `binary`
/// under `root`, owned by the product's own account (the owner of bin/, checked as the deploy
/// checks it). Returns (release id, cdhash). Err names why it cannot be read.
pub fn running_from_receipts(root: &str, product: &str, binary: &str) -> Result<(String, String), String> {
    use std::os::unix::fs::MetadataExt;
    let account_uid = check_account(root, product)?;
    let dir = std::path::Path::new(root).join("receipts");
    let mut newest: Option<(u128, String, String)> = None;
    for e in std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(id) = name.strip_suffix(".installed") else { continue };
        let Some(ms) = receipt_ms(id) else { continue };
        let text = std::fs::read_to_string(e.path()).map_err(|err| format!("{}: {err}", e.path().display()))?;
        if receipt_field(&text, "binary") != Some(binary) { continue; }
        let uid = e.metadata().map(|m| m.uid()).map_err(|err| err.to_string())?;
        if uid != account_uid {
            return Err(format!("receipt {name} is owned by uid {uid}, not the product account (uid {account_uid})"));
        }
        let cdhash = receipt_field(&text, "cdhash").filter(|h| !h.is_empty())
            .ok_or_else(|| format!("receipt {name} names no cdhash"))?.to_string();
        if newest.as_ref().is_none_or(|(m, _, _)| ms > *m) {
            newest = Some((ms, id.to_string(), cdhash));
        }
    }
    newest.map(|(_, id, h)| (id, h)).ok_or_else(|| format!("no installed receipt for {binary} in {}", dir.display()))
}
