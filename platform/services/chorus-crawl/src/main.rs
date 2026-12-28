// @domain: tests — placed by chorus-crawl's domain rules (#4538)
//! chorus-crawl — the one herald (#4173).
//!
//! Walks the repo, keeps a row per tracked file in the graph through the
//! generated door, and says what it did. Zero external crates: `git` and
//! `curl` as subprocesses, std for the rest.
//!
//! Every decision this binary makes lives in lib.rs as a pure function. main
//! is I/O and reporting only — so the rules are testable without a repo, a
//! server, or a clock.

use chorus_crawl::cases::{self, CaseAction, CaseInGraph, CaseRow};
use chorus_crawl::pages;
use chorus_crawl::domain;
use chorus_crawl::*;
use std::collections::HashMap;
use std::process::Command;

mod product_scope; // #5117 — a product's file takes only its product's domains

fn sh(cmd: &str, args: &[&str], cwd: &str) -> Result<String, String> {
    let out = Command::new(cmd)
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|e| format!("{cmd}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{cmd} {:?} exited {}: {}",
            args,
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Every tracked file, from git — not a directory walk. git already knows what
/// is in the repo and what is ignored; re-deriving it is how a walker ends up
/// indexing node_modules.
fn tracked_files(root: &str) -> Result<Vec<String>, String> {
    Ok(sh("git", &["ls-files"], root)?
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| l.to_string())
        .collect())
}

fn head_commit(root: &str) -> Result<String, String> {
    Ok(sh("git", &["rev-parse", "HEAD"], root)?.trim().to_string())
}

/// Is this commit in this clone? A watermark naming a commit we do not have
/// (rebase, force-push, shallow clone) must force a full walk, not a crash and
/// not a silent empty delta.
fn commit_is_reachable(root: &str, sha: &str) -> bool {
    sh(
        "git",
        &["cat-file", "-e", &format!("{sha}^{{commit}}")],
        root,
    )
    .is_ok()
}

fn changes_since(root: &str, from: &str, to: &str) -> Result<Vec<Change>, String> {
    let raw = sh(
        "git",
        &["diff", "--name-status", "-M", &format!("{from}..{to}")],
        root,
    )?;
    let mut out = Vec::new();
    for line in raw.lines().filter(|l| !l.is_empty()) {
        match parse_name_status(line) {
            Some(c) => out.push(c),
            // An unreadable status is not skipped quietly: the caller widens to
            // a full walk rather than lose a file nobody knows about.
            None => return Err(format!("unreadable git status line: {line}")),
        }
    }
    Ok(out)
}

/// Content hashes for every tracked file, in ONE git call.
///
/// The first cut shelled to `shasum` per file: 6,175 processes, 2m02s wall and
/// 78% of a core to compute something git already stores. `git ls-files -s`
/// prints `<mode> <blob-sha> <stage>\t<path>` for the whole index at once.
/// The blob sha IS the content hash, and using git's own is both faster and
/// more honest — it is the hash the rest of the system already agrees on.
fn tree_hashes(root: &str) -> Result<HashMap<String, String>, String> {
    let raw = sh("git", &["ls-files", "-s"], root)?;
    let mut out = HashMap::new();
    for line in raw.lines().filter(|l| !l.is_empty()) {
        let (meta, path) = match line.split_once('\t') {
            Some(p) => p,
            None => continue,
        };
        if let Some(sha) = meta.split_whitespace().nth(1) {
            out.insert(path.to_string(), sha.to_string());
        }
    }
    Ok(out)
}

fn rust_declares_tests(abs: &str) -> bool {
    std::fs::read_to_string(abs)
        .map(|s| s.contains("#[test]") || s.contains("#[cfg(test)]"))
        .unwrap_or(false)
}

/// The file list the tree reports, classified. Returns the reading quality
/// alongside: if any file could not be read, deletes are refused for this run.
/// First bytes of a file, for the extension-less rule (#4199). None when unreadable.
fn head_of(abs: &str) -> Option<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(abs).ok()?;
    let mut buf = [0u8; 160];
    let n = f.read(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf[..n]).into_owned())
}

/// The verdict for one tracked path, opening the file only when the rule needs
/// its content: a .rs (does it declare tests) or an extension-less name (shebang).
fn verdict_for(root: &str, rel: &str) -> Verdict {
    let is_rs = rel.ends_with(".rs");
    let no_ext = {
        let base = rel.rsplit('/').next().unwrap_or(rel);
        !base[1.min(base.len())..].contains('.')
    };
    let head = if no_ext {
        head_of(&format!("{root}/{rel}"))
    } else {
        None
    };
    classify_with_head(
        rel,
        is_rs && rust_declares_tests(&format!("{root}/{rel}")),
        head.as_deref(),
    )
}

/// The file list the tree reports, classified. Returns the reading quality
/// alongside: if any file could not be read, deletes are refused for this run.
fn read_tree(
    root: &str,
    paths: &[String],
    hashes: &HashMap<String, String>,
    scoped: bool,
) -> (Vec<OnDisk>, TreeRead) {
    let mut out = Vec::new();
    let mut complete = if scoped {
        TreeRead::Scoped
    } else {
        TreeRead::Complete
    };
    for rel in paths {
        let verdict = verdict_for(root, rel);
        let classified = matches!(verdict, Verdict::Classified(..));
        let sha = match hashes.get(rel) {
            Some(s) => s.clone(),
            None => {
                complete = TreeRead::Partial;
                continue;
            }
        };
        out.push(OnDisk {
            path: rel.clone(),
            sha,
            classified,
        });
    }
    (out, complete)
}

// ─────────────────────────── the door ───────────────────────────

/// The server is the authority on its own routes. #4158 renamed every
/// collection (/codefiles → /code/files); a hardcoded path here would 404 the
/// night that lands and have to be flipped by hand in every caller — the drift
/// class this card removes. Ask once per run.
fn collection_for(api: &str, kind: &str) -> Result<String, String> {
    let doc = curl(api, "GET", "/", None, None)?;
    // discovery advertises /v1/<domain>/<segment>; the server answers the bare
    // path too, and the bare one is what every other caller uses.
    let needle = format!("\"kind\": \"{kind}\"");
    let at = doc
        .find(&needle)
        .ok_or_else(|| format!("discovery does not serve {kind} — refusing to guess a route"))?;
    let tail = &doc[at..];
    let key = "\"collection\": \"";
    let cs = tail.find(key).ok_or("discovery row has no collection")? + key.len();
    let ce = tail[cs..].find('"').ok_or("unterminated collection")? + cs;
    Ok(tail[cs..ce].trim_start_matches("/v1").to_string())
}

/// This run's identity. The crawler holds its own credential (principal-crawler,
/// #4154) — it never reaches for shared admin, which is the thing that makes a
/// write attributable at all.
///
/// #4192 — the identity lives 600 s and a full pass over the registry does not.
/// The token is re-minted inside the run: before any write that would land
/// within a minute of `exp`, and once more on a 401. A run that cannot re-mint
/// goes RED — it never keeps writing with a token it knows is dead.
struct Identity {
    root: String,
    role: String,
    token: String,
    exp: Option<u64>,
    mints: usize,
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn mint_token(root: &str, role: &str) -> Result<String, String> {
    let script = std::env::var("CHORUS_IDENTITY_MINT")
        .unwrap_or_else(|_| format!("{root}/platform/scripts/chorus-identity-token"));
    let t = sh(&script, &[role], root)?.trim().to_string();
    if t.is_empty() {
        return Err(format!("no identity token for {role}"));
    }
    Ok(t)
}

impl Identity {
    /// The first token: the environment's if one is set (a test's fixture, a
    /// caller's hand), else a fresh mint.
    fn open(root: &str, role: &str) -> Result<Identity, String> {
        let token = match std::env::var("CHORUS_IDENTITY_TOKEN") {
            Ok(t) if !t.trim().is_empty() => t,
            _ => mint_token(root, role)?,
        };
        let exp = token_exp(&token);
        Ok(Identity {
            root: root.to_string(),
            role: role.to_string(),
            token,
            exp,
            mints: 0,
        })
    }
    /// A token good for at least the next minute, minting if not.
    fn bearer(&mut self) -> Result<String, String> {
        if token_needs_mint(self.exp, now_secs(), 60) {
            self.remint()?;
        }
        Ok(self.token.clone())
    }
    fn remint(&mut self) -> Result<(), String> {
        let t = mint_token(&self.root, &self.role).map_err(|e| {
            format!("identity re-mint failed ({e}) — refusing to keep writing with a dead token")
        })?;
        self.exp = token_exp(&t);
        self.token = t;
        self.mints += 1;
        Ok(())
    }
}

/// One write through the door under a live identity: mints when the token is
/// about to expire, and retries exactly once on a 401 after a fresh mint.
/// #4201 — one queued full-replace, written after the planning loops.
struct PendingPut {
    kind: &'static str,
    label: String,
    path: String,
    fields: Vec<(String, String)>,
}

/// CHORUS_CRAWL_WRITERS, clamped to 1..=8; unset or unparsable is 4.
fn writers_from_env(v: Option<&str>) -> usize {
    v.and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(4)
        .clamp(1, 8)
}

/// Write the queued PUTs `writers` at a time. The FIRST goes alone through
/// `write()` so the door's prefix is learned and the token minted; the rest go
/// in chunks of 200 under one token (a chunk is well inside the 600 s TTL), and
/// any 401 in a chunk is retried once, alone, after a re-mint. Order within a
/// chunk does not matter: every PUT is a full replace of its own row.
fn flush_puts(
    puts: &mut Vec<PendingPut>,
    ident: &std::cell::RefCell<Identity>,
    api: &str,
    prefixes: &mut PrefixMemory,
    writers: usize,
    failed: &mut Vec<String>,
    wrote: &mut usize,
) {
    if puts.is_empty() {
        return;
    }
    let mut queue: std::collections::VecDeque<PendingPut> = puts.drain(..).collect();
    // the first one, alone: learn the prefix, mint the token
    if let Some(mut first) = queue.pop_front() {
        let path = first.path.clone();
        let mut send = |f: &[(String, String)]| write(ident, api, "PUT", &path, Some(&fields_json(f))).map(|_| ());
        match chorus_crawl::put_learning(&mut first.fields, prefixes, &mut send) {
            Ok(()) => *wrote += 1,
            Err(e) => failed.push(format!("update {} {}: {e}", first.kind, first.label)),
        }
    }
    for p in queue.iter_mut() {
        prefixes.apply(&mut p.fields);
    }
    while !queue.is_empty() {
        let chunk: Vec<PendingPut> = queue.drain(..queue.len().min(200)).collect();
        let token = match ident.borrow_mut().bearer() {
            Ok(t) => t,
            Err(e) => {
                for p in chunk {
                    failed.push(format!("update {} {}: {e}", p.kind, p.label));
                }
                continue;
            }
        };
        let work = std::sync::Mutex::new(std::collections::VecDeque::from(chunk));
        let results: std::sync::Mutex<Vec<(PendingPut, Result<(), String>)>> =
            std::sync::Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..writers {
                s.spawn(|| loop {
                    let next = work.lock().ok().and_then(|mut q| q.pop_front());
                    let Some(p) = next else { break };
                    let body = fields_json(&p.fields);
                    let r = curl(api, "PUT", &p.path, Some(&body), Some(&token)).map(|_| ());
                    if let Ok(mut v) = results.lock() {
                        v.push((p, r));
                    }
                });
            }
        });
        let results = results.into_inner().unwrap_or_default();
        for (p, r) in results {
            match r {
                Ok(()) => *wrote += 1,
                // token died mid-chunk (once more, alone, after a re-mint), or
                // the door named a prefix this row carries (#4586): learn it,
                // strip it, send again alone
                Err(e) if e.contains("HTTP 401") || chorus_crawl::named_prefix(&e).is_some() => {
                    let mut p = p;
                    prefixes.learn(&e);
                    let path = p.path.clone();
                    let mut send = |f: &[(String, String)]| write(ident, api, "PUT", &path, Some(&fields_json(f))).map(|_| ());
                    match chorus_crawl::put_learning(&mut p.fields, prefixes, &mut send) {
                        Ok(()) => *wrote += 1,
                        Err(e2) => failed.push(format!("update {} {}: {e2}", p.kind, p.label)),
                    }
                }
                Err(e) => failed.push(format!("update {} {}: {e}", p.kind, p.label)),
            }
        }
        // a prefix learned in this chunk is stripped from every row still queued
        for p in queue.iter_mut() {
            prefixes.apply(&mut p.fields);
        }
    }
}

#[cfg(test)]
mod writers_4201 {
    use super::writers_from_env;
    #[test]
    fn writers_default_four_and_clamp() {
        assert_eq!(writers_from_env(None), 4);
        assert_eq!(writers_from_env(Some("x")), 4);
        assert_eq!(writers_from_env(Some("1")), 1);
        assert_eq!(writers_from_env(Some("0")), 1);
        assert_eq!(writers_from_env(Some("64")), 8);
    }
}

fn write(
    ident: &std::cell::RefCell<Identity>,
    api: &str,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<String, String> {
    let token = ident.borrow_mut().bearer()?;
    match curl(api, method, path, body, Some(&token)) {
        Err(e) if chorus_crawl::readings::token_expired(&e) => {
            ident.borrow_mut().remint()?;
            let token = ident.borrow().token.clone();
            curl(api, method, path, body, Some(&token))
        }
        r => r,
    }
}

fn curl(
    api: &str,
    method: &str,
    path: &str,
    body: Option<&str>,
    token: Option<&str>,
) -> Result<String, String> {
    let url = format!("{api}{path}");
    let mut args: Vec<String> = vec![
        "-s".into(),
        "--max-time".into(),
        "180".into(),
        "-X".into(),
        method.into(),
        "-w".into(),
        "\n%{http_code}".into(),
    ];
    if let Some(t) = token {
        args.push("-H".into());
        args.push(format!("Authorization: Bearer {t}"));
    }
    if let Some(b) = body {
        args.push("-H".into());
        args.push("Content-Type: application/json".into());
        args.push("--data-binary".into());
        args.push(b.into());
    }
    args.push(url.clone());
    let out = Command::new("curl")
        .args(&args)
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let (payload, code) = text.rsplit_once('\n').unwrap_or(("", "000"));
    if !code.trim().starts_with('2') {
        return Err(format!(
            "{method} {path} -> HTTP {} {}",
            code.trim(),
            chorus_crawl::error_body(payload)
        ));
    }
    Ok(payload.to_string())
}


/// The repository a checkout is: its remote's last segment, else its directory.
fn repo_of_dir(dir: &str) -> String {
    let abs = std::fs::canonicalize(dir).map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| dir.to_string());
    chorus_crawl::code::repo_id(sh("git", &["remote", "get-url", "origin"], dir).ok().as_deref(), std::path::Path::new(&abs))
}

/// #4214 — the gathering checkout, whose absence makes two page sources a
/// reported SKIP rather than an error (#3097).
const GATHERING_ROOT: &str = "../jeff-bridwell-personal-site";

/// A Page row as the door expects it: the parent CodeFile floor plus the two
/// fields a page adds. `hasDomain` is present only when the rules placed it —
/// an unplaced page is listed by name, never filed under a default.
fn page_fields(row: &pages::PageRow, domain: Option<&str>, repo: &str) -> Vec<(String, String)> {
    let mut f = vec![
        ("name".to_string(), pages::page_row_name(&row.route)),
        ("filePath".to_string(), row.path.clone()),
        ("inRepository".to_string(), repo.to_string()),
        ("hasKind".to_string(), "code".to_string()),
        ("route".to_string(), row.route.clone()),
        ("pageType".to_string(), row.page_type.clone()),
    ];
    if let Some(d) = domain {
        f.push(("hasDomain".to_string(), d.to_string()));
    }
    f
}

/// An Endpoint row: the same floor, keyed on method AND path together.
fn endpoint_fields(row: &pages::EndpointRow, domain: Option<&str>, repo: &str) -> Vec<(String, String)> {
    let mut f = vec![
        (
            "name".to_string(),
            pages::endpoint_row_name(&row.http_method, &row.route_path),
        ),
        ("filePath".to_string(), row.path.clone()),
        ("inRepository".to_string(), repo.to_string()),
        ("hasKind".to_string(), "code".to_string()),
        ("routePath".to_string(), row.route_path.clone()),
        ("httpMethod".to_string(), row.http_method.clone()),
    ];
    if let Some(d) = domain {
        f.push(("hasDomain".to_string(), d.to_string()));
    }
    f
}

/// Every served row of one class as the planner wants it: the door name, the
/// key the plan matches on, and the domain currently stored.
fn rows_as_in_graph(
    api: &str,
    token: &str,
    kind: &str,
    key_field: &str,
) -> Result<Vec<pages::InGraph>, String> {
    let mut out = Vec::new();
    for fields in fetch_rows(api, token, kind)? {
        let get = |k: &str| -> String {
            fields
                .iter()
                .find(|(f, _)| f == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let name = get("name");
        if name.is_empty() {
            continue;
        }
        // An endpoint's key is method AND path: GET /x and POST /x are two rows.
        let key = if kind == "Endpoint" {
            format!("{} {}", get("httpMethod"), get(key_field))
        } else {
            get(key_field)
        };
        let domain = Some(get("hasDomain")).filter(|d| !d.is_empty());
        out.push(pages::InGraph { name, key, domain, fields });
    }
    Ok(out)
}

/// One batch POST, shared by the page and endpoint legs.
fn flush_batch(
    batch: &mut Vec<String>,
    ident: &std::cell::RefCell<Identity>,
    api: &str,
    coll: &str,
    label: &str,
    failed: &mut Vec<String>,
    wrote: &mut usize,
) {
    if batch.is_empty() {
        return;
    }
    let body = format!("[{}]", batch.join(","));
    match write(ident, api, "POST", &format!("{coll}/batch"), Some(&body)) {
        Ok(_) => *wrote += batch.len(),
        Err(e) => failed.push(format!("{label} batch of {}: {e}", batch.len())),
    }
    batch.clear();
}


/// #4214 — the domain a page or endpoint belongs to, READ FROM ITS FILE by the
/// same rules that place a CodeFile. Never the folder, never the name.
fn place_row(
    root: &str,
    path: &str,
    unit_rows: &[(String, String)],
    dir_rows: &[(String, String)],
    valid_domains: &[String],
    card_domain: &dyn Fn(u32) -> Option<String>,
) -> Option<String> {
    let read = |q: &str| std::fs::read_to_string(std::path::Path::new(root).join(q)).ok();
    let content = read(path)?;
    let unit = domain::declared_unit(path, &read);
    domain::place_in_file(
                    &content,
                    path,
                    unit.as_deref(),
                    unit_rows,
                    dir_rows, valid_domains, card_domain, &read)
        .domain()
        .map(str::to_string)
}

/// #4214 — perform the undo. Each name is deleted from whichever fold serves it;
/// a name in neither is REPORTED, never silently counted as done.
fn run_undo(file: &str) -> i32 {
    let body = match std::fs::read_to_string(file) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("chorus-crawl: cannot read the undo list {file} ({e})");
            return 2;
        }
    };
    let names: Vec<&str> = body.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let api = std::env::var("CHORUS_OWL_API").unwrap_or_else(|_| "http://localhost:3360".to_string());
    let root = std::env::var("CHORUS_ROOT").unwrap_or_else(|_| ".".to_string());
    let role = match declared_role(std::env::var("CHORUS_ROLE").ok()) {
        Ok(r) => r,
        Err(why) => {
            eprintln!("chorus-crawl: {why}");
            return 2;
        }
    };
    let ident = match Identity::open(&root, &role) {
        Ok(i) => std::cell::RefCell::new(i),
        Err(e) => {
            eprintln!("chorus-crawl: {e} — an undo is a write and needs an identity");
            return 2;
        }
    };
    let (mut gone, mut failed) = (0usize, Vec::new());
    for line in &names {
        // "<kind> <name>" — the kind is recorded because a bare name cannot say
        // which fold it belongs to.
        let (kind_word, name) = match line.split_once(' ') {
            Some((k, n)) => (k, n),
            None => {
                failed.push(format!("{line}: malformed undo line, expected '<kind> <name>'"));
                continue;
            }
        };
        let coll = if kind_word == "endpoint" { "Endpoint" } else { "Page" };
        let path = match collection_for(&api, coll) {
            Ok(c) => format!("{c}/{name}"),
            Err(e) => {
                failed.push(format!("{name}: {e}"));
                continue;
            }
        };
        match write(&ident, &api, "DELETE", &path, None) {
            Ok(_) => gone += 1,
            Err(e) => failed.push(format!("{name}: {e}")),
        }
    }
    println!("chorus-crawl: undo — {} of {} row(s) deleted", gone, names.len());
    for f in &failed {
        println!("chorus-crawl: undo could NOT delete {f}");
    }
    if failed.is_empty() { 0 } else { 1 }
}

fn json_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o
}

/// #4290 — the name the door serves for the row at `path`, if it serves one.
fn served_name_for(graph: &[InGraph], path: &str) -> Option<String> {
    graph
        .iter()
        .find(|g| g.path == path)?
        .other
        .iter()
        .find(|(k, v)| k == "name" && !v.is_empty())
        .map(|(_, v)| v.clone())
}

#[cfg(test)]
mod served_name_4290 {
    use super::*;

    fn row(path: &str, name: Option<&str>) -> InGraph {
        InGraph {
            path: path.into(),
            sha: String::new(),
            other: name.map(|n| vec![("name".to_string(), n.to_string())]).unwrap_or_default(),
        }
    }

    /// NEGATIVE PROOF: the 2026-09-23 probe row — its served name is not the
    /// name this crawler mints from its path. Deleting by stable_name was the
    /// nightly 404; the served name is the one the door addresses.
    #[test]
    fn a_row_another_writer_minted_is_deleted_by_its_served_name() {
        let path = "zz-4267-zz-probe-20260923T193502Z-codefile-filePath";
        let g = [row(path, Some("zz-probe-20260923t193502z-codefile"))];
        assert_eq!(served_name_for(&g, path).as_deref(), Some("zz-probe-20260923t193502z-codefile"));
        assert_ne!(stable_name(path), "zz-probe-20260923t193502z-codefile", "the minted name is the one that 404'd");
    }

    #[test]
    fn no_served_name_falls_back_to_none() {
        assert_eq!(served_name_for(&[row("a.rs", None)], "a.rs"), None);
        assert_eq!(served_name_for(&[row("a.rs", Some(""))], "a.rs"), None);
        assert_eq!(served_name_for(&[], "a.rs"), None);
    }
}

#[cfg(test)]
mod stable_name_4173 {
    use super::stable_name;

    // NEGATIVE PROOF (#3734): the two real paths that collided on the first live
    // run. A slug-only key maps both to the same row; the door refused the batch
    // with "duplicate entity name". Distinct paths must stay distinct.
    #[test]
    fn negative_proof_two_paths_differing_only_in_case_do_not_share_a_row() {
        let a = stable_name("designing/docs/LOG_RELATEDNESS.html");
        let b = stable_name("designing/docs/log-relatedness.html");
        assert_ne!(a, b, "these are two different files and must be two rows");
    }

    // The control: the same path must answer the same name every run, or the
    // walk would mint a fresh row each pass instead of addressing the old one.
    #[test]
    fn the_same_path_answers_the_same_name_every_time() {
        assert_eq!(
            stable_name("platform/api/src/server.ts"),
            stable_name("platform/api/src/server.ts")
        );
        assert!(stable_name("platform/api/src/server.ts")
            .starts_with("file-platform-api-src-server-ts-"));
    }
}

/// Every CodeFile the door already serves, as path → sha.
///
/// Pages by the CURSOR the door hands back, not by an offset we invent. The
/// first cut incremented `offset`, which this API ignores: every page returned
/// the same first rows, the loop never saw a short page, and the run spent ten
/// minutes going nowhere. The response carries `links.next` — following what
/// the server says is next is the only paging that cannot silently loop.
///
/// A row past the end would look absent, and absent means delete, so this walks
/// to exhaustion rather than stopping at a ceiling.
fn existing_rows(api: &str, token: &str, repo: &str, home_pass: bool) -> Result<Vec<InGraph>, String> {
    let mut out = Vec::new();
    // #4405 R6.5 — read with array fields: a file with two domains was read
    // back as none, so ~500 unchanged rows were rewritten on every pass
    for fields in fetch_rows_with(api, Some(token), "CodeFile", "", chorus_crawl::services::door_page_rows)? {
        let get = |k: &str| fields.iter().find(|(f, _)| f == k).map(|(_, v)| v.clone());
        let Some(path) = get("filePath").filter(|p| !p.is_empty()) else {
            continue;
        };
        let sha = get("fileSha").unwrap_or_default();
        let other = fields
            .iter()
            .filter(|(k, _)| k != "filePath" && k != "fileSha")
            .cloned()
            .collect();
        out.push(InGraph { path, sha, other });
    }
    // #4405 reopen 7 — scoped here, so no caller can compare another repo's rows
    Ok(chorus_crawl::code_run::rows_in_pass(out, repo, home_pass))
}

/// #5090 AC4 — File row name -> the repository it lives in, for every File row
/// that names one: how a Test row (inFile) finds its repo without a copy.
fn file_repo_index(api: &str, token: &str) -> Result<std::collections::HashMap<String, String>, String> {
    let mut out = std::collections::HashMap::new();
    for fields in fetch_rows_with(api, Some(token), "CodeFile", "", chorus_crawl::services::door_page_rows)? {
        let name = fields.iter().find(|(k, _)| k == "name").map(|(_, v)| v.clone()).unwrap_or_default();
        if let (false, Some(repo)) = (name.is_empty(), chorus_crawl::code_run::repo_of_row(&fields)) {
            out.insert(name, repo.to_string());
        }
    }
    Ok(out)
}

/// #5090 AC4 — the Test rows this pass owns: a Chorus pass never compares or
/// deletes a product's rows, and a product pass sees only its own.
fn existing_case_rows_in_pass(api: &str, token: &str, repo: &str, home_pass: bool) -> Result<Vec<CaseInGraph>, String> {
    let index = file_repo_index(api, token)?;
    Ok(cases::case_rows_in_pass(existing_case_rows(api, token)?, &index, repo, home_pass))
}

