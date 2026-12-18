// @domain: builds — placed by chorus-crawl's domain rules (#4538)
//! werk-merge — `/werk/merge` v2 logic (atomic PR open+merge verb, #3175).
//!
//! Self-contained: std only + a direct libc `flock` extern; calls `git` and `gh`
//! as subprocesses. No dependency on any other chorus code. The v2 verb-binary
//! blueprint is werk-pull (#3045).
//!
//! ATOMIC VERB — merge ONLY. Lands an already-pushed card branch `<role>/<card>`
//! to `main` and content-verifies the merge actually happened. It RETIRES two
//! inline `gh pr merge <branch>` call sites that resolved a PR by branch NAME:
//!   - werk-accept's finalize block (accept becomes finalize-only)
//!   - werk-mcp.sh step 5's interim `gh pr merge`
//!
//! Both were `merged≠live` generators (2026-06-03, Wren + Kade): a stale, already-merged PR with the same branch name matched, gh reported "already merged", and ZERO new commits landed — caught only by content-verify.
//!
//! THE FIX (#3175):
//!   - Resolve the OPEN PR for the current HEAD oid, not the branch name.
//!   - Create the PR if none open for this oid (covers never-PR'd + stale-merged).
//!   - ONE merge mechanism: squash (the 2026-06-02 Kade+Silas decision — binary = f(source TREE), so squash vs --merge is irrelevant to the artifact).
//!   - POST-MERGE CONTENT-VERIFY: the PR is MERGED and its merge commit is on origin/main. Never assumed — verified, or the verb refuses.
//!   - Typed R<T> refusals: no-werk / branch-mismatch / auth-fail (#4771) / no-open-pr / pr-create-fail / merge-conflict / not-mergeable / merge-fail.
//!   - All-or-nothing under one flock; JSONL witness per step (never affects the op); idempotent (this exact oid already merged onto main -> no-op success).

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// #3513 — the ONE shared failure classifier (failure_class / fail_extra), lifted
// out of this crate's private #3495 copy so every verb classifies identically.
include!("../../shared/failure_class.rs");
include!("../../shared/deploy_credential.rs"); // #4771 AC4
include!("../../shared/build_bundle.rs"); // #5060 AC3 head_bundle, moved_under
include!("../../shared/crate_dirs.rs"); // #5060 AC3 crate_rel_dir
include!("../../shared/crate_bins.rs"); // #5060 AC3 build_inputs
include!("../../shared/pkg_json.rs"); // #5060 AC3 ts_build_inputs
include!("../../shared/target_werk.rs"); // #4522 a target repo's werk
include!("../../shared/patch_id.rs"); // #5129 S3 the patch every review verdict must be at

extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}
const LOCK_EX_NB: i32 = 0x02 | 0x04; // LOCK_EX | LOCK_NB
const LOCK_UN: i32 = 0x08;

pub type R<T> = Result<T, String>;

// ─────────────────────────── pure helpers (unit-tested) ───────────────────────────

pub fn branch_name(role: &str, card: u64) -> String {
    format!("{}/{}", role, card)
}

pub fn trace_id() -> String {
    let ns = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:x}-{:x}", ns, std::process::id())
}

pub fn jsonl_line(ts: u128, event: &str, role: &str, card: u64, trace: &str, extra: &str) -> String {
    format!(
        "{{\"ts\":{},\"event\":\"{}\",\"role\":\"{}\",\"card_id\":{},\"trace_id\":\"{}\"{}}}\n",
        ts, event, role, card, trace, extra
    )
}

/// Find a `"key":"value"` string field within a flat JSON object slice. Tolerant of
/// whitespace around the colon. Zero-dep — gh's `--json` output for our narrow
/// queries (number, headRefOid, state, oid) is flat and well-formed.
fn json_str_field(s: &str, key: &str) -> Option<String> {
    let pat = format!("\"{}\"", key);
    let i = s.find(&pat)? + pat.len();
    let rest = &s[i..];
    let colon = rest.find(':')?;
    let after = rest[colon + 1..].trim_start();
    let after = after.strip_prefix('"')?;
    let end = after.find('"')?;
    Some(after[..end].to_string())
}

/// Find a `"key":<int>` numeric field within a flat JSON object slice.
fn json_int_field(s: &str, key: &str) -> Option<u64> {
    let pat = format!("\"{}\"", key);
    let i = s.find(&pat)? + pat.len();
    let rest = &s[i..];
    let colon = rest.find(':')?;
    let digits: String = rest[colon + 1..].trim_start().chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

/// Split a flat JSON array `[{...},{...}]` into its top-level object slices.
fn split_objects(json: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for ch in json.chars() {
        match ch {
            '{' => {
                depth += 1;
                cur.push(ch);
            }
            '}' => {
                depth -= 1;
                cur.push(ch);
                if depth == 0 {
                    out.push(std::mem::take(&mut cur));
                }
            }
            _ if depth > 0 => cur.push(ch),
            _ => {}
        }
    }
    out
}

/// KEYSTONE (#3175): given `gh pr list --json number,headRefOid` output, return the
/// PR number whose headRefOid == the current HEAD sha. Resolve by OID, never by
/// branch name — the whole point of the card. None if no object matches.
pub fn pr_number_for_sha(json: &str, head_sha: &str) -> Option<u64> {
    for obj in split_objects(json) {
        if json_str_field(&obj, "headRefOid").as_deref() == Some(head_sha) {
            return json_int_field(&obj, "number");
        }
    }
    None
}

/// Does this `gh pr merge` failure mean the PR is ALREADY IN, rather than that
/// nothing landed?
///
/// #3932 — on #3928's land the PR was MERGED and its commit was on origin/main,
/// yet the step reported failure and skipped sync/deploy/accept. `gh pr merge`
/// errors on an already-merged PR, and every error was read as "nothing landed".
///
/// This only ROUTES: a true answer sends the run to the post-merge content
/// verify it would have reached anyway, which still requires state == MERGED and
/// the merge commit present on origin/main. Nothing is taken on trust here.
pub fn already_landed(stderr: &str) -> bool {
    let s = stderr.to_lowercase();
    // "not open" / "is closed" reach the verify, which refuses a PR that closed
    // without merging — so a closed-unmerged PR still fails, and fails loudly.
    s.contains("already merged") || s.contains("not open") || s.contains("is closed")
}

/// Map a failed `gh pr merge` stderr to a typed refusal reason.
pub fn classify_merge_error(stderr: &str) -> &'static str {
    let s = stderr.to_lowercase();
    if s.starts_with("auth-fail") || is_auth_error(&s) {
        "auth-fail"
    } else if s.contains("conflict") {
        "merge-conflict"
    } else if s.contains("not mergeable") || s.contains("not in mergeable") || s.contains("mergeable state") {
        "not-mergeable"
    } else {
        "merge-fail"
    }
}

