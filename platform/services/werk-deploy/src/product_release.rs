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

// #5065 AC8 — the account and receipt rules, one copy shared with borg-prove: product_root,
// receipt_field, expected_account, account_seam, seam_applies(_at), account_refusal,
// check_account, receipt_verdict, receipt_ms, running_from_receipts
include!("../../shared/product_receipt.rs");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub binary: String,
    pub cdhash: String,
    pub commit: String,
    pub card: u64,
    /// #5078 AC2 — the sha256 of `<id>.page.tar` (the product's built web/dist), when it has a
    /// page: the installer unpacks it into `<root>/web` and names the digest in its receipt.
    pub page: Option<String>,
}

/// `<id>.tsv`: one `key\tvalue` line each. Pure.
pub fn release_tsv(r: &Release) -> String {
    let page = r.page.as_ref().map(|p| format!("page\t{p}\n")).unwrap_or_default();
    format!("binary\t{}\ncdhash\t{}\ncommit\t{}\ncard\t{}\n{page}", r.binary, r.cdhash, r.commit, r.card)
}

/// #5078 AC2 — where the installer puts the page: `<root>/web` (the model's server.static_dir).
pub const WEB: &str = "web";

/// #5078 AC2 — Jeff's one root step after a land that first ships a page (Kade 16:45): the
/// account's installer is its own (Chorus cannot replace it), so an older one installs the
/// binary and ignores the page. Exact and idempotent; the deploy names it when it is needed.
pub fn installer_upgrade_command(product: &str) -> String {
    format!("bash ~/CascadeProjects/chorus/platform/scripts/install-product-installer {product}")
}