/// #4185 — every Test (case) row the door serves. Identity is filePath +
/// testName (the model's word, and the runner's join); `name` is whatever the
/// row was minted as, legacy or ours, and is only used to address it.
fn existing_case_rows(api: &str, token: &str) -> Result<Vec<CaseInGraph>, String> {
    let mut out = Vec::new();
    for fields in fetch_rows(api, token, "Test")? {
        let get = |k: &str| {
            fields
                .iter()
                .find(|(f, _)| f == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let (name, file, case) = (get("name"), get("filePath"), get("testName"));
        if name.is_empty() || file.is_empty() {
            continue;
        }
        out.push(CaseInGraph {
            name,
            file,
            case,
            fields,
        });
    }
    Ok(out)
}

/// #4199 — every log file this box writes: the StandardOut/ErrPath of every
/// plist under platform/launchd (with the job's Label), plus every *.log / *.err
/// in the directories launchd, the app and the spine write into.
///
/// #5117 reopen AC3 (Wren 12-12 15:27) — plus a PRODUCT daemon's logs: a plist in
/// /Library/LaunchDaemons whose Label a UnitDomainMapping row names (`mapped`)
/// and is not Chorus's or Gathering's own. The Wine Diary API's one log was never
/// seen, because its plist lives there, not under platform/launchd.
fn box_log_files(root: &str, mapped: &[String]) -> Vec<LogFile> {
    let mut out: Vec<LogFile> = Vec::new();
    let mut push = |path: String, label: Option<String>| {
        // #5117 reopen AC3 (Wren 12-12 15:34) — a log the OS will not let the
        // crawler stat (a product daemon's, owned by another account) is still a
        // log the box writes: it is walked as unobservable, never silently skipped.
        let md = match std::fs::metadata(&path) {
            Ok(md) => md,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                if let Some(f) = out.iter_mut().find(|f| f.path == path) {
                    if f.launchd_label.is_none() {
                        f.launchd_label = label;
                    }
                    return;
                }
                out.push(LogFile { path, launchd_label: label, size: 0, written_secs: 0, observable: false });
                return;
            }
            Err(_) => return,
        };
        if !md.is_file() {
            return;
        }
        if let Some(e) = out.iter_mut().find(|f| f.path == path) {
            if e.launchd_label.is_none() {
                e.launchd_label = label;
            }
            return;
        }
        let written = md
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        out.push(LogFile {
            path,
            launchd_label: label,
            size: md.len(),
            written_secs: written,
            observable: true, // #5117 reopen AC3
        });
    };
    if let Ok(rd) = std::fs::read_dir(format!("{root}/platform/launchd")) {
        for e in rd.flatten() {
            let path = e.path();
            if path.extension().map(|x| x == "plist").unwrap_or(false) {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    let label = plist_label(&text);
                    for l in log_paths_in_plist(&text) {
                        push(l, label.clone());
                    }
                }
            }
        }
    }
    // #5117 reopen AC3 — product daemons only, and only when a mapping row names them
    let product = |l: &str| {
        mapped.iter().any(|m| m == l) && !l.starts_with("com.chorus.") && !l.starts_with("com.gathering.")
    };
    if mapped.iter().any(|l| product(l.as_str())) {
        if let Ok(rd) = std::fs::read_dir("/Library/LaunchDaemons") {
            for e in rd.flatten() {
                let path = e.path();
                if path.extension().map(|x| x == "plist").unwrap_or(false) {
                    if let Ok(text) = std::fs::read_to_string(&path) {
                        let Some(label) = plist_label(&text).filter(|l| product(l.as_str())) else { continue };
                        for l in log_paths_in_plist(&text) {
                            push(l, Some(label.clone()));
                        }
                    }
                }
            }
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        for dir in [
            format!("{home}/Library/Logs/Chorus"),
            format!("{home}/Library/Logs/Gathering"),
            format!("{home}/.chorus"),
            format!("{home}/.chorus/logs"),
        ] {
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    let p = e.path();
                    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    if name.ends_with(".log") || name.ends_with(".err") {
                        push(p.to_string_lossy().to_string(), None);
                    }
                }
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// #4199 — every LogSource row the door serves, whole, addressed by its name.
/// #5117 reopen AC3 (Wren 12-12 15:27) — read with array fields: a log that serves
/// five domains is served `"hasDomain": [...]`, which `row_fields` skips, so the
/// row would read as domain-less and be restated on every pass.
fn existing_log_rows(api: &str, token: &str) -> Result<Vec<LogInGraph>, String> {
    let mut out = Vec::new();
    for fields in fetch_rows_with(api, Some(token), "LogSource", "", chorus_crawl::services::door_page_rows)? {
        let get = |k: &str| {
            fields
                .iter()
                .find(|(f, _)| f == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let (name, path) = (get("name"), get("logPath"));
        if name.is_empty() {
            continue;
        }
        out.push(LogInGraph { name, path, fields });
    }
    Ok(out)
}

/// #5117 reopen AC3 (Wren 12-12 15:27) — the authored UnitDomainMapping rows as
/// (launchdLabel, its domains by local name), read once per pass with array
/// fields (a row's hasDomain can be a list). A read that fails never breaks the
/// pass: it is said, and the log leg falls back to the single-domain rule.
fn unit_domain_mapping(api: &str, token: &str) -> Vec<(String, Vec<String>)> {
    let tok = (!token.is_empty()).then_some(token);
    match fetch_rows_with(api, tok, "UnitDomainMapping", "", chorus_crawl::services::door_page_rows) {
        Ok(rows) => {
            let mut out: Vec<(String, Vec<String>)> = Vec::new();
            for fields in rows {
                let Some(label) = fields.iter().find(|(k, _)| k == "launchdLabel").map(|(_, v)| v.clone()).filter(|l| !l.is_empty()) else {
                    continue;
                };
                let doms: Vec<String> = fields
                    .iter()
                    .filter(|(k, _)| k == "hasDomain")
                    .map(|(_, v)| chorus_crawl::domain_local_name(v).to_string())
                    .filter(|d| !d.is_empty())
                    .collect();
                match out.iter_mut().find(|(l, _)| *l == label) {
                    Some((_, ds)) => ds.extend(doms),
                    None => out.push((label, doms)),
                }
            }
            out
        }
        Err(e) => {
            println!("chorus-crawl: UnitDomainMapping rows not read ({e}) — logs placed by the single-domain rule this pass");
            Vec::new()
        }
    }
}

/// Every row of one served class, as flat field maps — paged by the door's own
/// `links.next`, to exhaustion (see the note on existing_rows' first cut).
fn fetch_rows(api: &str, token: &str, kind: &str) -> Result<Vec<Vec<(String, String)>>, String> {
    fetch_rows_where(api, Some(token), kind, "")
}

/// #4433 — `fetch_rows` narrowed by the door's field filter (`field=value`, ""
/// for every row). The door carries the filter on its own `links.next`.
fn fetch_rows_where(api: &str, token: Option<&str>, kind: &str, filter: &str) -> Result<Vec<Vec<(String, String)>>, String> {
    fetch_rows_with(api, token, kind, filter, |page| row_objects(page).into_iter().map(row_fields).collect())
}

/// The paging loop, with the page→rows reading passed in (#4472: the services
/// crawl reads array fields, which `row_fields` skips).
fn fetch_rows_with(
    api: &str,
    token: Option<&str>,
    kind: &str,
    filter: &str,
    rows_of: impl Fn(&str) -> Vec<Vec<(String, String)>>,
) -> Result<Vec<Vec<(String, String)>>, String> {
    let coll = collection_for(api, kind)?;
    let mut out = Vec::new();
    let mut next = if filter.is_empty() { format!("{coll}?limit=1000") } else { format!("{coll}?limit=1000&{filter}") };
    let mut pages = 0usize;
    loop {
        let page = curl(api, "GET", &next, None, token)?;
        // #4178 — read the WHOLE row, not two strings. An update has to put the
        // complete entity back (the DAL is full-replace, #3345), so anything
        // dropped here is deleted from the graph on the next content change.
        out.extend(rows_of(&page));
        pages += 1;
        // The door's own "next", with the /v1 prefix stripped the way every
        // other caller addresses it. No next link means this was the last page.
        let link = page
            .find("\"next\"")
            .and_then(|i| {
                let t = page[i..]
                    .trim_start_matches("\"next\"")
                    .trim_start()
                    .trim_start_matches(':')
                    .trim()
                    .trim_start_matches('"');
                t.find('"').map(|j| t[..j].to_string())
            })
            .filter(|l| !l.is_empty());
        match link {
            Some(l) => next = l.trim_start_matches("/v1").to_string(),
            None => break,
        }
        if pages > 10_000 {
            return Err(
                "paging did not terminate after 10,000 pages — the door is not advancing".into(),
            );
        }
    }
    Ok(out)
}

/// A Test row as the create batch expects it.
fn case_row_json(name: &str, row: &CaseRow) -> String {
    let mut fields = vec![("name".to_string(), name.to_string())];
    fields.extend(row.owned_fields());
    fields_json(&fields)
}

/// #4131 — platform/services/shared/ is a SOURCE directory other crates include,
/// not a crate; its #[test] fns run under the including crate's names, so a row
/// registered here is a name no lane can ever emit.
fn registers_cases(path: &str) -> bool {
    // #4201 — a file under tests/fixtures/ is DATA a test reads, not a suite.
    // My two placement fixtures landed in the registry the run after I wrote
    // them and moved the counts they exist to prove (read 1045 -> 1048).
    // #4925 — a generator's templates/ are SOURCE copied into the crates it
    // generates (athena-gen's door_tests.rs → pulse/api/src/door_tests.rs); their
    // #[test] fns run under the generated crates' names. Registering the template
    // too minted 47 rows no lane can emit ("no result" every night).
    !path.contains("platform/services/shared/") && !path.contains("/tests/fixtures/") && !path.contains("/templates/")
}

/// #4925 round 6 — the files whose case rows go: the ones git removed, and every file the
/// graph still names that the rules no longer register (a positive fact about the path, so a
/// delta deletes them too, not only a complete walk). Sorted, once each. Pure.
fn retired_case_files<'a>(
    removed_by_git: &[String],
    graph_files: impl Iterator<Item = &'a str>,
    registers: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    let mut out: Vec<String> = removed_by_git.to_vec();
    out.extend(graph_files.filter(|f| !registers(f)).map(String::from));
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod retired_case_files_4925 {
    use super::{registers_cases, retired_case_files};

    #[test]
    fn negative_proof_a_template_still_in_the_graph_is_retired_and_a_real_suite_is_not() {
        let graph = [
            "designing/services/athena-gen/templates/door_tests.rs",
            "designing/services/athena-gen/templates/door_tests.rs",
            "platform/tests/4925-first-message-reachable.bats",
        ];
        let got = retired_case_files(&["platform/tests/gone.bats".to_string()], graph.into_iter(), &registers_cases);
        assert_eq!(got, vec![
            "designing/services/athena-gen/templates/door_tests.rs".to_string(),
            "platform/tests/gone.bats".to_string(),
        ]);
        // control: with every file registered, only git's removals are retired (the old behaviour)
        assert_eq!(retired_case_files(&[], graph.into_iter(), &|_| true), Vec::<String>::new());
    }

    #[test]
    fn negative_proof_the_plan_deletes_a_retired_files_rows_on_a_delta() {
        use chorus_crawl::cases::{plan_cases, CaseAction, CaseInGraph};
        use chorus_crawl::TreeRead;
        let g = CaseInGraph { name: "t1".into(), file: "designing/services/athena-gen/templates/spine_tests.rs".into(), case: "c".into(), fields: vec![] };
        let retired = retired_case_files(&[], std::iter::once(g.file.as_str()), &registers_cases);
        let acts = plan_cases(&[], &[], &retired, std::slice::from_ref(&g), TreeRead::Scoped);
        assert!(acts.iter().any(|a| matches!(a, CaseAction::Delete { name, .. } if name == "t1")), "{acts:?}");
        // the old call (git removals only) kept it on a delta
        let old = plan_cases(&[], &[], &[], std::slice::from_ref(&g), TreeRead::Scoped);
        assert!(old.is_empty(), "{old:?}");
    }
}

#[cfg(test)]
mod registers_cases_4131 {
    use super::registers_cases;

    // #4131 — a source dir other crates include is not a crate; its #[test] fns
    // run under the including crate's names. Registering them minted three rows
    // no lane could ever emit (LANE SILENT every night).
    #[test]
    fn negative_proof_the_shared_source_dir_registers_no_cases_and_a_crate_does() {
        assert!(!registers_cases("platform/services/shared/scope_units.rs"));
        // #4201 — fixture data, read by a proof, never run as a suite
        assert!(!registers_cases(
            "platform/services/chorus-crawl/tests/fixtures/route-cards-header-search.test.ts"
        ));
        assert!(
            registers_cases("platform/services/chorus-crawl/tests/ac_fixtures_4201.rs"),
            "control: the proof itself is a real suite and does register"
        );
        assert!(
            registers_cases("platform/services/werk-test/src/lib.rs"),
            "control: a real crate's file does register"
        );
    }

    // #4925 — a generator template is copied into the crates it generates; only
    // the copies run. NEGATIVE: the template registers nothing; the generated copy does.
    #[test]
    fn negative_proof_a_generator_template_registers_no_cases_and_its_copy_does() {
        assert!(!registers_cases("designing/services/athena-gen/templates/door_tests.rs"));
        assert!(
            registers_cases("directing/products/pulse/api/src/door_tests.rs"),
            "control: the generated copy is the suite that runs"
        );
    }
}

/// #4185 — the case pass over one set of test files: parse each, decide the
/// rows. Returns (desired rows, files parsed, no-case files, declared, inferred,
/// whether every file could be read).
struct Parsed {
    desired: Vec<CaseRow>,
    parsed_files: Vec<String>,
    no_case: Vec<String>,
    /// #4199 — why each no-case file has none (cases::no_case_bucket), parallel to no_case.
    no_case_buckets: Vec<&'static str>,
    declared: usize,
    inferred: usize,
    complete: bool,
    /// #4201 — how the five rules placed the files that have cases
    tags: domain::TagCounts,
    /// one line per conflicted or unplaced file
    tag_lines: Vec<String>,
    /// #4539 — `file: word` for each `@needs:` header with an unknown word
    needs_unknown: Vec<String>,
}

/// The authored unit → domain rows, relative to the tree root (#4084).
const UNIT_DOMAIN_TTL: &str = "roles/silas/ontology/unit-domain-4084.ttl";
/// #4222 — the authored route → domain and log-file → domain rows. Beside the
/// unit rows, for the same reason: a mapping only a build can change is not a
/// model. An unmapped surface is reported unplaced, never defaulted.
const SURFACE_DOMAIN_TTL: &str = "roles/kade/ontology/surface-domain-4222.ttl";

fn parse_cases(
    root: &str,
    test_files: &[&str],
    valid_domains: &[String],
    card_domain: &dyn Fn(u32) -> Option<String>,
    file_name: &dyn Fn(&str) -> String,
) -> Parsed {
    // #4084's authored unit → domain rows, read once per run.
    let unit_rows = domain::unit_domain_rows(
        &std::fs::read_to_string(format!("{root}/{UNIT_DOMAIN_TTL}")).unwrap_or_default(),
    );
    let dir_rows = domain::surface_domain_rows(
        &std::fs::read_to_string(format!("{root}/{SURFACE_DOMAIN_TTL}")).unwrap_or_default(),
        "chorus:pathPrefix",
    );
    let unit_rows = &unit_rows[..];
    let mut p = Parsed {
        desired: Vec::new(),
        parsed_files: Vec::new(),
        no_case: Vec::new(),
        no_case_buckets: Vec::new(),
        declared: 0,
        inferred: 0,
        complete: true,
        tags: domain::TagCounts::default(),
        tag_lines: Vec::new(),
        needs_unknown: Vec::new(),
    };
    for path in test_files {
        if !registers_cases(path) {
            continue;
        }
        let content = match std::fs::read_to_string(format!("{root}/{path}")) {
            Ok(c) => c,
            Err(_) => {
                // A file we could not read is a fact about this run, not about the
                // repo: its rows are left alone and deletes are refused (#4022).
                p.complete = false;
                continue;
            }
        };
        p.parsed_files.push(path.to_string());
        let names = cases::case_names(path, &content);
        if names.is_empty() {
            p.no_case.push(path.to_string());
            p.no_case_buckets
                .push(cases::no_case_bucket(path, &content));
            continue;
        }
        let fc = cases::file_class(path, &content);
        if let Some(w) = &fc.needs_unknown {
            p.needs_unknown.push(format!("{path}: {w}"));
        }
        if fc.declared {
            p.declared += 1
        } else {
            p.inferred += 1
        }
        // #4201 — the domain comes from the file, never the folder
        // #4201 — the unit the file declares (nearest manifest), for the rule
        // that reads a crate source file's own identity.
        let unit = domain::declared_unit(path, &|p: &str| {
            std::fs::read_to_string(std::path::Path::new(&root).join(p)).ok()
        });
        let placement = domain::place_in_file(
                    &content,
                    path,
                    unit.as_deref(),
                    unit_rows,
                    &dir_rows,
            valid_domains,
            card_domain,
            &|p: &str| std::fs::read_to_string(std::path::Path::new(&root).join(p)).ok(),
        );
        p.tags.read += 1;
        match &placement {
            domain::Placement::Tagged { .. } => p.tags.placed += 1,
            domain::Placement::Conflict { .. } => p.tags.conflicts += 1,
            domain::Placement::Unplaced => p.tags.unplaced += 1,
        }
        if let Some(line) = domain::listing(path, &placement) {
            p.tag_lines.push(line);
        }
        let covers = cases::covers_from(placement.domain(), fc.concern);
        // #5090 AC4 — the File row this case lives in, by the same rule the File row was named
        let in_file = file_name(path);
        for case in names {
            p.desired.push(CaseRow {
                file: path.to_string(),
                case,
                covers: covers.clone(),
                layer: fc.layer.to_string(),
                hermeticity: fc.hermeticity.to_string(),
                concern: fc.concern.map(|c| c.to_string()),
                in_file: in_file.clone(),
                needs: fc.needs.unwrap_or_default().to_string(),
            });
        }
    }
    p
}

/// The share gate's cap and floor, from env (MAX_DOMAIN_SHARE, MIN_CORPUS_FOR_SHARES)
/// with testfiles.py's defaults.
fn share_limits() -> (f64, usize) {
    let cap = std::env::var("MAX_DOMAIN_SHARE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.30);
    let floor = std::env::var("MIN_CORPUS_FOR_SHARES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20);
    (cap, floor)
}

/// The hermetic seams the bats suites drive (#4022 #4106 #4111 #3924 #3996):
/// #4419 — the valid Domain names for a seam: CHORUS_VALID_DOMAINS when set
/// (hermetic), else the Domain rows from the door (an anonymous read, #4433).
fn valid_domains_for_seam() -> Vec<String> {
    let from_env: Vec<String> = std::env::var("CHORUS_VALID_DOMAINS")
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !from_env.is_empty() {
        return from_env;
    }
    let api = std::env::var("CHORUS_OWL_API").unwrap_or_else(|_| "http://localhost:3360".to_string());
    match fetch_rows_where(&api, None, "Domain", "") {
        Ok(rows) => rows
            .into_iter()
            .filter_map(|f| f.into_iter().find(|(k, _)| k == "name").map(|(_, v)| v))
            .filter(|v| !v.is_empty())
            .collect(),
        Err(e) => {
            eprintln!("chorus-crawl: cannot read the Domain list ({e}) — set CHORUS_VALID_DOMAINS or reach the API");
            std::process::exit(2);
        }
    }
}

/// #4419 — one path's domains by the pass's own chain: a readable file is
/// placed by its content (header, unit, rules); an unreadable one by its name,
/// then its tree, then the authored directory rows.
fn domains_for_path(
    path: &str,
    valid: &[String],
    unit_rows: &[(String, String)],
    dir_rows: &[(String, String)],
) -> Vec<String> {
    match std::fs::read_to_string(path) {
        Ok(content) => {
            let unit = domain::declared_unit(path, &|p: &str| std::fs::read_to_string(p).ok());
            domain::place_in_file(
                &content,
                path,
                unit.as_deref(),
                unit_rows,
                dir_rows,
                valid,
                &|_| None,
                &|p: &str| std::fs::read_to_string(p).ok(),
            )
            .domains()
        }
        Err(_) => domain::place_by_file_name(path, valid)
            .or_else(|| domain::place_by_tree(path, valid))
            .or_else(|| domain::place_by_dir(path, valid, dir_rows))
            .map(|s| vec![s.domain])
            .unwrap_or_default(),
    }
}

/// one file in, the answer out, no store, no network. Returns true if one ran.
fn seam(args: &[String]) -> bool {
    let arg = |i: usize| args.get(i).cloned().unwrap_or_default();
    match arg(1).as_str() {
        "--names-of" => {
            let path = arg(2);
            let content = std::fs::read_to_string(&path).unwrap_or_default();
            for n in cases::case_names(&path, &content) {
                println!("{n}");
            }
        }
        "--covers-of" => {
            // #4201 — hermetic: the valid Domain list comes from CHORUS_VALID_DOMAINS
            // (comma-separated) since no store is in reach; prints the domain, or
            // "conflict: ..." / "unplaced".
            let path = arg(2);
            let content = std::fs::read_to_string(&path).unwrap_or_default();
            let valid: Vec<String> = std::env::var("CHORUS_VALID_DOMAINS")
                .unwrap_or_default()
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            // #4201 — the seam must answer with the SAME rules the crawl runs,
            // unit rule included, or it reports a file unplaced that the pass
            // places (seen 2026-09-17 on chorus-hooks).
            let unit = domain::declared_unit(&path, &|p: &str| std::fs::read_to_string(p).ok());
            let unit_rows = domain::unit_domain_rows(
                &std::fs::read_to_string(UNIT_DOMAIN_TTL).unwrap_or_default(),
            );
            let dir_rows = domain::surface_domain_rows(
                &std::fs::read_to_string(SURFACE_DOMAIN_TTL).unwrap_or_default(),
                "chorus:pathPrefix",
            );
            let placement = domain::place_in_file(
                &content,
                &path,
                unit.as_deref(),
                &unit_rows,
                &dir_rows,
                &valid,
                &|_| None,
                &|p: &str| std::fs::read_to_string(p).ok(),
            );
            let concern = cases::file_class(&path, &content).concern;
            let covers = cases::covers_from(placement.domain(), concern);
            // #4201 — the answer on stdout, the reason on stderr. Printing
            // both on one line made the seam unreadable by anything that
            // compares it: `security (unplaced …)` never equals `security`.
            println!("{covers}");
            if let Some(l) = domain::listing(&path, &placement) {
                eprintln!("{l}");
            }
        }
        "--domains-of" => {
            // #4419 — the domains the crawler WILL give each path, from the same
            // rules the pass runs, read from the working tree (a new file is not
            // in the graph until after its land). One line per path:
            // `path<TAB>d1,d2` or `path<TAB>` when no rule places it. The valid
            // Domain list is CHORUS_VALID_DOMAINS, else the store's Domain rows.
            // Used by werk-test's selection and the pre-commit domain check.
            let valid = valid_domains_for_seam();
            let unit_rows = domain::unit_domain_rows(
                &std::fs::read_to_string(UNIT_DOMAIN_TTL).unwrap_or_default(),
            );
            let dir_rows = domain::surface_domain_rows(
                &std::fs::read_to_string(SURFACE_DOMAIN_TTL).unwrap_or_default(),
                "chorus:pathPrefix",
            );
            for path in args.iter().skip(2) {
                let doms = domains_for_path(path, &valid, &unit_rows, &dir_rows);
                println!("{path}\t{}", doms.join(","));
            }
        }
        "--classify" => {
            let path = arg(2);
            let content = std::fs::read_to_string(&path).unwrap_or_default();
            let fc = cases::file_class(&path, &content);
            println!(
                "{} {} {} {}",
                fc.layer,
                fc.hermeticity,
                fc.concern.unwrap_or("-"),
                if fc.declared { "declared" } else { "inferred" }
            );
        }
        "--check-shares" => {
            let json = std::fs::read_to_string(arg(2)).unwrap_or_default();
            let counts = match cases::parse_count_object(&json) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("chorus-crawl: {e}");
                    std::process::exit(2);
                }
            };
            let (cap, floor) = share_limits();
            match cases::check_shares(&counts, cap, floor) {
                Ok(()) => println!("shares ok"),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
        }
        _ => return false,
    }
    true
}

/// #4201 — a run that cannot write must say so ON the count line, not in a
/// footnote. `--reconcile` is read-only, but its `posted/replaced/deleted`
/// line was byte-identical to a write pass's, and the disclaimer sat eleven
/// lines below. On 2026-09-17 that cost an afternoon: two reconciles were read
/// as data changes, and the store never moved. The counts a run did not make
/// carry the reason on the same line.
fn wrote_nothing(dry_run: bool, reconciling: bool) -> &'static str {
    match (dry_run, reconciling) {
        (true, _) => "  (dry-run — NOTHING WRITTEN)",
        (_, true) => "  (--reconcile is read-only — NOTHING WRITTEN, this is what a write pass would do)",
        _ => "",
    }
}

#[cfg(test)]
mod wrote_nothing_4201 {
    use super::wrote_nothing;

    /// Negative proof: the state that cost the afternoon — a reconcile whose
    /// counts read as writes. The line must name itself read-only.
    #[test]
    fn a_reconcile_line_says_nothing_was_written() {
        let s = wrote_nothing(false, true);
        assert!(s.contains("NOTHING WRITTEN"), "{s}");
        assert!(s.contains("read-only"), "{s}");
    }

    #[test]
    fn a_dry_run_line_says_nothing_was_written() {
        assert!(wrote_nothing(true, false).contains("NOTHING WRITTEN"));
    }

    /// Control: a real write pass carries no disclaimer, so the marker never
    /// becomes noise that stops being read.
    #[test]
    fn a_write_pass_carries_no_disclaimer() {
        assert_eq!(wrote_nothing(false, false), "");
    }
}

// #4472 — the services crawl's I/O. Every rule is in services.rs.
//
// chorus-crawl services [--dry-run] [--timestamp ISO]
//                       [--mapping FILE --services-ttl FILE]
// Walks launchd on both machines, writes the changed rows through the door
// as CHORUS_ROLE, and reports every finding; any finding exits 1.
fn run_services(args: &[String]) -> i32 {
    use chorus_crawl::services::*;
    if args.first().map(String::as_str) == Some("--changed") {
        return run_services_changed(&args[1..]);
    }
    const WITH_VALUE: &[&str] = &["--timestamp", "--mapping", "--services-ttl"];
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if WITH_VALUE.contains(&a) {
            i += 2;
        } else if a == "--dry-run" || a == "--check-mapping" {
            i += 1;
        } else {
            eprintln!("chorus-crawl services: unknown arg {a} — nothing ran");
            return 2;
        }
    }
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let root = std::env::var("CHORUS_ROOT").unwrap_or_else(|_| ".".to_string());
    let mapping_path = flag("--mapping").unwrap_or_else(|| format!("{root}/platform/config/service-instance-map.json"));
    let ttl_path = flag("--services-ttl").unwrap_or_else(|| format!("{root}/designing/data/service-instances.ttl"));
    let mapping = {
        let parsed = std::fs::read_to_string(&mapping_path).map_err(|e| e.to_string()).and_then(|t| parse_mapping(&t));
        let ttl = std::fs::read_to_string(&ttl_path);
        match (parsed, ttl) {
            (Ok(map), Ok(ttl)) => {
                let bad = unknown_targets(&map, &authored_services(&ttl));
                if !bad.is_empty() {
                    eprintln!("chorus-crawl services: REFUSE — mapping targets unknown Service(s): {}", bad.join(", "));
                    return 2;
                }
                // a werk slot is service-werk by rule (service_for); an entry for
                // one goes stale the moment its card's env comes down
                let slots: Vec<&str> = map.iter().map(|(k, _)| k.as_str()).filter(|k| k.contains(".werk.")).collect();
                if !slots.is_empty() {
                    eprintln!("chorus-crawl services: REFUSE — werk-slot labels need no mapping entry: {}", slots.join(", "));
                    return 2;
                }
                map
            }
            (Err(e), _) => { eprintln!("chorus-crawl services: mapping {mapping_path}: {e}"); return 2; }
            (_, Err(e)) => { eprintln!("chorus-crawl services: services TTL {ttl_path}: {e}"); return 2; }
        }
    };
    // the mapping alone, checked without walking anything (its test's seam)
    if args.iter().any(|a| a == "--check-mapping") {
        println!("services: mapping {mapping_path} — {} entries, every target an authored Service or none", mapping.len());
        return 0;
    }
    let now = now_secs();
    let ts = flag("--timestamp").unwrap_or_else(|| chorus_crawl::iso_from_secs(now));
    let machines: Vec<(String, MachineWalk)> = vec![("library".into(), walk_local_units()), ("bedroom".into(), walk_bedroom_units())];
    let n = |w: &MachineWalk| match w { Ok(u) => u.len().to_string(), Err(e) => format!("error:{}", e.chars().take(40).collect::<String>()) };
    println!("services: walked library {} units, bedroom {}", n(&machines[0].1), n(&machines[1].1));
    let walked: Vec<&str> = machines.iter().filter(|(_, w)| w.is_ok()).map(|(m, _)| m.as_str()).collect();
    let unwalked: Vec<(String, String)> = machines.iter().filter_map(|(m, w)| w.as_ref().err().map(|e| (m.clone(), e.clone()))).collect();
    let desired: Vec<(&String, &Unit)> = machines
        .iter()
        .filter_map(|(m, w)| w.as_ref().ok().map(|us| (m, us)))
        .flat_map(|(m, us)| us.iter().map(move |u| (m, u)))
        .collect();

    let api = std::env::var("CHORUS_OWL_API").unwrap_or_else(|_| "http://localhost:3360".to_string());
    let role = match declared_role(std::env::var("CHORUS_ROLE").ok()) {
        Ok(r) => r,
        Err(e) => { eprintln!("chorus-crawl services: {e}"); return 2; }
    };
    let ident = match Identity::open(&root, &role) {
        Ok(i) => std::cell::RefCell::new(i),
        Err(e) => { eprintln!("chorus-crawl services: {e}"); return 2; }
    };
    // #4472 AC2 — where each library unit's code came from
    let prov = {
        let token = match ident.borrow_mut().bearer() { Ok(t) => t, Err(e) => { eprintln!("chorus-crawl services: {e}"); return 2; } };
        let codefiles = match fetch_rows(&api, &token, "CodeFile") {
            Ok(rows) => rows.iter().filter_map(|r| r.iter().find(|(k, _)| k == "name").map(|(_, v)| v.clone())).collect(),
            Err(e) => { eprintln!("chorus-crawl services: cannot read CodeFile rows — {e}"); return 2; }
        };
        let deploys = match spine_deploys(dry_run) { Ok(d) => d, Err(e) => { eprintln!("chorus-crawl services: spine: {e}"); return 2; } };
        Provenance { deploys, sources: repo_bins(&root), codefiles }
    };
    let desired: Vec<DoorRow> = desired
        .into_iter()
        .map(|(m, u)| {
            let row = desired_row(m, u, &mapping, &ts);
            if m == "library" { with_provenance(row, u, &prov) } else { row }
        })
        .collect();
    let has = |k: &str| desired.iter().filter(|r| !r.get(k).is_empty()).count();
    println!(
        "services: evidence — {} listening, {} with deployedCommit, {} with cdhash, {} with sourcePath",
        has("listensOn"), has("deployedCommit"), has("cdhash"), has("sourcePath")
    );
    let mut current: Vec<DoorRow> = Vec::new();
    let mut legacy = 0usize;
    let mut colls: Vec<(UnitClass, String)> = Vec::new();
    for (class, kind) in [(UnitClass::ServiceInstance, "ServiceInstance"), (UnitClass::ScheduledJob, "ScheduledJob")] {
        let token = match ident.borrow_mut().bearer() { Ok(t) => t, Err(e) => { eprintln!("chorus-crawl services: {e}"); return 2; } };
        let coll = match collection_for(&api, kind) { Ok(c) => c, Err(e) => { eprintln!("chorus-crawl services: {e}"); return 2; } };
        let rows = match fetch_rows_with(&api, Some(&token), kind, "", door_page_rows) { Ok(r) => r, Err(e) => { eprintln!("chorus-crawl services: cannot read {kind} rows — {e}"); return 2; } };
        for fields in rows {
            let name = fields.iter().find(|(k, _)| k == "name").map(|(_, v)| v.clone()).unwrap_or_default();
            // #3870 rows were written straight to the store with urn: names the
            // door cannot address; they are counted, never planned against.
            if name.starts_with("urn:") {
                legacy += 1;
                continue;
            }
            let fields = written_form(fields.into_iter().filter(|(k, _)| k != "name").collect());
            current.push(DoorRow { class, name, fields });
        }
        colls.push((class, coll));
    }
    let coll_of = |c: UnitClass| colls.iter().find(|(k, _)| *k == c).map(|(_, v)| v.clone()).unwrap_or_default();
    let p = plan(desired.clone(), &current, &walked, now, &secs_from_iso);
    let mut found = findings(&desired, &p, &mapping, &unwalked);
    // rows the run did not touch and nothing has refreshed in a day
    let touched: Vec<&str> = p.update.iter().chain(p.retire.iter()).map(|r| r.name.as_str()).collect();
    let untouched: Vec<DoorRow> = current.iter().filter(|c| !touched.contains(&c.name.as_str()) && !desired.iter().any(|d| d.name == c.name)).cloned().collect();
    found.extend(stale_rows(&untouched, now, &secs_from_iso));
    // AC4 — the #3870 rows are retired by the model deploy (staged in
    // model-retirements.jsonl); one still here is reported, never ignored
    if legacy > 0 {
        found.push(format!("legacy: {legacy} #3870 rows with urn: names the door cannot address are still in the graph"));
    }
    println!(
        "services: {} rows observed · create {} · update {} · retire {} · unchanged {} · old #3870 rows still in the graph {}",
        desired.len(), p.create.len(), p.update.len(), p.retire.len(), p.unchanged, legacy
    );
    let mut failed: Vec<String> = Vec::new();
    if dry_run {
        println!("services: dry-run — NOTHING WRITTEN");
    } else {
        let body = |r: &DoorRow| {
            let mut f = vec![("name".to_string(), r.name.clone())];
            f.extend(r.fields.iter().cloned());
            fields_json(&f)
        };
        for class in [UnitClass::ServiceInstance, UnitClass::ScheduledJob] {
            let coll = coll_of(class);
            let batch: Vec<String> = p.create.iter().filter(|r| r.class == class).map(body).collect();
            for chunk in batch.chunks(200) {
                if let Err(e) = write(&ident, &api, "POST", &format!("{coll}/batch"), Some(&format!("[{}]", chunk.join(",")))) {
                    failed.push(format!("create batch of {}: {e}", chunk.len()));
                }
            }
        }
        for r in &p.update {
            if let Err(e) = write(&ident, &api, "PUT", &format!("{}/{}", coll_of(r.class), r.name), Some(&body(r))) {
                failed.push(format!("update {}: {e}", r.name));
            }
        }
        for r in &p.retire {
            if let Err(e) = write(&ident, &api, "DELETE", &format!("{}/{}", coll_of(r.class), r.name), None) {
                failed.push(format!("retire {}: {e}", r.name));
            }
        }
    }
    // AC6 — one number, read back from the door, against what launchd listed
    let launchd = prod_count(&desired);
    if dry_run || !failed.is_empty() {
        println!("services: launchd lists {launchd} of our service instances on {}", walked.join(" + "));
    } else {
        let token = ident.borrow_mut().bearer().unwrap_or_default();
        match fetch_rows_with(&api, Some(&token), "ServiceInstance", "", door_page_rows) {
            Ok(rows) => {
                let rows: Vec<DoorRow> = rows
                    .into_iter()
                    .map(|f| DoorRow { class: UnitClass::ServiceInstance, name: f.iter().find(|(k, _)| k == "name").map(|(_, v)| v.clone()).unwrap_or_default(), fields: f })
                    .filter(|r| !r.name.starts_with("urn:") && walked.contains(&r.get("onMachine")))
                    .collect();
                let door = prod_count(&rows);
                println!("services in prod: {door} (door) · launchd lists {launchd} on {}", walked.join(" + "));
                if door != launchd {
                    found.push(format!("count: the door says {door} service instances, launchd lists {launchd}"));
                }
            }
            Err(e) => found.push(format!("count: could not read the rows back — {e}")),
        }
    }
    for f in &found {
        println!("  finding: {f}");
    }
    for f in &failed {
        eprintln!("  FAILED: {f}");
    }
    if !failed.is_empty() {
        return 2;
    }
    if found.is_empty() {
        println!("services: green — every unit is mapped or external, nothing stale");
        0
    } else {
        println!("services: RED — {} finding(s)", found.len());
        1
    }
}

/// AC7 — `services --changed <path>…`: the units a change touches, read from
/// the door (sourcePath → the CodeFile's filePath), one `machine label` line
/// each. Read-only. env-up asks this to know which services to start.
fn run_services_changed(paths: &[String]) -> i32 {
    use chorus_crawl::services::*;
    if paths.is_empty() {
        eprintln!("chorus-crawl services --changed: name at least one repo-relative path");
        return 2;
    }
    let api = std::env::var("CHORUS_OWL_API").unwrap_or_else(|_| "http://localhost:3360".to_string());
    let read = |kind: &str| fetch_rows_with(&api, None, kind, "", door_page_rows);
    let files: Vec<(String, String)> = match read("CodeFile") {
        Ok(rows) => rows
            .iter()
            .filter_map(|r| {
                let get = |k: &str| r.iter().find(|(f, _)| f == k).map(|(_, v)| v.clone());
                Some((get("name")?, get("filePath")?))
            })
            .collect(),
        Err(e) => { eprintln!("chorus-crawl services --changed: cannot read CodeFile rows — {e}"); return 2; }
    };
    let mut hits: Vec<String> = Vec::new();
    for kind in ["ServiceInstance", "ScheduledJob"] {
        let rows = match read(kind) { Ok(r) => r, Err(e) => { eprintln!("chorus-crawl services --changed: cannot read {kind} rows — {e}"); return 2; } };
        for r in rows {
            let r = written_form(r);
            let get = |k: &str| r.iter().find(|(f, _)| f == k).map(|(_, v)| v.as_str()).unwrap_or("");
            if get("runState") == "absent" {
                continue;
            }
            let Some((_, source)) = files.iter().find(|(n, _)| n == get("sourcePath")) else { continue };
            if paths.iter().any(|p| touched_by(p, source)) {
                hits.push(format!("{} {}", get("onMachine"), get("launchdLabel")));
            }
        }
    }
    hits.sort();
    for h in &hits {
        println!("{h}");
    }
    0
}

fn walk_local_units() -> chorus_crawl::services::MachineWalk {
    use chorus_crawl::services::*;
    let list = sh("launchctl", &["list"], "/").map_err(|e| e.to_string())?;
    let home = std::env::var("HOME").unwrap_or_default();
    let dirs = [format!("{home}/Library/LaunchAgents"), "/Library/LaunchAgents".into(), "/Library/LaunchDaemons".into()];
    let uid = sh("id", &["-u"], "/").map(|s| s.trim().to_string()).unwrap_or_default();
    // absolute path: launchd's PATH for this job has no /usr/sbin, so a bare "lsof"
    // failed there and every library port was silently empty (10 of 52 listening, 2026-10-10)
    let listens = match sh(LSOF, &["-nP", "-iTCP", "-sTCP:LISTEN", "-F", "pn"], "/") {
        Ok(t) => parse_lsof_listen(&t),
        Err(e) => {
            eprintln!("services: library ports unmeasured — {LSOF} failed: {e}");
            Default::default()
        }
    };
    let tree = parse_ps(&sh("ps", &["-axo", "pid=,ppid="], "/").unwrap_or_default());
    // #4081 — what launchd will actually run: print-disabled, not the plist's Disabled key
    let disabled = sh("launchctl", &["print-disabled", &format!("gui/{uid}")], "/").ok().map(|t| chorus_crawl::schedule::disabled_labels(&t));
    Ok(parse_launchctl_list(&list)
        .into_iter()
        .map(|u| {
            let mut meta = dirs
                .iter()
                .map(|d| format!("{d}/{}.plist", u.label))
                .find(|p| std::path::Path::new(p).exists())
                .and_then(|p| sh("plutil", &["-convert", "json", "-o", "-", &p], "/").ok())
                .and_then(|j| parse_json(&j).ok())
                .map(|j| plist_meta(&j))
                .unwrap_or_default();
            // print is read for every unit: it is where argv lives for app-bundle units,
            // and the only place that tells a clean exit from a job that never ran
            let text = sh("launchctl", &["print", &format!("gui/{uid}/{}", u.label)], "/").unwrap_or_default();
            if meta.argv.is_empty() {
                let (argv, bundle) = parse_launchctl_print(&text);
                meta.argv = argv;
                meta.bundle_id = bundle;
            }
            let last_exit_code = last_exit_from_print(&text);
            meta.runs = chorus_crawl::schedule::runs_from_print(&text);
            meta.never_exited = chorus_crawl::schedule::never_exited(&text);
            meta.disabled = disabled.as_ref().map(|d| d.contains(&u.label));
            meta.log_written = meta.log_path.as_ref().and_then(|p| std::fs::metadata(p).ok()).and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
            let ports = u.pid.as_deref().and_then(|p| p.parse().ok()).map(|p| ports_of(p, &listens, &tree)).unwrap_or_default();
            Unit { run_state: u.run_state().into(), last_exit_code, label: u.label, meta, evidence_unavailable: false, ports }
        })
        .collect())
}

/// Bedroom over ssh: the list, then each plist as JSON. No `launchctl print`
/// remotely — the gui domain is not reachable from a non-interactive session.
/// `find`, never a shell glob: bedroom's zsh makes an unmatched glob fatal.
fn walk_bedroom_units() -> chorus_crawl::services::MachineWalk {
    use chorus_crawl::services::*;
    let cmd = "launchctl list ; echo ---PLISTS--- ; \
        for f in $(find ~/Library/LaunchAgents /Library/LaunchAgents /Library/LaunchDaemons -maxdepth 1 -name 'com.*.plist' 2>/dev/null); do \
        case \"$f\" in *com.apple*) continue;; esac; \
        [ -f \"$f\" ] && echo \"FILE:$f\" && plutil -convert json -o - \"$f\" 2>/dev/null && echo; done ; \
        echo ---PRINT--- ; U=$(id -u); for f in $(find ~/Library/LaunchAgents -maxdepth 1 -name 'com.*.plist' 2>/dev/null); do \
        l=$(basename \"$f\" .plist); echo \"UNIT:$l\"; launchctl print gui/$U/$l 2>/dev/null | grep -E 'runs = |last exit code = '; \
        lp=$(plutil -extract StandardOutPath raw -o - \"$f\" 2>/dev/null); [ -n \"$lp\" ] && [ -e \"$lp\" ] && echo \"logmtime = $(stat -f %m \"$lp\")\"; done ; \
        echo ---DISABLED--- ; launchctl print-disabled gui/$(id -u) 2>/dev/null ; \
        echo ---LSOF--- ; /usr/sbin/lsof -nP -iTCP -sTCP:LISTEN -F pn 2>/dev/null ; echo ---PS--- ; ps -axo pid=,ppid=";
    let remote = sh("ssh", &["-o", "ConnectTimeout=5", "bedroom", cmd], "/").map_err(|e| e.to_string())?;
    Ok(parse_bedroom_walk(&remote))
}

/// #4472 AC2 — the latest promoted deploy of each binary, from the spine.
/// The spine is never rotated (it is the memory layer), so a ledger beside it
/// records how far it was read and the answer so far; each run folds in only
/// what was appended. A spine shorter than the ledger's offset is reread
/// whole. A dry run reads but does not move the ledger.
fn spine_deploys(dry_run: bool) -> Result<chorus_crawl::services::Deploys, String> {
    use chorus_crawl::services::*;
    use std::io::{BufRead, Seek};
    let home = std::env::var("HOME").map_err(|_| "HOME unset".to_string())?;
    let spine = std::env::var("CHORUS_SPINE").unwrap_or_else(|_| format!("{home}/.chorus/chorus.log"));
    let ledger = std::env::var("CHORUS_SERVICE_LEDGER").unwrap_or_else(|_| format!("{home}/.chorus/service-deploys.ledger"));
    let len = std::fs::metadata(&spine).map_err(|e| format!("{spine}: {e}"))?.len();
    let (mut offset, mut deploys) = std::fs::read_to_string(&ledger).ok().and_then(|t| parse_ledger(&t)).unwrap_or((0, Deploys::new()));
    if offset > len {
        (offset, deploys) = (0, Deploys::new());
    }
    let mut f = std::fs::File::open(&spine).map_err(|e| format!("{spine}: {e}"))?;
    f.seek(std::io::SeekFrom::Start(offset)).map_err(|e| e.to_string())?;
    let mut r = std::io::BufReader::with_capacity(1 << 20, f);
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = r.read_until(b'\n', &mut line).map_err(|e| e.to_string())?;
        if n == 0 || line.last() != Some(&b'\n') {
            break; // EOF, or a line still being written: read it next run
        }
        offset += n as u64;
        if line.windows(15).any(|w| w == b"binary.deployed") {
            fold_deploys(&mut deploys, &String::from_utf8_lossy(&line));
        }
    }
    if !dry_run {
        let tmp = format!("{ledger}.tmp");
        std::fs::write(&tmp, ledger_text(offset, &deploys)).and_then(|_| std::fs::rename(&tmp, &ledger)).map_err(|e| format!("{ledger}: {e}"))?;
    }
    Ok(deploys)
}

/// #4472 AC2 — every crate binary in the repo → its source file.
fn repo_bins(root: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let Ok(dirs) = std::fs::read_dir(format!("{root}/platform/services")) else { return out };
    let mut dirs: Vec<_> = dirs.flatten().map(|d| d.file_name().to_string_lossy().to_string()).collect();
    dirs.sort();
    for d in dirs {
        let rel = format!("platform/services/{d}");
        if let Ok(toml) = std::fs::read_to_string(format!("{root}/{rel}/Cargo.toml")) {
            let has_main = std::path::Path::new(&format!("{root}/{rel}/src/main.rs")).exists();
            out.extend(chorus_crawl::services::crate_bins(&rel, &toml, has_main));
        }
    }
    out
}

const PASS_FLAGS: &[&str] = &["--undo", "--dry-run", "--reconcile", "--validate", "--target"];

// #4446 — a scheduled job logs its own failure.
#[allow(dead_code)] // each crate uses part of the shared helper
mod service_lifecycle {
    include!("../../shared/service_lifecycle.rs");
}

/// #4485 — the infrastructure crawl: walk each machine (df and its own facts,
/// measured there, never config), write Machine and Disk rows through the door
/// changed-only, then report. Findings exit 1; a machine not walked is one.
fn run_infra(args: &[String]) -> i32 {
    use chorus_crawl::infra::*;
    if let Some(bad) = args.iter().find(|a| a.as_str() != "--dry-run") {
        eprintln!("chorus-crawl infra: unknown arg {bad} — nothing ran");
        return 2;
    }
    let dry_run = !args.is_empty();
    let root = std::env::var("CHORUS_ROOT").unwrap_or_else(|_| ".".to_string());
    let now = now_secs();
    let ts = chorus_crawl::iso_from_secs(now);
    let walk = |out: Result<String, String>| -> Result<(MachineFacts, Vec<DiskReading>), String> { out.and_then(|t| parse_walk(&t)) };
    let machines: Vec<(&str, Result<(MachineFacts, Vec<DiskReading>), String>)> = vec![
        ("library", walk(sh("sh", &["-c", WALK_CMD], "/"))),
        ("bedroom", walk(sh("ssh", &["-o", "ConnectTimeout=5", "-o", "BatchMode=yes", "bedroom", WALK_CMD], "/"))),
    ];
    // #4422 — the disks a live store sits on can be findings; a closed store (the
    // video archive) never makes its disk one. No store rows → system volumes only.
    let store_disks: Vec<String> = {
        let api = std::env::var("CHORUS_OWL_API").unwrap_or_else(|_| "http://localhost:3360".to_string());
        match fetch_rows_with(&api, None, "PersistenceStore", "", chorus_crawl::services::door_page_rows) {
            Ok(rows) => chorus_crawl::stores::live_store_disks(
                &rows.into_iter().map(|f| Row { kind: "PersistenceStore", name: String::new(), fields: chorus_crawl::services::written_form(f) }).collect::<Vec<_>>(),
            ),
            Err(e) => {
                println!("infra: no store rows read ({e}) — only the system volumes can be findings");
                Vec::new()
            }
        }
    };
    let (desired, found, notes) = walk_results(&machines, &store_disks, &ts);
    for n in &notes {
        println!("infra: {n}");
    }

    let api = std::env::var("CHORUS_OWL_API").unwrap_or_else(|_| "http://localhost:3360".to_string());
    let role = match declared_role(std::env::var("CHORUS_ROLE").ok()) {
        Ok(r) => r,
        Err(e) => { eprintln!("chorus-crawl infra: {e}"); return 2; }
    };
    let ident = match Identity::open(&root, &role) {
        Ok(i) => std::cell::RefCell::new(i),
        Err(e) => { eprintln!("chorus-crawl infra: {e}"); return 2; }
    };
    let mut current: Vec<Row> = Vec::new();
    let mut colls: Vec<(&str, String)> = Vec::new();
    for kind in ["Machine", "Disk"] {
        let token = match ident.borrow_mut().bearer() { Ok(t) => t, Err(e) => { eprintln!("chorus-crawl infra: {e}"); return 2; } };
        let coll = match collection_for(&api, kind) { Ok(c) => c, Err(e) => { eprintln!("chorus-crawl infra: {e}"); return 2; } };
        let rows = match fetch_rows_with(&api, Some(&token), kind, "", chorus_crawl::services::door_page_rows) {
            Ok(r) => r,
            Err(e) => { eprintln!("chorus-crawl infra: cannot read {kind} rows — {e}"); return 2; }
        };
        for fields in rows {
            let name = fields.iter().find(|(k, _)| k == "name").map(|(_, v)| v.clone()).unwrap_or_default();
            let fields = chorus_crawl::services::written_form(fields.into_iter().filter(|(k, _)| k != "name").collect());
            current.push(Row { kind, name, fields });
        }
        colls.push((kind, coll));
    }
    let coll_of = |k: &str| colls.iter().find(|(c, _)| *c == k).map(|(_, v)| v.clone()).unwrap_or_default();
    let p = plan(desired, &current, now, &chorus_crawl::services::secs_from_iso);
    println!("infra: create {} · update {} · unchanged {}", p.create.len(), p.update.len(), p.unchanged);
    let mut failed: Vec<String> = Vec::new();
    if dry_run {
        println!("infra: dry-run — NOTHING WRITTEN");
    } else {
        let body = |r: &Row| {
            let mut f = vec![("name".to_string(), r.name.clone())];
            f.extend(r.fields.iter().cloned());
            fields_json(&f)
        };
        for (kind, rows) in creates_by_kind(&p.create) {
            let creates: Vec<String> = rows.into_iter().map(body).collect();
            for chunk in creates.chunks(200) {
                if let Err(e) = write(&ident, &api, "POST", &format!("{}/batch", coll_of(kind)), Some(&format!("[{}]", chunk.join(",")))) {
                    failed.push(format!("create batch of {} {kind}: {e}", chunk.len()));
                }
            }
        }
        for r in &p.update {
            if let Err(e) = write(&ident, &api, "PUT", &format!("{}/{}", coll_of(r.kind), r.name), Some(&body(r))) {
                failed.push(format!("update {}: {e}", r.name));
            }
        }
        if failed.is_empty() {
            println!("infra: wrote {}", p.create.len() + p.update.len());
        }
    }
    for f in &failed {
        println!("infra: WRITE FAILED {f}");
    }
    for f in &found {
        match f {
            Finding::DiskFull { machine, mount, percent } => println!("infra: FINDING {machine} {mount} {percent}% full"),
            Finding::Unmeasured { machine, reason } => println!("infra: FINDING {machine} UNMEASURED — {reason}"),
        }
    }
    if !failed.is_empty() { 2 } else if !found.is_empty() { 1 } else { 0 }
}

/// #4499 — the code crawl: every unit of code (crate, package, model, shared
/// include) and its dependsOn edges, from the build files, written through the
/// door changed-only. A unit no build file states any more is deleted, and its
/// edges go with it: the data is rebuilt from the tree on every land.
/// #4405 reopen 4 — `sensor <name> [--target T] [--dry-run] [--requested-by R]`:
/// one sensor pass, recorded. It writes a SensorRun row (running), runs the
/// pass as a child of this same binary with its output passed through, reads
/// the pass's tally line back, and closes the row green or red with the
/// counts. borg-tend-herald starts this detached, so a 40-minute pass has no wall.
/// A store that does not serve SensorRun yet is said out loud and the pass
/// still runs: the record is missing, the look is not.
fn a_sensor(args: &[String]) -> &str {
    args.first().map(String::as_str).unwrap_or("")
}

fn run_sensor(args: &[String]) -> i32 {
    use chorus_crawl::sensor_run::*;
    let Some(sensor) = args.first().filter(|a| SENSORS.contains(&a.as_str())).cloned() else {
        eprintln!("chorus-crawl sensor: name one of {} — nothing ran", SENSORS.join(", "));
        return 2;
    };
    let (mut target, mut dry_run, mut requested_by, mut run) = (None::<String>, false, None::<String>, None::<String>);
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--dry-run" => dry_run = true,
            "--target" => target = it.next().cloned(),
            "--requested-by" => requested_by = it.next().cloned(),
            // borg-tend-herald names the run so it can hand the name back before the pass ends
            "--run" => match it.next() {
                Some(r) if is_run_name(r, a_sensor(args)) => run = Some(r.clone()),
                _ => { eprintln!("chorus-crawl sensor: --run needs a name like <sensor>-<stamp>, lowercase — nothing ran"); return 2; }
            },
            bad => { eprintln!("chorus-crawl sensor: unknown arg {bad} — nothing ran"); return 2; }
        }
    }
    // #4634 — the spine sensor is the events pass's 10-minute write-age check
    let mut pass: Vec<String> = match sensor.as_str() {
        "files" => vec![],
        "spine" => vec!["events".to_string(), "--age-only".to_string()],
        _ => vec![sensor.clone()],
    };
    if let Some(t) = &target { pass.extend(["--target".to_string(), t.clone()]); }
    if dry_run { pass.push("--dry-run".to_string()); }
    let home = std::env::var("CHORUS_ROOT").unwrap_or_else(|_| ".".to_string());
    let what = target.as_deref().map(repo_of_dir).unwrap_or_else(|| {
        if matches!(sensor.as_str(), "code" | "files") { repo_of_dir(&home) } else { sh("scutil", &["--get", "LocalHostName"], &home).map(|h| h.trim().to_lowercase()).unwrap_or_else(|_| "localhost".into()) }
    });
    let now = || sh("date", &["-u", "+%Y-%m-%dT%H:%M:%SZ"], ".").map(|d| d.trim().to_string()).unwrap_or_default();
    let started = now();
    let name = run.unwrap_or_else(|| run_name(&sensor, &started));

    // the record, when the store can hold it; never on a dry run (it writes nothing)
    let api = std::env::var("CHORUS_OWL_API").unwrap_or_else(|_| "http://localhost:3360".to_string());
    // #4568 — herald-run runs as its caller; the pass writes the Sensor owner's
    // rows, so it runs only as that owner (a dry run writes nothing)
    let mut owner: Option<String> = None;
    if !dry_run {
        let caller = std::env::var("CHORUS_ROLE").unwrap_or_default();
        // no row yet (404) → its first run creates it; any other failed read refuses
        let row = match collection_for(&api, "Sensor").and_then(|sc| match curl(&api, "GET", &format!("{sc}/{sensor}"), None, None) {
            Ok(body) => Ok(Some(body)),
            Err(e) if e.contains("HTTP 404") => Ok(None),
            Err(e) => Err(e),
        }) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("chorus-crawl sensor: cannot read the {sensor} Sensor row ({e}) — nothing ran");
                return 2;
            }
        };
        if let Err(e) = owner_may_run(&sensor, &caller, row.as_deref()) {
            eprintln!("chorus-crawl sensor: {e}");
            return 2;
        }
        owner = event_owner(row.as_deref(), &caller);
    }
    let record = if dry_run { None } else {
        let ident = declared_role(std::env::var("CHORUS_ROLE").ok()).and_then(|r| Identity::open(&home, &r));
        match (ident, collection_for(&api, "SensorRun")) {
            (Ok(i), Ok(coll)) => Some((std::cell::RefCell::new(i), coll)),
            (Err(e), _) | (_, Err(e)) => { println!("sensor {sensor}: run NOT recorded ({e}) — UNMEASURED, the pass still runs"); None }
        }
    };
    // the Sensor row, written by its first run as its owner (rows live in the store)
    if let Some((ident, _)) = &record {
        match collection_for(&api, "Sensor") {
            Ok(sc) => {
                if curl(&api, "GET", &format!("{sc}/{sensor}"), None, None).is_err() {
                    let mut body = vec![("name".to_string(), sensor.clone())];
                    body.extend(sensor_fields(&sensor).unwrap_or_default());
                    match write(ident, &api, "POST", &format!("{sc}/batch"), Some(&format!("[{}]", fields_json(&body)))) {
                        Ok(_) => println!("sensor {sensor}: Sensor row created"),
                        Err(e) => println!("sensor {sensor}: Sensor row NOT created ({e})"),
                    }
                }
            }
            Err(e) => println!("sensor {sensor}: Sensor row NOT checked ({e})"),
        }
    }
    // #4405 reopen 5 — a run the store did not take is not closed and does not
    // read green: on prod the first runs were refused (422) and still said green.
    let mut recorded = false;
    if let Some((ident, coll)) = &record {
        let row = run_fields(&sensor, &what, &started, None, "running", None, requested_by.as_deref());
        let mut body = vec![("name".to_string(), name.clone())];
        body.extend(row);
        match write(ident, &api, "POST", &format!("{coll}/batch"), Some(&format!("[{}]", fields_json(&body)))) {
            Ok(_) => recorded = true,
            Err(e) => println!("sensor {sensor}: run NOT recorded ({e}) — the pass still runs"),
        }
    }
    println!("sensor {sensor}: run {name} on {what} started {started}");

    let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "chorus-crawl".into());
    let out = Command::new(&exe).args(&pass).env("CHORUS_SENSOR_RUN", &name).output();
    let (exit, text) = match out {
        Ok(o) => {
            let t = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
            (o.status.code().unwrap_or(1), t)
        }
        Err(e) => (1, format!("sensor {sensor}: could not start the pass: {e}")),
    };
    print!("{text}");
    let counts = tally(&sensor, &text);
    let result = outcome(exit, counts);
    let ended = now();
    if let (true, Some((ident, coll))) = (recorded, &record) {
        // only what the end adds: the door's PATCH merges, and the fields set
        // at the start do not change
        let row: Vec<(String, String)> = run_fields(&sensor, &what, &started, Some(&ended), result, counts, None)
            .into_iter().filter(|(k, _)| !matches!(k.as_str(), "runOfSensor" | "runTarget" | "startedAt")).collect();
        if let Err(e) = write(ident, &api, "PATCH", &format!("{coll}/{name}"), Some(&fields_json(&row))) {
            println!("sensor {sensor}: run {name} could not be closed ({e})");
        }
    }
    if !dry_run && !recorded {
        println!("sensor {sensor}: run {name} UNMEASURED at {ended} (the pass was {result}, but the store holds no record of it)");
        return if exit != 0 { exit } else { 1 };
    }
    println!("sensor {sensor}: run {name} {result} at {ended}");
    // #4666 — the event the not-green alert reads (Loki job=chorus-operations)
    let reason = chorus_crawl::sensor_run::run_reason(result, &text);
    if let Some(r) = &reason {
        println!("sensor {sensor}: run {name} {result} because: {r}");
    }
    if let Some(mut ev) = run_event_args(&sensor, &name, result, owner.as_deref(), dry_run) {
        // #4714 — the reason rides the event, so Loki shows why, not only that
        ev.extend(reason.map(|r| format!("reason={r}")));
        let log = format!("{home}/platform/scripts/chorus-log");
        if let Err(e) = Command::new(&log).args(&ev).output() {
            println!("sensor {sensor}: run {name} event NOT emitted ({e}) — the alert cannot see this run");
        }
    }
    if result == "green" { 0 } else if exit != 0 { exit } else { 1 }
}