// #3513 — failure_class + refused_extra (renamed fail_extra) were lifted to the
// shared classifier at services/shared/failure_class.rs (include!d above). One
// classifier, all verbs. merge.refused now calls the shared `fail_extra`.

// #3499 — REMOVED: round_check / RoundCheck / demoed_patch_ids / round_landable /
// patch_id. These all served the demo-facts land gate (#3365/#3459/#3461 round +
// patch-id reconciliation, and the later announce_ready_full facts check). The
// gate is gone — werk-merge no longer audits the demo step (orchestrator owns
// ordering, #3499) — so the scaffolding that fed it is gone with it. #3495's
// failure_class / refused_extra stay: they label REAL refusals (no-werk,
// pr-create-fail, merge-fail, …) with the DORA discriminator, independent of the
// retired demo gate.

// ─────────────────────────── side-effecting helpers ───────────────────────────

fn jsonl(home: &Path, role: &str, card: u64, trace: &str, event: &str, extra: &str) {
    let p = home.join("ops/logs/werk-merge.jsonl");
    if let Some(d) = p.parent() {
        let _ = fs::create_dir_all(d);
    }
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let line = jsonl_line(ts, event, role, card, trace, extra);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&p) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// #4771 AC4 — `gh` / `git` never use a keyring and carry the land's deploy
/// credential once armed (services/shared/deploy_credential.rs).
fn tool(cmd: &str) -> Command {
    let mut c = Command::new(cmd);
    with_deploy_credential(&mut c, cmd);
    c
}

/// Run a CLI in a working dir; non-zero exit is a typed error carrying stderr.
/// #4771 — an auth failure from gh/git names the credential file (path only).
fn run_in(dir: &str, cmd: &str, args: &[&str]) -> R<String> {
    let out = tool(cmd)
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|e| format!("{} failed to start: {}", cmd, e))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if (cmd == "gh" || cmd == "git") && is_auth_error(&err) {
            return Err(auth_fail_message(&err));
        }
        return Err(err);
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// #3926 — run a command and keep the EXIT CODE and stdout. `run_in` throws the
/// code away, but `git merge-tree` says "clean" vs "conflicted" in exactly that
/// code, so the verification needs it.
fn run_capture(dir: &str, cmd: &str, args: &[&str]) -> (i32, String) {
    match tool(cmd).args(args).current_dir(dir).output() {
        Ok(out) => (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        ),
        Err(_) => (-1, String::new()),
    }
}

/// #3926 — ask GIT what the trees actually do, independent of GitHub's cache.
pub fn verify_merge_against_trees(werk: &str, base: &str, head: &str) -> TreeVerdict {
    let (rc, out) = run_capture(
        werk,
        "git",
        &["merge-tree", "--write-tree", "--name-only", base, head],
    );
    parse_merge_tree(rc, &out)
}

pub struct FlockGuard(std::fs::File);
impl Drop for FlockGuard {
    fn drop(&mut self) {
        unsafe { flock(self.0.as_raw_fd(), LOCK_UN) };
    }
}

pub fn lock(home: &Path, timeout: Duration) -> R<FlockGuard> {
    let p = home.join(".git/chorus-merge.lock");
    let f = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false) // a lock file is opened only for flock — never truncate it.
        .open(&p)
        .map_err(|e| format!("cannot open lock {}: {}", p.display(), e))?;
    let start = Instant::now();
    loop {
        if unsafe { flock(f.as_raw_fd(), LOCK_EX_NB) } == 0 {
            return Ok(FlockGuard(f));
        }
        if start.elapsed() >= timeout {
            return Err("another merge holds the repo lock (timed out after 30s)".to_string());
        }
        sleep(Duration::from_millis(100));
    }
}

fn path(p: &Path) -> R<&str> {
    p.to_str().ok_or_else(|| format!("non-utf8 path: {}", p.display()))
}