/// Read a release. A binary name that is a path, or any missing field, is refused. Pure.
pub fn parse_release(text: &str) -> R<Release> {
    let need = |k: &str| receipt_field(text, k).filter(|v| !v.is_empty()).ok_or_else(|| format!("the release names no {k}"));
    let binary = need("binary")?.to_string();
    if binary.contains('/') || binary.starts_with('.') {
        return Err(format!("the release's binary '{binary}' is not a plain file name"));
    }
    let card = need("card")?.parse().map_err(|_| "the release's card is not a number".to_string())?;
    let page = receipt_field(text, "page").filter(|v| !v.is_empty()).map(str::to_string);
    Ok(Release { binary, cdhash: need("cdhash")?.to_string(), commit: need("commit")?.to_string(), card, page })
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
/// #5197 — write every file of one drop whole OUTSIDE inbox/, then move them into inbox/ in order,
/// the manifest (`.tsv`) last. The installer is woken by any change under inbox/ (launchd WatchPaths;
/// Silas measured 12-31 that a write in a sub-folder of inbox/ wakes it too). Writing a 19 MB
/// `.bin.part` straight into inbox/ woke it before the manifest existed; it found nothing whole,
/// exited, and the rest of the drop did not wake it again for minutes (12-31: drop 15:00:17,
/// installed 15:03:42, deploy gave up at 15:02). Now inbox/ changes only in the final burst of
/// renames, so the one wake finds the drop whole. The staging folder is the deployer's own temp
/// folder; it must share inbox/'s filesystem so each move is a rename, and a different one is refused.
fn place_drop(inbox: &Path, files: &[(PathBuf, &[u8], u32)]) -> R<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    // a fresh, private folder: create_dir refuses one that already exists (a folder or a symlink
    // another account planted), and 0700 keeps the staged binary and manifest out of anyone else's reach
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let staging = std::env::temp_dir().join(format!("chorus-drop-{}-{}-{nanos}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    fs::create_dir(&staging).map_err(|e| format!("create {}: {e}", staging.display()))?;
    fs::set_permissions(&staging, fs::Permissions::from_mode(0o700)).map_err(|e| format!("chmod {}: {e}", staging.display()))?;
    let placed = (|| -> R<()> {
        let dev = |p: &Path| fs::metadata(p).map(|m| m.dev()).map_err(|e| format!("stat {}: {e}", p.display()));
        if dev(&staging)? != dev(inbox)? {
            return Err(format!("{} is not on {}'s filesystem: a drop must be moved in by rename, never copied", staging.display(), inbox.display()));
        }
        let mut staged = Vec::new();
        for (dest, bytes, mode) in files {
            let name = dest.file_name().ok_or_else(|| format!("{} has no file name", dest.display()))?;
            let s = staging.join(name);
            write_whole(&s, bytes, *mode)?;
            staged.push((s, dest));
        }
        let mut placed: Vec<&PathBuf> = Vec::new();
        for (s, dest) in staged {
            if let Err(e) = fs::rename(&s, dest) {
                // a drop that stops partway leaves nothing behind in inbox/: no orphan .bin without its manifest
                for p in placed { let _ = fs::remove_file(p); }
                return Err(format!("rename {} -> {}: {e}", s.display(), dest.display()));
            }
            placed.push(dest);
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&staging);
    placed
}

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

/// Chorus's side, step 1 — drop the release: the binary (and the page's tar, #5078), then the
/// manifest that marks it whole. Answered releases are cleared from inbox/ first (Chorus owns those files).
pub fn stage_release(root: &str, id: &str, src_binary: &str, r: &Release) -> R<()> {
    stage_release_with_page(root, id, src_binary, None, r)
}

pub fn stage_release_with_page(root: &str, id: &str, src_binary: &str, page_tar: Option<&str>, r: &Release) -> R<()> {
    let inbox = dir(root, INBOX);
    if !inbox.is_dir() {
        return Err(format!("{} does not exist: the product's account is not set up (its one root step)", inbox.display()));
    }
    let bytes = fs::read(src_binary).map_err(|e| format!("read {src_binary}: {e}"))?;
    let page = match page_tar { Some(tar) => Some(fs::read(tar).map_err(|e| format!("read {tar}: {e}"))?), None => None };
    let tsv = release_tsv(r);
    let mut files: Vec<(PathBuf, &[u8], u32)> = vec![(inbox_file(root, id, "bin"), &bytes, 0o755)];
    if let Some(p) = &page { files.push((inbox_file(root, id, "page.tar"), p, 0o644)); }
    files.push((inbox_file(root, id, "tsv"), tsv.as_bytes(), 0o644));
    place_drop(&inbox, &files)?;
    clear_answered(root, &inbox, id);
    Ok(())
}

/// Answered releases are cleared from inbox/ (Chorus owns those files) — AFTER the new drop is in
/// place (#5197 review): clearing first changed inbox/ and woke the installer before the drop existed.
/// A wake these removals cause afterwards is harmless: a receipted release is never acted on twice.
/// The drop just placed (`keep`) is never cleared, even if the installer has already answered it.
fn clear_answered(root: &str, inbox: &Path, keep: &str) {
    for e in fs::read_dir(inbox).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if let Some(old) = name.strip_suffix(".tsv").or_else(|| name.strip_suffix(".bin")).or_else(|| name.strip_suffix(".page.tar"))
            .or_else(|| name.strip_suffix(".data.trig")) {
            if old != keep && has_receipt(root, old) { let _ = fs::remove_file(e.path()); }
        }
    }
}

/// #5078 AC2 — a release that shipped a page is green only when the receipt names the same page
/// digest. A receipt with none came from an installer older than the page (Kade 16:45): refused
/// by name, with the one command that upgrades it, never a silent wait.
pub fn page_verdict(receipt: &str, want_page: Option<&str>, product: &str) -> R<()> {
    let Some(want) = want_page else { return Ok(()) };
    match receipt_field(receipt, "page") {
        Some(got) if got == want => Ok(()),
        Some(got) => Err(format!("the installer unpacked page {got}, the release shipped {want}")),
        None => Err(format!("the binary is installed but the page is not: the account's product-installer predates pages (#5078). Jeff's one root step, then retry the land: {}",
            installer_upgrade_command(product))),
    }
}

/// Chorus's side, step 3 — wait for the installer's answer. Ok(receipt) only for a verified install.
pub fn wait_receipt(root: &str, id: &str, want_cdhash: &str, want_page: Option<String>, product: &str, account_uid: u32, timeout: Duration) -> R<String> {
    let t = Instant::now();
    loop {
        if let Ok(why) = fs::read_to_string(receipt_path(root, id, "refused")) {
            return Err(format!("the product installer refused release {id}: {}", why.trim()));
        }
        let ok = receipt_path(root, id, "installed");
        if let (Ok(text), Ok(meta)) = (fs::read_to_string(&ok), fs::metadata(&ok)) {
            receipt_verdict(&text, meta.uid(), account_uid, want_cdhash)?;
            page_verdict(&text, want_page.as_deref(), product)?;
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
    ship_release_with_page(root, product, src_binary, None, r, timeout)
}

/// #5078 AC2 — the same, with the product's page tar beside the binary (`r.page` its digest).
pub fn ship_release_with_page(root: &str, product: &str, src_binary: &str, page_tar: Option<&str>, r: &Release, timeout: Duration) -> R<(String, String)> {
    let account_uid = check_account(root, product)?;
    let id = release_id(&r.commit);
    stage_release_with_page(root, &id, src_binary, page_tar, r)?;
    let receipt = wait_receipt(root, &id, &r.cdhash, r.page.clone(), product, account_uid, timeout)?;
    Ok((id, receipt))
}

/// #5078 AC2 — the product's built page as one tar of web/dist's contents, and its sha256:
/// what the release ships and the receipt must name. None when the product has no page.
pub fn page_tarball(werk_s: &str, out_dir: &str) -> R<Option<(String, String)>> {
    let Some(dist) = crate::product_env::product_page(werk_s) else { return Ok(None) };
    if !Path::new(&dist).is_dir() {
        return Err(format!("{dist} is absent: werk-build builds web/dist before the deploy"));
    }
    fs::create_dir_all(out_dir).map_err(|e| format!("mkdir {out_dir}: {e}"))?;
    let tar = format!("{}/page.tar", out_dir.trim_end_matches('/'));
    let ok = std::process::Command::new("/usr/bin/tar").args(["-cf", &tar, "-C", &dist, "."]).status()
        .map(|s| s.success()).unwrap_or(false);
    if !ok { return Err(format!("could not tar {dist}")); }
    let digest = crate::file_sha256(&tar).ok_or_else(|| format!("could not hash {tar}"))?;
    Ok(Some((tar, digest)))
}

// ---- #5078 AC2 — the public route, from the model, into the tunnel's ingress ----

/// The route a product's model declares: public.host, public.path, and the port of server.bind
/// (no port key of its own to drift), read from the generated api/src/model.rs SETTINGS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicRoute { pub host: String, pub path: String, pub port: u16 }

pub fn model_route(werk_s: &str) -> R<Option<PublicRoute>> {
    // no generated model: no route declared (the account and bundle checks refuse what cannot ship)
    let Some(set) = crate::product_env::generated_settings(werk_s)? else { return Ok(None) };
    let get = |k: &str| set.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let (Some(host), Some(path)) = (get("public.host"), get("public.path")) else { return Ok(None) };
    let bind = get("server.bind").ok_or("the model declares a public route but no server.bind")?;
    let port = bind.rsplit(':').next().and_then(|p| p.parse().ok()).ok_or_else(|| format!("server.bind '{bind}' names no port"))?;
    if !path.starts_with('/') || path.len() < 2 || path.contains(['(', ')', '*', '$', '^', ' ']) {
        return Err(format!("public.path '{path}' is not a plain /<prefix>"));
    }
    Ok(Some(PublicRoute { host, path, port }))
}

/// #5079 AC1 — the product's own sign-in host, from the same model: identity.issuer's host,
/// whole host (path ""), to identity.bind's port. None when the model declares no identity.bind
/// (no sign-in server of its own). The host must be a subdomain of public.host, so a sign-in on
/// another site's domain (lightlifeurbangardens.com) is refused before anything ships, and the
/// port must not be server.bind's.
pub fn identity_route(werk_s: &str) -> R<Option<PublicRoute>> {
    let Some(set) = crate::product_env::generated_settings(werk_s)? else { return Ok(None) };
    let get = |k: &str| set.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let Some(bind) = get("identity.bind") else { return Ok(None) };
    let issuer = get("identity.issuer").ok_or("the model declares identity.bind but no identity.issuer")?;
    let host = issuer.strip_prefix("https://").and_then(|r| r.split('/').next())
        .filter(|h| !h.is_empty() && !h.contains([':', '@', ' ', '*']))
        .ok_or_else(|| format!("identity.issuer '{issuer}' is not an https://<host>/ URL"))?.to_string();
    let public = get("public.host").ok_or("the model declares identity.bind but no public.host")?;
    if !host.ends_with(&format!(".{public}")) {
        return Err(format!("identity.issuer host {host} is not a subdomain of the product's public host {public}"));
    }
    let port: u16 = bind.rsplit(':').next().and_then(|p| p.parse().ok()).ok_or_else(|| format!("identity.bind '{bind}' names no port"))?;
    if get("server.bind").and_then(|b| b.rsplit(':').next().and_then(|p| p.parse::<u16>().ok())) == Some(port) {
        return Err(format!("identity.bind port {port} is the API's own server.bind"));
    }
    Ok(Some(PublicRoute { host, path: String::new(), port }))
}

/// #5079 AC2 — the running sign-in server must already serve the model's issuer: its base URL is
/// set in its LaunchAgent (Jeff's gui domain, which a deploy cannot write), so a deploy reads the
/// live discovery issuer and refuses a mismatch by name rather than routing to a server that would
/// mint tokens for the old host. Pure: `live` is the discovery document's issuer, None when unread.
pub fn signin_issuer_refused(model_issuer: &str, live: Option<&str>) -> Option<String> {
    let norm = |u: &str| u.trim_end_matches('/').to_string();
    match live {
        None => Some(format!("the sign-in server gave no discovery issuer, so its base URL cannot be checked against identity.issuer {model_issuer}")),
        Some(l) if norm(l) != norm(model_issuer) => Some(format!(
            "the sign-in server's base URL is {l} but the model's identity.issuer is {model_issuer}: change CSS_BASE_URL in its LaunchAgent (a Jeff step) before this deploy")),
        _ => None,
    }
}

/// The live issuer the sign-in server on `port` reports for `host` (CSS answers 500 to a bare
/// 127.0.0.1 request: the Host header puts it in its identifier space).
pub fn live_issuer(port: u16, host: &str) -> Option<String> {
    let o = std::process::Command::new("/usr/bin/curl").args(["-s", "--max-time", "10", "-H", &format!("Host: {host}"),
        "-H", "X-Forwarded-Proto: https", &format!("http://127.0.0.1:{port}/.well-known/openid-configuration")]).output().ok()?;
    let body = String::from_utf8_lossy(&o.stdout).into_owned();
    let v: serde_json::Value = serde_json::from_str(&body).ok()?;
    v.get("issuer")?.as_str().map(str::to_string)
}

/// Refuse a route whose port another chorus product binds (Kade 16:14: :3393 was principles-api,
/// so the row would have routed the diary to principles). `taken` are the chorus model's
/// server.bind ports; an empty list means the chorus model was not read, which fails, never passes.
pub fn route_port_refused(route: &PublicRoute, taken: &[u16]) -> Option<String> {
    if taken.is_empty() { return Some("the chorus model's server.bind ports were not read: no chorus checkout".into()); }
    taken.contains(&route.port).then(|| format!("port {} is another chorus product's server.bind", route.port))
}

/// Every server.bind port the chorus model at `chorus_root` gives its own products.
pub fn chorus_ports(chorus_root: &str) -> Vec<u16> {
    let o = std::process::Command::new("git").args(["-C", chorus_root, "grep", "-h", "-E", "propertyKey \"server.bind\" ; chorus:propertyValue", "--", "*.ttl"]).output();
    let text = o.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let mut ports: Vec<u16> = text.lines().filter_map(|l| l.split("propertyValue \"").nth(1)?.split('"').next()?.rsplit(':').next()?.parse().ok()).collect();
    // #5079 AC1 (Silas 07:44) — and the Chorus sign-in server's port, which no chorus model row
    // names: com.security.css takes it from shared-security/bin/start.sh (PORT=${CSS_PORT:-3001}),
    // another repo; the canonical com.gathering.css plist that says -p 3001 is retired, so reading
    // it would pass for the wrong reason. A constant until the model carries the row.
    // only beside ports the model scan read: an unread chorus model stays empty, which refuses
    if !ports.is_empty() { ports.push(CHORUS_SIGNIN_PORT); }
    ports.sort(); ports.dedup();
    ports
}

/// The Chorus sign-in server's port (shared-security/bin/start.sh's default; see chorus_ports).
pub const CHORUS_SIGNIN_PORT: u16 = 3001;

/// The tunnel's ingress rule for a route. Pure.
pub fn ingress_rule(r: &PublicRoute, product: &str) -> String {
    if r.path.is_empty() {
        // #5079 — a whole-host rule (the product's sign-in host): no path line
        return format!("  # chorus #5079 — {host} IS {product}'s sign-in, from its model (identity.issuer, identity.bind).\n  \
                        # Generated by werk-deploy.\n  \
                        - hostname: {host}\n    service: http://127.0.0.1:{port}\n", host = r.host, port = r.port);
    }
    format!("  # chorus #5078 — {host}{path} IS {product}, from its model (public.host, public.path, server.bind).\n  \
             # Generated by werk-deploy; precedes the bare {host} rule — first match wins.\n  \
             - hostname: {host}\n    path: ^{path}(/.*)?$\n    service: http://127.0.0.1:{port}\n",
            host = r.host, path = r.path, port = r.port)
}

/// The config with the route's rule in place: None when it is already there (nothing to change,
/// so the tunnel is not restarted). The rule goes before the first rule for the same host (path
/// rules before the bare host), or before the final catch-all. Err when there is no ingress list. Pure.
pub fn with_ingress(config: &str, r: &PublicRoute, product: &str) -> R<Option<String>> {
    let want = if r.path.is_empty() {
        format!("- hostname: {}\n    service: http://127.0.0.1:{}", r.host, r.port)
    } else {
        format!("- hostname: {}\n    path: ^{}(/.*)?$\n    service: http://127.0.0.1:{}", r.host, r.path, r.port)
    };
    if config.contains(&want) { return Ok(None); }
    let lines: Vec<&str> = config.lines().collect();
    let start = lines.iter().position(|l| l.trim_end() == "ingress:").ok_or("the tunnel config has no ingress: list")?;
    let same = format!("- hostname: {}", r.host);
    // a stale rule for the same host and path (an old port) is replaced, not stacked
    let path_line = format!("path: ^{}(/.*)?$", r.path);
    let mut out: Vec<String> = Vec::new();
    // #5079 (gate-code note, Silas 08:55) — a removed rule takes its own indented keys with it
    // (originRequest: and its children, nested lists included), up to a line no deeper than its dash or a blank line
    let indent = |l: &str| l.len() - l.trim_start().len();
    let rule_end = |h: usize, from: usize| -> usize {
        let dash = indent(lines[h]);
        let mut j = from;
        // a sibling rule's `- ` sits at the dash's own indent, so indent alone ends the rule; a
        // deeper `- ` is a list nested under one of its keys and stays with it (Silas 08:57)
        while j < lines.len() && !lines[j].trim().is_empty() && indent(lines[j]) > dash { j += 1; }
        j
    };
    let mut i = 0;
    while i < lines.len() {
        // #5079 — a whole-host rule's stale twin is the same host with no path line
        // #5079 (Silas 07:42) — and another host's whole-host rule to the same port is the
        // product's old sign-in host (wine-diary-id.lightlifeurbangardens.com): replaced too
        let old_host = r.path.is_empty() && i > start && lines[i].trim().starts_with("- hostname: ") && lines[i].trim() != same
            && lines.get(i + 1).is_some_and(|l| {
                let t = l.trim();
                t == format!("service: http://127.0.0.1:{}", r.port) || t == format!("service: http://localhost:{}", r.port)
                    || t == format!("service: http://127.0.0.1:{}/", r.port) || t == format!("service: http://localhost:{}/", r.port)
            });
        if old_host {
            i = rule_end(i, i + 2);
            while out.last().is_some_and(|l| l.trim_start().starts_with("# chorus #5079") || l.trim_start().starts_with("# Generated by werk-deploy")) { out.pop(); }
            continue;
        }
        let stale = if r.path.is_empty() {
            lines.get(i + 1).is_some_and(|l| l.trim_start().starts_with("service:")).then_some(2)
        } else {
            lines.get(i + 1).is_some_and(|l| l.trim() == path_line).then_some(3)
        };
        if let (true, Some(n)) = (i > start && lines[i].trim() == same, stale) {
            i = rule_end(i, i + n); // hostname, (path,) service of the stale rule, and its keys
            // and the generated comment that headed it, so a replace never stacks comments
            while out.last().is_some_and(|l| l.trim_start().starts_with("# chorus #5078") || l.trim_start().starts_with("# chorus #5079") || l.trim_start().starts_with("# Generated by werk-deploy")) { out.pop(); }
            continue;
        }
        out.push(lines[i].to_string());
        i += 1;
    }
    let at = out.iter().enumerate().skip(start + 1)
        .find(|(_, l)| l.trim() == same || l.trim() == "- service: http_status:404")
        .map(|(n, _)| n).ok_or("the ingress list has no rule for the host and no catch-all")?;
    // keep a comment block that heads the found rule above the new rule
    let mut at = at;
    while at > start + 1 && out[at - 1].trim_start().starts_with('#') { at -= 1; }
    let mut text = out[..at].join("\n");
    text.push('\n');
    text.push_str(&ingress_rule(r, product));
    text.push_str(&out[at..].join("\n"));
    if config.ends_with('\n') { text.push('\n'); }
    Ok(Some(text))
}

/// The binary the live tunnel runs (Jeff's com.cloudflare.tunnel).
pub const CLOUDFLARED: &str = "/opt/homebrew/bin/cloudflared";

/// What applying a route does to the outside world: check a written config, restart the tunnel,
/// and ask whether the public pages answer. Real ones in `tunnel_ops`; the tests count them.
pub struct TunnelOps<'a> {
    pub validate: &'a dyn Fn(&str) -> bool,
    pub reload: &'a dyn Fn() -> bool,
    pub answers: &'a dyn Fn() -> Option<String>,
}

/// #5078 AC2 (Kade 16:54) — put the route's rule into the tunnel config at `config_path`:
/// equal -> no write, no reload; absent or different -> write (the old kept as `.prev`), validate,
/// reload once, and check the public pages; any failure restores `.prev`, reloads once more and
/// refuses loudly. Returns what it did.
pub fn apply_ingress(config_path: &str, r: &PublicRoute, product: &str, ops: &TunnelOps) -> R<String> {
    let old = fs::read_to_string(config_path).map_err(|e| format!("read the tunnel config {config_path}: {e}"))?;
    let Some(new) = with_ingress(&old, r, product)? else { return Ok("ingress unchanged (no write, no reload)".into()) };
    let prev = format!("{config_path}.prev");
    fs::write(&prev, &old).map_err(|e| format!("keep {prev}: {e}"))?;
    fs::write(config_path, &new).map_err(|e| format!("write {config_path}: {e}"))?;
    let restore = |why: String| -> String {
        if let Err(e) = fs::write(config_path, &old) {
            return format!("{why}; the previous config could NOT be restored ({e}): it is kept at {prev}");
        }
        let back = (ops.reload)();
        format!("{why}; the previous config is restored and the tunnel {}", if back { "reloaded" } else { "did NOT reload" })
    };
    if !(ops.validate)(config_path) { return Err(restore("the new ingress did not validate".into())); }
    if !(ops.reload)() { return Err(restore("the tunnel did not restart".into())); }
    if let Some(down) = (ops.answers)() { return Err(restore(format!("after the reload {down} did not answer"))); }
    Ok(format!("ingress {}{} -> :{} written, tunnel reloaded, public pages answer", r.host, r.path, r.port))
}

/// The real tunnel: `cloudflared tunnel ingress validate`, `launchctl kickstart -k` of Jeff's
/// com.cloudflare.tunnel, and the public pages that must answer after (/, /go, the route).
pub fn tunnel_answers(r: &PublicRoute) -> Option<String> {
    let urls = ["https://lightlifeurbangardens.com/".to_string(), "https://lightlifeurbangardens.com/go/approvals".to_string(),
                format!("https://{}{}/", r.host, r.path)];
    for u in urls {
        let t = Instant::now();
        loop {
            let code = std::process::Command::new("/usr/bin/curl").args(["-s", "-o", "/dev/null", "-w", "%{http_code}", "--max-time", "10", &u]).output()
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
            if code.starts_with('2') || code.starts_with('3') || code == "401" { break; }
            if t.elapsed() > Duration::from_secs(60) { return Some(format!("{u} ({code})")); }
            sleep(Duration::from_secs(2));
        }
    }
    None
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
    // Kade 16:57 — the account is checked first: a deploy into an account not set up is refused
    // as that (#4522 AC13), before any page or route check can speak for it
    check_account(&root, product).map_err(|e| die("product-install-refused", e))?;
    // #5078 AC2 — the built page rides the release beside the binary
    let page = page_tarball(werk_s, &format!("{werk_s}/target/release-page")).map_err(|e| die("page-missing", e))?;
    let r = Release { binary: name.clone(), cdhash: cdhash.clone(), commit: commit.clone(), card, page: page.as_ref().map(|p| p.1.clone()) };
    // #5078 AC2 — the route is checked before anything ships: a taken port or no chorus checkout refuses
    let route = model_route(werk_s).map_err(|e| die("route-invalid", e))?;
    // #5079 AC1 — and the product's own sign-in host, checked the same way, before anything ships
    let identity = identity_route(werk_s).map_err(|e| die("identity-route-invalid", e))?;
    let routes: Vec<&PublicRoute> = route.iter().chain(identity.iter()).collect();
    let taken = chorus_ports(&home.to_string_lossy());
    for rt in &routes {
        if let Some(why) = route_port_refused(rt, &taken) { return Err(die("route-port-refused", why)); }
    }
    if let Some(idr) = &identity {
        let model_issuer = format!("https://{}/", idr.host);
        if let Some(why) = signin_issuer_refused(&model_issuer, live_issuer(idr.port, &idr.host).as_deref()) {
            return Err(die("signin-issuer-mismatch", why));
        }
    }
    // the tunnel's own preconditions too, so a deploy never installs and then finds it cannot route
    let config = format!("{}/.cloudflared/config.yml", std::env::var("HOME").unwrap_or_default());
    if !routes.is_empty() {
        // Kade 16:57 — the land's PATH has no /opt/homebrew/bin: the tunnel's own binary, by path,
        // and a missing one is its own refusal, never read as "the config did not validate"
        if !Path::new(CLOUDFLARED).is_file() {
            return Err(die("cloudflared-missing", format!("{CLOUDFLARED} is absent, so {name}'s route cannot be validated")));
        }
        let old = fs::read_to_string(&config).map_err(|e| die("ingress-refused", format!("read the tunnel config {config}: {e}")))?;
        let mut cfg = old;
        for rt in &routes {
            if let Some(next) = with_ingress(&cfg, rt, product).map_err(|e| die("ingress-refused", e))? { cfg = next; }
        }
    }
    let (id, _) = ship_release_with_page(&root, product, &binary, page.as_ref().map(|p| p.0.as_str()), &r, install_timeout())
        .map_err(|e| die("product-install-refused", e))?;
    let mut done: Vec<String> = Vec::new();
    for rt in &routes {
        let uid = String::from_utf8_lossy(&std::process::Command::new("/usr/bin/id").arg("-u").output().map(|o| o.stdout).unwrap_or_default()).trim().to_string();
        let validate = |p: &str| std::process::Command::new(CLOUDFLARED).args(["tunnel", "--config", p, "ingress", "validate"]).status().map(|s| s.success()).unwrap_or(false);
        let reload = || std::process::Command::new("/bin/launchctl").args(["kickstart", "-k", &format!("gui/{uid}/com.cloudflare.tunnel")]).status().map(|s| s.success()).unwrap_or(false);
        let answers = || tunnel_answers(rt);
        done.push(apply_ingress(&config, rt, product, &TunnelOps { validate: &validate, reload: &reload, answers: &answers })
            .map_err(|e| die("ingress-refused", format!("{name} is installed (release {id}) but its route {}{} is not: {e}", rt.host, rt.path)))?);
    }
    let ingress = if done.is_empty() { "no public route declared".to_string() } else { done.join("; ") };
    crate::emit_spine(home, "deploy.ingress", role, card, trace, &[("product", product), ("ingress", &ingress)]);
    // #5065 AC8 — the Deployment row borg-verify-in-prod reads, from the verified receipt's
    // cdhash (the product's bin/ is its own account's: no chorus account can codesign it).
    // A row that cannot be written fails the deploy (Borg Queen 16:54): a land must never
    // read green with no manifest for what it shipped.
    let door = std::env::var("CHORUS_DOOR").unwrap_or_else(|_| "http://127.0.0.1:3360".to_string());
    let machine = std::env::var("CHORUS_MACHINE").unwrap_or_else(|_| "library".to_string());
    let sha256 = crate::file_sha256(&binary).unwrap_or_default();
    let previous = crate::latest_deployment_for_binary(&door, &name);
    let dep = crate::post_deployment_manifest(&door, crate::resolve_deployer_token(home).as_deref(), card, &commit,
        &name, &cdhash, &sha256, role, &machine, previous.as_deref(), None)
        .map_err(|e| die("deployment-manifest-failed", format!("{name} is installed (release {id}) but its Deployment row was not written: {e}")))?;
    crate::emit_spine(home, "deployment.manifest.posted", role, card, trace,
        &[("crate", &name), ("deployment_id", &dep), ("cdhash", &cdhash), ("rollback", "false")]);
    // #5166 AC2 — ship the product's data drop (the regenerate's output in target/release-data) to its
    // prod inbox LAST, once the binary, its route and the Deployment row are all in place. If this ship
    // fails the deploy returns red, but the binary is already installed, routed and recorded in its
    // Deployment row — never left un-routed or unrecorded; only the data drop is outstanding. Nothing
    // retries it on its own: re-running the deploy re-ships it (the build's drop is still in
    // target/release-data). Nothing ships when the build made no drop; the installer loads it at the
    // API's next start (drops.rs).
    if let Some((data_id, _)) = deploy_product_data(&root, product, product_data_drop(werk_s).as_deref(), card, data_timeout())
        .map_err(|e| die("product-data-drop-refused", e))?
    {
        crate::emit_spine(home, "deploy.data", role, card, trace, &[("product", product), ("drop", &data_id)]);
    }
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
    // #5078 AC2 — the page, checked and unpacked beside the live one before anything is swapped
    let page = match &r.page {
        Some(want) => Some(unpack_page(root, id, want)?),
        None => None,
    };
    let bin = dir(root, BIN);
    let live = bin.join(&r.binary);
    let prev = bin.join(format!("{}.prev", r.binary));
    let bytes = fs::read(&src).map_err(|e| format!("read {}: {e}", src.display()))?;
    // the page goes live first (swap_page undoes itself on failure), so a page that cannot be put
    // live refuses before the binary is touched; a binary that cannot be written puts the page back
    let swapped_page = match &page { Some(new) => Some(swap_page(root, new)?), None => None };
    let had_prev = live.exists();
    let kept = if had_prev { fs::rename(&live, &prev).map_err(|e| format!("keep previous: {e}")) } else { Ok(()) };
    if let Err(e) = kept.and_then(|_| write_whole(&live, &bytes, 0o755)) {
        if had_prev && !live.exists() { let _ = fs::rename(&prev, &live); }
        if let Some(had_old) = swapped_page { unswap_page(root, had_old); }
        return Err(e);
    }
    if run_ok(&inst.restart) && healthy(inst) {
        let page_line = r.page.as_ref().map(|p| format!("page\t{p}\n")).unwrap_or_default();
        return Ok(format!("cdhash\t{}\nbinary\t{}\ncommit\t{}\ncard\t{}\n{page_line}", r.cdhash, r.binary, r.commit, r.card));
    }
    if let Some(had_old) = swapped_page { unswap_page(root, had_old); }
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

/// #5078 AC2 — check `<id>.page.tar` against the release's digest and unpack it into a fresh
/// `<root>/web.new`. Returns that folder; nothing live is touched yet.
fn unpack_page(root: &str, id: &str, want: &str) -> R<PathBuf> {
    let tar = inbox_file(root, id, "page.tar");
    let got = crate::file_sha256(&tar.to_string_lossy()).ok_or_else(|| format!("the release names page {want} but {} is missing", tar.display()))?;
    if got != want {
        return Err(format!("page digest mismatch: the release names {want}, its tar is {got}"));
    }
    // Kade 16:49 — a page is plain files and folders: any link or device entry is refused
    // before anything is unpacked (bsdtar already refuses `..` and absolute paths)
    let listing = std::process::Command::new("/usr/bin/tar").arg("-tvf").arg(&tar).output()
        .map_err(|e| format!("list {}: {e}", tar.display()))?;
    if !listing.status.success() { return Err(format!("could not list {}", tar.display())); }
    if let Some(bad) = page_entry_refused(&String::from_utf8_lossy(&listing.stdout)) {
        return Err(format!("the page holds an entry that is not a plain file or folder: {bad}"));
    }
    let new = dir(root, &format!("{WEB}.new"));
    let _ = fs::remove_dir_all(&new);
    fs::create_dir_all(&new).map_err(|e| format!("mkdir {}: {e}", new.display()))?;
    let ok = std::process::Command::new("/usr/bin/tar").arg("-xf").arg(&tar).arg("--no-same-owner").arg("-C").arg(&new).status()
        .map(|s| s.success()).unwrap_or(false);
    if !ok { let _ = fs::remove_dir_all(&new); return Err(format!("could not unpack {}", tar.display())); }
    Ok(new)
}

/// The first `tar -tv` line whose entry is not a plain file (`-`) or folder (`d`), or that names
/// a link target (` -> `, ` link to `). None: every entry may be unpacked. Pure.
pub fn page_entry_refused(listing: &str) -> Option<String> {
    listing.lines().map(str::trim).filter(|l| !l.is_empty())
        .find(|l| !(l.starts_with('-') || l.starts_with('d')) || l.contains(" -> ") || l.contains(" link to "))
        .map(String::from)
}

/// Put the unpacked page live: `web` -> `web.prev`, `web.new` -> `web`. Returns whether an old
/// page was kept (for unswap_page).
fn swap_page(root: &str, new: &Path) -> R<bool> {
    let (live, prev) = (dir(root, WEB), dir(root, &format!("{WEB}.prev")));
    let had_old = live.exists();
    if had_old {
        let _ = fs::remove_dir_all(&prev);
        fs::rename(&live, &prev).map_err(|e| format!("keep previous page: {e}"))?;
    }
    fs::rename(new, &live).map_err(|e| { if had_old { let _ = fs::rename(&prev, &live); } format!("put the page live: {e}") })?;
    Ok(had_old)
}

/// Undo swap_page after a failed health check.
fn unswap_page(root: &str, had_old: bool) {
    let (live, prev) = (dir(root, WEB), dir(root, &format!("{WEB}.prev")));
    let _ = fs::remove_dir_all(&live);
    if had_old { let _ = fs::rename(&prev, &live); }
}

/// #5090 AC3 — the account's log folder, where its launchd writes the API's log.
pub const LOGS: &str = "logs";

/// #5090 AC3 — open the account's logs to Chorus's log shipper, read-only: the folder 0750
/// and each plain file in it 0640. The group is left as it is (staff, which the shipper's
/// account is in); the account's home (0750, group chorus) still keeps everyone else out.
/// Runs on every installer run, so a log launchd re-creates is opened again on the next
/// deploy. Returns one line per thing it could not do; empty means the logs are readable.
pub fn open_logs(root: &str) -> Vec<String> {
    let d = dir(root, LOGS);
    let mut out = Vec::new();
    if !d.is_dir() {
        out.push(format!("logs: no {} — the API's log cannot be shipped", d.display()));
        return out;
    }
    if let Err(e) = fs::set_permissions(&d, fs::Permissions::from_mode(0o750)) {
        out.push(format!("logs: cannot open {} to its group: {e}", d.display()));
        return out;
    }
    for e in fs::read_dir(&d).into_iter().flatten().flatten() {
        let p = e.path();
        let plain = fs::symlink_metadata(&p).map(|m| m.file_type().is_file()).unwrap_or(false);
        if !plain { continue; }
        if let Err(err) = fs::set_permissions(&p, fs::Permissions::from_mode(0o640)) {
            out.push(format!("logs: cannot open {} to its group: {err}", p.display()));
        }
    }
    out
}

// ---- #5155 AC1 — a DATA drop through the same inbox (Jeff 12-22 16:50 "so im the permanent copy
// paste monkey for data loads?"; design with Silas 16:53-16:57, 19:02). Chorus drops `<id>.data.trig`
// then `<id>.tsv` naming `kind data` and the file's sha256. The installer, AS the product account,
// checks the digest and MOVES the file into `<root>/data-drops/`, then restarts the API with its
// existing restart command (no new privilege). The diary loads data-drops/ at start, into a side copy
// swapped in whole (the Wine Diary half). A drop whose digest does not match never reaches data-drops/.

/// Where verified data drops wait for the diary's next start (product-owned, read at start).
pub const DATA_DROPS: &str = "data-drops";

/// A data drop's manifest: `kind\tdata`, `data\t<sha256>`, `card\t<n>`. Pure.
pub fn data_tsv(sha256: &str, card: u64) -> String {
    format!("kind\tdata\ndata\t{sha256}\ncard\t{card}\n")
}

/// The sha256 a manifest names when it is a data drop; None for a release. Pure.
pub fn data_drop_digest(manifest: &str) -> Option<String> {
    (receipt_field(manifest, "kind") == Some("data")).then(|| receipt_field(manifest, "data").unwrap_or("").to_string())
}

/// Chorus's side — drop a data file: the file first, then the manifest that marks it whole.
pub fn stage_data(root: &str, id: &str, src: &str, card: u64) -> R<String> {
    let inbox = dir(root, INBOX);
    if !inbox.is_dir() {
        return Err(format!("{} does not exist: the product's account is not set up (its one root step)", inbox.display()));
    }
    let sha = crate::file_sha256(src).ok_or_else(|| format!("could not read or hash {src}"))?;
    let bytes = fs::read(src).map_err(|e| format!("read {src}: {e}"))?;
    let tsv = data_tsv(&sha, card);
    place_drop(&inbox, &[(inbox_file(root, id, "data.trig"), &bytes, 0o644), (inbox_file(root, id, "tsv"), tsv.as_bytes(), 0o644)])?;
    Ok(sha)
}

/// How long the installer waits for the diary's own outcome (loaded/ or refused/) after the
/// restart: PRODUCT_DATA_TIMEOUT_SECS, default 600 (a large drop loads before the API serves).
fn data_timeout() -> Duration {
    Duration::from_secs(std::env::var("PRODUCT_DATA_TIMEOUT_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(600))
}

/// The diary's outcome for a placed drop, if it has given one: Ok(()) loaded, Err(why) refused.
fn data_outcome(drops: &Path, name: &str) -> Option<R<()>> {
    if drops.join("loaded").join(name).exists() { return Some(Ok(())); }
    if drops.join("refused").join(name).exists() {
        let why = fs::read_to_string(drops.join("refused").join(format!("{name}.why"))).unwrap_or_default();
        return Some(Err(format!("the diary refused the data drop and its store is unchanged: {}", why.trim())));
    }
    None
}

/// The installer's side of a data drop. Ok(Some(installed receipt)), Err(why refused), or Ok(None)
/// when the diary has not answered yet: then no receipt is written and the drop keeps waiting.
/// The answer is always the diary's own (it moves each drop to loaded/ or refused/ at start); the
/// installer moves a drop itself only when the API is serving and the drop is still waiting, which
/// means the loader has already run and passed it by (an old diary, or a store that is not embedded).
/// Re-entrant and non-blocking on a re-ask: a drop already placed is not placed again and causes no
/// restart and no wait; one the diary has already answered is answered from that.
fn install_data(inst: &Installer, id: &str, want: &str) -> R<Option<String>> {
    let root = inst.root.as_str();
    if want.len() != 64 || !want.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("the data drop names no sha256 (got '{want}')"));
    }
    let src = inbox_file(root, id, "data.trig");
    let drops = dir(root, DATA_DROPS);
    let name = format!("{id}.trig");
    let placed = drops.join(&name);
    let installed = |api: &str| -> R<Option<String>> { let _ = fs::remove_file(&src); Ok(Some(format!("kind\tdata\ndata\t{want}\napi\t{api}\n"))) };
    let fresh = data_outcome(&drops, &name).is_none() && !placed.exists();
    if fresh {
        let bytes = fs::read(&src).map_err(|e| format!("the data drop names {want} but {} cannot be read: {e}", src.display()))?;
        fs::create_dir_all(&drops).map_err(|e| format!("mkdir {}: {e}", drops.display()))?;
        // the digest is checked on the very bytes that are placed: read once, hash the placed copy
        let part = drops.join(format!(".{name}.part"));
        let placed_ok = (|| -> R<()> {
            fs::write(&part, &bytes).map_err(|e| format!("write {}: {e}", part.display()))?;
            let got = crate::file_sha256(&part.to_string_lossy()).ok_or_else(|| format!("could not hash {}", part.display()))?;
            if got != want { return Err(format!("data digest mismatch: the drop names {want}, its file is {got}")); }
            fs::set_permissions(&part, fs::Permissions::from_mode(0o640)).map_err(|e| e.to_string())?;
            fs::rename(&part, &placed).map_err(|e| format!("rename {} -> {}: {e}", part.display(), placed.display()))
        })();
        if let Err(why) = placed_ok { let _ = fs::remove_file(&part); return Err(why); }
    }
    // a re-ask (Silas 03:57, option b): placed by an earlier run and not answered yet. No restart and
    // no wait, so the releases queued behind it are never held up; the drop stays safe in data-drops/
    // and loads at the API's next start. Chorus's side owns asking again.
    if !fresh && data_outcome(&drops, &name).is_none() { return Ok(None); }
    // placed now: restart so the diary's loader sees it
    if fresh && !run_ok(&inst.restart) {
        // nothing restarted: the drop loads at the API's next start, so the answer waits for it
        return Ok(None);
    }
    let came_back = healthy(inst);
    let t = Instant::now();
    loop {
        match data_outcome(&drops, &name) {
            Some(Ok(())) => {
                if placed.exists() { let _ = fs::remove_file(&placed); }
                // the loader answers before the API serves: wait the health window again, not one look
                return installed(if came_back || healthy(inst) { "healthy" } else { "not healthy" });
            }
            Some(Err(why)) => { let _ = fs::remove_file(&src); return Err(why); }
            None => {}
        }
        if !placed.exists() {
            // the loader renames the drop into loaded/ or refused/ in one step: look once more
            if data_outcome(&drops, &name).is_some() { continue; }
            let _ = fs::remove_file(&src);
            return Err("the drop left data-drops/ with no outcome from the diary: it was not loaded".to_string());
        }
        if run_ok(&inst.health) {
            // serving, so the loader has run and left this drop waiting: it will not load it
            let why = "the API is serving but its diary did not load the drop (is it new enough, #5155, with an embedded store?)";
            let refused = drops.join("refused");
            let _ = fs::create_dir_all(&refused);
            // the move first, the reason after: a drop the diary answered meanwhile keeps the diary's reason
            if fs::rename(&placed, refused.join(&name)).is_ok() {
                let _ = fs::write(refused.join(format!("{name}.why")), why);
                let _ = fs::remove_file(&src);
                return Err(why.to_string());
            }
            // it moved under us, or the move failed: the next pass reads the outcome, bounded below
        }
        if t.elapsed() >= data_timeout() { return Ok(None); }
        sleep(Duration::from_millis(500));
    }
}

/// Chorus's side — wait for the installer's answer to a data drop: green only on an `installed`
/// receipt naming the same digest, owned by the product account.
pub fn wait_data_receipt(root: &str, id: &str, want: &str, account_uid: u32, timeout: Duration) -> R<String> {
    let t = Instant::now();
    loop {
        if let Ok(why) = fs::read_to_string(receipt_path(root, id, "refused")) {
            return Err(format!("the product installer refused data drop {id}: {}", why.trim()));
        }
        let ok = receipt_path(root, id, "installed");
        if let (Ok(text), Ok(meta)) = (fs::read_to_string(&ok), fs::metadata(&ok)) {
            if meta.uid() != account_uid {
                return Err(format!("the receipt for data drop {id} is owned by uid {}, not the product account", meta.uid()));
            }
            return match receipt_field(&text, "data") {
                Some(got) if got == want && receipt_field(&text, "api") == Some("not healthy") =>
                    Err(format!("data drop {id} loaded, but the API did not come back healthy after it")),
                Some(got) if got == want => Ok(text),
                got => Err(format!("the installer answered data {} for a drop of {want}", got.unwrap_or("none"))),
            };
        }
        if t.elapsed() >= timeout {
            return Err(format!("no answer from the product installer for data drop {id} within {timeout:?}: is its installer new enough (#5155)?"));
        }
        sleep(Duration::from_millis(200));
    }
}

/// The whole of Chorus's side for a data drop: the account check, the drop, the verified receipt.
pub fn ship_data(root: &str, product: &str, src: &str, card: u64, timeout: Duration) -> R<(String, String)> {
    let account_uid = check_account(root, product)?;
    let id = release_id(&format!("data{card}"));
    let sha = stage_data(root, &id, src, card)?;
    let receipt = wait_data_receipt(root, &id, &sha, account_uid, timeout)?;
    Ok((id, receipt))
}

/// #5166 AC2 — the product's built data drop, if the build produced one: `target/release-data/data.trig`
/// (where the regenerate writes the product's seed/scale data, parallel to `release-page` for the web).
/// None when there is no drop — not every deploy ships data.
pub fn product_data_drop(werk_s: &str) -> Option<String> {
    let p = format!("{}/target/release-data/data.trig", werk_s.trim_end_matches('/'));
    Path::new(&p).is_file().then_some(p)
}

/// #5166 AC2 — ship a product's data drop to its production inbox on deploy, when the build made one.
/// `ship_data` stages it beside the inbox and waits for the installer's verified receipt; Ok(None)
/// when there is no drop to ship. deploy_product_prod calls this after the binary release, with the
/// build's own drop (`product_data_drop`); the AC2 test drives the whole `deploy` so that removing
/// that call leaves no drop in the prod inbox and the test red.
pub fn deploy_product_data(root: &str, product: &str, drop_src: Option<&str>, card: u64, timeout: Duration) -> R<Option<(String, String)>> {
    match drop_src {
        Some(src) if Path::new(src).is_file() => ship_data(root, product, src, card, timeout).map(Some),
        _ => Ok(None),
    }
}

/// One run of the installer: every pending release in order, each answered with a receipt.
/// Returns one line per release acted on.
pub fn install_pending(inst: &Installer) -> Vec<String> {
    let mut out = open_logs(&inst.root);
    for id in pending(&inst.root) {
        // #5155 AC1 — a data drop is answered by install_data; a release by install_one
        let manifest = fs::read_to_string(inbox_file(&inst.root, &id, "tsv")).unwrap_or_default();
        let acted = match data_drop_digest(&manifest) {
            Some(want) => match install_data(inst, &id, &want) {
                Ok(Some(t)) => Ok(t),
                Ok(None) => { out.push(format!("{id}: the diary has not answered the data drop yet; no receipt, the drop waits in {DATA_DROPS}/ for the API's next start")); continue; }
                Err(why) => Err(why),
            },
            None => install_one(inst, &id),
        };
        let (kind, text) = match acted {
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
        Release { binary: "wine-diary-api".into(), cdhash: "abc".into(), commit: "0123456789abcdef".into(), card: 4522, page: None }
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