/// #4634 — the messages and events sensors. Each pass counts every past
/// Boston day from its source (so its first pass is the history), writes only
/// new and changed readings, and reports unmeasured when it cannot read the
/// source — never a zero. The readings name the SensorRun from
/// CHORUS_SENSOR_RUN, which `sensor` sets for the pass it starts.
fn run_readings(which: &str, args: &[String]) -> i32 {
    use chorus_crawl::readings::*;
    if let Some(bad) = args.iter().find(|a| !matches!(a.as_str(), "--dry-run" | "--age-only")) {
        eprintln!("chorus-crawl {which}: unknown arg {bad} — nothing ran");
        return 2;
    }
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let age_only = args.iter().any(|a| a == "--age-only");
    if age_only && which != "events" {
        eprintln!("chorus-crawl {which}: --age-only is the events sensor's 10-minute check — nothing ran");
        return 2;
    }
    let root = std::env::var("CHORUS_ROOT").unwrap_or_else(|_| ".".to_string());
    let today = boston_day(&chorus_crawl::iso_from_secs(now_secs())).unwrap_or_default();
    // #4634 — every 10 minutes: how long since the spine was last written, in
    // hours with its fraction. The full day count runs once a day.
    let extra: Vec<ReadingRow> = if which == "events" {
        let home = std::env::var("HOME").unwrap_or_default();
        let spine = std::env::var("CHORUS_SPINE").unwrap_or_else(|_| format!("{home}/.chorus/chorus.log"));
        match std::fs::metadata(&spine).and_then(|m| m.modified()) {
            Ok(t) => {
                let age = std::time::SystemTime::now().duration_since(t).map(|d| d.as_secs_f64()).unwrap_or(0.0) / 3600.0;
                println!("events: spine last written {age:.2} h ago");
                vec![decimal_reading(reading_sensor(which, age_only), "spine-write-age", &today, age, &std::env::var("CHORUS_SENSOR_RUN").unwrap_or_else(|_| "events-unrecorded".into()))]
            }
            Err(e) => { println!("events: UNMEASURED — cannot read {spine} ({e}); no readings written"); return 3; }
        }
    } else { vec![] };
    // #4666 — what this pass could not measure; any of it means the run is not green
    let mut unmeasured: Vec<String> = Vec::new();
    let mut counts = if age_only { Counts::new() } else if which == "messages" {
        let db = std::env::var("CHORUS_PULSE_DB").unwrap_or_else(|_| format!("{root}/platform/pulse/messages.db"));
        let out = match sh("sqlite3", &["-readonly", "-separator", "\u{1f}", &db, "select created_at, type, \"from\", delivery_status from messages"], "/") {
            Ok(o) => o,
            Err(e) => { println!("{which}: UNMEASURED — cannot read {db} ({e}); no readings written"); return 3; }
        };
        let rows: Vec<MessageRow> = out.lines().filter_map(|l| {
            let mut f = l.split('\u{1f}');
            Some(MessageRow { created_at: f.next()?, kind: f.next()?, from: f.next()?, status: f.next().unwrap_or("") })
        }).collect();
        let mut c = count_messages(&rows, &today);
        // sent vs kept in Buzz, by pulse's reader (the countKinds rule, #4592)
        let reader = format!("{root}/platform/pulse/dist/buzz-day-counts.js");
        let relay = std::env::var("PULSE_BUZZ_RELAY_URL").unwrap_or_else(|_| "ws://127.0.0.1:13000".into());
        // #4661 — no pinned LAN address: the relay's Host comes from pulse's own
        // installed config (the one writer to Buzz), never a literal here
        // #4666 — the reader loads pulse's better-sqlite3, so it runs on pulse's node
        let node = chorus_crawl::readings::pulse_node(std::env::var("PULSE_NODE").ok(), pulse_program());
        match (buzz_relay_host(), buzz_auth_relay_url()) {
            (None, _) => { println!("{which}: messages-kept UNMEASURED — the relay host is unknown (PULSE_BUZZ_RELAY_HOST unset and not in com.chorus.pulse)"); unmeasured.push("messages-kept".into()); }
            // #4984 — the sign-in must name the relay's public address; never guessed from the host
            (Some(_), None) => { println!("{which}: messages-kept UNMEASURED — the relay's public address is unknown (BUZZ_AUTH_RELAY_URL unset and not in com.chorus.pulse)"); unmeasured.push("messages-kept".into()); }
            _ if node.is_empty() => { println!("{which}: messages-kept UNMEASURED — pulse's node is unknown (PULSE_NODE unset and com.chorus.pulse names no node)"); unmeasured.push("messages-kept".into()); }
            (Some(relay_host), Some(auth_url)) => match Command::new(&node).args([reader.as_str(), "--db", db.as_str()]).envs(reader_env(&relay, &relay_host, &auth_url)).output() {
                Ok(o) if o.status.success() => c.extend(buzz_counts(&String::from_utf8_lossy(&o.stdout))),
                Ok(o) => { println!("{which}: messages-kept UNMEASURED — {}", String::from_utf8_lossy(&o.stderr).trim()); unmeasured.push("messages-kept".into()); }
                Err(e) => { println!("{which}: messages-kept UNMEASURED — cannot run {reader} ({e})"); unmeasured.push("messages-kept".into()); }
            },
        }
        let kept_read = c.keys().any(|(_, m, _)| m == "messages-kept");
        let mut metrics = vec!["nudges", "alerts", "jeff-inputs"];
        if kept_read { metrics.extend(["messages-sent", "messages-kept"]); }
        fill_zero_days(&mut c, &metrics, &today);
        c
    } else {
        let home = std::env::var("HOME").unwrap_or_default();
        let spine = std::env::var("CHORUS_SPINE").unwrap_or_else(|_| format!("{home}/.chorus/chorus.log"));
        let archives: Vec<String> = std::env::var("CHORUS_SPINE_ARCHIVES").map(|v| v.split(':').filter(|s| !s.is_empty()).map(String::from).collect())
            .unwrap_or_else(|_| {
                // #4925 — every rotated log too, not one named archive
                let dir = format!("{home}/{}", chorus_crawl::readings::SPINE_ARCHIVE_DIR);
                let names: Vec<String> = std::fs::read_dir(&dir).map(|d| d.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
                chorus_crawl::readings::spine_archives(&home, &names)
            });
        // streamed line by line: the spine is gigabytes, never read into memory whole
        use std::io::BufRead;
        let mut readers: Vec<Box<dyn BufRead>> = Vec::new();
        for a in &archives {
            match Command::new("gzip").args(["-dc", a]).stdout(std::process::Stdio::piped()).spawn() {
                Ok(child) => readers.push(Box::new(std::io::BufReader::new(child.stdout.expect("piped stdout")))),
                Err(e) => { println!("{which}: UNMEASURED — cannot read archive {a} ({e}); no readings written"); return 3; }
            }
        }
        match std::fs::File::open(&spine) {
            Ok(f) => readers.push(Box::new(std::io::BufReader::new(f))),
            Err(e) => { println!("{which}: UNMEASURED — cannot read {spine} ({e}); no readings written"); return 3; }
        }
        let lines = readers.into_iter().flat_map(|r| r.split(b'\n').map_while(Result::ok).map(|b| String::from_utf8_lossy(&b).into_owned()));
        let mut c = count_events(lines, &today);
        fill_zero_days(&mut c, &["events", "commands", "unreadable-lines"], &today);
        c
    };
    if counts.is_empty() && !age_only {
        println!("{which}: UNMEASURED — the source held no countable day; no readings written");
        return 3;
    }
    // #4634 AC1/2 — the store and its Bedroom copy: size, and the copy's age.
    if !age_only
    // Recorded for today (the day it was measured). An unreadable copy is
    // unmeasured: no copy readings, and the pass says so.
    {
        let home = std::env::var("HOME").unwrap_or_default();
        let (src, copy) = if which == "messages" {
            (std::env::var("CHORUS_PULSE_DB").unwrap_or_else(|_| format!("{root}/platform/pulse/messages.db")),
             std::env::var("CHORUS_BACKUP_COPY").unwrap_or_else(|_| "/Users/jeffbridwell/Backups/library/CascadeProjects/CascadeProjects/chorus/platform/pulse/messages.db".into()))
        } else {
            (std::env::var("CHORUS_SPINE").unwrap_or_else(|_| format!("{home}/.chorus/chorus.log")),
             std::env::var("CHORUS_BACKUP_COPY").unwrap_or_else(|_| chorus_crawl::readings::SPINE_SLICES.into()))
        };
        let store_bytes = std::fs::metadata(&src).ok().map(|m| m.len());
        // #4661 — Bedroom by name (mDNS), not a pinned address that DHCP can move
        let host = std::env::var("CHORUS_BACKUP_HOST").unwrap_or_else(|_| "Jeffs-Mac-mini.local".into());
        let stat = if host == "local" {
            sh("sh", &["-c", &chorus_crawl::readings::copy_stat_cmd(&copy)], "/")
        } else {
            sh("ssh", &["-o", "ConnectTimeout=8", "-o", "BatchMode=yes", &host, &chorus_crawl::readings::copy_stat_cmd(&copy)], "/")
        };
        let copy_read = stat.ok().and_then(|t| {
            let mut p = t.split_whitespace();
            Some((p.next()?.parse::<u64>().ok()?, p.next()?.parse::<u64>().ok()?))
        });
        if copy_read.is_none() {
            println!("{which}: backup copy UNMEASURED — could not read {copy} on {host}");
            unmeasured.push("backup-age".into());
        }
        let b = backup_readings(&today, store_bytes, copy_read, now_secs());
        if let Some(h) = backup_stale(&b, &today, 24) {
            println!("{which}: backup copy is {h} hours old (over 24)");
        }
        counts.extend(b);
    }
    if which == "events" {
        let z = zero_days(&counts, "events");
        if !z.is_empty() {
            println!("events: {} day(s) with 0 events — a gap in the spine, not a quiet day: {}", z.len(), z.join(" "));
        }
    }
    let gaps = missing_days(&counts);
    if !gaps.is_empty() {
        println!("{which}: {} day(s) with no reading: {}", gaps.len(), gaps.join(" "));
    }
    let run = std::env::var("CHORUS_SENSOR_RUN").unwrap_or_else(|_| format!("{which}-unrecorded"));
    let mut desired = reading_rows(which, &counts, &run);
    desired.extend(extra);
    counts.clear();
    let wrote = write_readings(which, reading_sensor(which, age_only), &stored_readings_filter(which, age_only), desired, dry_run, &root);
    chorus_crawl::sensor_run::pass_exit(wrote, &unmeasured)
}

/// #4647 — the sync sensor: the crawler's own read-only check, run against
/// the graph, written as today's readings, one missing and one stale per
/// crawled class. A check that could not measure writes nothing (exit 3).
fn run_sync(args: &[String]) -> i32 {
    use chorus_crawl::readings::*;
    if let Some(bad) = args.iter().find(|a| a.as_str() != "--dry-run") {
        eprintln!("chorus-crawl sync: unknown arg {bad} — nothing ran");
        return 2;
    }
    let dry_run = args.iter().any(|a| a == "--dry-run");
    let root = std::env::var("CHORUS_ROOT").unwrap_or_else(|_| ".".to_string());
    let today = boston_day(&chorus_crawl::iso_from_secs(now_secs())).unwrap_or_default();
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "chorus-crawl".into());
    let out = match Command::new(&exe).arg("--validate").env("CHORUS_ROOT", &root).current_dir(&root).output() {
        Ok(o) => format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
        Err(e) => { println!("sync: UNMEASURED — could not run the check ({e}); no readings written"); return 3; }
    };
    let readings = match sync_readings(&out) {
        Ok(r) => r,
        Err(e) => {
            // #4714 — the check said why on its own line; carry it, or the run ends with only "not measured: X"
            let why = why_lines(&out, &e);
            let why = if why.is_empty() { String::new() } else { format!(" ({})", why.join("; ")) };
            println!("sync: UNMEASURED — {e}{why}; no readings written");
            return 3;
        }
    };
    for (subject, metric, v) in readings.iter().filter(|(_, _, v)| *v > 0) {
        println!("sync: {subject} {metric} {v}");
    }
    let run = std::env::var("CHORUS_SENSOR_RUN").unwrap_or_else(|_| "sync-unrecorded".into());
    write_readings("sync", "sync", &stored_readings_filter("sync", false), sync_rows("sync", &readings, &today, &run), dry_run, &root)
}