/// True iff `oid` is present on origin/main (i.e., the merge commit landed).
fn oid_on_main(werk_s: &str, oid: &str) -> bool {
    // `git merge-base --is-ancestor <oid> origin/main` exits 0 iff oid is reachable.
    tool("git")
        .args(["merge-base", "--is-ancestor", oid, "origin/main"])
        .current_dir(werk_s)
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Resolve the OPEN PR for `head_sha`, or None. (gh pr list filtered to open + branch;
/// we re-filter by oid in Rust so the by-oid contract is ours, not jq's.)
fn open_pr_for_sha(werk_s: &str, branch: &str, head_sha: &str) -> R<Option<u64>> {
    let json = run_in(
        werk_s,
        "gh",
        &["pr", "list", "--state", "open", "--head", branch, "--json", "number,headRefOid"],
    )?;
    Ok(pr_number_for_sha(&json, head_sha))
}

/// #3336 — content-verify idempotency decision. `git diff --quiet origin/main HEAD`
/// exits 0 (-> diff_quiet_ok=true) iff the two trees are IDENTICAL, i.e. HEAD's content
/// is already on origin/main. This is the squash/branch-deletion-robust "did this land?"
/// signal the by-oid PR match can't give. Pure so the exit-code→meaning mapping is pinned
/// by test (a future refactor that inverts the sense fails loudly).
pub fn head_content_merged(diff_quiet_ok: bool) -> bool {
    diff_quiet_ok
}

/// Resolve a MERGED PR for `head_sha` (idempotency: this exact work already landed).
fn merged_pr_for_sha(werk_s: &str, branch: &str, head_sha: &str) -> Option<u64> {
    run_in(
        werk_s,
        "gh",
        &["pr", "list", "--state", "merged", "--head", branch, "--json", "number,headRefOid"],
    )
    .ok()
    .and_then(|json| pr_number_for_sha(&json, head_sha))
}

// ─────────────────────────── the verb ───────────────────────────

/// Entry: parse the contract args (`werk-merge <card> <role>`, role falls back to
/// #3297 — parse contract args + recognize `--atomic` ANYWHERE (push-pattern seam;
/// #3296/#3306 lesson: cover the CLI argv parse, not just the lib fn).
pub fn parse_merge_args(args: &[String], deploy_role: Option<String>) -> R<(u64, String, bool)> {
    let atomic = args.iter().any(|a| a == "--atomic");
    let pos: Vec<&String> = args.iter().filter(|a| a.as_str() != "--atomic").collect();
    let card_arg = pos
        .first()
        .ok_or_else(|| "usage: werk-merge <card> <role> [--atomic]".to_string())?;
    let card: u64 = card_arg
        .parse()
        .map_err(|_| format!("card id is not a number: {}", card_arg))?;
    let role = pos
        .get(1)
        .map(|s| s.to_string())
        .or(deploy_role)
        .ok_or_else(|| "usage: werk-merge <card> <role> [--atomic] (or set DEPLOY_ROLE)".to_string())?;
    Ok((card, role, atomic))
}

/// #3297 — the ADR-037 approval gate (merge mutates main; one gate, two doors). FLOW:
/// the demo→GO is the approval (the land supplies the accepter via $ACCEPTER) — record,
/// don't gate. `--atomic` (standalone, no land-GO): the verb DEMANDS an accepter or
/// refuses — the door `--atomic` must never become a quiet unauthorized ship. Returns
/// who authorized (for the {who, what, when} spine event).
pub fn require_approval(atomic: bool, accepter: Option<String>) -> R<String> {
    match accepter {
        Some(a) if !a.trim().is_empty() => Ok(a),
        _ if atomic => Err(
            "no-approval: merge --atomic mutates main — set ACCEPTER=<who> to authorize this standalone merge"
                .to_string(),
        ),
        _ => Ok("flow".to_string()), // flow: the demo→GO was the approval, recorded at the land
    }
}

/// chorus-log args contract (mirrors werk-commit): `event role card=N trace=T k=v...`.
pub fn spine_args(event: &str, role: &str, card: u64, trace: &str, extras: &[(&str, &str)]) -> Vec<String> {
    let mut v = vec![
        event.to_string(),
        role.to_string(),
        format!("card={}", card),
        format!("trace={}", trace),
    ];
    for (k, val) in extras {
        v.push(format!("{}={}", k, val));
    }
    v
}

/// Best-effort spine emit (#3297 — the approval event must reach the ONE spine, not just
/// the jsonl witness, so {who, what, when} is queryable; ADR-037 "kills invisible").
fn emit_spine(home: &Path, event: &str, role: &str, card: u64, trace: &str, extras: &[(&str, &str)]) {
    let log = home.join("platform/scripts/chorus-log");
    let _ = Command::new(&log)
        .args(spine_args(event, role, card, trace, extras))
        .output();
}

/// #3517 slice 1 (ADR-049) — the cicd→build/deploy TRIGGER, emitted INLINE from werk-merge
/// (FORK 1: inline, not a watcher — a watcher is a second runner that drifts, #3531).
/// Fired at EVERY success return — including the idempotent no-ops — so a transport-dropped
/// land SELF-HEALS on re-run (deploy is idempotent on its half: no-op when running==built).
/// `landed_commit` is the origin/main sha werk-merge already resolved ("from main, not the
/// slot" — already true; we EMIT it, never recompute). `changedUnits` is the dependency-
/// driven deploy set that retires the hardcoded allowlist.
fn emit_landed_trigger(home: &Path, role: &str, card: u64, trace: &str, werk_s: &str, landed_commit: &str) {
    let units = changed_units(werk_s, landed_commit);
    jsonl(home, role, card, trace, "merge.landed",
        &format!(",\"landedCommit\":\"{}\",\"changedUnits\":\"{}\"", landed_commit, units));
    emit_spine(home, "merge.landed", role, card, trace,
        &[("landedCommit", landed_commit), ("changedUnits", &units)]);
}

/// The git-diff (impure) half: `git diff --name-only landed~1..landed` → `units_from_files`.
/// A root/orphan commit yields a git error → `unwrap_or_default` → empty units (safe).
fn changed_units(werk_s: &str, landed_commit: &str) -> String {
    let files = run_in(werk_s, "git",
        &["diff", "--name-only", &format!("{}~1", landed_commit), landed_commit])
        .unwrap_or_default();
    units_from_files(&files)
}

/// #3517 — PURE: changed file list → the dependency-driven deploy set (`crate:<c>` / `pkg:<p>`),
/// deduped. REUSES werk.yml's affected-unit prefixes (cargo: platform/services/<crate>; the
/// fixed TS pkg set) — ONE mapping, no competing impl. Unit-tested (units.rs).
pub fn units_from_files(files: &str) -> String {
    let mut units: Vec<String> = Vec::new();
    let push = |u: String, units: &mut Vec<String>| { if !units.contains(&u) { units.push(u); } };
    for line in files.lines() {
        if let Some(rest) = line.strip_prefix("platform/services/") {
            if let Some(c) = rest.split('/').next().filter(|s| !s.is_empty()) {
                push(format!("crate:{}", c), &mut units);
            }
        }
        for pkg in ["platform/api", "platform/chorus-sdk", "platform/pulse", "platform/workflow-engine"] {
            if line.starts_with(&format!("{}/", pkg)) {
                push(format!("pkg:{}", pkg), &mut units);
            }
        }
    }
    units.join(",")
}

/// Entry: parse the contract args (`werk-merge <card> <role> [--atomic]`, role falls
/// back to $DEPLOY_ROLE) + env, then run the verb. The accepter (who authorized) comes
/// from $ACCEPTER — the land sets it; `--atomic` operators set it explicitly.
/// #5060 AC3 — may this werk's commit land? Its bundle must exist and check, and main
/// must not have changed any shipped unit's build inputs since the werk forked.
/// Err((reason, detail)): `no-bundle` or `main-moved`. A TS unit's input is its package dir.
pub fn land_bundle_gate(werk_s: &str) -> Result<(), (&'static str, String)> {
    let (_, entries) = head_bundle(werk_s).map_err(|e| ("no-bundle", e))?;
    let git = |args: &[&str]| run_in(werk_s, "git", args).map(|s| s.trim().to_string());
    let fork = git(&["merge-base", "origin/main", "HEAD"]).map_err(|e| ("main-moved", format!("no fork point with origin/main: {}", e)))?;
    let changed: Vec<String> = git(&["diff", "--name-only", &format!("{}..origin/main", fork)])
        .map_err(|e| ("main-moved", format!("cannot diff main since the fork: {}", e)))?
        .lines().map(String::from).filter(|l| !l.is_empty()).collect();
    let mut moved = Vec::new();
    // #4522 — a kind this gate cannot judge is red, never skipped (Kade 10:30: a reader
    // that filters rust/ts silently passes anything else)
    if let Some(e) = entries.iter().find(|e| !matches!(e.kind.as_str(), "rust" | "ts" | "product" | "generator")) {
        return Err(("main-moved", format!("bundle unit {} has kind {}, which the land cannot check", e.name, e.kind)));
    }
    // #4522 — a target repo's product is generated from the WHOLE repo's model: any change
    // main took since the fork moved it; and the generator that built it must still be the
    // one this land would use (Kade 10:09/10:13)
    if entries.iter().any(|e| e.kind == "product") {
        if !changed.is_empty() {
            moved.push(format!("product ({})", changed.join(", ")));
        }
        if let Some(why) = generator_moved(&entries, werk_s) {
            moved.push(why);
        }
    }
    let mut seen: Vec<&str> = Vec::new();
    for e in entries.iter().filter(|e| e.kind == "rust") {
        if seen.contains(&e.name.as_str()) { continue; }
        seen.push(&e.name);
        let rel = crate_rel_dir(Path::new(werk_s), &e.name);
        let toml = fs::read_to_string(Path::new(werk_s).join(&rel).join("Cargo.toml")).unwrap_or_default();
        let hits = moved_under(&changed, &build_inputs(&rel, &toml));
        if !hits.is_empty() {
            moved.push(format!("{} ({})", e.name, hits.join(", ")));
        }
    }
    // TS units: the package whose package.json names it, found by structure
    let pkgs = git(&["ls-files", "*package.json"]).unwrap_or_default();
    for e in entries.iter().filter(|e| e.kind == "ts") {
        let found = pkgs.lines().find_map(|pj| {
            let text = fs::read_to_string(Path::new(werk_s).join(pj)).ok()?;
            (pkg_name(&text).as_deref() == Some(e.name.as_str()))
                .then(|| (pj.trim_end_matches("package.json").trim_end_matches('/').to_string(), text))
        });
        let Some((dir, text)) = found else {
            return Err(("main-moved", format!("bundle unit {} names no package in this werk", e.name)));
        };
        // its own dir and every file: dep (a shared TS lib such as chorus-sdk)
        let hits = moved_under(&changed, &ts_build_inputs(&dir, &text));
        if !hits.is_empty() {
            moved.push(format!("{} ({})", e.name, hits.join(", ")));
        }
    }
    if moved.is_empty() { Ok(()) } else {
        Err(("main-moved", format!("main changed what the bundle built since this werk forked: {}", moved.join("; "))))
    }
}

/// #4522 — Some(why) when the generator recorded in a product bundle is not the pinned one
/// this land resolves now (pinned_generator), or either cannot be read: an unreadable
/// record is a moved one, never a pass.
pub fn generator_moved(entries: &[BundleEntry], werk_s: &str) -> Option<String> {
    let Ok((dir, _)) = head_bundle(werk_s) else { return Some("generator: the bundle cannot be read".into()) };
    let Some(e) = entries.iter().find(|e| e.kind == "generator") else {
        return Some("generator: the product bundle records no generator".into());
    };
    let rec = fs::read_to_string(Path::new(&dir).join(&e.rel).join("generator.tsv")).unwrap_or_default();
    let recorded_sha = rec.trim().split('\t').nth(1).unwrap_or("").to_string();
    // Kade 10:45 — the one pinned generator the build used (shared/target_werk.rs)
    let (path, now) = match pinned_generator() {
        Ok(p) => p,
        Err(e) => return Some(format!("generator: {e}")),
    };
    if recorded_sha.len() != 64 {
        return Some(format!("generator: the bundle's record {:?} is not a sha256", recorded_sha));
    }
    (recorded_sha != now).then(|| format!("generator: built by {} but this land would use {} ({})", recorded_sha, now, path))
}

/// #4522 — after a target repo's card lands, its own canonical checkout (the worktree
/// its git common dir belongs to) is fast-forwarded to origin/main, as werk-sync does for
/// chorus: a checkout behind its main reads stale. Refuses (never forces) when it is
/// dirty or holds commits origin/main does not.
pub fn ff_target_checkout(werk_s: &str) -> R<String> {
    let common = git_common_dir(Path::new(werk_s)).ok_or_else(|| format!("cannot read the git common dir of {werk_s}"))?;
    let root = common.parent().ok_or_else(|| "the git common dir has no parent".to_string())?.to_string_lossy().into_owned();
    run_in(&root, "git", &["fetch", "-q", "origin", "main"])?;
    let count = |range: &str| run_in(&root, "git", &["rev-list", "--count", range]).ok().and_then(|s| s.trim().parse::<u64>().ok());
    let (behind, ahead) = (count("HEAD..origin/main"), count("origin/main..HEAD"));
    let (Some(behind), Some(ahead)) = (behind, ahead) else { return Err(format!("cannot count {root} against origin/main")) };
    // Kade 10:45 — the checkout must be ON main: a ff of another branch moves nothing anyone reads
    let on = run_in(&root, "git", &["rev-parse", "--abbrev-ref", "HEAD"])?.trim().to_string();
    if on != "main" {
        return Err(format!("{root} is on '{on}', not main; nothing forced"));
    }
    let dirty = !run_in(&root, "git", &["status", "--porcelain", "--untracked-files=no"])?.trim().is_empty();
    if ahead > 0 || dirty {
        return Err(format!("{root} cannot fast-forward to origin/main (ahead={ahead}, dirty={dirty}); nothing forced"));
    }
    if behind > 0 {
        run_in(&root, "git", &["merge", "--ff-only", "-q", "origin/main"])?;
    }
    Ok(root)
}

pub fn run_merge() -> R<String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let (card, role, atomic) = parse_merge_args(&args, env::var("DEPLOY_ROLE").ok())?;
    let home = PathBuf::from(env::var("CHORUS_HOME").map_err(|_| "CHORUS_HOME not set".to_string())?);
    let werk_base =
        PathBuf::from(env::var("CHORUS_WERK_BASE").map_err(|_| "CHORUS_WERK_BASE not set".to_string())?);
    let accepter = env::var("ACCEPTER").ok().filter(|s| !s.trim().is_empty());
    merge_inner(card, &role, &home, &werk_base, atomic, accepter)
}

/// The whole verb, all inputs explicit so it is testable against a real temp repo
/// (deps injected via PATH: real `git`, stateful shimmed `gh`). Returns the merged
/// origin/main sha.
/// Flow entry (atomic=false): the land's demo→GO is the approval; accepter from $ACCEPTER.
pub fn merge(card: u64, role: &str, home: &Path, werk_base: &Path) -> R<String> {
    let accepter = env::var("ACCEPTER").ok().filter(|s| !s.trim().is_empty());
    merge_inner(card, role, home, werk_base, false, accepter)
}

/// #3297 — `merge --atomic`: standalone PR squash-merge (the deadlock hand-recovery).
/// Requires an explicit accepter (ADR-037 approval gate — merge mutates main).
pub fn merge_atomic(card: u64, role: &str, home: &Path, werk_base: &Path, accepter: Option<String>) -> R<String> {
    merge_inner(card, role, home, werk_base, true, accepter)
}

/// The whole verb, all inputs explicit so it is testable against a real temp repo.
/// `atomic` selects the standalone door; `accepter` is who authorized (ADR-037).
/// #4710 — ask chorus-go (subprocess, like git and gh: this verb has no deps)
/// whether Jeff's passkey signed this card's go for this round. A missing
/// chorus-go refuses: a guard whose checker is gone must not pass.
/// #5129 S3 — and passes `patch`, the patch_id of the HEAD being merged: chorus-go requires every
/// stored review verdict to be at exactly that patch (Silas 16:03, "thread P to werk-merge").
pub fn go_check(card: u64, round: &str, patch: &str) -> R<String> {
    let bin = std::env::var("CHORUS_GO_BIN").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "chorus-go".to_string());
    let out = std::process::Command::new(&bin).args(["check", &card.to_string(), round, patch]).output()
        .map_err(|e| format!("go-unsigned: cannot run {} to check Jeff's signed go ({}) — refusing to merge (#4710)", bin, e))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)).trim().to_string();
    if out.status.success() { Ok(text) } else { Err(format!("go-unsigned: {}", text)) }
}