/// The write half every reading sensor shares (#4647: the sync sensor is the
/// second caller; before it this lived inside run_readings): sign in, read the
/// stored readings, plan, print the tally line, write.
fn write_readings(which: &str, tally: &str, filter: &str, desired: Vec<chorus_crawl::readings::ReadingRow>, dry_run: bool, root: &str) -> i32 {
    use chorus_crawl::readings::*;
    let api = std::env::var("CHORUS_OWL_API").unwrap_or_else(|_| "http://localhost:3360".to_string());
    let role = match declared_role(std::env::var("CHORUS_ROLE").ok()) {
        Ok(r) => r,
        Err(e) => { eprintln!("chorus-crawl {which}: {e}"); return 2; }
    };
    let ident = match Identity::open(root, &role) {
        Ok(i) => std::cell::RefCell::new(i),
        Err(e) => { eprintln!("chorus-crawl {which}: {e}"); return 2; }
    };
    let token = match ident.borrow_mut().bearer() { Ok(t) => t, Err(e) => { eprintln!("chorus-crawl {which}: {e}"); return 2; } };
    let coll = match collection_for(&api, "SensorReading") {
        Ok(c) => c,
        // a dry run still shows what it would write, against an empty store
        Err(e) if dry_run => { println!("{which}: the store has no SensorReading collection yet ({e}) — dry run compares against nothing"); String::new() }
        Err(e) => { println!("{which}: UNMEASURED — the store has no SensorReading collection ({e}); no readings written"); return 3; }
    };
    let stored: std::collections::BTreeMap<String, String> = if coll.is_empty() { Default::default() } else { match fetch_rows_with(&api, Some(&token), "SensorReading", filter, chorus_crawl::services::door_page_rows) {
        Ok(rows) => rows.into_iter().filter_map(|f| {
            let get = |k: &str| f.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
            Some((get("name")?, get("readingValue")?))
        }).collect(),
        Err(e) => { println!("{which}: UNMEASURED — cannot read stored readings ({e}); no readings written"); return 3; }
    } };
    // #4671 — the gauges a Grafana rule reads, from every desired reading (not only the changed ones)
    let gauges = desired.clone();
    let (create, update, unchanged) = plan_readings(desired, &stored);
    // the tally line names the sensor the run belongs to: the spine check runs
    // the events pass, and a line headed "events:" leaves the spine run uncounted (red)
    println!("{}: create {} · update {} · unchanged {}", tally, create.len(), update.len(), unchanged);
    if dry_run {
        for (name, f) in create.iter().chain(update.iter()) {
            let v = f.iter().find(|(k, _)| k == "readingValue").map(|(_, v)| v.as_str()).unwrap_or("");
            println!("{which}: would write {name} = {v}");
        }
        println!("{which}: dry-run — NOTHING WRITTEN");
        return 0;
    }
    let body = |r: &(String, Vec<(String, String)>)| {
        let mut f = vec![("name".to_string(), r.0.clone())];
        f.extend(r.1.iter().cloned());
        fields_json(&f)
    };
    let mut failed = 0;
    for chunk in create.chunks(200) {
        let batch = format!("[{}]", chunk.iter().map(body).collect::<Vec<_>>().join(","));
        if let Err(e) = write(&ident, &api, "POST", &format!("{coll}/batch"), Some(&batch)) {
            println!("{which}: {} readings NOT written ({e})", chunk.len());
            failed += chunk.len();
        }
    }
    for r in &update {
        if let Err(e) = write(&ident, &api, "PATCH", &format!("{coll}/{}", r.0), Some(&fields_json(&r.1))) {
            println!("{which}: {} NOT updated ({e})", r.0);
            failed += 1;
        }
    }
    // #4671 — a reading no gauge carries is a reading no alert can see: say so, and the run is red
    match prom_dir(std::env::var("CHORUS_SENSOR_PROM_DIR").ok(), std::env::var("HOME").ok()) {
        Err(e) => { println!("{which}: gauges NOT written ({e})"); failed += 1; }
        Ok(dir) => match write_prom(&dir, which, &gauges) {
            Ok(p) => println!("{which}: gauges written to {}", p.display()),
            Err(e) => { println!("{which}: gauges NOT written to {} ({e})", dir.display()); failed += 1; }
        },
    }
    if failed > 0 { 1 } else { 0 }
}

fn run_code(args: &[String]) -> i32 {
    use chorus_crawl::code::*;
    // #4405 — `--target <dir>` points the code leg at another repository; the
    // tool's own home (identity, door) stays CHORUS_ROOT. `--adopt` claims
    // stored units that name no repository for this pass (one-time, by hand).
    let mut dry_run = false;
    let mut adopt = false;
    let mut target: Option<String> = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--dry-run" => dry_run = true,
            "--adopt" => adopt = true,
            "--target" => match it.next() {
                Some(t) => target = Some(t.clone()),
                None => { eprintln!("chorus-crawl code: --target needs a directory — nothing ran"); return 2; }
            },
            bad => { eprintln!("chorus-crawl code: unknown arg {bad} — nothing ran"); return 2; }
        }
    }
    let home = std::env::var("CHORUS_ROOT").unwrap_or_else(|_| ".".to_string());
    let root = target.clone().unwrap_or_else(|| home.clone());
    let repo = repo_of_dir(&root);
    let home_repo = repo_of_dir(&home);
    let remote = sh("git", &["remote", "get-url", "origin"], &root).ok().map(|r| r.trim().to_string()).filter(|r| !r.is_empty());
    println!("code: repository {repo}{}", remote.as_deref().map(|r| format!(" ({r})")).unwrap_or_default());
    let ls = |pat: &str| -> Vec<String> {
        sh("git", &["ls-files", "--", pat], &root).unwrap_or_default().lines()
            .filter(|l| is_unit_file(l)).map(String::from).collect()
    };
    let read = |f: &str| std::fs::read_to_string(format!("{root}/{f}")).ok();
    let sources = |dir: &str| -> Vec<String> {
        std::fs::read_dir(format!("{root}/{dir}/src")).map(|rd| rd.flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "rs"))
            .filter_map(|e| std::fs::read_to_string(e.path()).ok()).collect()).unwrap_or_default()
    };
    let python: Vec<String> = ["*pyproject.toml", "*setup.py", "*requirements.txt"].iter().flat_map(|p| ls(p)).collect();
    let all = units(&ls("*Cargo.toml"), &ls("*package.json"), &python, &read, &sources);
    let edges: usize = all.iter().map(|u| u.deps.len()).sum();
    println!("code: {} units ({} crates, {} packages) · {} dependsOn edges",
        all.len(), all.iter().filter(|u| u.kind == "crate").count(), all.iter().filter(|u| u.kind == "package").count(), edges);
    if dry_run {
        for u in all.iter().filter(|u| !u.deps.is_empty()) {
            println!("code:   {} ({}) → {}", u.path, u.kind, u.deps.join(", "));
        }
    }
    let desired = chorus_crawl::code_run::desired_rows(&all, &repo);

    let api = std::env::var("CHORUS_OWL_API").unwrap_or_else(|_| "http://localhost:3360".to_string());
    let role = match declared_role(std::env::var("CHORUS_ROLE").ok()) {
        Ok(r) => r,
        Err(e) => { eprintln!("chorus-crawl code: {e}"); return 2; }
    };
    let ident = match Identity::open(&home, &role) {
        Ok(i) => std::cell::RefCell::new(i),
        Err(e) => { eprintln!("chorus-crawl code: {e}"); return 2; }
    };
    let token = match ident.borrow_mut().bearer() { Ok(t) => t, Err(e) => { eprintln!("chorus-crawl code: {e}"); return 2; } };
    // the class must be served: a store that has not loaded CodeUnit is
    // UNMEASURED, never "no units"
    let coll = match collection_for(&api, "CodeUnit") {
        Ok(c) => c,
        // a dry run still shows what it would write against an empty store
        Err(e) if dry_run => { println!("code: (the door does not serve CodeUnit yet: {e})"); String::new() }
        Err(e) => { println!("code: UNMEASURED — the door does not serve CodeUnit yet ({e}); nothing written"); return 1; }
    };
    let current: Vec<(String, Vec<(String, String)>)> = if coll.is_empty() { Vec::new() } else { match fetch_rows_with(&api, Some(&token), "CodeUnit", "", chorus_crawl::services::door_page_rows) {
        Ok(rows) => {
            let all_rows = chorus_crawl::code_run::current_rows(rows);
            let loose = chorus_crawl::code_run::unowned(&all_rows);
            if !loose.is_empty() {
                println!("code: {} stored units name no repository{}", loose.len(),
                    if adopt { format!(" — adopted by {repo}") } else { " — left alone; `--adopt` claims them for this repository".to_string() });
            }
            chorus_crawl::code_run::rows_of_repo(all_rows, &repo, adopt)
        }
        Err(e) => { eprintln!("chorus-crawl code: cannot read CodeUnit rows — {e}"); return 2; }
    } };
    let p = plan_units(&desired, &current);
    println!("code: create {} · update {} · delete {} · unchanged {}", p.create.len(), p.update.len(), p.delete.len(), p.unchanged);
    // services → the units they are built from, through what each instance
    // runs: its source file, its binary, or the code its launch script names
    let bins: Vec<(String, String)> = ls("*Cargo.toml").iter()
        .filter_map(|f| f.rsplit_once('/').map(|(d, _)| (d.to_string(), read(f).unwrap_or_default())))
        .flat_map(|(d, t)| cargo_bins(&d, &t)).collect();
    let abs_root = std::fs::canonicalize(&root).map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|_| root.clone());
    let home = std::env::var("HOME").unwrap_or_default();
    let instances: Vec<(String, String)> = {
        // a scheduled job runs a service's code as much as a resident instance does
        let mut rows = fetch_rows_with(&api, Some(&token), "ServiceInstance", "", chorus_crawl::services::door_page_rows).unwrap_or_default();
        rows.extend(fetch_rows_with(&api, Some(&token), "ScheduledJob", "", chorus_crawl::services::door_page_rows).unwrap_or_default());
        let cf = collection_for(&api, "CodeFile").unwrap_or_default();
        let mut file_of = |src: &str| -> String {
            if cf.is_empty() {
                return String::new();
            }
            let door = chorus_crawl::code_run::code_file_door_name(src);
            curl(&api, "GET", &format!("{cf}/{door}"), None, Some(&token)).ok()
                .and_then(|b| b.split("\"filePath\"").nth(1).and_then(|t| t.split('"').nth(1)).map(String::from))
                .unwrap_or_default()
        };
        chorus_crawl::code_run::instance_links(&rows, &mut file_of, &abs_root, &home, &all, &bins, &|a: &str| std::fs::read_to_string(a).ok())
    };
    // #4405 — services are the home repo's: another repo's pass links none and
    // never touches a Service row's builtFrom
    let built = if repo == home_repo { built_from(&instances, &all, &repo) } else { Vec::new() };
    println!("code: {} services built from {} unit links", built.len(), built.iter().map(|(_, v)| v.len()).sum::<usize>());
    // #4499 reopen 3 — what each test file exercises, by werk-test's own rule
    // (Jeff 2026-10-13: a script in no unit answered with the root package's
    // 452 tests). Changed rows only; a test that names nothing is cleared.
    let exercise_plan: Option<Vec<(String, String)>> = match fetch_rows_with(&api, Some(&token), "CodeFile", "", chorus_crawl::services::door_page_rows) {
        Err(e) => { println!("code: exercises UNMEASURED — cannot read CodeFile rows ({e})"); None }
        Ok(rows) => {
            let get = |r: &Vec<(String, String)>, k: &str| r.iter().find(|(f, _)| f == k).map(|(_, v)| v.clone()).unwrap_or_default();
            let bare = |v: &str| v.trim_start_matches("chorus:").trim_start_matches("code-file-").to_string();
            let mine: Vec<&Vec<(String, String)>> = rows.iter().filter(|r| get(r, "inRepository").ends_with(&format!("repository-{repo}"))).collect();
            let kind_of = |r: &Vec<(String, String)>| get(r, "hasKind").rsplit('-').next().unwrap_or_default().to_string();
            let tests: Vec<String> = mine.iter().filter(|r| kind_of(r) == "test").map(|r| get(r, "filePath")).collect();
            let files: Vec<String> = mine.iter()
                .filter(|r| matches!(kind_of(r).as_str(), "code" | "config" | "data" | "query" | "template"))
                .map(|r| get(r, "filePath")).collect();
            let stored: std::collections::HashMap<String, Vec<String>> = mine.iter()
                .map(|r| (get(r, "filePath"), r.iter().filter(|(k, _)| k == "exercises").map(|(_, v)| bare(v)).collect()))
                .collect();
            let text_of = |q: &str| std::fs::read_to_string(format!("{root}/{q}")).ok();
            let crate_of = |q: &str| werk_test::crate_dir_of_path(q, &|d: &str| std::path::Path::new(&root).join(d).join("Cargo.toml").is_file());
            let started = std::time::Instant::now();
            let want = chorus_crawl::code_run::exercise_edges(&tests, &files, &text_of, &crate_of);
            let edges: usize = want.iter().map(|(_, v)| v.len()).sum();
            // a row's name as the door serves it (another repo's names carry the repo, #4405 R6.4)
            let served: std::collections::HashMap<String, String> = mine.iter().map(|r| (get(r, "filePath"), get(r, "name"))).filter(|(_, n)| !n.is_empty()).collect();
            let name_of = |p: &str| served.get(p).cloned().unwrap_or_else(|| stable_name(p));
            let patches = chorus_crawl::code_run::exercise_patches(&want, &|t: &str| stored.get(t).cloned().unwrap_or_default(), &name_of);
            println!("code: exercises — {} test files name {} files ({} edges) in {:.1}s · {} rows to write",
                tests.len(), want.iter().flat_map(|(_, v)| v.iter()).collect::<std::collections::BTreeSet<_>>().len(), edges, started.elapsed().as_secs_f64(), patches.len());
            Some(patches)
        }
    };
    if dry_run {
        for (svc, us) in &built {
            println!("code:   service {svc} ← {}", us.join(", "));
        }
        println!("code: dry-run — NOTHING WRITTEN");
        return 0;
    }
    // #4405 — the repository row first, so every unit's inRepository edge
    // names a row that exists; a door that does not serve Repository yet is
    // UNMEASURED and nothing is written.
    let repo_coll = match collection_for(&api, "Repository") {
        Ok(c) => c,
        Err(e) => { println!("code: UNMEASURED — the door does not serve Repository yet ({e}); nothing written"); return 1; }
    };
    // what the repository declares about itself: what it depends on, what it is part of
    let decl = match read(".repository").map(|t| chorus_crawl::code_run::parse_repo_decl(&t)).unwrap_or(Ok(Default::default())) {
        Ok(d) => d,
        Err(e) => { println!("code: {e} — nothing written"); return 2; }
    };
    let stored: Vec<String> = match fetch_rows_with(&api, Some(&token), "Repository", "", chorus_crawl::services::door_page_rows) {
        Ok(rows) => rows.iter().filter_map(|f| f.iter().find(|(k, _)| k == "name").map(|(_, v)| v.clone())).collect(),
        Err(e) => { eprintln!("chorus-crawl code: cannot read Repository rows — {e}"); return 2; }
    };
    let (repo_fields, missing) = chorus_crawl::code_run::repository_fields(remote.as_deref(), &decl, &stored);
    if !missing.is_empty() {
        println!("code: {repo} declares {} not crawled yet — crawl them, then this repository again", missing.join(", "));
    }
    if let Some(rw) = chorus_crawl::code_run::repository_write(&repo_coll, &repo, &repo_fields, stored.contains(&repo)) {
        let body = if rw.method == "POST" { format!("[{}]", fields_json(&rw.rows[0])) } else { fields_json(&rw.rows[0]) };
        if let Err(e) = write(&ident, &api, rw.method, &rw.path, Some(&body)) {
            println!("code: WRITE FAILED {}: {e}", rw.what);
            return 2;
        }
    }
    let svc_coll = collection_for(&api, "Service").ok();
    let mut failed: Vec<String> = Vec::new();
    for w in chorus_crawl::code_run::code_writes(&coll, svc_coll.as_deref(), &p, &built) {
        let body = match w.rows.len() {
            0 => None,
            // #4562 — the door's delete-batch takes a list of names
            _ if w.path.ends_with("/delete-batch") => Some(chorus_crawl::cases::delete_batch_body(
                &w.rows.iter().filter_map(|r| r.iter().find(|(k, _)| k == "name").map(|(_, v)| v.clone())).collect::<Vec<_>>())),
            1 if w.method != "POST" => Some(fields_json(&w.rows[0])),
            _ => Some(format!("[{}]", w.rows.iter().map(|r| fields_json(r)).collect::<Vec<_>>().join(","))),
        };
        if let Err(e) = write(&ident, &api, w.method, &w.path, body.as_deref()) {
            // #4562 (Silas) — one name already gone refuses the whole
            // delete-batch (athena-make lib.rs:2863): fall back to one at a time,
            // so each failure is named and the rest still go
            if w.path.ends_with("/delete-batch") {
                let base = w.path.trim_end_matches("/delete-batch");
                for n in w.rows.iter().filter_map(|r| r.iter().find(|(k, _)| k == "name").map(|(_, v)| v.clone())) {
                    if let Err(e) = write(&ident, &api, "DELETE", &format!("{base}/{n}"), None) {
                        failed.push(format!("delete {n}: {e}"));
                    }
                }
            } else {
                failed.push(format!("{}: {e}", w.what));
            }
        }
    }
    // #4499 reopen 3 — written last, after the units they name exist
    if let (Some(patches), Ok(cf)) = (&exercise_plan, collection_for(&api, "CodeFile")) {
        for (name, body) in patches {
            if let Err(e) = write(&ident, &api, "PATCH", &format!("{cf}/{name}"), Some(body)) {
                failed.push(format!("exercises {name}: {e}"));
            }
        }
    }
    for f in &failed {
        println!("code: WRITE FAILED {f}");
    }
    if failed.is_empty() {
        println!("code: wrote {}", p.create.len() + p.update.len() + p.delete.len());
        0
    } else {
        2
    }
}