fn merge_inner(card: u64, role: &str, home: &Path, werk_base: &Path, atomic: bool, accepter: Option<String>) -> R<String> {
    let trace = trace_id();
    merge_steps(card, role, home, werk_base, atomic, accepter, &trace).map_err(|e| {
        // #4771 AC4 — an auth failure is its own spine event, for the alert;
        // the text names the credential file's path, never its contents.
        if e.starts_with("auth-fail") {
            jsonl(home, role, card, &trace, "merge.refused", &fail_extra("auth-fail"));
            let file = env::var(CRED_FILE_ENV).unwrap_or_default();
            emit_spine(home, "land.auth.failed", role, card, &trace, &[("file", &file)]);
        }
        e
    })
}

#[allow(clippy::too_many_arguments)]
fn merge_steps(card: u64, role: &str, home: &Path, werk_base: &Path, atomic: bool, accepter: Option<String>, trace: &str) -> R<String> {
    let trace = trace.to_string();
    // #3297 — approval gate up front (ADR-037): --atomic demands an accepter or refuses;
    // in the flow the demo→GO already authorized, so this returns "flow".
    let approver = require_approval(atomic, accepter)?;
    let branch = branch_name(role, card);
    let werk = werk_base.join(format!("{}-{}", role, card));
    let werk_s = path(&werk)?.to_string();

    jsonl(home, role, card, &trace, "merge.started", "");

    // Refuse if no werk (deterministic, no canonical fallback — the #3012/#3013 fix).
    if !werk.is_dir() {
        jsonl(home, role, card, &trace, "merge.refused", &fail_extra("no-werk"));
        return Err(format!("no werk for #{} at {} — pull/commit/push the card first", card, werk.display()));
    }
    // werk must be on the card's branch (carries the #2580 cross-role intent).
    let cur = run_in(&werk_s, "git", &["rev-parse", "--abbrev-ref", "HEAD"])?.trim().to_string();
    if cur != branch {
        jsonl(home, role, card, &trace, "merge.refused", &fail_extra("branch-mismatch"));
        return Err(format!("werk is on '{}', not '{}' — refusing to merge", cur, branch));
    }

    // #4522 (Kade 10:45) — a werk that is neither chorus nor a target repo with its manifest
    // is refused before anything lands: after the merge its checkout could not be synced.
    let kind = werk_kind(&werk, home);
    if let WerkKind::Refused(why) = &kind {
        jsonl(home, role, card, &trace, "merge.refused", &fail_extra("werk-kind"));
        return Err(format!("werk-kind: {why} — nothing landed"));
    }

    // #4771 AC4 — before any GitHub call: the deploy credential, or a loud refusal.
    let cred = arm_deploy_credential()?;
    jsonl(home, role, card, &trace, "merge.credential.armed", &format!(",\"file\":\"{}\"", cred.display()));

    let head_sha = run_in(&werk_s, "git", &["rev-parse", "HEAD"])?.trim().to_string();
    // Refresh remote view so PR resolution + content-verify see current origin/main.
    let _ = run_in(&werk_s, "git", &["fetch", "-q", "origin", "main"]);

    // Idempotent: this exact oid already merged onto main -> no-op success.
    if let Some(pr) = merged_pr_for_sha(&werk_s, &branch, &head_sha) {
        let main_sha = run_in(&werk_s, "git", &["rev-parse", "origin/main"]).unwrap_or_default().trim().to_string();
        jsonl(home, role, card, &trace, "merge.idempotent", &format!(",\"pr\":{},\"sha\":\"{}\"", pr, main_sha));
        emit_landed_trigger(home, role, card, &trace, &werk_s, &main_sha); // #3517 — self-heal: fire on idempotent no-op
        return Ok(main_sha);
    }

    // #4710 — a go nobody's phone signed does not land. Borg Queen completed
    // #4717's go step through dagu's API on 10-24 with `accepter=jeff` typed by
    // her; the step cannot tell who answered it. chorus-go re-verifies the go
    // Jeff's passkey signed for this card and this round (the werk HEAD). With
    // no passkey registered it says so and the land goes on as before.
    // #5129 S3 — the patch of what this land merges; the reviews must be of exactly this
    let patch = git_patch_id(&werk_s);
    let go = go_check(card, &head_sha, &patch)
        .map_err(|e| { jsonl(home, role, card, &trace, "merge.refused", &fail_extra("go-unsigned")); e })?;
    jsonl(home, role, card, &trace, "merge.go.checked", &format!(",\"go\":\"{}\"", go.replace('"', "'")));

    // #3336 — CONTENT-VERIFY idempotency (the dropped-land-resume fix). The by-oid check
    // above is brittle: a SQUASH merge orphans the branch tip's oid, and GitHub may delete
    // the branch on merge, so `gh pr list --head <branch>` + headRefOid match can miss a
    // land that genuinely happened. The robust signal is CONTENT: if HEAD's tree is already
    // identical to origin/main (`git diff --quiet` exits 0 = no diff), the work is on main —
    // no-op success regardless of PR/branch/oid state. This makes a transport-dropped land
    // resume cleanly (re-run finalizes) instead of a false no-open-pr stranding it in WIP.
    // `git diff --quiet A B` exits 0 (Ok) when the trees are identical, 1 (Err) when they
    // differ — so is_ok() == "HEAD's content is already on origin/main". head_content_merged
    // encodes that semantic as a pure, testable boolean.
    let diff_quiet_ok = run_in(&werk_s, "git", &["diff", "--quiet", "origin/main", "HEAD"]).is_ok();
    if head_content_merged(diff_quiet_ok) {
        let main_sha = run_in(&werk_s, "git", &["rev-parse", "origin/main"]).unwrap_or_default().trim().to_string();
        jsonl(home, role, card, &trace, "merge.idempotent",
            &format!(",\"reason\":\"content-on-main\",\"sha\":\"{}\"", main_sha));
        emit_landed_trigger(home, role, card, &trace, &werk_s, &main_sha); // #3517 — self-heal: content-on-main re-triggers deploy
        return Ok(main_sha);
    }

    // #5060 AC3 — build once, promote: the land ships this commit's bundle. Before the
    // irreversible merge, refuse when there is no bundle, or when main changed a shipped
    // unit's build inputs since the werk forked: the bundle is then not a build of what
    // main holds, and the old answer (rebuild from main at deploy-prod, warn) shipped an
    // untested binary. Refused here, nothing lands; the card re-runs on current main.
    if let Err((reason, why)) = land_bundle_gate(&werk_s) {
        jsonl(home, role, card, &trace, "merge.refused", &fail_extra(reason));
        return Err(format!("{}: {} — nothing landed; rebase the werk on main and re-run the card (/cw {})", reason, why, card));
    }

    // #3476 — PUSH local HEAD to origin BEFORE the by-oid PR-resolve. The #3175
    // header assumed an already-pushed branch, but a post-present werk-commit
    // advances LOCAL HEAD without pushing — so origin's branch sits at the OLD oid,
    // gh pr list returns the open PR at that stale headRefOid, the by-oid match
    // misses, and the create-fallback hits "a pull request for this branch already
    // exists" → pr-create-fail. (Jeff: "happens almost every cw"; Wren root-caused
    // it on #3466.) Pushing first makes origin == local, so the open PR's
    // headRefOid == HEAD and the resolve finds it — no spurious create. --force is
    // safe: it's the role's own per-card branch (one werk, one writer), and it
    // covers the rebase-onto-advancing-main (round-churn) case where a plain push
    // would be non-fast-forward. Best-effort + witnessed: a push failure degrades to
    // the existing resolve/create path (no regression), never strands silently.
    match run_in(&werk_s, "git", &["push", "--force", "origin", &format!("HEAD:{}", branch)]) {
        Ok(_) => jsonl(home, role, card, &trace, "merge.branch.pushed",
            &format!(",\"sha\":\"{}\",\"branch\":\"{}\"", head_sha, branch)),
        Err(e) => jsonl(home, role, card, &trace, "merge.branch.push.failed",
            &format!("{},\"branch\":\"{}\",\"err\":\"{}\"", fail_extra("push-rejected"), branch, e.replace('"', "'"))),
    }

    // Resolve the OPEN PR for the current HEAD oid — NOT the branch name. Create one
    // if none open for this oid (covers never-PR'd AND the stale-merged-PR case that
    // generated the false-green). This is the #3175 fix.
    let pr = match open_pr_for_sha(&werk_s, &branch, &head_sha)? {
        Some(n) => n,
        None => {
            jsonl(home, role, card, &trace, "merge.pr.create", &format!(",\"sha\":\"{}\"", head_sha));
            run_in(
                &werk_s,
                "gh",
                &[
                    "pr", "create", "--base", "main", "--head", &branch,
                    "--title", &format!("#{} ({})", card, role),
                    "--body", &format!("werk-merge #{} — role={} trace={} sha={}", card, role, trace, head_sha),
                ],
            )
            .map_err(|e| {
                jsonl(home, role, card, &trace, "merge.refused", &fail_extra("pr-create-fail"));
                format!("pr-create-fail: {}", e)
            })?;
            // re-resolve by oid. GitHub's list API lags its create API — tonight's
            // #3269 land hit exactly this (create succeeded, immediate re-list missed
            // it, land went red while the PR sat open). A bounded backoff kills that
            // false-red class (#3266 AC1); a PR still invisible after ~14s is real.
            let mut found = None;
            for (attempt, wait_s) in [0u64, 2, 4, 8].iter().enumerate() {
                if *wait_s > 0 {
                    std::thread::sleep(Duration::from_secs(*wait_s));
                    jsonl(home, role, card, &trace, "merge.pr.resolve.retry",
                        &format!(",\"attempt\":{}", attempt));
                }
                found = open_pr_for_sha(&werk_s, &branch, &head_sha)?;
                if found.is_some() {
                    break;
                }
            }
            found.ok_or_else(|| {
                jsonl(home, role, card, &trace, "merge.refused", &fail_extra("no-open-pr"));
                // #3336 — if you hit this on a MANUAL resume, the usual cause is operator
                // discipline, not a bug: the local HEAD commit was not PUSHED before go, so
                // no PR matches the oid (and the content-verify above found nothing on main
                // either, because the unpushed work never merged). PUSH first, then resume.
                "no-open-pr: created a PR but none open matches HEAD oid (after 4 resolve attempts over ~14s). \
                 If resuming a manual land: push HEAD first (the content isn't on main and no PR matches the oid)."
                    .to_string()
            })?
        }
    };

    // #3499 — the demo-facts gate is GONE from this verb. werk-merge is a PURE
    // STEP: it does its own work (resolve the PR by HEAD oid, squash-merge,
    // content-verify) and NEVER audits whether the demo step ran. A downstream
    // step checking an upstream step's completion is the anti-pattern that built
    // the witness wall — merge grepping werk-demo.jsonl for a `demo.presented`
    // event that failed to emit for a dozen independent reasons broke every land
    // 2026-06-18/19 while the work was actually proven.
    //
    // Ordering is the ORCHESTRATOR's job (werk.yml): it runs `demo` and only on
    // the human GO runs `merge` (the go-invocation is the only-door). Reaching
    // merge MEANS the demo presented and Jeff gave go — structurally, not because
    // the verb re-derives it. The override and the per-round demo check are gone,
    // not relocated (that check WAS the churn). (Retired with this block: the
    // #3365/#3459/#3461 round_check / patch-id / demo.presented scaffolding.)

    // #3297 — record the approval on the spine BEFORE the irreversible merge (ADR-037
    // {who, what, when} — kills "invisible"). Flow approvals carry accepter="flow".
    jsonl(home, role, card, &trace, "merge.approved",
        &format!(",\"accepter\":\"{}\",\"pr\":{},\"atomic\":{}", approver, pr, atomic));
    emit_spine(home, "merge.approved", role, card, &trace,
        &[("accepter", &approver), ("pr", &pr.to_string()), ("atomic", &atomic.to_string())]);

    // ── merge, serialized under one flock. ONE mechanism: squash. ──
    {
        let _lock = lock(home, Duration::from_secs(30))?;
        jsonl(home, role, card, &trace, "lock.acquired", &format!(",\"pr\":{}", pr));
        // #3926 — a conflict REPORTED by gh is a claim about a cached field, not
        // proof about the trees. Verify it with git before it becomes a refusal:
        // a stale flag was blocking clean branches and sending roles to rebase
        // work that was never needed. One bounded retry; everything else refuses
        // exactly as before.
        let mut attempt = 0;
        loop {
            let err = match run_in(&werk_s, "gh", &["pr", "merge", &pr.to_string(), "--squash"]) {
                Ok(_) => break,
                Err(e) => e,
            };
            // #3932 — already in? Fall through to the content-verify below,
            // which proves it (state == MERGED + merge commit on origin/main)
            // before this run claims anything. Refusing here was what turned a
            // successful land into "Failure - Main merge" on #3928.
            if already_landed(&err) {
                jsonl(home, role, card, &trace, "merge.already_landed", &format!(",\"pr\":{}", pr));
                emit_spine(home, "merge.already_landed", role, card, &trace,
                    &[("pr", &pr.to_string())]);
                break;
            }
            let reason = classify_merge_error(&err);
            if reason == "merge-conflict" && attempt == 0 {
                let _ = run_in(&werk_s, "git", &["fetch", "-q", "origin", "main"]);
                let head_ref = format!("origin/{}/{}", role, card);
                let verdict = verify_merge_against_trees(&werk_s, "origin/main", &head_ref);
                match verdict {
                    TreeVerdict::Clean => {
                        // The trees merge. GitHub's mergeable field was stale.
                        jsonl(home, role, card, &trace, "merge.stale_flag", &format!(",\"pr\":{}", pr));
                        emit_spine(home, "merge.stale_flag", role, card, &trace,
                            &[("pr", &pr.to_string()), ("verdict", "clean-trees-retrying")]);
                        attempt += 1;
                        continue;
                    }
                    TreeVerdict::Conflicted(files) => {
                        jsonl(home, role, card, &trace, "merge.refused", &fail_extra(reason));
                        return Err(verified_conflict_message(pr, &files));
                    }
                    TreeVerdict::Unmeasurable => {
                        // #3753 — absence of evidence is not evidence of clean.
                        jsonl(home, role, card, &trace, "merge.refused", &fail_extra(reason));
                        return Err(format!(
                            "{}: pr #{} did not merge; nothing landed (could not verify against trees): {}",
                            reason, pr, err
                        ));
                    }
                }
            }
            jsonl(home, role, card, &trace, "merge.refused", &fail_extra(reason));
            return Err(format!("{}: pr #{} did not merge; nothing landed: {}", reason, pr, err));
        }
        jsonl(home, role, card, &trace, "merged", &format!(",\"pr\":{}", pr));
    }

    // ── POST-MERGE CONTENT-VERIFY (#3175): the PR is MERGED and its merge commit is
    // on origin/main. Never assumed. This is the guard that catches the false-green:
    // gh reporting success while ZERO commits landed. ──
    let _ = run_in(&werk_s, "git", &["fetch", "-q", "origin", "main"]);
    let view = run_in(&werk_s, "gh", &["pr", "view", &pr.to_string(), "--json", "state,mergeCommit"])
        .map_err(|e| format!("merge-fail: cannot verify pr #{} state: {}", pr, e))?;
    let state = json_str_field(&view, "state").unwrap_or_default();
    let merge_oid = json_str_field(&view, "oid").unwrap_or_default();
    if state != "MERGED" {
        jsonl(home, role, card, &trace, "merge.refused", &fail_extra("merge-fail"));
        return Err(format!("merge-fail: pr #{} state is '{}', not MERGED — content did not land", pr, state));
    }
    if merge_oid.is_empty() || !oid_on_main(&werk_s, &merge_oid) {
        jsonl(home, role, card, &trace, "merge.refused", &fail_extra("merge-fail"));
        return Err(format!(
            "merge-fail: pr #{} reports MERGED but merge commit {} is not on origin/main (false-green guard)",
            pr, merge_oid
        ));
    }
    jsonl(home, role, card, &trace, "content.verified", &format!(",\"merge_commit\":\"{}\"", merge_oid));

    let main_sha = run_in(&werk_s, "git", &["rev-parse", "origin/main"]).unwrap_or_default().trim().to_string();

    // gh chorus/merge/<card> status on the merged main HEAD (best-effort, like push).
    let endpoint = format!("repos/{{owner}}/{{repo}}/statuses/{}", main_sha);
    let desc = format!("role={} trace={} pr={} sha={} status=merged", role, trace, pr, main_sha);
    let _ = run_in(
        &werk_s,
        "gh",
        &[
            "api", &endpoint,
            "-f", "state=success",
            "-f", &format!("context=chorus/merge/{}", card),
            "-f", &format!("description={}", desc),
        ],
    );

    jsonl(home, role, card, &trace, "merge.completed", &format!(",\"pr\":{},\"sha\":\"{}\"", pr, main_sha));
    emit_landed_trigger(home, role, card, &trace, &werk_s, &main_sha); // #3517 — real-merge land fires the deploy trigger
    // #4522 — werk-sync fast-forwards chorus only (Kade 10:03: on a wine land it went green
    // on the wrong repo). A target repo's card brings its own checkout up to its main here.
    if let WerkKind::Target(product) = kind {
        let root = ff_target_checkout(&werk_s).map_err(|e| {
            jsonl(home, role, card, &trace, "merge.refused", &fail_extra("target-ff-fail"));
            format!("target-ff-fail: #{card} merged into {product}'s main, but its checkout did not follow: {e}")
        })?;
        jsonl(home, role, card, &trace, "merge.target.synced", &format!(",\"product\":\"{}\",\"root\":\"{}\"", product, root));
    }
    Ok(main_sha)
}

// ---------------------------------------------------------------------------
// #3926 — a reported conflict is a CLAIM, not proof.
//
// werk-merge already refuses to trust `gh` in the SUCCESS direction: the
// post-merge content-verify exists because gh once reported success while zero
// commits landed. The FAILURE direction had no such skepticism — stderr
// containing "conflict" became a refusal, full stop.
//
// GitHub's `mergeable` is an async cached computation. After a push to the base
// branch it goes stale and can report CONFLICTING for a branch that merges
// clean. On 2026-08-18 that blocked PR #1013 twice while `git merge-tree`
// reported zero conflicted files and the head OID never changed. The refusal
// then sent a role to rebase and regenerate a branch that was fine.
// ---------------------------------------------------------------------------

/// What the REAL trees say about a merge, independent of GitHub's cache.
#[derive(Debug, PartialEq, Eq)]
pub enum TreeVerdict {
    /// git merged the trees with no conflicts — a reported conflict was stale.
    Clean,
    /// git hit real conflicts, in these files.
    Conflicted(Vec<String>),
    /// git could not answer (old git, missing ref). NOT a licence to retry —
    /// an unanswerable check must never silently become a pass (#3753).
    Unmeasurable,
}

/// Parse `git merge-tree --write-tree --name-only <base> <head>`.
///
/// Success (exit 0): first line is the written tree OID, and any following
/// lines are informational — there are NO conflicts. Conflict (exit 1): the
/// first line is the tree OID, subsequent lines are the conflicted paths.
pub fn parse_merge_tree(exit_code: i32, stdout: &str) -> TreeVerdict {
    let mut lines = stdout.lines().map(str::trim).filter(|l| !l.is_empty());
    let oid = match lines.next() {
        Some(o) if o.len() >= 7 && o.chars().all(|c| c.is_ascii_hexdigit()) => o,
        _ => return TreeVerdict::Unmeasurable,
    };
    let _ = oid;
    match exit_code {
        0 => TreeVerdict::Clean,
        1 => {
            let files: Vec<String> = lines.map(|s| s.to_string()).collect();
            if files.is_empty() {
                // Exit 1 with no named files is not something we can act on.
                TreeVerdict::Unmeasurable
            } else {
                TreeVerdict::Conflicted(files)
            }
        }
        _ => TreeVerdict::Unmeasurable,
    }
}