/// #4422 — does this named graph exist? Fuseki's Graph Store Protocol answers a
/// HEAD with 200 or 404: HTTP, not SPARQL (#4433). None = could not ask.
fn fuseki_graph_exists(base: &str, dataset: &str, graph: &str) -> Option<bool> {
    let out = fuseki_curl(&["-s", "-o", "/dev/null", "-w", "%{http_code}", "-I", "--max-time", "20", &format!("{base}{dataset}/data?graph={graph}")])?;
    match out.trim() {
        "200" => Some(true),
        "404" => Some(false),
        _ => None,
    }
}

fn fuseki_read(url: &str) -> Option<String> {
    fuseki_curl(&["-sf", "--max-time", "60", url])
}

fn fuseki_curl(curl_args: &[&str]) -> Option<String> {
    use std::io::Write;
    let env = std::env::var("FUSEKI_WRITE_ENV")
        .unwrap_or_else(|_| format!("{}/.gathering/data/fuseki-write.env", std::env::var("HOME").unwrap_or_default()));
    let text = std::fs::read_to_string(&env).ok();
    let key = |k: &str| {
        std::env::var(k).ok().or_else(|| {
            text.as_deref()?.lines().find_map(|l| l.strip_prefix(&format!("{k}=")).map(|v| v.trim().trim_matches('"').to_string()))
        })
    };
    let (user, pass) = (key("FUSEKI_ADMIN_USER").unwrap_or_else(|| "admin".into()), key("FUSEKI_ADMIN_PASSWORD")?);
    let mut args: Vec<&str> = vec!["-K", "-"];
    args.extend_from_slice(curl_args);
    let mut child = std::process::Command::new("curl")
        .args(&args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    child.stdin.take()?.write_all(format!("user = \"{user}:{pass}\"\n").as_bytes()).ok()?;
    let out = child.wait_with_output().ok()?;
    // a HEAD that answers 404 is a status, not a failure: the caller reads the code
    (out.status.success() || curl_args.contains(&"-w")).then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// #4422 — the stores crawl: discover what exists (Fuseki's datasets and graphs,
/// the mapped paths and ports on each machine), give each the role the map
/// authors, write the rows through the door changed-only, mark the gone absent.
/// Unmapped and unmeasured are findings, exit 1.
fn run_stores(args: &[String]) -> i32 {
    use chorus_crawl::infra::{plan, Row};
    use chorus_crawl::stores::*;
    if let Some(bad) = args.iter().find(|a| a.as_str() != "--dry-run") {
        eprintln!("chorus-crawl stores: unknown arg {bad} — nothing ran");
        return 2;
    }
    let dry_run = !args.is_empty();
    let root = std::env::var("CHORUS_ROOT").unwrap_or_else(|_| ".".to_string());
    let map_path = format!("{root}/platform/config/store-map.json");
    let map = match std::fs::read_to_string(&map_path).map_err(|e| e.to_string()).and_then(|t| parse_map(&t)) {
        Ok(m) => m,
        Err(e) => { eprintln!("chorus-crawl stores: map {map_path}: {e}"); return 2; }
    };
    let now = now_secs();
    let ts = chorus_crawl::iso_from_secs(now);
    let fuseki = std::env::var("CHORUS_FUSEKI_BASE").unwrap_or_else(|_| "http://localhost:3030".into());
    let datasets = fuseki_read(&format!("{fuseki}/$/datasets")).map(|t| datasets_from(&t));
    // #4422 / #4433 — no SPARQL from the crawler (Jeff: "we must not craft custom sparql
    // to do what apis do"). The chorus graphs are each Domain row's instancesGraph, read
    // from the door; the other families (urn:jb, urn:gathering, urn:borg) and the model
    // graphs are the map's own entries. The known gap (Wren, 2026-10-11): a graph family
    // nobody mapped and no Domain names is not seen.
    let api = std::env::var("CHORUS_OWL_API").unwrap_or_else(|_| "http://localhost:3360".to_string());
    // Each Domain's graph is the instancesGraph its row names — read, never guessed
    // from a naming rule (Wren 2026-10-11: missing data is fixed in the graph, not
    // worked around in code). Each is checked with a Graph Store HEAD, so a domain
    // with no rows yet is not written as a store that exists.
    let graphs = fetch_rows_with(&api, None, "Domain", "", chorus_crawl::services::door_page_rows)
        .ok()
        .and_then(|rows| domain_graphs(&rows, &map, &|g| fuseki_graph_exists(&fuseki, "/pods", g)));
    // one walk per machine: which mapped paths exist and the mount each sits on,
    // the home volume's mount (for port and dataset stores), listening ports, and
    // the scanned directories for the unmapped check
    let walk = |machine: &str| -> Result<MachineSeen, String> {
        let cmd = walk_cmd(&map, machine);
        let out = if machine == "library" {
            sh("sh", &["-c", &cmd], "/")
        } else {
            sh("ssh", &["-o", "ConnectTimeout=5", "-o", "BatchMode=yes", machine, &cmd], "/")
        }?;
        parse_seen(&out)
    };
    let seen = Seen { machines: vec![("library".into(), walk("library")), ("bedroom".into(), walk("bedroom"))], datasets, graphs };
    for (m, w) in &seen.machines {
        match w {
            Ok(ms) => println!("stores: walked {m} — {} mapped paths present, {} ports listening", ms.paths.len(), ms.ports.len()),
            Err(e) => println!("stores: could not walk {m} — {e}"),
        }
    }
    println!(
        "stores: Fuseki — {} datasets, {} graphs",
        seen.datasets.as_ref().map_or("UNMEASURED".into(), |d| d.len().to_string()),
        seen.graphs.as_ref().map_or("UNMEASURED".into(), |g| g.len().to_string())
    );
    let want = desired(&map, &seen, &ts);

    let role = match declared_role(std::env::var("CHORUS_ROLE").ok()) { Ok(r) => r, Err(e) => { eprintln!("chorus-crawl stores: {e}"); return 2; } };
    let ident = match Identity::open(&root, &role) { Ok(i) => std::cell::RefCell::new(i), Err(e) => { eprintln!("chorus-crawl stores: {e}"); return 2; } };
    let token = match ident.borrow_mut().bearer() { Ok(t) => t, Err(e) => { eprintln!("chorus-crawl stores: {e}"); return 2; } };
    let coll = match collection_for(&api, "PersistenceStore") { Ok(c) => c, Err(e) => { eprintln!("chorus-crawl stores: {e}"); return 2; } };
    let current: Vec<Row> = match fetch_rows_with(&api, Some(&token), "PersistenceStore", "", chorus_crawl::services::door_page_rows) {
        Ok(rows) => rows
            .into_iter()
            .map(|fields| {
                let name = fields.iter().find(|(k, _)| k == "name").map(|(_, v)| v.clone()).unwrap_or_default();
                Row { kind: "PersistenceStore", name, fields: door_form(fields) }
            })
            .collect(),
        Err(e) => { eprintln!("chorus-crawl stores: cannot read PersistenceStore rows — {e}"); return 2; }
    };
    // a store can only link to a disk that is already a row (#4485's crawl writes them)
    let disks: Vec<String> = match fetch_rows_with(&api, Some(&token), "Disk", "", chorus_crawl::services::door_page_rows) {
        Ok(rows) => rows.iter().filter_map(|r| r.iter().find(|(k, _)| k == "name").map(|(_, v)| v.clone())).collect(),
        Err(e) => { eprintln!("chorus-crawl stores: cannot read Disk rows — {e}"); return 2; }
    };
    let mut want = want;
    hold_unwritten_disks(&mut want, &disks);
    let gone = absent(&current, &want);
    let mut p = plan(want.rows.clone(), &current, now, &chorus_crawl::services::secs_from_iso);
    p.update.extend(gone.iter().cloned());
    println!("stores: {} rows observed · create {} · update {} (absent {}) · unchanged {}", want.rows.len(), p.create.len(), p.update.len(), gone.len(), p.unchanged);
    let mut failed: Vec<String> = Vec::new();
    if dry_run {
        println!("stores: dry-run — NOTHING WRITTEN");
    } else {
        let body = |r: &Row| {
            let mut f = vec![("name".to_string(), r.name.clone())];
            f.extend(r.fields.iter().cloned());
            fields_json(&f)
        };
        // a row's parent or source must exist before it is written: datasets and
        // files first, the graph families that sit in them after
        for group in create_groups(&p.create) {
            let batch: Vec<String> = group.iter().map(|r| body(r)).collect();
            for chunk in batch.chunks(200) {
                if let Err(e) = write(&ident, &api, "POST", &format!("{coll}/batch"), Some(&format!("[{}]", chunk.join(",")))) {
                    failed.push(format!("create batch of {}: {e}", chunk.len()));
                }
            }
        }
        for r in &p.update {
            if let Err(e) = write(&ident, &api, "PUT", &format!("{coll}/{}", r.name), Some(&body(r))) {
                failed.push(format!("update {}: {e}", r.name));
            }
        }
        if failed.is_empty() {
            println!("stores: wrote {}", p.create.len() + p.update.len());
        }
    }
    // AC2 — one number, read back from the door: the present rows it holds must
    // equal what this run discovered. A difference is a failure, not a note.
    let mut short = false;
    if !dry_run && failed.is_empty() {
        let token = ident.borrow_mut().bearer().unwrap_or_default();
        match fetch_rows_with(&api, Some(&token), "PersistenceStore", "", chorus_crawl::services::door_page_rows) {
            Ok(rows) => {
                let present = present_count(&rows);
                println!("stores: read back {present} present rows from the door — discovered {}", want.rows.len());
                short = present != want.rows.len();
            }
            Err(e) => { println!("stores: read-back UNMEASURED — {e}"); short = true; }
        }
    }
    for f in &failed { println!("stores: WRITE FAILED {f}"); }
    for r in &want.reported { println!("stores: reported (not a store) {r}"); }
    for r in &gone { println!("stores: {} is gone — marked absent", r.name); }
    for f in &want.findings {
        match f {
            Finding::Unmapped { what } => println!("stores: FINDING unmapped {what} — add it to {map_path} with its role"),
            Finding::Unmeasured { store, reason } => println!("stores: FINDING {store} UNMEASURED — {reason}"),
        }
    }
    if !failed.is_empty() || short { 2 } else if !want.findings.is_empty() { 1 } else { 0 }
}

/// #4661 — the Buzz relay's Host header: PULSE_BUZZ_RELAY_HOST, else the value in
/// pulse's installed LaunchAgent (pulse is the one writer to Buzz, so its config is
/// the source). None when neither says, so the caller reads unmeasured.
/// #4666 — the program com.chorus.pulse runs (ProgramArguments[0]).
fn pulse_program() -> Option<String> {
    let home = std::env::var("HOME").ok()?;
    let plist = format!("{home}/Library/LaunchAgents/com.chorus.pulse.plist");
    let out = Command::new("/usr/libexec/PlistBuddy").args(["-c", "Print :ProgramArguments:0", &plist]).output().ok()?;
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !p.is_empty()).then_some(p)
}

/// A key from pulse's environment: the process env first, else pulse's installed
/// LaunchAgent (pulse is the one writer to Buzz, so its config is the source).
fn pulse_env(key: &str) -> Option<String> {
    if let Ok(h) = std::env::var(key) {
        if !h.is_empty() { return Some(h); }
    }
    let home = std::env::var("HOME").ok()?;
    let plist = format!("{home}/Library/LaunchAgents/com.chorus.pulse.plist");
    let out = Command::new("/usr/libexec/PlistBuddy").args(["-c", &format!("Print :EnvironmentVariables:{key}"), &plist]).output().ok()?;
    let h = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !h.is_empty()).then_some(h)
}

fn buzz_relay_host() -> Option<String> { pulse_env("PULSE_BUZZ_RELAY_HOST") }

/// #4984 — the relay's public address, named in the reader's sign-in (NIP-42 `relay` tag).
/// Since the 10-25 cutover the relay refuses any other; without it the reader is unmeasured.
fn buzz_auth_relay_url() -> Option<String> { pulse_env("BUZZ_AUTH_RELAY_URL") }

/// #5132 AC4 — the card-flow drift sensor's pass. Streams the live spine and keeps
/// the lines whose Boston day is the last day or the one before (the sensor runs
/// daily, so a day-granular lookback reuses the tested boston_day, offset and all),
/// then counts the two INDEPENDENT signals with sensor_run::card_flow_counts. A
/// bypass — cards reached WIP with zero card-pipeline runs — reds (exit 1); activity,
/// or a quiet window, is green (a tally line and exit 0); a spine it cannot read is
/// unmeasured (exit 3), never a false green. The 10-minute sensor framework records
/// the SensorRun and emits the owner-routed event; this pass only reads and reports.
fn run_card_flow(args: &[String]) -> i32 {
    use std::io::BufRead;
    if let Some(bad) = args.iter().find(|a| a.as_str() != "--dry-run") {
        eprintln!("chorus-crawl card-flow: unknown arg {bad} — nothing ran");
        return 2;
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let spine = std::env::var("CHORUS_SPINE").unwrap_or_else(|_| format!("{home}/.chorus/chorus.log"));
    let cutoff = chorus_crawl::readings::boston_day(&chorus_crawl::iso_from_secs(now_secs().saturating_sub(86_400))).unwrap_or_default();
    let file = match std::fs::File::open(&spine) {
        Ok(f) => f,
        Err(e) => { println!("card-flow: UNMEASURED — cannot read {spine} ({e}); nothing counted"); return chorus_crawl::sensor_run::UNMEASURED_EXIT; }
    };
    // streamed line by line: the spine is gigabytes, never read whole into memory;
    // only the window's lines are kept
    let lines: Vec<String> = std::io::BufReader::new(file)
        .split(b'\n')
        .map_while(Result::ok)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .filter(|l| chorus_crawl::readings::json_str(l, "timestamp")
            .and_then(chorus_crawl::readings::boston_day)
            .map(|d| d >= cutoff)
            .unwrap_or(false))
        .collect();
    let (pulls, runs) = chorus_crawl::sensor_run::card_flow_counts(lines.iter().map(String::as_str));
    if chorus_crawl::sensor_run::card_flow_outcome(pulls, runs) == "red" {
        // the finding is the last line, so run_reason carries it onto the event
        println!("card-flow: {pulls} card(s) moved to WIP in the window but {runs} card-pipeline run(s) started — cards are reaching WIP outside the card pipeline (a routing bypass, #5132)");
        return 1;
    }
    // green: a tally line (so the run reads measured, never a bare exit 0) and the reason in plain words
    println!("card-flow: create 0 · update 0 · unchanged {}", pulls + runs);
    println!("card-flow: {pulls} card(s) to WIP, {runs} card-pipeline run(s) in the window — no bypass");
    0
}

fn main() {
    // #4446 — under launchd, a failed run is logged as service.failed (shared/service_lifecycle.rs).
    service_lifecycle::run_as_job();
    let argv: Vec<String> = std::env::args().collect();
    if seam(&argv) {
        return;
    }
    // #4472 — `services`: the launchd crawl.
    if argv.get(1).map(String::as_str) == Some("services") {
        std::process::exit(run_services(&argv[2..]));
    }
    // #4405 reopen 4 — `sensor`: one pass, recorded as a SensorRun.
    if argv.get(1).map(String::as_str) == Some("sensor") {
        std::process::exit(run_sensor(&argv[2..]));
    }
    // #4499 — `code`: units of code and what they depend on.
    if argv.get(1).map(String::as_str) == Some("code") {
        std::process::exit(run_code(&argv[2..]));
    }
    // #4422 — `stores`: every place Chorus keeps data.
    if argv.get(1).map(String::as_str) == Some("stores") {
        std::process::exit(run_stores(&argv[2..]));
    }
    // #4634 — `messages` / `events`: counts per Boston day, as SensorReadings.
    if argv.get(1).map(String::as_str) == Some("sync") {
        std::process::exit(run_sync(&argv[2..]));
    }
    if let Some(which) = argv.get(1).filter(|a| matches!(a.as_str(), "messages" | "events")) {
        std::process::exit(run_readings(which, &argv[2..]));
    }
    // #5132 AC4 — `card-flow`: the card-pipeline drift sensor's pass (run_sensor
    // starts it as this binary; its default pass arm routes the name here).
    if argv.get(1).map(String::as_str) == Some("card-flow") {
        std::process::exit(run_card_flow(&argv[2..]));
    }
    // #4485 — `infra`: machines and their disks.
    if argv.get(1).map(String::as_str) == Some("infra") {
        std::process::exit(run_infra(&argv[2..]));
    }
    // #4419 — an unknown flag is refused, never read as "run a write pass":
    // a seam name the installed binary did not have yet started a full pass
    // against the store on 2026-10-06.
    if let Some(bad) = argv.iter().skip(1).find(|a| a.starts_with("--") && !PASS_FLAGS.contains(&a.as_str())) {
        eprintln!("chorus-crawl: unknown flag {bad} — nothing ran");
        std::process::exit(2);
    }
    // #4405 reopen 6 — `--target <dir>` walks another repository's files (Silas
    // for Jeff, #4518: personal-site had 0 file rows because the pass refused the
    // flag). `home` keeps the identity and chorus's own model files; `root` is
    // the tree walked, and every row it writes names that tree's repository.
    let home = std::env::var("CHORUS_ROOT").unwrap_or_else(|_| ".".to_string());
    let target: Option<String> = argv.iter().position(|a| a == "--target").map(|i| match argv.get(i + 1) {
        Some(t) if !t.starts_with("--") => t.clone(),
        _ => { eprintln!("chorus-crawl: --target needs a directory — nothing ran"); std::process::exit(2); }
    });
    let foreign = target.is_some();
    let root = target.clone().unwrap_or_else(|| home.clone());
    // #4405 reopen 3 — every file row names the repository it lives in
    let home_repo = repo_of_dir(&root);
    if foreign {
        println!("chorus-crawl: files of {home_repo} ({root}) — its files and its tests (#5090); the code, log, page and endpoint legs are chorus's and do not run");
    }
    // #4214 — `--undo <file>`: delete exactly the rows a previous run created,
    // by the names that run recorded. Runs alone, writes nothing else, and says
    // what it could not delete rather than reporting a clean sweep.
    if let Some(i) = std::env::args().position(|a| a == "--undo") {
        let file = match std::env::args().nth(i + 1) {
            Some(f) => f,
            None => {
                eprintln!("chorus-crawl: --undo needs the undo list a run wrote");
                std::process::exit(2);
            }
        };
        std::process::exit(run_undo(&file));
    }
    let dry_run = std::env::args().any(|a| a == "--dry-run");
    // #4292 — `--validate` is the crawler-validate control's name for the
    // same read-only pass (#4290); the nightly lane calls it by that name.
    let reconciling = std::env::args().any(|a| a == "--reconcile" || a == "--validate");
    // #4185 — every pass says when it started and (below) when it ended, so a
    // pass killed midway reads as a start with no end, never as silence. On
    // 2026-09-30 a land SIGTERMed a 56-minute pass and the log just stopped.
    println!(
        "chorus-crawl: pass start {} pid={} mode={}",
        chorus_crawl::iso_from_secs(now_secs()),
        std::process::id(),
        if reconciling { "validate" } else if dry_run { "dry-run" } else { "write" }
    );
    // #4499 — first, the code units and their dependsOn edges: seconds, and the
    // blast radius reads them, so every pass (each land kicks one) refreshes them
    if !reconciling && !foreign {
        let code_args: Vec<String> = if dry_run { vec!["--dry-run".to_string()] } else { Vec::new() };
        let rc = run_code(&code_args);
        println!("chorus-crawl: code leg rc={rc}");
    }

    let head = match head_commit(&root) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("chorus-crawl: cannot read HEAD — {e}");
            std::process::exit(2);
        }
    };

    // The watermark lives on the graph; until the door carries it, a full walk
    // is the honest answer and it says so.
    // --reconcile ALWAYS walks the whole tree. It ran once in delta scope and
    // reported "clean" having compared ZERO files against 5,533 rows — a check
    // that passes because it looked at nothing is the hollow gate #3734 exists
    // to forbid, and this one was in the reconcile itself.
    let watermark: Option<String> = if reconciling || foreign {
        None
    } else {
        std::env::var("CHORUS_CRAWL_WATERMARK")
            .ok()
            .or_else(|| std::fs::read_to_string(format!("{root}/.chorus-crawl-watermark")).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let reachable = watermark
        .as_deref()
        .map(|w| commit_is_reachable(&root, w))
        .unwrap_or(false);
    // scope_for cannot know WHY the watermark is absent; on a reconcile we
    // cleared it ourselves, and reporting that as "first run" would have the
    // run narrate a state it is not in.
    let scope = match scope_for(watermark.as_deref(), &head, reachable) {
        Scope::Full { .. } if reconciling => Scope::Full {
            why: "--reconcile: forced full walk",
        },
        Scope::Full { .. } if foreign => Scope::Full { why: "--target: another repository is always walked full" },
        // #4185 — the nightly job sets CHORUS_CRAWL_WATERMARK="" on purpose: the
        // 04:30 pass is the full reconcile. It said "no watermark on the graph —
        // first run" every night (and on every land-triggered kickstart of the
        // same job), which read as a watermark that was being lost.
        Scope::Full { .. } if std::env::var("CHORUS_CRAWL_WATERMARK").map(|v| v.trim().is_empty()).unwrap_or(false) => {
            Scope::Full { why: "full pass requested by the job (CHORUS_CRAWL_WATERMARK is empty)" }
        }
        s => s,
    };

    // On a delta, the ONLY rows eligible for deletion are the ones git says
    // were removed or renamed away. The walk never sees the rest.
    let mut removed_by_git: Vec<String> = Vec::new();
    let paths = match (&scope, tracked_files(&root)) {
        (_, Err(e)) => {
            eprintln!("chorus-crawl: cannot list tracked files — {e}");
            std::process::exit(2);
        }
        (Scope::Full { .. }, Ok(all)) => all,
        (Scope::Delta { from, to }, Ok(all)) => match changes_since(&root, from, to) {
            Ok(changes) => {
                let mut touched: Vec<String> = Vec::new();
                for c in changes {
                    match c {
                        Change::Touched(p) => touched.push(p),
                        // A rename is a move: the new path is walked, the old
                        // one is removed. Never a delete-plus-add.
                        Change::Renamed { from, to } => {
                            touched.push(to);
                            removed_by_git.push(from);
                        }
                        Change::Removed(p) => removed_by_git.push(p),
                    }
                }
                touched.retain(|p| all.contains(p));
                touched
            }
            Err(e) => {
                eprintln!("chorus-crawl: delta unreadable ({e}) — widening to a full walk");
                all
            }
        },
    };

    let hashes = match tree_hashes(&root) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("chorus-crawl: cannot read git's content hashes — {e}");
            std::process::exit(2);
        }
    };
    // A delta walked only the changed files. Absence from that view says
    // nothing about the rest of the graph — see TreeRead::Scoped.
    let walked_subset = matches!(scope, Scope::Delta { .. });
    let (disk, read) = read_tree(&root, &paths, &hashes, walked_subset);

    let api =
        std::env::var("CHORUS_OWL_API").unwrap_or_else(|_| "http://localhost:3360".to_string());
    // #4210 — a default here INVENTS a principal. Every row this pass wrote
    // landed owned by `crawler`, and Silas hand-moved them three times on
    // 2026-09-18 alone. The caller says who it is or the pass refuses.
    let role = match declared_role(std::env::var("CHORUS_ROLE").ok()) {
        Ok(r) => r,
        Err(why) => {
            eprintln!("chorus-crawl: {why}");
            std::process::exit(2);
        }
    };

    // What the graph already holds. Read BEFORE deciding anything — the walk is
    // idempotent by diff, not by luck.
    let started = std::time::Instant::now();
    // #4568 — a dry run reads the graph too when it can sign in: token-less it
    // read 0 rows and planned a full re-post of 6,771 files as "store reset"
    let ident: Option<std::cell::RefCell<Identity>> = match Identity::open(&home, &role) {
        Ok(i) => Some(std::cell::RefCell::new(i)),
        Err(e) if dry_run && !reconciling => {
            println!("chorus-crawl: dry run with no identity ({e}) — planning against an empty graph");
            None
        }
        Err(e) => {
            eprintln!("chorus-crawl: {e} — refusing to write without an identity");
            std::process::exit(2);
        }
    };
    let token: String = match &ident {
        Some(i) => match i.borrow_mut().bearer() {
            Ok(t) => t,
            Err(e) => {
                eprintln!("chorus-crawl: {e}");
                std::process::exit(2);
            }
        },
        None => String::new(),
    };
    let graph = if token.is_empty() {
        Vec::new()
    } else {
        match existing_rows(&api, &token, &home_repo, !foreign) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("chorus-crawl: cannot read existing rows ({e}) — refusing to plan against an unknown graph");
                std::process::exit(2);
            }
        }
    };

    // #4185 — the case registry, read under the same identity and the same
    // "read before deciding" rule. Empty in a token-less dry run, like `graph`.
    let case_graph: Vec<CaseInGraph> = if token.is_empty() {
        Vec::new()
    } else {
        match existing_case_rows_in_pass(&api, &token, &home_repo, !foreign) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("chorus-crawl: cannot read existing Test rows ({e}) — refusing to plan against an unknown registry");
                std::process::exit(2);
            }
        }
    };

    // The store can be rebuilt under a surviving watermark. A delta planned
    // against a graph that no longer holds the rows the watermark promises is
    // not a small run — it is a run that leaves the hole in place and then
    // advances the watermark over it. Re-scope to a full walk and say so.
    let (scope, paths, disk, read) = if !delta_is_trustworthy(graph.len(), hashes.len())
        && matches!(scope, Scope::Delta { .. })
    {
        eprintln!(
            "chorus-crawl: the graph holds 0 rows but a watermark claims {} tracked files are already there — the store was reset; widening to a full walk",
            hashes.len()
        );
        let all = match tracked_files(&root) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("chorus-crawl: cannot list tracked files — {e}");
                std::process::exit(2);
            }
        };
        let (d, r) = read_tree(&root, &all, &hashes, false);
        (
            Scope::Full {
                why: "graph was reset under a live watermark",
            },
            all,
            d,
            r,
        )
    } else {
        (scope, paths, disk, read)
    };
    let _ = &paths;

    let mut actions = plan(&disk, &graph, read);
    for path in &removed_by_git {
        if graph.iter().any(|g| &g.path == path) {
            actions.push(Action::Delete { path: path.clone() });
        }
    }
    // #4185 — a plan that would delete most of the graph is not a plan, it is a
    // wrong CHORUS_ROOT. Refuse every delete, say so, hold the watermark.
    let file_deletes = actions
        .iter()
        .filter(|a| matches!(a, Action::Delete { .. }))
        .count();
    let mut mass_delete = mass_delete_refused(file_deletes, graph.len());
    if mass_delete {
        eprintln!(
            "chorus-crawl: MASS DELETE REFUSED — the plan would delete {} of {} file rows. A full pass never removes half the graph; this tree is not the tree the graph describes (wrong CHORUS_ROOT?). No row is deleted this run.",
            file_deletes,
            graph.len()
        );
        actions.retain(|a| !matches!(a, Action::Delete { .. }));
    }
    // #4201 — tallied AFTER the hasDomain restate below, or the line reports
    // 30 replaces on a run that restates 1,563 rows.

    // #4185 — the case pass: every kind=test file this run walked, parsed.
    // #5090 AC4 — a product repo's tests are found by Chorus's own rules (Jeff
    // 17:47: "normalize how we build"), never by a second reader of its suite list.
    let test_files: Vec<&str> = disk
        .iter()
        .filter(|f| f.classified)
        .filter(|f| {
            matches!(
                verdict_for(&root, &f.path),
                Verdict::Classified(Kind::Test, _)
            )
        })
        .map(|f| f.path.as_str())
        .collect();
    // #4201 — only a real Domain row can be a tag; read them from the API.
    let valid_domains: Vec<String> = match fetch_rows(&api, &token, "Domain") {
        Ok(rows) => rows
            .into_iter()
            .filter_map(|f| f.into_iter().find(|(k, _)| k == "name").map(|(_, v)| v))
            .filter(|v| !v.is_empty())
            .collect(),
        Err(e) => {
            eprintln!("chorus-crawl: cannot read Domain rows ({e}) — refusing to tag tests against an unknown domain list");
            std::process::exit(2);
        }
    };
    // #5117 (Wren 12-11 20:42) — on a product's crawl the rules choose only from the product's
    // own domains, never Chorus's (wine-diary's index.html was tagged `search`). Unreadable
    // Product rows refuse the run, never fall back to the whole list.
    let valid_domains: Vec<String> = match product_scope::crawl_domains(
        &valid_domains,
        foreign,
        if foreign {
            curl(&api, "GET", "/products?limit=1000", None, None).map(|b| cases::product_domains(&b, &home_repo))
        } else {
            Ok(Vec::new())
        },
    ) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("chorus-crawl: {e} — refusing to tag a product's files against Chorus's domain list");
            std::process::exit(2);
        }
    };
    // rule 5: a card's labels name a real Domain. Today the board carries
    // sequence/subproduct labels (athena, werk, borg), not Domain rows, so this
    // answers None for every card; the rule is wired and inert until a label does.
    let card_domain = |_card: u32| -> Option<String> { None };

    // #4201 — a row whose stored hasDomain is not what the rules now say is
    // stale even though its sha has not moved. plan() ran before the Domain
    // list was readable, so the eligibility is settled here: Unchanged becomes
    // Replace for exactly those rows, and for nothing else.
    {
        let unit_rows = domain::unit_domain_rows(
            &std::fs::read_to_string(format!("{home}/{UNIT_DOMAIN_TTL}")).unwrap_or_default(),
        );
    let dir_rows = domain::surface_domain_rows(
        &std::fs::read_to_string(format!("{home}/{SURFACE_DOMAIN_TTL}")).unwrap_or_default(),
        "chorus:pathPrefix",
    );
        let read_file = |q: &str| std::fs::read_to_string(std::path::Path::new(&root).join(q)).ok();
        let in_graph: std::collections::HashMap<&str, &InGraph> =
            graph.iter().map(|g| (g.path.as_str(), g)).collect();
        let mut restated = 0usize;
        for a in actions.iter_mut() {
            let Action::Unchanged { path } = a else { continue };
            let Some(g) = in_graph.get(path.as_str()) else {
                continue;
            };
            if chorus_crawl::code_run::file_needs_repo(&g.other, &home_repo) {
                restated += 1;
                *a = Action::Replace { path: path.clone() };
                continue;
            }
            // #4222 — an unreadable file (image, binary) never reached the
            // restate pass, so 362 PNGs whose sha never moves could never pick
            // up a rule: they are Unchanged forever. Same path chain here.
            let Some(content) = read_file(path) else {
                let want_path: Vec<String> = domain::place_by_file_name(path, &valid_domains)
                    .or_else(|| domain::place_by_tree(path, &valid_domains))
                    .or_else(|| domain::place_by_dir(path, &valid_domains, &dir_rows))
                    .map(|s| vec![s.domain])
                    .unwrap_or_default();
                let want_path = chorus_crawl::domain_set(want_path.iter().map(String::as_str));
                let held_path = chorus_crawl::domain_set(g.other.iter().filter(|(k, _)| k == "hasDomain").map(|(_, v)| v.as_str()));
                if want_path != held_path {
                    restated += 1;
                    *a = Action::Replace { path: path.clone() };
                }
                continue;
            };
            let unit = domain::declared_unit(path, &read_file);
            let want = domain::place_in_file(
                        &content,
                        path,
                        unit.as_deref(),
                        &unit_rows,
                        &dir_rows,
                &valid_domains,
                &card_domain,
                &read_file,
            );
            // #4222 — the stored value may now be a set. Compare sets, not one
            // string, or every multi-domain row restates on every run.
            // #4416 / #4405 R6.5 — the unplaced marker "" is no domain on EITHER
            // side; it counted on one side only, so unplaced rows restated forever
            let want_set = chorus_crawl::domain_set(want.domains().iter().map(String::as_str));
            let held_set = chorus_crawl::domain_set(g.other.iter().filter(|(k, _)| k == "hasDomain").map(|(_, v)| v.as_str()));
            if want_set != held_set {
                restated += 1;
                *a = Action::Replace { path: path.clone() };
            }
        }
        if restated > 0 {
            println!("chorus-crawl: {restated} code row(s) restated — hasDomain differs from the rules");
        }
    }

    let c = counts(&actions);
    let file_name = |p: &str| chorus_crawl::file_row_name(&home_repo, p, !foreign);
    let parsed = parse_cases(&root, &test_files, &valid_domains, &card_domain, &file_name);
    // A test file we could not read outranks a clean tree read: no deletes.
    let case_read = if parsed.complete {
        read
    } else {
        TreeRead::Partial
    };
    // #4925 round 6 — a file the rules stopped registering (a generator template, round 1) is
    // never parsed again, so a delta never deleted its rows: 47 "no result" every night.
    let retired = retired_case_files(&removed_by_git, case_graph.iter().map(|g| g.file.as_str()), &registers_cases);
    let case_actions = cases::plan_cases(
        &parsed.desired,
        &parsed.parsed_files,
        &retired,
        &case_graph,
        case_read,
    );
    let case_deletes = case_actions
        .iter()
        .filter(|a| matches!(a, CaseAction::Delete { .. }))
        .count();
    let mut case_actions = case_actions;
    if mass_delete_refused(case_deletes, case_graph.len()) {
        eprintln!(
            "chorus-crawl: MASS DELETE REFUSED — the plan would delete {} of {} case rows. A full pass never removes half the registry; this tree is not the tree the graph describes (wrong CHORUS_ROOT?). No case row is deleted this run.",
            case_deletes,
            case_graph.len()
        );
        case_actions.retain(|a| !matches!(a, CaseAction::Delete { .. }));
        mass_delete = true;
    }
    let cc = cases::case_counts(&case_actions);

    // #4222 — the authored surface rows, read once. Two keys, one file:
    // `chorus:routePath` for an endpoint, `chorus:logFileName` for a log file.
    // A missing file is not a default — it is zero rows, and every surface that
    // needed one is reported unplaced by name.
    let surface_ttl =
        std::fs::read_to_string(format!("{home}/{SURFACE_DOMAIN_TTL}")).unwrap_or_default();
    let route_rows = domain::surface_domain_rows(&surface_ttl, "chorus:routePath");
    let log_file_rows = domain::surface_domain_rows(&surface_ttl, "chorus:logFileName");

    // #4199 — the log leg: every log file the box writes has a LogSource row.
    // A full pass refreshes the rows it owns; a delta adds and retires only.
    // #5117 reopen AC3 (Wren 12-12 15:27) — the authored label → domains rows, once
    // per pass: they name a product daemon's log to walk and give it every domain.
    // Silas 08:01 — product units only: a Chorus log keeps its single-domain rule.
    let unit_domain_rows: Vec<(String, Vec<String>)> =
        if foreign { Vec::new() } else { chorus_crawl::product_unit_rows(unit_domain_mapping(&api, &token)) };
    let mapped_labels: Vec<String> = unit_domain_rows.iter().map(|(l, _)| l.clone()).collect();
    let log_files = if foreign { Vec::new() } else { box_log_files(&root, &mapped_labels) };
    let log_graph = if foreign { Ok(Vec::new()) } else { existing_log_rows(&api, &token) };
    let log_graph = match log_graph {
        Ok(r) => r,
        Err(e) => {
            eprintln!("chorus-crawl: cannot read existing LogSource rows ({e}) — refusing to plan the log leg against an unknown registry");
            std::process::exit(2);
        }
    };
    // #5117 reopen AC3 — a log the OS refused to stat is present, never deleted
    let on_box = |p: &str| log_on_box(std::fs::metadata(p).map(|m| m.is_file()).map_err(|e| e.kind()));
    let mut log_actions = plan_logs(&log_files, &log_graph, scope_was_full_walk(&scope), &on_box);
    // #4185 — a row whose only change is the crawl's clock is left alone.
    let log_observed = now_secs();
    let log_machine = std::env::var("CHORUS_MACHINE").unwrap_or_else(|_| "library".to_string());
    log_actions = chorus_crawl::settle_log_replaces(log_actions, &log_graph, &log_machine, log_observed, &|row| {
        log_domains(&row.launchd_label, &row.path, &valid_domains, &log_file_rows, &unit_domain_rows)
    });
    let log_deletes = log_actions
        .iter()
        .filter(|a| matches!(a, LogAction::Delete { .. }))
        .count();
    if mass_delete_refused(log_deletes, log_graph.len()) {
        eprintln!(
            "chorus-crawl: MASS DELETE REFUSED — the plan would delete {} of {} log rows. No log row is deleted this run.",
            log_deletes,
            log_graph.len()
        );
        log_actions.retain(|a| !matches!(a, LogAction::Delete { .. }));
        mass_delete = true;
    }
    let lc = log_counts(&log_actions);

    println!(
        "chorus-crawl: {} · tracked={} read={:?}",
        scope.label(),
        paths.len(),
        read
    );
    println!(
        "chorus-crawl: posted={} replaced={} unchanged={} deleted={} skipped={}{}",
        c.posted,
        c.replaced,
        c.unchanged,
        c.deleted,
        c.skipped,
        wrote_nothing(dry_run, reconciling)
    );
    // #4568 — the files sensor's tally line: without it every files run read
    // red (31 red, 0 green by 10-19), because a run with no tally is not green
    println!("files: create {} · update {} · delete {} · unchanged {}", c.posted, c.replaced, c.deleted, c.unchanged);
    println!(
        "chorus-crawl: cases posted={} replaced={} unchanged={} to-delete={} · test files parsed={} declared={} inferred={} no-case={}{}",
        cc.posted, cc.replaced, cc.unchanged, cc.deleted,
        parsed.parsed_files.len(), parsed.declared, parsed.inferred, parsed.no_case.len(),
        wrote_nothing(dry_run, reconciling)
    );
    if !parsed.no_case.is_empty() {
        println!("chorus-crawl: {}", cases::no_case_report(&parsed.no_case));
    }
    println!("chorus-crawl: tags: {}", parsed.tags.render());
    for l in &parsed.tag_lines {
        println!("chorus-crawl: {l}");
    }
    if !parsed.needs_unknown.is_empty() {
        println!(
            "chorus-crawl: unknown @needs: {} — these tests stay in card runs until the word is machine or nightly: {}",
            parsed.needs_unknown.len(),
            parsed.needs_unknown.join("; ")
        );
    }
    println!(
        "chorus-crawl: logs posted={} replaced={} unchanged={} deleted={} · log files={} rows={}{}",
        lc.posted, lc.replaced, lc.unchanged, lc.deleted, log_files.len(), log_graph.len(),
        if dry_run { "  (dry-run — nothing written)" } else { "" }
    );
    if read == TreeRead::Partial {
        println!("chorus-crawl: tree read was PARTIAL — deletes refused this run (#4022: absent must not mean delete)");
    } else if case_read == TreeRead::Partial {
        println!("chorus-crawl: a test file could not be read — case read was PARTIAL, case deletes refused this run (#4022: absent must not mean delete)");
    }
    // `--reconcile`: the nightly pass. Compares the graph to the tree BOTH ways
    // and names the paths. Drift is not a number to log — "6,140 vs 6,175"
    // tells nobody which thirty-five.
    if reconciling {
        // Refuse to grade an empty walk. "Clean" over zero files is not a pass.
        if disk.is_empty() || read != TreeRead::Complete {
            eprintln!(
                "chorus-crawl: reconcile REFUSED — walked {} file(s), read={:?}. A reconcile that looked at nothing cannot say clean.",
                disk.len(),
                read
            );
            std::process::exit(2);
        }
        // #4180 — the counts line above reads exactly like a run's outcome, and
        // --reconcile writes NOTHING: it exited here with "posted=1" on the line
        // and the row still absent, and I read that as work done. Say what the
        // numbers are.
        if c.posted + c.replaced + c.deleted + lc.posted + lc.replaced + lc.deleted > 0 {
            println!(
                "chorus-crawl: reconcile is read-only — the {} post / {} replace / {} delete above (logs {} / {} / {}) are what a write pass WOULD do, not what happened",
                c.posted, c.replaced, c.deleted, lc.posted, lc.replaced, lc.deleted
            );
        }
        let all_test_files: Vec<String> = test_files
            .iter()
            .map(|s| s.to_string())
            .filter(|p| registers_cases(p))
            .collect();
        let wm_file = std::fs::read_to_string(format!("{root}/.chorus-crawl-watermark"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let clean = print_graph_vs_project(
            &root,
            &api,
            &token,
            &disk,
            &graph,
            &parsed.desired,
            &all_test_files,
            &case_graph,
            &head,
            wm_file.as_deref(),
            &parsed.no_case_buckets,
            &parsed.no_case,
            &parsed.tags,
            if foreign { Some(home_repo.as_str()) } else { None },
        );
        std::process::exit(if clean { 0 } else { 1 });
    }

    // ── #4214: plan the UI-Pages and API-Contract folds. Deliberately ABOVE the
    // dry-run return: the code, case and log legs all report their plan on a dry
    // run, and a leg that can only be seen by writing cannot be previewed at all.
    // Mine could not, which the first dry run against the variant showed.
    let (want_pages, want_endpoints, page_plan, endpoint_plan, page_graph, endpoint_graph) = {
        // #4201's authored unit rows, read here because planning now happens
        // before the write section that used to own them.
        let unit_rows = domain::unit_domain_rows(
            &std::fs::read_to_string(format!("{home}/{UNIT_DOMAIN_TTL}")).unwrap_or_default(),
        );
    let dir_rows = domain::surface_domain_rows(
        &std::fs::read_to_string(format!("{home}/{SURFACE_DOMAIN_TTL}")).unwrap_or_default(),
        "chorus:pathPrefix",
    );
        let gathering_present = std::path::Path::new(GATHERING_ROOT).is_dir();
        let read_file = |q: &str| std::fs::read_to_string(std::path::Path::new(&root).join(q)).ok();
        let no_paths: Vec<String> = Vec::new();
        let (want_pages, want_endpoints, skipped) =
            pages::desired_rows(if foreign { &no_paths } else { &paths }, &read_file, gathering_present);
        for dir in &skipped {
            println!("chorus-crawl: pages SKIPPED {dir} — that checkout is not present on this box");
        }
        let page_graph = if foreign { Vec::new() } else { rows_as_in_graph(&api, &token, "Page", "route").unwrap_or_default() };
        let endpoint_graph = if foreign { Vec::new() } else { rows_as_in_graph(&api, &token, "Endpoint", "routePath").unwrap_or_default() };
        let full = scope_was_full_walk(&scope) && read == TreeRead::Complete;
        let mut page_plan = pages::plan_rows(
            &want_pages,
            &page_graph,
            &|r: &pages::PageRow| r.route.clone(),
            &|r: &pages::PageRow| pages::page_domain(&r.route, &valid_domains)
                .or_else(|| place_row(&root, &r.path, &unit_rows, &dir_rows, &valid_domains, &card_domain)),
            full,
        );
        let mut endpoint_plan = pages::plan_rows(
            &want_endpoints,
            &endpoint_graph,
            &|r: &pages::EndpointRow| format!("{} {}", r.http_method, r.route_path),
            &|r: &pages::EndpointRow| pages::endpoint_domain(&r.route_path, &valid_domains, &route_rows)
                .or_else(|| place_row(&root, &r.path, &unit_rows, &dir_rows, &valid_domains, &card_domain)),
            full,
        );
        // #4022 + #4214 — absent must not mean delete, and the shared guard has a
        // 100-row floor that a 63-row collection never reaches.
        for (label, dels, have) in [
            ("page", page_plan.iter().filter(|a| matches!(a, pages::RowAction::Delete { .. })).count(), page_graph.len()),
            ("endpoint", endpoint_plan.iter().filter(|a| matches!(a, pages::RowAction::Delete { .. })).count(), endpoint_graph.len()),
        ] {
            if dels > 0 && (read != TreeRead::Complete || pages::leg_mass_delete_refused(dels, have)) {
                // #4568 — a delta sees only what changed, so its absent rows are
                // not deletes at all; only a whole-tree read can refuse a delete
                if read == TreeRead::Complete {
                    eprintln!("chorus-crawl: {label} deletes REFUSED this run ({dels} of {have})");
                }
                // #4880 — a delta still deletes the rows whose file git removed;
                // a refused whole-tree wipe deletes nothing.
                // ...and the rows whose file git no longer tracks at all, so a
                // removal an earlier delta missed (#4748's 12) is not stranded.
                let gone: Vec<String> = if read == TreeRead::Complete { Vec::new() } else {
                    let graph = if label == "page" { &page_graph } else { &endpoint_graph };
                    pages::untracked_sources(graph, &tracked_files(&root).unwrap_or_default(), &removed_by_git)
                };
                if label == "page" {
                    page_plan = pages::keep_git_removed_deletes(std::mem::take(&mut page_plan), &page_graph, &gone);
                } else {
                    endpoint_plan = pages::keep_git_removed_deletes(std::mem::take(&mut endpoint_plan), &endpoint_graph, &gone);
                }
            }
        }
        // #4185 — a full pass rewrites only rows whose written fields changed.
        // hasDomain always rides the comparison (empty when unplaced), because a
        // write of an unplaced row removes a stored domain.
        let with_domain = |mut f: Vec<(String, String)>, d: Option<String>| {
            if d.is_none() {
                f.push(("hasDomain".to_string(), String::new()));
            }
            f
        };
        page_plan = pages::settle_replaces(page_plan, &page_graph, &|r: &pages::PageRow| r.route.clone(), &|r: &pages::PageRow| {
            let d = pages::page_domain(&r.route, &valid_domains)
                .or_else(|| place_row(&root, &r.path, &unit_rows, &dir_rows, &valid_domains, &card_domain));
            with_domain(page_fields(r, d.as_deref(), &home_repo), d)
        });
        endpoint_plan = pages::settle_replaces(endpoint_plan, &endpoint_graph, &|r: &pages::EndpointRow| format!("{} {}", r.http_method, r.route_path), &|r: &pages::EndpointRow| {
            let d = pages::endpoint_domain(&r.route_path, &valid_domains, &route_rows)
                .or_else(|| place_row(&root, &r.path, &unit_rows, &dir_rows, &valid_domains, &card_domain));
            with_domain(endpoint_fields(r, d.as_deref(), &home_repo), d)
        });
        let pc = pages::counts(&page_plan);
        let ec = pages::counts(&endpoint_plan);
        println!(
            "chorus-crawl: pages posted={} replaced={} unchanged={} deleted={} · endpoints posted={} replaced={} unchanged={} deleted={} · page files={} endpoint routes={} rows={}/{}{}",
            pc.posted, pc.replaced, pc.unchanged, pc.deleted,
            ec.posted, ec.replaced, ec.unchanged, ec.deleted,
            want_pages.len(), want_endpoints.len(), page_graph.len(), endpoint_graph.len(),
            wrote_nothing(dry_run, reconciling)
        );
        // #4214 — the undo list, written BEFORE the run performs anything. Wren's
        // condition: a plan that can only go forward is not a plan. This file is
        // what `--undo <file>` deletes, and it names ONLY rows this run creates.
        let undo = pages::created_names(&page_plan, &endpoint_plan);
        if !undo.is_empty() {
            let dir = format!("{}/.chorus/ops", std::env::var("HOME").unwrap_or_default());
            let _ = std::fs::create_dir_all(&dir);
            let path = format!("{dir}/crawl-folds-undo-{}.txt", now_secs());
            match std::fs::write(&path, undo.join("\n") + "\n") {
                Ok(()) => println!("chorus-crawl: undo list ({} row(s)) → {path}", undo.len()),
                Err(e) => eprintln!("chorus-crawl: could not write the undo list ({e}) — refusing to write rows I cannot take back"),
            }
        }
        (want_pages, want_endpoints, page_plan, endpoint_plan, page_graph, endpoint_graph)
    };

    if dry_run {
        return;
    }

    // Writes. One failed write fails the run: a crawler that reports success
    // while rows are missing is the silence this card exists to end.
    let coll = match collection_for(&api, "CodeFile") {
        Ok(c) => c,
        Err(e) => {
            eprintln!("chorus-crawl: {e}");
            std::process::exit(2);
        }
    };
    let by_path: HashMap<&str, &OnDisk> = disk.iter().map(|f| (f.path.as_str(), f)).collect();
    // #4201 — the authored unit rows, for tagging each code row's domain.
    let unit_rows = domain::unit_domain_rows(
        &std::fs::read_to_string(format!("{home}/{UNIT_DOMAIN_TTL}")).unwrap_or_default(),
    );
    let dir_rows = domain::surface_domain_rows(
        &std::fs::read_to_string(format!("{home}/{SURFACE_DOMAIN_TTL}")).unwrap_or_default(),
        "chorus:pathPrefix",
    );
    let mut wrote = 0usize;
    let mut failed: Vec<String> = Vec::new();
    // #4185 — what the case deletes DID, not what the plan wanted. The plan line
    // said deleted=704 every night while the cases whose results another
    // principal holds stayed put, so the number never fell and looked like a
    // delete that did not stick.
    let mut cases_gone: usize = 0;
    let mut batch: Vec<String> = Vec::new();

    let ident = ident.as_ref().expect("writes happen only with an identity");
    let mut prefixes = PrefixMemory::default();
    // #4201 — updates are queued and written `writers` at a time (CHORUS_CRAWL_WRITERS, default 4)
    let writers = writers_from_env(std::env::var("CHORUS_CRAWL_WRITERS").ok().as_deref());
    let mut puts: Vec<PendingPut> = Vec::new();
    let flush = |batch: &mut Vec<String>, failed: &mut Vec<String>, wrote: &mut usize| {
        if batch.is_empty() {
            return;
        }
        let body = format!("[{}]", batch.join(","));
        match write(ident, &api, "POST", &format!("{coll}/batch"), Some(&body)) {
            Ok(_) => *wrote += batch.len(),
            Err(e) => failed.push(format!("batch of {}: {e}", batch.len())),
        }
        batch.clear();
    };

    let in_graph: HashMap<&str, &InGraph> = graph.iter().map(|g| (g.path.as_str(), g)).collect();

    // #4416 — one placement for a code row, used by the create AND the
    // update. The create wrote no hasDomain at all, so every new file was
    // restated by the next full pass (and the crawl was not idempotent).
    let place_file = |path: &String| -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
            // #4222 — a file we cannot read AS TEXT still has a path, and for
            // the non-source trees the path is the fact. 261 screenshots and
            // other binaries carried no domain for exactly this reason: the
            // read failed, so nothing below ever ran and the row was written
            // with no hasDomain at all. Silent, and invisible in the counts.
            let text = std::fs::read_to_string(std::path::Path::new(&root).join(path));
            if text.is_err() {
                // #4222 — the SAME path chain a readable file gets: its own
                // name, then the tree, then the authored directory rows.
                // place_by_tree alone covers only three trees, so 362 images
                // under platform/ and designing/ still carried nothing.
                if let Some(s) = domain::place_by_file_name(path, &valid_domains)
                    .or_else(|| domain::place_by_tree(path, &valid_domains))
                    .or_else(|| domain::place_by_dir(path, &valid_domains, &dir_rows))
                {
                    out.push(("hasDomain".to_string(), s.domain));
                }
            }
            if let Ok(content) = text
            {
                let unit = domain::declared_unit(path, &|q: &str| {
                    std::fs::read_to_string(std::path::Path::new(&root).join(q)).ok()
                });
                let placement = domain::place_in_file(
                    &content,
                    path,
                    unit.as_deref(),
                    &unit_rows,
                    &dir_rows,
                    &valid_domains,
                    &card_domain,
                    &|q: &str| {
                        std::fs::read_to_string(std::path::Path::new(&root).join(q)).ok()
                    },
                );
                out.extend(domain_fields(&placement));
            }
        out
    };

    // #4915 — the rows still live once this pass is done: every served row
    // name, less the rows this pass deletes. A replace drops an `exercises`
    // edge to anything else (drop_dead_edges).
    let gone: std::collections::HashSet<&str> = actions.iter()
        .filter_map(|a| match a { Action::Delete { path } => Some(path.as_str()), _ => None })
        .collect();
    let gone_names: std::collections::HashSet<String> = graph.iter()
        .filter(|g| gone.contains(g.path.as_str()))
        .filter_map(|g| g.other.iter().find(|(k, v)| k == "name" && !v.is_empty()).map(|(_, v)| v.clone()))
        .collect();
    // a row this pass creates is live too (review 11-06): its name is the one the pass mints
    let live_names: std::collections::HashSet<String> = graph.iter()
        .filter(|g| !gone.contains(g.path.as_str()))
        .filter_map(|g| g.other.iter().find(|(k, v)| k == "name" && !v.is_empty()).map(|(_, v)| v.clone()))
        .chain(actions.iter().filter_map(|a| match a {
            // only a Post this pass will really send (review 11-06): a known, classified file
            Action::Post { path } if by_path.contains_key(path.as_str())
                && matches!(verdict_for(&root, path), Verdict::Classified(..)) =>
                Some(chorus_crawl::file_row_name(&home_repo, path, !foreign)),
            _ => None,
        }))
        .collect();
    // Silas 11-06: `graph` is this repo's rows; an edge to another repo's file is
    // live too. On the first miss, every repo's CodeFile names are read once. If
    // that read fails nothing is dropped: an unknown is never treated as gone.
    let every_repo: std::cell::OnceCell<Option<std::collections::HashSet<String>>> = std::cell::OnceCell::new();
    let is_live = |n: &str| -> bool {
        if live_names.contains(n) {
            return true;
        }
        if gone_names.contains(n) {
            return false;
        }
        match every_repo.get_or_init(|| fetch_rows(&api, &token, "CodeFile").ok().map(|rows| rows.iter()
            .filter_map(|r| r.iter().find(|(k, v)| k == "name" && !v.is_empty()).map(|(_, v)| v.clone()))
            .collect())) {
            Some(all) => all.contains(n),
            None => true,
        }
    };

    for a in &actions {
        match a {
            Action::Post { path } => {
                let f = match by_path.get(path.as_str()) {
                    Some(f) => *f,
                    None => continue,
                };
                if let Verdict::Classified(k, l) = verdict_for(&root, path) {
                    let mut fields = vec![
                        ("name".to_string(), chorus_crawl::file_row_name(&home_repo, &f.path, !foreign)),
                        ("filePath".to_string(), f.path.clone()),
                        ("hasKind".to_string(), k.as_str().to_string()),
                        ("fileSha".to_string(), f.sha.clone()),
                        ("inRepository".to_string(), home_repo.clone()),
                    ];
                    if let Some(lang) = l {
                        fields.push(("hasLanguage".to_string(), lang.to_string()));
                    }
                    fields.extend(place_file(path));
                    prefixes.apply(&mut fields);
                    let row = fields_json(&fields);
                    if !batch_accepts(batch_bytes(&batch), row.len(), BATCH_BODY_BUDGET) {
                        flush(&mut batch, &mut failed, &mut wrote);
                    }
                    batch.push(row);
                    if batch.len() >= 200 {
                        flush(&mut batch, &mut failed, &mut wrote);
                    }
                }
            }
            // #4178 — an UPDATE cannot go through the create batch (409
            // already-exists) and cannot restate only the crawler's fields
            // (full-replace deletes the rest). It puts the complete entity:
            // the row as served, with our four fields written over it.
            Action::Replace { path } => {
                let f = match by_path.get(path.as_str()) {
                    Some(f) => *f,
                    None => continue,
                };
                let Verdict::Classified(k, l) = verdict_for(&root, path) else {
                    continue;
                };
                let existing: &[(String, String)] = match in_graph.get(path.as_str()) {
                    Some(g) => &g.other,
                    None => &[],
                };
                let mut owned = vec![
                    ("filePath".to_string(), path.clone()),
                    ("fileSha".to_string(), f.sha.clone()),
                    ("hasKind".to_string(), k.as_str().to_string()),
                    ("inRepository".to_string(), home_repo.clone()),
                ];
                if let Some(lang) = l {
                    owned.push(("hasLanguage".to_string(), lang.to_string()));
                }
                // #4201 — the same rules that place a test place the file it
                // tests. `hasDomain` was declared and empty on all 6,226 code
                // rows, which is why a test whose only signal is the module it
                // imports still cannot be placed: the module has no domain
                // either. Read from the file, never the folder; silence when
                // the rules cannot agree, exactly as for a test.
                owned.extend(place_file(path));
                let merged = merge_row(existing, &owned);
                let mut fields = chorus_crawl::drop_dead_edges(merged.clone(), "exercises", &is_live);
                // Wren 11-06: a dropped edge is said, never silent — a test that still
                // names a retired file must stay in view
                for (_, v) in merged.iter().filter(|kv| !fields.contains(kv)) {
                    println!("chorus-crawl: dropped-edge {path} -> {v}");
                }
                // the name the door serves for this row, else the one this pass mints
                let name = served_name_for(&graph, path).unwrap_or_else(|| chorus_crawl::file_row_name(&home_repo, path, !foreign));
                // The door names the prefix its mint adds; a refusal that names
                // one is retried once with those values bared, never guessed at
                // from a table kept in step by hand — and once learned, the
                // prefix is stripped from every later row BEFORE its first PUT (#4192).
                prefixes.apply(&mut fields);
                // #4201 — queued; flushed writers at a time after the loop
                puts.push(PendingPut {
                    kind: "file",
                    label: path.clone(),
                    path: format!("{coll}/{name}"),
                    fields,
                });
            }
            Action::Delete { path } => {
                // #4290 — address the row by the name the door SERVES for it,
                // not the name this crawler would have minted. A row another
                // writer created (the 09-23 quartet probe) has a different
                // name, so stable_name(path) 404'd every night, the run went
                // red and the watermark held. The report named it first.
                let name = served_name_for(&graph, path).unwrap_or_else(|| chorus_crawl::file_row_name(&home_repo, path, !foreign));
                if let Err(e) = write(ident, &api, "DELETE", &format!("{coll}/{name}"), None) {
                    failed.push(format!("delete {path}: {e}"));
                }
            }
            _ => {}
        }
    }
    flush(&mut batch, &mut failed, &mut wrote);

    // ── #4185: the case rows. Files first, cases second: a case's inFile edge
    // names the CodeFile row the batch above just created.
    // The share gate (#3996) judges CORPUS shape, so it only has meaning on a
    // full walk; a delta's handful of files is below the floor by construction.
    if scope_was_full_walk(&scope) {
        let mut per_domain: Vec<(String, usize)> = Vec::new();
        let mut seen_files: Vec<&str> = Vec::new();
        for r in &parsed.desired {
            // #4201 — the tests domain is the explicit home of the unplaced, counted
            // on the line as unplaced/conflicts; it is not a corpus share to gate
            if r.covers == cases::UNPLACED_HOME || seen_files.contains(&r.file.as_str()) {
                continue;
            }
            seen_files.push(&r.file);
            match per_domain.iter_mut().find(|(d, _)| *d == r.covers) {
                Some(e) => e.1 += 1,
                None => per_domain.push((r.covers.clone(), 1)),
            }
        }
        // #5098 AC5 — a product's crawl is judged by the product rule (every modeled domain has
        // a test); Chorus's own crawl keeps the share cap. A product whose domains cannot be read
        // is refused, never judged by the cap it was moved off.
        let verdict = if foreign {
            cases::product_verdict(curl(&api, "GET", "/products?limit=1000", None, None), &per_domain, &home_repo)
        } else {
            let (cap, floor) = share_limits();
            cases::check_shares(&per_domain, cap, floor)
        };
        if let Err(e) = verdict {
            eprintln!("chorus-crawl: {e}");
            eprintln!("chorus-crawl: case rows NOT written this run — the file rows above stand");
            failed.push(if foreign { "product-domain gate refused the case pass" } else { "covers-share gate refused the case pass" }.to_string());
        }
    }
    if !failed.iter().any(|f| f.contains("covers-share") || f.contains("product-domain")) {
        let case_coll = match collection_for(&api, "Test") {
            Ok(c) => c,
            Err(e) => {
                eprintln!("chorus-crawl: {e}");
                std::process::exit(2);
            }
        };
        let case_in_graph: HashMap<&str, &CaseInGraph> =
            case_graph.iter().map(|g| (g.name.as_str(), g)).collect();
        let mut cbatch: Vec<String> = Vec::new();
        let cflush = |cbatch: &mut Vec<String>, failed: &mut Vec<String>, wrote: &mut usize| {
            if cbatch.is_empty() {
                return;
            }
            let body = format!("[{}]", cbatch.join(","));
            match write(
                ident,
                &api,
                "POST",
                &format!("{case_coll}/batch"),
                Some(&body),
            ) {
                Ok(_) => *wrote += cbatch.len(),
                Err(e) => failed.push(format!("case batch of {}: {e}", cbatch.len())),
            }
            cbatch.clear();
        };
        for a in &case_actions {
            match a {
                CaseAction::Post(row) => {
                    // #5090 AC4 — a product's row name carries its repo, as its File row's does;
                    // Chorus names are unchanged
                    let key = if foreign { format!("{home_repo}/{}", row.file) } else { row.file.clone() };
                    let body = case_row_json(&cases::case_row_name(&key, &row.case), row);
                    if !batch_accepts(batch_bytes(&cbatch), body.len(), BATCH_BODY_BUDGET) {
                        cflush(&mut cbatch, &mut failed, &mut wrote);
                    }
                    cbatch.push(body);
                    if cbatch.len() >= 200 {
                        cflush(&mut cbatch, &mut failed, &mut wrote);
                    }
                }
                CaseAction::Replace { name, row } => {
                    let existing: &[(String, String)] = case_in_graph
                        .get(name.as_str())
                        .map(|g| g.fields.as_slice())
                        .unwrap_or(&[]);
                    // #4162 retired fields, #4201 untagged covers, #4539 a removed @needs:
                    let mut fields = row.replace_fields(merge_row(existing, &row.owned_fields()));
                    prefixes.apply(&mut fields);
                    puts.push(PendingPut {
                        kind: "case",
                        label: format!("{} :: {}", row.file, row.case),
                        path: format!("{case_coll}/{name}"),
                        fields,
                    });
                }
                CaseAction::Delete { name, file, case } => {
                    // #4579 — no TestResult rows remain (Jeff 10-17: the graph
                    // stops logging test results), so a case goes alone; the
                    // #4310 result cascade went with them.
                    match write(ident, &api, "DELETE", &format!("{case_coll}/{name}"), None) {
                        Ok(_) => cases_gone += 1,
                        Err(e) => failed.push(format!("delete case {file} :: {case}: {e}")),
                    }
                }
                CaseAction::Unchanged { .. } => {}
            }
        }
        cflush(&mut cbatch, &mut failed, &mut wrote);
    }

    // ── #4199: the log rows. Same identity, same refusals, same door.
    {
        let log_coll = match collection_for(&api, "LogSource") {
            Ok(c) => c,
            Err(e) => {
                eprintln!("chorus-crawl: {e}");
                std::process::exit(2);
            }
        };
        let log_in_graph: HashMap<&str, &LogInGraph> =
            log_graph.iter().map(|g| (g.name.as_str(), g)).collect();
        let observed = now_secs();
        let machine = std::env::var("CHORUS_MACHINE").unwrap_or_else(|_| "library".to_string());
        let mut lbatch: Vec<String> = Vec::new();
        let lflush = |lbatch: &mut Vec<String>, failed: &mut Vec<String>, wrote: &mut usize| {
            if lbatch.is_empty() {
                return;
            }
            let body = format!("[{}]", lbatch.join(","));
            match write(
                ident,
                &api,
                "POST",
                &format!("{log_coll}/batch"),
                Some(&body),
            ) {
                Ok(_) => *wrote += lbatch.len(),
                Err(e) => failed.push(format!("log batch of {}: {e}", lbatch.len())),
            }
            lbatch.clear();
        };
        for a in &log_actions {
            match a {
                LogAction::Post(row) => {
                    let mut fields = vec![("name".to_string(), log_row_name(&row.path))];
                    fields.extend(row.owned_fields(&machine, observed));
                    // #4222 — the domain the log belongs to, from the job that
                    // writes it and the file's own name. No tag when neither says.
                    // #5117 reopen AC3 (Wren 12-12 15:27) — every domain a mapped label serves
                    for d in log_domains(&row.launchd_label, &row.path, &valid_domains, &log_file_rows, &unit_domain_rows) {
                        fields.push(("hasDomain".to_string(), d));
                    }
                    let body = fields_json(&fields);
                    if !batch_accepts(batch_bytes(&lbatch), body.len(), BATCH_BODY_BUDGET) {
                        lflush(&mut lbatch, &mut failed, &mut wrote);
                    }
                    lbatch.push(body);
                    if lbatch.len() >= 200 {
                        lflush(&mut lbatch, &mut failed, &mut wrote);
                    }
                }
                LogAction::Replace { name, row } => {
                    let existing: &[(String, String)] = log_in_graph
                        .get(name.as_str())
                        .map(|g| g.fields.as_slice())
                        .unwrap_or(&[]);
                    let mut owned = row.owned_fields(&machine, observed);
                    // #5117 reopen AC3 — one hasDomain per domain; merge_row replaces every stored one
                    for d in log_domains(&row.launchd_label, &row.path, &valid_domains, &log_file_rows, &unit_domain_rows) {
                        owned.push(("hasDomain".to_string(), d));
                    }
                    let mut fields = merge_row(existing, &owned);
                    prefixes.apply(&mut fields);
                    puts.push(PendingPut {
                        kind: "log",
                        label: row.path.clone(),
                        path: format!("{log_coll}/{name}"),
                        fields,
                    });
                }
                LogAction::Delete { name, path } => {
                    if let Err(e) =
                        write(ident, &api, "DELETE", &format!("{log_coll}/{name}"), None)
                    {
                        failed.push(format!("delete log {path}: {e}"));
                    }
                }
                LogAction::Unchanged { .. } => {}
            }
        }
        lflush(&mut lbatch, &mut failed, &mut wrote);
    }

    // ── #4214: write the folds. The plan was made above; this only performs it.
    {
        let _ = (&want_pages, &want_endpoints);
        let page_coll = collection_for(&api, "Page");
        let endpoint_coll = collection_for(&api, "Endpoint");
        match (page_coll, endpoint_coll) {
            (Ok(page_coll), Ok(endpoint_coll)) => {
                let page_in_graph: HashMap<&str, &pages::InGraph> =
                    page_graph.iter().map(|g| (g.name.as_str(), g)).collect();
                let endpoint_in_graph: HashMap<&str, &pages::InGraph> =
                    endpoint_graph.iter().map(|g| (g.name.as_str(), g)).collect();
                let mut pbatch: Vec<String> = Vec::new();
                for a in &page_plan {
                    match a {
                        pages::RowAction::Post(row) => {
                            let d = pages::page_domain(&row.route, &valid_domains)
                                .or_else(|| place_row(&root, &row.path, &unit_rows, &dir_rows, &valid_domains, &card_domain));
                            let body = fields_json(&page_fields(row, d.as_deref(), &home_repo));
                            if !batch_accepts(batch_bytes(&pbatch), body.len(), BATCH_BODY_BUDGET) || pbatch.len() >= 200 {
                                flush_batch(&mut pbatch, ident, &api, &page_coll, "page", &mut failed, &mut wrote);
                            }
                            pbatch.push(body);
                        }
                        pages::RowAction::Replace { name, row } => {
                            let d = pages::page_domain(&row.route, &valid_domains)
                                .or_else(|| place_row(&root, &row.path, &unit_rows, &dir_rows, &valid_domains, &card_domain));
                            let existing: &[(String, String)] = page_in_graph
                                .get(name.as_str())
                                .map(|g| g.fields.as_slice())
                                .unwrap_or(&[]);
                            let mut fields = merge_row(existing, &page_fields(row, d.as_deref(), &home_repo));
                            if d.is_none() {
                                fields.retain(|(k, _)| k != "hasDomain");
                            }
                            prefixes.apply(&mut fields);
                            puts.push(PendingPut { kind: "page", label: row.route.clone(), path: format!("{page_coll}/{name}"), fields });
                        }
                        pages::RowAction::Delete { name, key } => {
                            if let Err(e) = write(ident, &api, "DELETE", &format!("{page_coll}/{name}"), None) {
                                failed.push(format!("delete page {key}: {e}"));
                            }
                        }
                        pages::RowAction::Unchanged { .. } => {}
                    }
                }
                flush_batch(&mut pbatch, ident, &api, &page_coll, "page", &mut failed, &mut wrote);

                let mut ebatch: Vec<String> = Vec::new();
                for a in &endpoint_plan {
                    match a {
                        pages::RowAction::Post(row) => {
                            // #4222 — an endpoint's own route is the better
                            // signal; the file it sits in is the fallback.
                            let d = pages::endpoint_domain(&row.route_path, &valid_domains, &route_rows)
                                .or_else(|| place_row(&root, &row.path, &unit_rows, &dir_rows, &valid_domains, &card_domain));
                            let body = fields_json(&endpoint_fields(row, d.as_deref(), &home_repo));
                            if !batch_accepts(batch_bytes(&ebatch), body.len(), BATCH_BODY_BUDGET) || ebatch.len() >= 200 {
                                flush_batch(&mut ebatch, ident, &api, &endpoint_coll, "endpoint", &mut failed, &mut wrote);
                            }
                            ebatch.push(body);
                        }
                        pages::RowAction::Replace { name, row } => {
                            let d = pages::endpoint_domain(&row.route_path, &valid_domains, &route_rows)
                                .or_else(|| place_row(&root, &row.path, &unit_rows, &dir_rows, &valid_domains, &card_domain));
                            let existing: &[(String, String)] = endpoint_in_graph
                                .get(name.as_str())
                                .map(|g| g.fields.as_slice())
                                .unwrap_or(&[]);
                            let mut fields = merge_row(existing, &endpoint_fields(row, d.as_deref(), &home_repo));
                            if d.is_none() {
                                fields.retain(|(k, _)| k != "hasDomain");
                            }
                            prefixes.apply(&mut fields);
                            puts.push(PendingPut { kind: "endpoint", label: format!("{} {}", row.http_method, row.route_path), path: format!("{endpoint_coll}/{name}"), fields });
                        }
                        pages::RowAction::Delete { name, key } => {
                            if let Err(e) = write(ident, &api, "DELETE", &format!("{endpoint_coll}/{name}"), None) {
                                failed.push(format!("delete endpoint {key}: {e}"));
                            }
                        }
                        pages::RowAction::Unchanged { .. } => {}
                    }
                }
                flush_batch(&mut ebatch, ident, &api, &endpoint_coll, "endpoint", &mut failed, &mut wrote);
            }
            (p, e) => {
                if let Err(err) = p { eprintln!("chorus-crawl: Page leg SKIPPED — {err}"); }
                if let Err(err) = e { eprintln!("chorus-crawl: Endpoint leg SKIPPED — {err}"); }
            }
        }
    }

    flush_puts(&mut puts, ident, &api, &mut prefixes, writers, &mut failed, &mut wrote);

    let elapsed = started.elapsed().as_secs_f64();
    let attempted = wrote + failed.len();
    println!(
        "chorus-crawl: wrote={} failed={} · elapsed={:.0}s rate={:.1}/s mints={} · writes ended {}",
        wrote,
        failed.len(),
        elapsed,
        if elapsed > 0.0 {
            attempted as f64 / elapsed
        } else {
            0.0
        },
        ident.borrow().mints,
        chorus_crawl::iso_from_secs(now_secs())
    );

    // The watermark moves only when this run earned it.
    let scope_was_full = matches!(scope, Scope::Full { .. });
    // #4199 — a FULL pass that wrote clean re-reads the graph and prints the
    // morning line, so the nightly log carries complete / current / consistent /
    // lossless and the readout's TOTAL can quote it. A pass with failures says so
    // above and skips the grading — a red run does not also grade itself clean.
    if scope_was_full && failed.is_empty() && !mass_delete {
        let all_test_files: Vec<String> = test_files
            .iter()
            .map(|s| s.to_string())
            .filter(|p| registers_cases(p))
            .collect();
        match (
            existing_rows(&api, &token, &home_repo, !foreign),
            existing_case_rows_in_pass(&api, &token, &home_repo, !foreign),
        ) {
            (Ok(g2), Ok(cg2)) => {
                print_graph_vs_project(
                    &root,
                    &api,
                    &token,
                    &disk,
                    &g2,
                    &parsed.desired,
                    &all_test_files,
                    &cg2,
                    &head,
                    Some(&head),
                    &parsed.no_case_buckets,
                    &parsed.no_case,
                    &parsed.tags,
                    if foreign { Some(home_repo.as_str()) } else { None },
                );
            }
            (Err(e), _) | (_, Err(e)) => println!(
                "chorus-crawl: graph vs project: UNMEASURED — re-read after the pass failed ({e})"
            ),
        }
    }

    // a refused mass delete means this graph does NOT match this commit
    let read_for_watermark = if mass_delete {
        TreeRead::Partial
    } else {
        case_read
    };
    match watermark_after(&head, read_for_watermark, failed.len(), scope_was_full) {
        Watermark::Advance(sha) => {
            println!("chorus-crawl: watermark -> {}", &sha[..sha.len().min(9)]);
            if foreign {
                println!("chorus-crawl: no watermark kept for {home_repo} — every --target pass walks full");
            } else if let Err(e) = std::fs::write(format!("{root}/.chorus-crawl-watermark"), &sha) {
                eprintln!(
                    "chorus-crawl: could not record the watermark ({e}) — next run walks full"
                );
            }
        }
        Watermark::Hold(why) => {
            println!("chorus-crawl: watermark HELD — {why}");
        }
    }

    if !dry_run {
        println!("chorus-crawl: cases deleted={cases_gone}");
    }
    if !failed.is_empty() {
        for f in failed.iter().take(5) {
            eprintln!("chorus-crawl: FAILED {f}");
        }
        // #4201 — five named lines out of thousands says nothing about WHY.
        // Every failure is counted by its verb, route family and status, so
        // the run names its classes, not a sample of them.
        for (class, n) in failure_classes(&failed) {
            eprintln!("chorus-crawl: FAILED x{n} — {class}");
        }
        eprintln!(
            "chorus-crawl: {} write(s) failed — the run is RED, not partially green",
            failed.len()
        );
        std::process::exit(1);
    }
}