/// Should werk-merge retry the merge after `gh` reported a conflict?
///
/// ONLY when git itself proves the trees merge clean. An unmeasurable verdict
/// refuses — we do not retry on the absence of evidence.
pub fn should_retry_after_reported_conflict(reason: &str, verdict: &TreeVerdict) -> bool {
    reason == "merge-conflict" && matches!(verdict, TreeVerdict::Clean)
}

/// The refusal message for a VERIFIED conflict — names the files, so the role
/// knows what to fix instead of guessing (the cost that made #3926 expensive).
pub fn verified_conflict_message(pr: u64, files: &[String]) -> String {
    format!(
        "merge-conflict: pr #{} has REAL conflicts in {} file(s), verified against the trees: {}",
        pr,
        files.len(),
        files.join(", ")
    )
}

#[cfg(test)]
mod stale_mergeable_3926 {
    // #4771 AC4 — the seam's own tests live in shared/deploy_credential.rs.
    #[test]
    fn a_401_classifies_as_auth_fail_and_the_others_still_separate() {
        assert_eq!(classify_merge_error("HTTP 401: Requires authentication"), "auth-fail");
        assert_eq!(classify_merge_error("merge conflict in a.txt"), "merge-conflict");
        assert_eq!(classify_merge_error("something else broke"), "merge-fail");
    }