/// Each failure reduced to `VERB /route/family -> STATUS`, counted, most first.
/// A failure line the crawler prints reads like
/// `delete case path :: name: DELETE /tests/tests/<id> -> HTTP 403`.
fn failure_classes(failed: &[String]) -> Vec<(String, usize)> {
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for f in failed {
        // The verb must be followed by an actual path. A case NAME can contain
        // the word DELETE ("a DELETE fires the guard") and did, inventing five
        // one-off classes in the first run that used this.
        let w: Vec<&str> = f.split_whitespace().collect();
        let verb_route = w
            .iter()
            .enumerate()
            // #4352 — the LAST verb+path is the call that failed. A case title
            // can hold one too ("POST /api/nudge ..."), and it comes first:
            // taking the first match reported 36 case titles as routes.
            .rposition(|(i, x)| {
                matches!(*x, "POST" | "PUT" | "DELETE" | "PATCH")
                    && w.get(i + 1).is_some_and(|r| r.starts_with('/'))
            })
            .map(|i| {
                let family: String = w[i + 1].split('/').take(3).collect::<Vec<_>>().join("/");
                format!("{} {}", w[i], family)
            })
            .unwrap_or_else(|| "(no route in line)".to_string());
        let status = f
            .split("HTTP ")
            .nth(1)
            .map(|t| t.chars().take_while(char::is_ascii_digit).collect::<String>())
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "?".to_string());
        *counts.entry(format!("{verb_route} -> HTTP {status}")).or_default() += 1;
    }
    let mut out: Vec<(String, usize)> = counts.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

/// The principal this pass writes as. #4210 — a default here INVENTS one: every
/// row the nightly wrote landed owned by `crawler`, and Silas hand-moved them
/// three times on 2026-09-18 alone. The caller says who it is or the pass
/// refuses; an unset variable is not a licence to pick a name.
fn declared_role(env: Option<String>) -> Result<String, String> {
    match env {
        Some(r) if !r.trim().is_empty() => Ok(r.trim().to_string()),
        _ => Err("CHORUS_ROLE is unset — refusing to write as an invented principal. \
                  Set it to the principal that OWNS these rows (the plist's \
                  EnvironmentVariables)."
            .to_string()),
    }
}

#[cfg(test)]
mod declared_role_4210 {
    use super::declared_role;

    /// NEGATIVE PROOF: the state that cost three hand-migrations in one day.
    #[test]
    fn an_unset_role_refuses_instead_of_inventing_one() {
        assert!(declared_role(None).is_err());
        assert!(declared_role(Some("   ".to_string())).is_err());
        let why = declared_role(None).unwrap_err();
        assert!(why.contains("CHORUS_ROLE"), "{why}");
        assert!(!why.contains("crawler"), "the refusal must not suggest a name: {why}");
    }

    #[test]
    fn a_declared_role_is_taken_as_given() {
        assert_eq!(declared_role(Some(" kade ".to_string())).unwrap(), "kade");
    }
}

/// The joined size of a batch body so far (rows plus the commas between them).
fn batch_bytes(batch: &[String]) -> usize {
    batch.iter().map(|b| b.len()).sum::<usize>() + batch.len().saturating_sub(1)
}

/// #4334 / #5175 — the per-file drift lines for the declared-domain reconcile.
/// The DRIFT summary counted ("1 of 2201 carry no @domain header") but never
/// said WHICH file, which is the gap that walls the fixer. One line per
/// drifting file, named. `unknown` (a file naming an unlisted domain) is only
/// reportable when the store's Domain list was read; otherwise it is unmeasured.
fn undeclared_domain_report(missing: &[String], unknown: &[String], measured: bool) -> Vec<String> {
    let mut out: Vec<String> = missing
        .iter()
        .map(|f| format!("{f} carries no @domain header"))
        .collect();
    if measured {
        out.extend(
            unknown
                .iter()
                .map(|f| format!("{f} names a domain the store does not list")),
        );
    }
    out
}

#[cfg(test)]
mod undeclared_domain_report_5175 {
    use super::undeclared_domain_report;

    /// NEGATIVE PROOF: before #5175 the reconcile printed only "N of M carry no
    /// @domain header" — a count that never named the file, so the fixer could
    /// not find which of 2201 test files to fix. A drifting file must be NAMED.
    #[test]
    fn a_missing_file_is_named_not_only_counted() {
        let r = undeclared_domain_report(&["platform/tests/x.bats".to_string()], &[], true);
        assert!(
            r.iter().any(|l| l.contains("platform/tests/x.bats") && l.contains("carries no @domain header")),
            "a missing file must be named in the output, not only counted: {r:?}"
        );
    }

    /// An unlisted-domain file is named — but only when the Domain list was read
    /// (unmeasured, the unknown half cannot be judged, so it names nothing).
    #[test]
    fn an_unknown_domain_file_is_named_only_when_measured() {
        let unknown = vec!["a.bats".to_string()];
        assert!(undeclared_domain_report(&[], &unknown, true)
            .iter()
            .any(|l| l.contains("a.bats") && l.contains("does not list")));
        assert!(undeclared_domain_report(&[], &unknown, false).is_empty());
    }

    /// A clean reconcile names nothing — the lines appear only on real drift.
    #[test]
    fn no_drift_names_nothing() {
        assert!(undeclared_domain_report(&[], &[], true).is_empty());
    }
}

/// #4538 — the "test" script of the nearest package.json above `rel`, or None.
fn package_test_script(root: &str, rel: &str) -> Option<String> {
    let mut dir = std::path::Path::new(rel).parent();
    while let Some(d) = dir {
        let pj = std::path::Path::new(root).join(d).join("package.json");
        if let Ok(text) = std::fs::read_to_string(&pj) {
            // the crate has no JSON parser; the "test" key's string value is enough
            let i = text.find("\"test\"")?;
            let rest = text[i + 6..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
            return rest.find('"').map(|e| rest[..e].to_string());
        }
        dir = d.parent();
    }
    None
}

/// #4199 — the graph-vs-project verdicts, printed after a FULL read of tree and
/// graph. Read-only: nothing here writes. Returns whether everything was clean.
#[allow(clippy::too_many_arguments)]
fn print_graph_vs_project(
    root: &str,
    api: &str,
    token: &str,
    disk: &[OnDisk],
    graph: &[InGraph],
    desired: &[CaseRow],
    test_files: &[String],
    case_graph: &[CaseInGraph],
    head: &str,
    watermark: Option<&str>,
    no_case_buckets: &[&str],
    no_case: &[String],
    tags: &domain::TagCounts,
    product_repo: Option<&str>,
) -> bool {
    let drift = reconcile(disk, graph);
    println!("chorus-crawl: {}", drift.report());
    let case_drift = cases::reconcile_cases(desired, test_files, case_graph);
    println!("chorus-crawl: {}", case_drift.report());

    // logs: what the box writes vs what the logs domain holds (the same walk the log leg writes from)
    // #5117 reopen AC3 — the same walk the log leg writes from, product daemons included
    let mapped_labels: Vec<String> = chorus_crawl::product_unit_rows(unit_domain_mapping(api, token)).into_iter().map(|(l, _)| l).collect();
    let log_files: Vec<String> = box_log_files(root, &mapped_labels).into_iter().map(|f| f.path).collect();
    let mut logs_measured = true;
    let log_rows: Vec<String> = match fetch_rows(api, token, "LogSource") {
        Ok(rows) => rows
            .into_iter()
            .filter_map(|f| f.into_iter().find(|(k, _)| k == "logPath").map(|(_, v)| v))
            .filter(|v| !v.is_empty())
            .collect(),
        Err(e) => {
            println!("chorus-crawl: reconcile logs: UNMEASURED — cannot read LogSource rows ({e})");
            logs_measured = false;
            Vec::new()
        }
    };
    let on_disk = |p: &str| std::path::Path::new(p).is_file();
    let log_drift = reconcile_logs(&log_files, &log_rows, &on_disk);
    println!("chorus-crawl: {}", log_drift.report());

    // #4290 — the fold rows of the control record, filled by the loop below.
    let mut fold_rows: Vec<chorus_crawl::ValidateRow> = Vec::new();
    // #4334 — every bats suite declares the domain it guards
    // #4538 — every test file does, and the domain it names is one the store lists
    {
        let read = |q: &str| std::fs::read_to_string(std::path::Path::new(root).join(q)).ok();
        let valid: Option<Vec<String>> = fetch_rows(api, token, "Domain").ok().map(|rows| {
            rows.into_iter()
                .filter_map(|f| f.into_iter().find(|(k, _)| k == "name").map(|(_, v)| v))
                .filter(|v| !v.is_empty())
                .collect()
        });
        // #5117 — a product's test must name one of its product's own domains, never Chorus's:
        // on a product crawl the list it is checked against is the product's (same rule as the files pass).
        let valid: Option<Vec<String>> = match (valid, product_repo) {
            (Some(all), Some(repo)) => product_scope::crawl_domains(
                &all,
                true,
                curl(api, "GET", "/products?limit=1000", None, None).map(|b| cases::product_domains(&b, repo)),
            )
            .ok(),
            (v, _) => v,
        };
        let (n, all_missing, unknown) = domain::undeclared_tests(test_files, &read, valid.as_deref().unwrap_or(&[]));
        // #4538 — a test with no runner is not a missing header: it is named,
        // one line per file, UNMEASURED until #4537 gives it a runner
        let script = |f: &str| package_test_script(root, f);
        let (no_runner, mut missing): (Vec<String>, Vec<String>) =
            all_missing.into_iter().partition(|f| domain::has_no_runner(f, &script));
        for f in &no_runner {
            println!("chorus-crawl: reconcile declared domains: UNMEASURED — no runner for {f} (#4537)");
        }
        match &valid {
            // no Domain list: the unknown-name half cannot be measured, so it is
            // named UNMEASURED and the row says so, never clean
            None => println!("chorus-crawl: reconcile declared domains: UNMEASURED — the store did not list its Domains; {} of {n} test files carry no @domain header", missing.len()),
            Some(_) if missing.is_empty() && unknown.is_empty() => println!("chorus-crawl: reconcile declared domains: clean — {n} test files, each with an @domain header naming a listed domain"),
            Some(_) => println!("chorus-crawl: reconcile declared domains: DRIFT — {} of {n} test files carry no @domain header, {} name a domain the store does not list", missing.len(), unknown.len()),
        }
        // #4334 / #5175 — name the drifting files, not only count them. "1 of
        // 2201 carry no @domain header" never says WHICH file; a count with no
        // name is the gap that walls the fixer. Mirror the no_runner naming above.
        for line in undeclared_domain_report(&missing, &unknown, valid.is_some()) {
            println!("chorus-crawl: reconcile declared domains: {line}");
        }
        if valid.is_some() {
            missing.extend(unknown);
        }
        fold_rows.push(chorus_crawl::ValidateRow {
            domain: "tests".to_string(),
            class: "Test (declared domain)".to_string(),
            tree: n,
            graph: n - missing.len(),
            missing,
            stale: Vec::new(),
            excluded: no_runner,
            measured: valid.is_some(),
        });
    }
    // #4091 AC4 — the Grafana framework: Alert rows against Grafana's rules
    {
        let bin = chorus_crawl::convergence_land_bin(std::env::var("CONVERGENCE_LAND").ok(), &std::env::var("HOME").unwrap_or_default(), |p| std::path::Path::new(p).is_file());
        // #4925 — validate went silent for 280+ s after the declared-domain line as
        // jeffbridwell (26 s as a role, where this step refuses at once for want of a
        // Grafana credential). Each slow step names itself and its seconds, so a stall
        // reads as the step that stalled, never as silence.
        let t0 = std::time::Instant::now();
        println!("chorus-crawl: reconcile grafana rules: start ({bin} sync)");
        let out = Command::new(&bin).arg("sync").output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_else(|e| format!("unmeasured cannot run {bin}: {e}"));
        println!("chorus-crawl: reconcile grafana rules: {} s", t0.elapsed().as_secs());
        let row = chorus_crawl::grafana_rule_row(&out);
        if !row.measured {
            println!("chorus-crawl: reconcile grafana rules: UNMEASURED — {}", out.lines().next().unwrap_or("no output").trim_start_matches("unmeasured "));
        }
        fold_rows.push(row);
    }
    // #4214 — the folds, both directions. The classes shipped without this, so
    // for one afternoon nothing proved that every page on disk had a row or that
    // every row still had a file. Jeff caught it by asking the obvious question.
    {
        let t0 = std::time::Instant::now();
        println!("chorus-crawl: reconcile pages and endpoints: start");
        let read_file = |q: &str| std::fs::read_to_string(std::path::Path::new(root).join(q)).ok();
        let tracked = tracked_files(root).unwrap_or_default();
        let (want_pages, want_endpoints, _) = pages::desired_rows(
            &tracked,
            &read_file,
            std::path::Path::new(GATHERING_ROOT).is_dir(),
        );
        println!("chorus-crawl: reconcile pages and endpoints: tree read in {} s", t0.elapsed().as_secs());
        for (kind, key_field, want) in [
            (
                "pages",
                "route",
                want_pages.iter().map(|r| r.route.clone()).collect::<Vec<_>>(),
            ),
            (
                "endpoints",
                "routePath",
                want_endpoints
                    .iter()
                    .map(|r| format!("{} {}", r.http_method, r.route_path))
                    .collect::<Vec<_>>(),
            ),
        ] {
            let class = if kind == "pages" { "Page" } else { "Endpoint" };
            match rows_as_in_graph(api, token, class, key_field) {
                Err(e) => {
                    println!(
                        "chorus-crawl: reconcile {kind}: UNMEASURED — cannot read {class} rows ({e})"
                    );
                    fold_rows.push(chorus_crawl::ValidateRow {
                        domain: kind.to_string(),
                        class: class.to_string(),
                        tree: want.len(),
                        graph: 0,
                        missing: Vec::new(),
                        stale: Vec::new(),
                        excluded: Vec::new(),
                        measured: false,
                    });
                }
                Ok(rows) => {
                    let have: Vec<String> = rows.iter().map(|r| r.key.clone()).collect();
                    let missing: Vec<&String> = want.iter().filter(|k| !have.contains(k)).collect();
                    let orphan: Vec<&String> = have.iter().filter(|k| !want.contains(k)).collect();
                    fold_rows.push(chorus_crawl::ValidateRow {
                        domain: kind.to_string(),
                        class: class.to_string(),
                        tree: want.len(),
                        graph: have.len(),
                        missing: missing.iter().map(|s| s.to_string()).collect(),
                        stale: orphan.iter().map(|s| s.to_string()).collect(),
                        excluded: Vec::new(),
                        measured: true,
                    });
                    if missing.is_empty() && orphan.is_empty() {
                        println!(
                            "chorus-crawl: reconcile {kind}: clean — {} in the tree, {} in the graph, same set",
                            want.len(),
                            have.len()
                        );
                    } else {
                        println!(
                            "chorus-crawl: reconcile {kind}: DRIFT — {} in the tree without a row, {} rows without a source",
                            missing.len(),
                            orphan.len()
                        );
                        for k in missing.iter().take(10) {
                            println!("chorus-crawl:   no row for {k}");
                        }
                        for k in orphan.iter().take(10) {
                            println!("chorus-crawl:   no source for {k}");
                        }
                    }
                }
            }
        }
    }

    // current: commits between the watermark and HEAD
    let lag = match watermark {
        Some(w) => sh(
            "git",
            &["rev-list", "--count", &format!("{w}..{head}")],
            root,
        )
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(0),
        None => 0,
    };
    // lossless: every land since the first pass in the nightly log is covered by a pass
    let crawl_log = std::env::var("CRAWL_LOG").unwrap_or_else(|_| {
        format!(
            "{}/Library/Logs/Chorus/crawl-nightly.log",
            std::env::var("HOME").unwrap_or_default()
        )
    });
    let log_text = std::fs::read_to_string(&crawl_log).unwrap_or_default();
    let wms = passes_watermarks(&log_text);
    let (lands, uncovered) = match wms.first() {
        Some(first) => {
            let raw = sh(
                "git",
                &[
                    "log",
                    "--first-parent",
                    "--format=%H %h %s",
                    &format!("{first}..{head}"),
                ],
                root,
            )
            .unwrap_or_default();
            // (full, short) of each land: the subject starts with '#'
            let lands: Vec<(String, String)> = raw
                .lines()
                .filter_map(|l| {
                    let mut it = l.splitn(3, ' ');
                    match (it.next(), it.next(), it.next()) {
                        (Some(full), Some(short), Some(subj)) if subj.starts_with('#') => {
                            Some((full.to_string(), short.to_string()))
                        }
                        _ => None,
                    }
                })
                .collect();
            // #4925 round 5 — one rev-list over every watermark, not one merge-base per pair
            let reach = |wms: &[String]| -> std::collections::HashSet<String> {
                let mut args = vec!["rev-list", "--ignore-missing"];
                args.extend(wms.iter().map(String::as_str));
                match sh("git", &args, root) {
                    Ok(out) => out.lines().map(|l| l.trim().to_string()).collect(),
                    // (code review) never silent: every land then reads uncovered, and this says why
                    Err(e) => {
                        println!("chorus-crawl: lossless UNMEASURED — git rev-list over {} watermark(s) failed: {}", wms.len(), e.trim());
                        std::collections::HashSet::new()
                    }
                }
            };
            let unc = uncovered_lands(&lands, &wms, &reach);
            (lands.len(), unc)
        }
        None => (0, Vec::new()),
    };
    let skipped: Vec<String> = disk
        .iter()
        .filter(|f| !f.classified)
        .map(|f| f.path.clone())
        .collect();
    let (no_kind, top) = no_kind_summary(&skipped);
    let (no_case_missing, no_case_detail) = cases::no_case_summary(no_case_buckets);
    let line = ProjectLine {
        file_rows: graph.len(),
        tracked: disk.len(),
        no_kind,
        no_kind_top: top,
        case_rows: case_graph.len(),
        no_case: no_case_missing,
        no_case_detail: no_case_detail.clone(),
        log_rows: log_rows.len(),
        log_files: log_files.len(),
        lag_commits: lag,
        files_drift: drift.missing_from_graph.len()
            + drift.missing_from_tree.len()
            + drift.stale_sha.len(),
        cases_drift: case_drift.rows_without_file.len()
            + case_drift.files_without_rows.len()
            + case_drift.cases_without_rows.len()
            + case_drift.rows_without_case.len(),
        logs_drift: log_drift.files_without_rows.len() + log_drift.rows_without_files.len(),
        lands,
        uncovered,
        tag_placed: tags.placed,
        tag_conflicts: tags.conflicts,
        tag_unplaced: tags.unplaced,
    };
    println!("chorus-crawl: {}", line.render());

    // #4290 — the control record: one row per crawler-generated domain, both
    // directions, names on both sides, kept per run. The nightly lane reads
    // the VALIDATE| lines; the /crawler-validate page reads the kept JSON.
    let case_files_in_graph = {
        let mut v: Vec<&str> = case_graph.iter().map(|g| g.file.as_str()).collect();
        v.sort_unstable();
        v.dedup();
        v.len()
    };
    let mut rows = vec![
        chorus_crawl::ValidateRow {
            domain: "code".into(),
            class: "CodeFile".into(),
            tree: disk.iter().filter(|f| f.classified).count(),
            graph: graph.len(),
            missing: drift.missing_from_graph.clone(),
            stale: drift
                .missing_from_tree
                .iter()
                .cloned()
                .chain(drift.stale_sha.iter().map(|p| format!("{p} (stale sha)")))
                .collect(),
            excluded: Vec::new(),
            measured: true,
        },
        chorus_crawl::ValidateRow {
            domain: "tests".into(),
            class: "Test (files)".into(),
            tree: test_files.len(),
            graph: case_files_in_graph,
            // a test file in git with no row is a gap whether the crawler
            // could not extract its cases or simply never wrote them — the
            // bucket says which (#4199). The one exception is a file that
            // holds no test at all (bucket no-tests): listed, not counted.
            missing: case_drift
                .files_without_rows
                .iter()
                .cloned()
                .chain(
                    no_case
                        .iter()
                        .zip(no_case_buckets.iter())
                        .filter(|(_, b)| **b != "no-tests")
                        .map(|(f, b)| format!("{f} (no case extracted: {b})")),
                )
                .collect(),
            excluded: no_case
                .iter()
                .zip(no_case_buckets.iter())
                .filter(|(_, b)| **b == "no-tests")
                .map(|(f, _)| format!("{f} (contains no test)"))
                .collect(),
            stale: case_drift.rows_without_file.clone(),
            measured: true,
        },
        chorus_crawl::ValidateRow {
            domain: "tests".into(),
            class: "Test (cases)".into(),
            tree: desired.len(),
            graph: case_graph.len(),
            missing: case_drift.cases_without_rows.clone(),
            stale: case_drift.rows_without_case.clone(),
            excluded: Vec::new(),
            measured: true,
        },
        chorus_crawl::ValidateRow {
            domain: "logs".into(),
            class: "LogSource".into(),
            tree: log_files.len(),
            graph: log_rows.len(),
            missing: log_drift.files_without_rows.clone(),
            stale: log_drift.rows_without_files.clone(),
            excluded: Vec::new(),
            measured: logs_measured,
        },
    ];
    rows.extend(fold_rows);
    let rec = chorus_crawl::ValidateRecord {
        ts: sh("date", &["-u", "+%Y-%m-%dT%H:%M:%SZ"], root).unwrap_or_default().trim().to_string(),
        head: head.to_string(),
        head_time: sh("git", &["show", "-s", "--format=%cI", head], root).unwrap_or_default().trim().to_string(),
        watermark: watermark.unwrap_or("").to_string(),
        crawled_at: std::fs::metadata(&crawl_log)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| {
                sh("date", &["-u", "-r", &d.as_secs().to_string(), "+%Y-%m-%dT%H:%M:%SZ"], root).ok()
            })
            .map(|s| s.trim().to_string())
            .unwrap_or_default(),
        rows,
    };
    for l in rec.lines() {
        println!("{l}");
    }
    let dir = chorus_crawl::validate_dir();
    match chorus_crawl::write_validate_record(&dir, &rec) {
        Ok(kept) => println!(
            "chorus-crawl: validate {} — {} gap(s) across {} row(s) → {kept}",
            if rec.is_clean() { "clean" } else { "DRIFT" },
            rec.gaps(),
            rec.rows.len()
        ),
        Err(e) => println!("chorus-crawl: validate record NOT kept ({e}) — the page will not see this run"),
    }
    drift.is_clean() && case_drift.is_clean() && log_drift.is_clean() && line.is_clean() && rec.is_clean()
}

fn scope_was_full_walk(scope: &Scope) -> bool {
    matches!(scope, Scope::Full { .. })
}

/// A flat field map as a JSON object body.
/// #4222 — the hasDomain fields a row carries: EVERY domain the rules found.
///
/// Pure, so the choice between "one answer" and "all of them" is testable. The
/// write site used `.domain()`, which returns None the moment two rules
/// disagree — 217 files that genuinely serve several domains were stored with
/// no domain at all rather than with all of theirs.
fn domain_fields(placement: &chorus_crawl::domain::Placement) -> Vec<(String, String)> {
    placement
        .domains()
        .into_iter()
        .map(|d| ("hasDomain".to_string(), d))
        .collect()
}

/// #4222 — a key repeated in `fields` is written as a JSON array, so a row can
/// carry every domain the rules found. Jeff: "its 1.n - period". The CodeFile
/// shape has minCount 1 and no maxCount, so 1..n was always legal in the store;
/// only this writer flattened it to one and dropped the rest.
fn fields_json(fields: &[(String, String)]) -> String {
    let mut order: Vec<&str> = Vec::new();
    for (k, _) in fields {
        if !order.contains(&k.as_str()) {
            order.push(k.as_str());
        }
    }
    let body: Vec<String> = order
        .iter()
        .map(|k| {
            let vals: Vec<&String> = fields
                .iter()
                .filter(|(fk, _)| fk == k)
                .map(|(_, v)| v)
                .collect();
            if vals.len() == 1 {
                format!("\"{}\":\"{}\"", json_escape(k), json_escape(vals[0]))
            } else {
                let items: Vec<String> = vals
                    .iter()
                    .map(|v| format!("\"{}\"", json_escape(v)))
                    .collect();
                format!("\"{}\":[{}]", json_escape(k), items.join(","))
            }
        })
        .collect();
    format!("{{{}}}", body.join(","))
}

#[cfg(test)]
mod failure_classes_4201 {
    use super::failure_classes;

    /// NEGATIVE PROOF: thousands of failures printed as five lines cannot tell
    /// one refused class from another. Same five names, two different causes.
    #[test]
    fn the_classes_separate_two_causes_the_sample_would_not() {
        let failed: Vec<String> = (0..3)
            .map(|i| format!("delete case a{i}.ts :: n: DELETE /tests/tests/x{i} -> HTTP 403 "))
            .chain((0..2).map(|i| {
                format!("post case b{i}.ts :: n: POST /tests/results -> HTTP 422 ")
            }))
            .collect();
        let classes = failure_classes(&failed);
        assert_eq!(
            classes,
            vec![
                ("DELETE /tests/tests -> HTTP 403".to_string(), 3),
                ("POST /tests/results -> HTTP 422".to_string(), 2),
            ]
        );
    }

    /// CONTROL: a line with no route still counts, and says so, rather than
    /// vanishing from the total.
    /// NEGATIVE PROOF: a case NAME containing the word DELETE. The first run
    /// that used these classes invented five one-off entries from lines like
    /// "a DELETE fires the guard" — the verb was real, the next word was not a
    /// route.
    #[test]
    fn a_verb_inside_a_case_name_is_not_a_route() {
        let failed = vec![
            "delete case a.ts :: a DELETE fires the guard: DELETE /tests/tests/x -> HTTP 403 "
                .to_string(),
        ];
        assert_eq!(
            failure_classes(&failed),
            vec![("DELETE /tests/tests -> HTTP 403".to_string(), 1)]
        );
    }

    /// #4352 NEGATIVE PROOF: a case TITLE that holds a verb and a route. The
    /// 09-26 nightly reported "x19 POST /api/nudge" and "x17 POST
    /// /api/doc-catalog" — case titles; every one of them was a result DELETE.
    #[test]
    fn a_route_inside_a_case_title_is_not_the_call_that_failed() {
        let failed = vec![
            "delete result r1 of t.ts :: POST /api/nudge persists the message: DELETE /tests/results/r1 -> HTTP 403 "
                .to_string(),
        ];
        assert_eq!(
            failure_classes(&failed),
            vec![("DELETE /tests/results -> HTTP 403".to_string(), 1)]
        );
    }

    #[test]
    fn a_line_with_no_route_is_still_counted() {
        let failed = vec!["could not serialise row".to_string()];
        assert_eq!(
            failure_classes(&failed),
            vec![("(no route in line) -> HTTP ?".to_string(), 1)]
        );
    }
}

/// #4222 — 1..n domains, end to end through the writer.
///
/// Jeff, after the fourth time: "its 1.n - period". The store always allowed it
/// (CodeFile's hasDomain is minCount 1, no maxCount) and a live PUT with four
/// domains returned 200. These pin the two places that flattened it.
#[cfg(test)]
mod multi_domain_4222 {
    use super::fields_json;
    use chorus_crawl::merge_row;

    fn f(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// NEGATIVE PROOF: with the old one-value-per-key writer this body was
    /// `{"hasDomain":"tests"}` — three of the four domains silently dropped.
    #[test]
    fn a_repeated_key_is_written_as_an_array() {
        let body = fields_json(&f(&[
            ("filePath", "a.rs"),
            ("hasDomain", "code"),
            ("hasDomain", "logs"),
            ("hasDomain", "tests"),
        ]));
        assert_eq!(body, r#"{"filePath":"a.rs","hasDomain":["code","logs","tests"]}"#);
    }

    /// One value still writes a plain string — the 6,000 single-domain rows
    /// must not change shape.
    #[test]
    fn one_value_stays_a_string() {
        let body = fields_json(&f(&[("hasDomain", "code")]));
        assert_eq!(body, r#"{"hasDomain":"code"}"#);
    }

    /// NEGATIVE PROOF: the old merge kept the first slot and overwrote it, so a
    /// row that used to be `logs` and is now `code`+`tests` came out as one
    /// value. All the caller's values replace all the stored ones.
    #[test]
    fn a_multi_valued_key_replaces_every_stored_value() {
        let out = merge_row(
            &f(&[("filePath", "a.rs"), ("hasDomain", "logs")]),
            &f(&[("hasDomain", "code"), ("hasDomain", "tests")]),
        );
        let domains: Vec<&str> = out
            .iter()
            .filter(|(k, _)| k == "hasDomain")
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(domains, vec!["code", "tests"]);
        assert!(out.iter().any(|(k, v)| k == "filePath" && v == "a.rs"));
    }

    /// A single supplied value still overwrites in place, one slot.
    #[test]
    fn a_single_valued_key_still_overwrites_in_place() {
        let out = merge_row(
            &f(&[("hasDomain", "logs")]),
            &f(&[("hasDomain", "code")]),
        );
        assert_eq!(out, f(&[("hasDomain", "code")]));
    }

    /// NEGATIVE PROOF: with `.domain()` at the write site a conflicted file
    /// contributed NO hasDomain field at all. This is the 217-file case.
    #[test]
    fn a_conflicted_file_contributes_every_domain_it_serves() {
        use chorus_crawl::domain::{Placement, Rule, Signal};
        let sig = |d: &str| Signal {
            rule: Rule::Route,
            domain: d.to_string(),
            evidence: format!("route {d}"),
        };
        let p = Placement::Conflict {
            signals: vec![sig("tests"), sig("code"), sig("logs")],
        };
        assert_eq!(
            super::domain_fields(&p),
            f(&[
                ("hasDomain", "code"),
                ("hasDomain", "logs"),
                ("hasDomain", "tests"),
            ])
        );
    }

    /// An agreed placement is still exactly one field.
    #[test]
    fn an_agreed_file_contributes_one_domain() {
        use chorus_crawl::domain::Placement;
        let p = Placement::Tagged {
            domain: "code".to_string(),
            signals: vec![],
        };
        assert_eq!(super::domain_fields(&p), f(&[("hasDomain", "code")]));
    }
}

#[cfg(test)]
mod row_body_tests {
    use super::*;

    #[test]
    fn a_page_or_endpoint_with_no_domain_carries_no_domain_field_never_an_empty_one() {
        let p = pages::PageRow { path: "platform/api/public/athena/schedule.html".into(), route: "/athena/schedule.html".into(), page_type: "athena".into() };
        let f = page_fields(&p, None, "chorus");
        assert!(!f.iter().any(|(k, _)| k == "hasDomain"));
        assert!(f.iter().any(|(k, v)| k == "route" && v == "/athena/schedule.html"));
        assert!(page_fields(&p, Some("schedule"), "chorus").contains(&("hasDomain".to_string(), "schedule".to_string())));
        let e = pages::EndpointRow { path: "src/routes.ts".into(), route_path: "/v1/schedule/scheduledjobs".into(), http_method: "GET".into() };
        let f = endpoint_fields(&e, None, "chorus");
        assert!(!f.iter().any(|(k, _)| k == "hasDomain"));
        assert!(f.iter().any(|(k, v)| k == "httpMethod" && v == "GET"));
        assert_ne!(f[0].1, endpoint_fields(&pages::EndpointRow { http_method: "POST".into(), ..e.clone() }, None, "chorus")[0].1, "method and path together name the row");
    }

    #[test]
    fn a_body_with_a_repeated_field_writes_a_list_and_escapes_what_json_needs() {
        let f = vec![("name".to_string(), "a\"b".to_string()), ("scheduleSpec".to_string(), "Mon 09:30".to_string()), ("scheduleSpec".to_string(), "Thu\t09:30".to_string())];
        assert_eq!(fields_json(&f), r#"{"name":"a\"b","scheduleSpec":["Mon 09:30","Thu\t09:30"]}"#);
        assert_eq!(json_escape("\u{1}"), "\\u0001");
    }
}