    use super::*;

    #[test]
    fn clean_merge_tree_means_the_reported_conflict_was_stale() {
        let out = "ee9a6dd9c49c82ae8e6676dd907d636e703b9264\n";
        assert_eq!(parse_merge_tree(0, out), TreeVerdict::Clean);
        assert!(should_retry_after_reported_conflict("merge-conflict", &TreeVerdict::Clean));
    }

    /// NEGATIVE PROOF (#3734): a REAL conflict must still refuse. If this ever
    /// retries, the fix has deleted the check it was meant to make honest.
    #[test]
    fn a_real_conflict_still_refuses_and_names_the_files() {
        let out = "abc1234567890abc\nknowledge/doc-coherence.md\nplatform/api/src/server.ts\n";
        let v = parse_merge_tree(1, out);
        assert_eq!(
            v,
            TreeVerdict::Conflicted(vec![
                "knowledge/doc-coherence.md".to_string(),
                "platform/api/src/server.ts".to_string(),
            ])
        );
        assert!(!should_retry_after_reported_conflict("merge-conflict", &v));
        let msg = verified_conflict_message(1013, &["knowledge/doc-coherence.md".to_string()]);
        assert!(msg.contains("knowledge/doc-coherence.md"), "must name the file: {}", msg);
        assert!(msg.contains("REAL"));
    }

    /// An unanswerable check must not become a pass (#3753).
    #[test]
    fn unmeasurable_never_retries() {
        for (rc, out) in [(0, ""), (1, "abc1234567890abc\n"), (128, "fatal: bad ref\n")] {
            let v = parse_merge_tree(rc, out);
            assert_eq!(v, TreeVerdict::Unmeasurable, "rc={} out={:?}", rc, out);
            assert!(!should_retry_after_reported_conflict("merge-conflict", &v));
        }
    }

    /// The verification is scoped to conflict claims — other refusals are
    /// untouched, so this cannot become a general retry-everything loop.
    #[test]
    fn other_refusals_are_not_retried() {
        for r in ["merge-fail", "not-mergeable", "no-open-pr", "pr-create-fail"] {
            assert!(!should_retry_after_reported_conflict(r, &TreeVerdict::Clean), "{}", r);
        }
    }
}

#[cfg(test)]
mod moved_under_5060 {
    use super::moved_under;
    fn v(x: &[&str]) -> Vec<String> { x.iter().map(|s| s.to_string()).collect() }

    #[test]
    fn moved_under_counts_only_a_units_own_inputs() {
        let inputs = v(&["platform/services/widget", "platform/services/shared"]);
        assert_eq!(moved_under(&v(&["platform/services/widget/src/main.rs"]), &inputs), v(&["platform/services/widget/src/main.rs"]));
        assert_eq!(moved_under(&v(&["platform/services/shared/x.rs"]), &inputs).len(), 1);
        // NEGATIVE: a sibling whose name only starts the same, and an unrelated file
        assert!(moved_under(&v(&["platform/services/widget-two/src/main.rs", "README"]), &inputs).is_empty());
    }

    #[test]
    fn a_ts_packages_inputs_are_its_dir_and_its_file_deps() {
        let pj = r#"{ "name": "chorus-api", "dependencies": { "chorus-sdk": "file:../chorus-sdk", "zod": "^4" } }"#;
        assert_eq!(super::ts_build_inputs("platform/api", pj), v(&["platform/api", "platform/chorus-sdk"]));
        // NEGATIVE: a registry dep is not a repo input
        assert!(!super::ts_build_inputs("platform/api", pj).iter().any(|p| p.contains("zod")));
    }
}
