// @domain: builds — placed by chorus-crawl's domain rules (#4538)
//! werk-deploy — `/werk/deploy` v2 logic (card #3062).
//!
//! Self-contained: std only; calls werk-build, chorus-bin-install, launchctl,
//! codesign, gh as subprocesses. No dependency on any other chorus code
//! (ADR-032 §1 blueprint; mirrors werk-pull #3045 / werk-build #3061).
//!
//! Owns ALL system mutation. GUARANTEES a rebuild (werk-build → fresh cdhash),
//! installs to the right slot, and (for prod) kickstarts + verifies running==built.
//!
//! TWO SLOT TARGETS (the test-in-demo vs test-in-prod cases):
//! - target=werk (TEST-IN-DEMO): install to $WERK_<ROLE>_BIN, NO kickstart — the
//!   role's own session PATH-resolves it to demo the card's binary in isolation,
//!   without touching canonical or other roles.
//! - target=canonical (TEST-IN-PROD): install to $CHORUS_BIN (~/.chorus/bin),
//!   kickstart the launchd service, verify running cdhash == just-built cdhash.
//!   The shared prod deploy (acp-time).
//!
//! All-or-nothing: any failure rolls the prior binary back atomically under the lock.

use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// #3513 — the ONE shared failure classifier (failure_class / fail_extra).
include!("../../shared/failure_class.rs");
include!("../../shared/trace_carrier.rs"); // #4771
include!("../../shared/crate_dirs.rs");
include!("../../shared/target_seed.rs"); // #4555 built_binary, current_account
include!("../../shared/build_bundle.rs"); // #5060 head_bundle
include!("../../shared/crate_bins.rs"); // #5060 crate_binaries_in
include!("../../shared/pkg_json.rs"); // #5060 package.json reader
include!("../../shared/target_werk.rs"); // #4522 a target repo's werk

// #3092 — per-role demo env lifecycle (env_start / env_deploy / env_stop).
// Encapsulated in demo_env.rs so the per-service plist/marker logic has ONE
// home instead of being scattered across werk-deploy + chorus-werk + future
// verbs. Named demo_env (not env) to avoid colliding with std::env in lib.rs.
pub mod demo_env;
// #4522 — a target repo's product demo (its own API, from the bundle)
pub mod product_env;
// #4522 AC13 — a target repo's deploy-prod: a release into the product's own account
pub mod product_release;
// #5065 AC1 — the land reads back every binary it installed before it says done
pub mod installed_gate;

extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}
const LOCK_EX_NB: i32 = 0x02 | 0x04;
const LOCK_UN: i32 = 0x08;

pub type R<T> = Result<T, String>;

// --- pure helpers (unit-tested) ---

pub fn branch_name(role: &str, card: u64) -> String {
    format!("{}/{}", role, card)
}

fn mint_trace() -> String {
    let ns = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:x}-{:x}", ns, std::process::id())
}

/// Shared trace per ADR-032 §3: CHORUS_TRACE_ID env → /tmp/<card>-trace → mint+persist.
pub fn resolve_trace(card: u64) -> String {
    if let Ok(t) = env::var("CHORUS_TRACE_ID") {
        if !t.trim().is_empty() {
            return t.trim().to_string();
        }
    }
    let p = trace_carrier(card); // #4771 — shared carrier dir
    if let Ok(t) = fs::read_to_string(&p) {
        if !t.trim().is_empty() {
            return t.trim().to_string();
        }
    }
    let t = mint_trace();
    let _ = fs::write(&p, &t);
    t
}

/// Parse `--target werk|canonical` from args; default canonical (prod), mirroring
/// chorus-deploy. werk = test-in-demo (role slot, no kickstart); canonical = test-in-prod.
/// #3517 — parse the optional `--landedCommit <sha>` flag. None = flag ABSENT (a manual / --atomic
/// recovery deploy not via the pipeline → ungated, skip the one-sha gate). Some(value) = flag PRESENT
/// (the pipeline passed it; value may be "" if the werk.yml capture failed → Some("") → RED, never
/// silent-pass). Mirrors parse_target's argv scan exactly — no new path, no competing impl.
pub fn parse_landed_commit(args: &[String]) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--landedCommit" {
            return Some(args.get(i + 1).cloned().unwrap_or_default());
        }
        i += 1;
    }
    None
}

pub fn parse_target(args: &[String]) -> R<&'static str> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--target" {
            return match args.get(i + 1).map(|s| s.as_str()) {
                Some("werk") => Ok("werk"),
                Some("canonical") => Ok("canonical"),
                other => Err(format!("--target must be 'werk' or 'canonical' (got {:?})", other)),
            };
        }
        i += 1;
    }
    Ok("canonical")
}

/// werk-build prints `crate=cdhash` (comma-joined) on success. Parse to pairs.
pub fn parse_build_summary(out: &str) -> Vec<(String, String)> {
    out.split([',', '\n'])
        .filter_map(|p| {
            let p = p.trim();
            let (c, h) = p.split_once('=')?;
            if c.is_empty() || h.is_empty() { None } else { Some((c.to_string(), h.to_string())) }
        })
        .collect()
}

/// #3316 — the demo-phase cdhashes for a card, read from the werk-deploy jsonl witness.
/// The demo (target=werk) writes a `"rebuilt"` event with `"built":"crate=cdhash,..."`.
/// We take the LAST such event for the card (most recent demo build). Best-effort:
/// no demo recorded → empty → no comparison, never a false divergence.
pub fn demo_cdhashes(jsonl_content: &str, card: u64) -> Vec<(String, String)> {
    let key = format!("\"card_id\":{}", card);
    jsonl_content
        .lines()
        .filter(|l| l.contains(&key) && l.contains("\"event\":\"rebuilt\"") && l.contains("\"built\":\""))
        .next_back()
        .and_then(|l| {
            let start = l.find("\"built\":\"")? + "\"built\":\"".len();
            let rest = &l[start..];
            let end = rest.find('"')?;
            Some(parse_build_summary(&rest[..end]))
        })
        .unwrap_or_default()
}

/// #3316 — compare demo'd cdhashes against prod-built cdhashes. A divergence is a crate the
/// demo recorded whose prod-built hash differs — "what you demo'd is NOT what shipped" (the
/// integration trap: source moved between demo and land). Because build is a pure function of
/// source, an identical-source rebuild MUST match; divergence means the source changed.
/// Crates with no demo baseline are skipped (nothing to compare → no false divergence).
/// Returns (crate, demo_hash, prod_hash) per divergence.
pub fn cdhash_divergences(
    demo: &[(String, String)],
    prod: &[(String, String)],
) -> Vec<(String, String, String)> {
    prod.iter()
        .filter_map(|(c, ph)| {
            demo.iter()
                .find(|(dc, _)| dc == c)
                .filter(|(_, dh)| dh != ph)
                .map(|(_, dh)| (c.clone(), dh.clone(), ph.clone()))
        })
        .collect()
}

/// Extract a cdhash from `codesign -d --verbose=4` output (`CDHash=<hash>`).
pub fn extract_running_cdhash(codesign_out: &str) -> Option<String> {
    for line in codesign_out.lines() {
        if let Some(rest) = line.trim().strip_prefix("CDHash=") {
            let h = rest.trim();
            if !h.is_empty() {
                return Some(h.to_string());
            }
        }
    }
    None
}

/// #3317 — every binary a crate emits, discovered STRUCTURALLY (`crate_binaries_in`),
/// each flagged `is_service` (true = the binary the crate's launchd service runs;
/// that's the one whose cdhash gates the deploy). The service binary is the one named
/// like the crate (cargo's package binary — chorus-hooks' daemon, not its shim);
/// when no binary carries the crate name, the first discovered one is the service.
/// Replaces the hardcoded per-crate map (#3179's fix, which itself drifted the moment
/// a crate gained a binary nobody added by hand — the #3250/#3313 allowlist class).
pub fn crate_binaries_with_service_in(crate_dir: &Path, crate_name: &str) -> Vec<(String, bool)> {
    let bins = crate_binaries_in(crate_dir);
    let svc_name = if bins.iter().any(|b| b == crate_name) {
        crate_name.to_string()
    } else {
        bins.first().cloned().unwrap_or_else(|| crate_name.to_string())
    };
    bins.into_iter().map(|b| { let is_svc = b == svc_name; (b, is_svc) }).collect()
}


/// #3785 — the allow-set gate is scoped: it runs only when a deploy changes a
/// file that looks identity-related. Always-on would tie every land to the
/// store being reachable, so an outage would block the fix for the outage.
/// A path heuristic can quietly stop matching when a file is renamed, so the
/// tests below check every pattern still names a real file (#4333 moved that
/// canary here from a bats suite that read this source as text).
pub const IDENTITY_SCOPE: &[&str] = &[
    "chorus-oidc",
    "solid-auth",
    "identity-principals",
    "security-model",
    "athena-make/src/lib.rs",
];

/// True when any changed path in `diff` (one path per line) is in the scope.
pub fn touches_identity(diff: &str) -> bool {
    diff.lines().any(|f| IDENTITY_SCOPE.iter().any(|p| f.contains(p)))
}

/// The scope patterns that match none of `files` — each one is a place the
/// gate has silently stopped applying.
pub fn dead_scope_patterns<'a>(files: &[&str], scope: &[&'a str]) -> Vec<&'a str> {
    scope.iter().copied().filter(|p| !files.iter().any(|f| f.contains(p))).collect()
}

#[cfg(test)]
mod identity_scope_3785 {
    use super::*;

    fn tracked_files() -> Vec<String> {
        // the repo root at run time, never a path baked in at compile time
        let top = std::process::Command::new("git").args(["rev-parse", "--show-toplevel"]).output().expect("git rev-parse");
        let root = String::from_utf8_lossy(&top.stdout).trim().to_string();
        let out = std::process::Command::new("git").arg("ls-files").current_dir(&root).output().expect("git ls-files");
        String::from_utf8_lossy(&out.stdout).lines().map(str::to_string).collect()
    }

    #[test]
    fn an_identity_change_fires_the_gate_and_an_unrelated_one_does_not() {
        assert!(touches_identity("README.md\nplatform/services/athena-make/src/lib.rs\n"));
        assert!(!touches_identity("platform/tests/3370-no-new-hardcoded-lan-ips.bats\ndocs/x.md\n"));
    }

    /// CANARY: a rename that leaves a pattern matching nothing turns the gate
    /// off for that surface without a word. Every pattern must still match.
    #[test]
    fn every_scope_pattern_matches_a_real_file_today() {
        let files = tracked_files();
        let refs: Vec<&str> = files.iter().map(String::as_str).collect();
        assert!(!refs.is_empty(), "git ls-files returned nothing");
        let dead = dead_scope_patterns(&refs, IDENTITY_SCOPE);
        assert!(dead.is_empty(), "scope patterns matching no file (the gate stopped applying there): {dead:?}");
    }

    /// NEGATIVE PROOF: the canary names a pattern that matches nothing.
    #[test]
    fn a_pattern_that_matches_nothing_is_reported() {
        let files = ["platform/services/athena-make/src/lib.rs", "x/security-model.ttl"];
        let scope = ["security-model", "renamed-away"];
        assert_eq!(dead_scope_patterns(&files, &scope), vec!["renamed-away"]);
    }
}

#[cfg(test)]
mod discovery_3902 {
    use super::*;
    use std::fs;

    #[test]
    fn explicitly_pathed_src_bin_is_not_a_phantom_autobin() {
        let dir = std::env::temp_dir().join(format!("disc3902-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/bin")).unwrap();
        fs::write(dir.join("Cargo.toml"),
            "[package]\nname = \"athena-model\"\n\n[[bin]]\nname = \"athena-model\"\npath = \"src/main.rs\"\n\n[[bin]]\nname = \"chorus-model\"\npath = \"src/bin/chorus_model_retired.rs\"\n").unwrap();
        fs::write(dir.join("src/bin/chorus_model_retired.rs"), "fn main(){}").unwrap();
        fs::write(dir.join("src/bin/real_autobin.rs"), "fn main(){}").unwrap();
        let bins = crate_binaries_in(&dir);
        // The claimed file must NOT re-appear under its stem (the #3902 phantom
        // that failed a live land); the true autobin still discovers.
        assert!(!bins.contains(&"chorus_model_retired".to_string()), "phantom: {:?}", bins);
        assert!(bins.contains(&"athena-model".to_string()), "{:?}", bins);
        assert!(bins.contains(&"chorus-model".to_string()), "{:?}", bins);
        assert!(bins.contains(&"real_autobin".to_string()), "{:?}", bins);
        let _ = fs::remove_dir_all(&dir);
    }
}





/// launchd service name for a crate (kickstart target on prod deploy).
pub fn service_for_crate(crate_name: &str) -> String {
    format!("com.chorus.{}", crate_name.strip_prefix("chorus-").unwrap_or(crate_name))
}

/// What KIND of thing is this unit, and what does it need at deploy time?
///
/// #3132 — these classes are now DERIVED FROM STRUCTURE (`target_class` below scans
/// the werk), not from a hardcoded name allowlist. The kickstart-or-not question
/// reduces to "is there a committed LaunchAgent plist referencing this unit?" — a
/// fact read from the repo, not a list a human keeps in sync.
/// - **RustService:** signed Rust crate with a committed `com.chorus.<svc>` plist.
/// - **TsService:** TS package whose dist a committed plist runs (`node dist/...`).
/// - **CliVerb:** standalone Rust binary, no plist — runs once per invocation.
/// - **SharedLib:** TS package that is the target of a `file:` dep (cascade consumers).
/// - **TsPackage:** TS package with a build script but no plist and no consumers
///   (a CLI like `cards`/`clearing`) — copy dist to canonical, no restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetClass {
    /// Rust binary + LaunchAgent.
    RustService { svc: String, bin: String },
    /// TypeScript service + LaunchAgent: dist install + kickstart + (declared) smoke.
    /// `dist_dir_rel` is the dist dir relative to repo root. `smoke_url` is the
    /// self-declared health endpoint (empty = fall back to launchd liveness, never
    /// gate the deploy on a missing declaration — #3132 Kade constraint).
    TsService { svc: String, dist_dir_rel: String, smoke_url: String },
    /// Rust binary, no LaunchAgent. werk-* CLI verbs.
    CliVerb { bin: String },
    /// #3126 — shared TS library: dist→canonical + cascade-redeploy graph consumers.
    SharedLib { name: String, lib_dist_rel: String },
    /// #3132 — TS package, build script, no plist, not a lib: copy dist, no restart.
    TsPackage { name: String, dist_dir_rel: String },
}

/// #3132 — std-only: collect paths named `filename` under `root`, skipping
/// node_modules/.git/target. Mirrors werk-build's helper (verbs don't import each
/// other, ADR-032 §1). Sorted for deterministic results.
fn find_files(root: &Path, filename: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            let nm = e.file_name();
            let nm = nm.to_string_lossy();
            if p.is_dir() {
                if nm == "node_modules" || nm == ".git" || nm == "target" {
                    continue;
                }
                stack.push(p);
            } else if nm == filename {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// #3132 — does this package.json declare a `build` script? (mirror of werk-build's.)
fn has_build_script(pkg_json: &str) -> bool {
    let tokens = quoted_tokens(pkg_json);
    let Some(at) = tokens.iter().position(|t| t == "scripts") else { return false };
    tokens[at + 1..].iter().any(|t| t == "build")
}

/// #3132 — self-declared health URL: package.json `"chorus":{"health":"<url>"}` or
/// Cargo.toml `chorus_health = "<url>"` under `[package.metadata.chorus]`. The token
/// scan keys on a `health` token followed by its value (JSON) — shape-tolerant,
/// std-only. Absent = empty string = liveness floor (never gates the deploy).
fn declared_health(manifest: &str) -> String {
    // JSON: ... "chorus" ... "health" "<url>" ...
    let tokens = quoted_tokens(manifest);
    if let Some(i) = tokens.iter().position(|t| t == "health") {
        if let Some(v) = tokens.get(i + 1) {
            if v.starts_with("http") {
                return v.clone();
            }
        }
    }
    // TOML: chorus_health = "<url>"  (quoted_tokens grabs "<url>" as the only http token
    // following a line we can't see; fall back to first http(s) quoted token).
    for t in &tokens {
        if t.starts_with("http") {
            return t.clone();
        }
    }
    String::new()
}

/// #3132 — the committed LaunchAgent label whose plist references `dir_rel`, or None.
/// Scans committed `*.plist` (find_files) for one whose body contains the unit's
/// directory path (`node dist/...` or WorkingDirectory) and is NOT a per-role `.werk.`
/// variant. The label is the plist's filename stem (`com.gathering.messaging`).
/// This replaces the hardcoded svc-name map: "is it a service?" is now read from the
/// repo's own plists, including a brand-new committed-but-not-yet-loaded one (#3132
/// Kade constraint #3 — never derive targets from loaded agents alone).
fn service_label_for_dir(werk_root: &Path, dir_rel: &str) -> Option<String> {
    let needle = format!("{}/", dir_rel.trim_end_matches('/'));
    let mut best: Option<String> = None;
    for pl in find_plists(werk_root) {
        let stem = pl.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if stem.is_empty() || stem.contains(".werk.") {
            continue;
        }
        let Ok(body) = fs::read_to_string(&pl) else { continue };
        if body.contains(&needle) || body.contains(dir_rel.trim_end_matches('/')) {
            // Prefer a label that isn't a probe/herald sidecar; first wins otherwise.
            best.get_or_insert_with(|| stem.to_string());
        }
    }
    best
}

/// #3132 — committed `*.plist` files under the werk (any depth), excl node_modules.
/// #4494 — "committed" is git's answer, not a walk: canonical holds 658,446
/// retirement backups under platform/backups, and stat-ing each one per unit
/// held #4493's deploy-canonical for 10+ minutes (Wren, 2026-10-10). A root git
/// cannot read (a test dir) is walked, still skipping the backups.
pub fn find_plists(root: &Path) -> Vec<PathBuf> {
    let listed = Command::new("git")
        .args(["-C", &root.to_string_lossy(), "ls-files", "-z", "--", "*.plist"])
        .output()
        .ok()
        .filter(|o| o.status.success());
    if let Some(o) = listed {
        let mut out: Vec<PathBuf> = o.stdout.split(|b| *b == 0)
            .filter(|f| !f.is_empty())
            .map(|f| root.join(String::from_utf8_lossy(f).as_ref()))
            .filter(|p| p.is_file())
            .collect();
        out.sort();
        return out;
    }
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            let nm = e.file_name();
            let nm = nm.to_string_lossy();
            if p.is_dir() {
                if nm == "node_modules" || nm == ".git" || nm == "target" || nm == "backups" {
                    continue;
                }
                stack.push(p);
            } else if nm.ends_with(".plist") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// #3132 — locate a built unit (by its build-summary name) in the werk and classify
/// it STRUCTURALLY. The name is a Rust crate dir under platform/services/, or the
/// `"name"` of a TS package.json with a build script. Returns Err only if the name
/// can't be located at all (a real contract break between build and deploy), never
/// for "not on a list".
pub fn target_class(name: &str) -> R<TargetClass> {
    // Backwards-compatible entry: resolve the werk root from env, then derive.
    let werk_root = env::var("CHORUS_DEPLOY_WERK_ROOT")
        .map(PathBuf::from)
        .map_err(|_| "target_class: CHORUS_DEPLOY_WERK_ROOT not set (use target_class_in)".to_string())?;
    target_class_in(name, &werk_root)
}

/// #3132 — structural classification rooted at an explicit werk dir (testable).
pub fn target_class_in(name: &str, werk_root: &Path) -> R<TargetClass> {
    // werk-* CLI verbs short-circuit: standalone Rust binaries, no plist.
    if name.starts_with("werk-") {
        return Ok(TargetClass::CliVerb { bin: name.to_string() });
    }

    // Rust crate? Any crate home (crate_dirs.rs, #4491).
    let crate_dir = werk_root.join(crate_rel_dir(werk_root, name));
    if crate_dir.join("Cargo.toml").is_file() {
        // #3317 — the service binary comes from structural discovery (the binary named
        // like the crate = cargo's package binary), not a hardcoded crate→bin map.
        let bin = crate_binaries_with_service_in(&crate_dir, name)
            .into_iter()
            .find(|(_, is_service)| *is_service)
            .map(|(b, _)| b)
            .unwrap_or_else(|| name.to_string());
        let svc = service_for_crate(name);
        // RustService iff a committed plist with that label exists in the repo.
        // #4652 — a plist naming a UserName is a system daemon Jeff installs as
        // root (chorus-jeff-signer); a role's deploy never kickstarts it.
        let has_plist = find_plists(werk_root).iter().any(|p| {
            p.file_stem().and_then(|s| s.to_str()).map(|st| st == svc).unwrap_or(false)
                && !fs::read_to_string(p).is_ok_and(|b| b.contains("<key>UserName</key>"))
        });
        return if has_plist {
            Ok(TargetClass::RustService { svc, bin })
        } else {
            Ok(TargetClass::CliVerb { bin })
        };
    }

    // TS package: find the package.json whose "name" matches.
    let pkg_files = find_files(werk_root, "package.json");
    // Shared-lib dirs = canonicalized `file:` dep targets across all packages.
    let mut sharedlib_dirs: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    for pj in &pkg_files {
        let Ok(content) = fs::read_to_string(pj) else { continue };
        let pdir = pj.parent().unwrap_or(werk_root);
        for (_d, target) in extract_file_deps(&content) {
            if let Ok(c) = fs::canonicalize(pdir.join(&target)) {
                sharedlib_dirs.insert(c);
            }
        }
    }
    for pj in &pkg_files {
        let Ok(content) = fs::read_to_string(pj) else { continue };
        if pkg_name(&content).as_deref() != Some(name) || !has_build_script(&content) {
            continue;
        }
        let pdir = pj.parent().unwrap_or(werk_root);
        let dir_rel = pdir.strip_prefix(werk_root).unwrap_or(pdir).to_string_lossy().to_string();
        let dist_dir_rel = format!("{}/dist", dir_rel);
        let is_lib = fs::canonicalize(pdir).map(|c| sharedlib_dirs.contains(&c)).unwrap_or(false);
        if is_lib {
            return Ok(TargetClass::SharedLib { name: name.to_string(), lib_dist_rel: dist_dir_rel });
        }
        if let Some(svc) = service_label_for_dir(werk_root, &dir_rel) {
            return Ok(TargetClass::TsService {
                svc,
                dist_dir_rel,
                smoke_url: declared_health(&content),
            });
        }
        return Ok(TargetClass::TsPackage { name: name.to_string(), dist_dir_rel });
    }

    Err(format!(
        "target_class: '{}' is in the build summary but no matching crate or build-script package was found in the werk — build/deploy contract break",
        name
    ))
}

// --- side-effecting helpers ---

fn jsonl(home: &Path, role: &str, card: u64, trace: &str, event: &str, extra: &str) {
    let p = home.join("ops/logs/werk-deploy.jsonl");
    if let Some(d) = p.parent() {
        let _ = fs::create_dir_all(d);
    }
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let line = format!(
        "{{\"ts\":{},\"event\":\"{}\",\"role\":\"{}\",\"card_id\":{},\"trace_id\":\"{}\"{}}}\n",
        ts, event, role, card, trace, extra
    );
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&p) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// #3167 — witness `deploy.failed{reason}` on a TRUE terminal Err: a deploy that DIED
/// before it could roll back (werk-build subprocess fail, empty build summary, lock
/// timeout). Distinct from `deploy.rolled_back` (caught + reverted) and `deploy.refused`
/// (guard-rejected) — both of which already emit. Same witness channel
/// (ops/logs/werk-deploy.jsonl) + card_id/trace the other events use; the rollup counts
/// `.failed`. Returns the message so call sites read `return Err(died(..))` /
/// `.map_err(|e| died(.., e))?` with no behavior change beyond the added witness line.
/// disposition=died distinguishes it from reverted at a glance.
fn died(home: &Path, role: &str, card: u64, trace: &str, reason: &str, msg: String) -> String {
    jsonl(home, role, card, trace, "deploy.failed",
        &format!("{},\"disposition\":\"died\"", fail_extra(reason)));
    msg
}

/// #3215 — build the positional arg vector for a structured spine event.
/// Pure (no IO) so the event shape is unit-testable. Mirrors the
/// werk-push/werk-build/werk-pull `spine_args` convention (ADR-033: copy the
/// common convention into each verb crate) — event, role, card=, trace=, then
/// k=v extras. Shared across this crate (lib.rs handlers + demo_env per-service).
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

/// #3215 — emit a STRUCTURED event onto the spine (chorus-log → spine event
/// store), not just the jsonl witness. The demo-env lifecycle was dark to
/// Borg's trace-reader because env.up/env.down were jsonl-witness-only (#3119)
/// and never reached the spine — so a teardown that never fired was invisible.
/// Best-effort: a missing/failing chorus-log never affects the deploy, same as
/// the werk-push emit_spine. The jsonl witness stays (its own Loki consumer,
/// job=werk-verbs); this adds the spine plane Borg reads.
pub fn emit_spine(home: &Path, event: &str, role: &str, card: u64, trace: &str, extras: &[(&str, &str)]) {
    let log = home.join("platform/scripts/chorus-log");
    let log_s = match log.to_str() {
        Some(s) => s,
        None => return,
    };
    let args = spine_args(event, role, card, trace, extras);
    let mut c = Command::new("bash");
    c.arg(log_s);
    for a in &args {
        c.arg(a);
    }
    let _ = c.output(); // best-effort; a missing/failing chorus-log never affects the deploy
}

/// #3192 — resolve `chorus-bin-install` to an ABSOLUTE path; never rely on PATH.
/// werk-deploy runs under the werk PATH (`~/.chorus/bin` + role bin-slots), which does
/// NOT include `platform/scripts/`, so spawning the helper by bare name ENOENTs and
/// breaks every canonical deploy (the same bare-PATH class as #3151). Resolution order:
/// explicit `CHORUS_BIN_INSTALL` override → canonical (`home`)/platform/scripts →
/// werk/platform/scripts → bare name. Canonical is tried before the werk so a card's own
/// branch cannot redefine how installs happen; the bare-name tail lets PATH-shimmed tests
/// resolve their shim when no real `platform/scripts` is present.
pub fn chorus_bin_install_cmd(home: &Path, werk_s: &str) -> String {
    if let Ok(p) = env::var("CHORUS_BIN_INSTALL") {
        if !p.is_empty() {
            return p;
        }
    }
    for root in [home.to_string_lossy().to_string(), werk_s.to_string()] {
        let cand = format!("{}/platform/scripts/chorus-bin-install", root);
        if Path::new(&cand).exists() {
            return cand;
        }
    }
    "chorus-bin-install".to_string()
}

fn run_env(dir: Option<&str>, envs: &[(&str, &str)], cmd: &str, args: &[&str]) -> R<String> {
    let mut c = Command::new(cmd);
    c.args(args);
    if let Some(d) = dir {
        c.current_dir(d);
    }
    for (k, v) in envs {
        c.env(k, v);
    }
    let out = c.output().map_err(|e| format!("{} failed to start: {}", cmd, e))?;
    if !out.status.success() {
        return Err(format!("{} {}: {}", cmd, args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

pub struct FlockGuard(std::fs::File);
impl Drop for FlockGuard {
    fn drop(&mut self) {
        unsafe { flock(self.0.as_raw_fd(), LOCK_UN) };
    }
}

/// Lock the deploy (system mutation must serialize). Lives in the werk.
pub fn lock(werk: &Path, timeout: Duration) -> R<FlockGuard> {
    let p = werk.join(".git-deploy.lock");
    let f = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&p)
        .map_err(|e| format!("cannot open lock {}: {}", p.display(), e))?;
    let start = Instant::now();
    loop {
        if unsafe { flock(f.as_raw_fd(), LOCK_EX_NB) } == 0 {
            return Ok(FlockGuard(f));
        }
        if start.elapsed() >= timeout {
            return Err("another deploy holds the werk lock (timed out)".to_string());
        }
        sleep(Duration::from_millis(100));
    }
}

fn path(p: &Path) -> R<&str> {
    p.to_str().ok_or_else(|| format!("non-utf8 path: {}", p.display()))
}

/// #3315 — ADR-037 approval gate for deploy (the OTHER irreversible verb; mirrors
/// werk-merge's #3297 require_approval). ONE gate, two doors — adapted for deploy's
/// --target axis:
///   • in-flow (no --atomic): the werk-land GO already authorized; the land sets
///     $ACCEPTER → record, don't gate. Returns the accepter, or "flow". NEVER blocks —
///     this is the load-bearing safety (no double-gate deadlock of the pipeline).
///   • standalone `--atomic --target canonical` (mutates PROD): DEMANDS an accepter or
///     refuses — the standalone door must never be a quiet unauthorized prod ship.
///   • `--atomic --target werk` (the local demo slot, reversible): no gate.
/// Returns who authorized (for the {who, what, when} deploy.approved spine event).
pub fn require_approval(atomic: bool, target: &str, accepter: Option<String>) -> R<String> {
    match accepter {
        Some(a) if !a.trim().is_empty() => Ok(a),
        _ if atomic && target == "canonical" => Err(
            "no-approval: deploy --atomic --target canonical mutates prod — set ACCEPTER=<who> to authorize this standalone prod deploy"
                .to_string(),
        ),
        _ => Ok("flow".to_string()),
    }
}

/// Entry: `werk-deploy <card> <role> [--target werk|canonical] [--atomic]`.
pub fn run_deploy() -> R<String> {
    let argv: Vec<String> = env::args().skip(1).collect();

    // #3092 — env-* subcommands intercept BEFORE the standard <card> <role>
    // parse. Two verbs: env-up (build + bootstrap + smoke + markers; idempotent;
    // re-running refreshes against current werk source) and env-down (teardown).
    // Builds are cheap (~2s for TS), so up is also the "deploy a change to demo"
    // path — no separate start/deploy boundary.
    if let Some(first) = argv.first() {
        match first.as_str() {
            "env-up" => return run_env_up(&argv[1..]),
            "env-down" => return run_env_down(&argv[1..]),
            // #3317 — crate-scoped canonical deploy, the standalone surface that
            // replaced bash `chorus-deploy <crate> [--rollback]`.
            "crate" => return run_crate_mode(&argv[1..]),
            // #4494 — the deferred orchestrator restart (see restart_when_idle)
            "restart-when-idle" => return restart_when_idle(&argv[1..]),
            _ => {}
        }
    }

    let card_arg = argv.first().ok_or_else(|| "usage: werk-deploy <card> <role> [--target werk|canonical]  |  werk-deploy env-{up,down} <role> [card]  |  werk-deploy crate <name> [--rollback]".to_string())?;
    let card: u64 = card_arg.parse().map_err(|_| format!("card id is not a number: {}", card_arg))?;
    let role = argv
        .get(1)
        .filter(|s| !s.starts_with("--"))
        .cloned()
        .or_else(|| env::var("DEPLOY_ROLE").ok())
        .ok_or_else(|| "usage: werk-deploy <card> <role> [--target ...] (or set DEPLOY_ROLE)".to_string())?;
    let target = parse_target(&argv)?;
    let home = PathBuf::from(env::var("CHORUS_HOME").map_err(|_| "CHORUS_HOME not set".to_string())?);
    let werk_base = PathBuf::from(env::var("CHORUS_WERK_BASE").map_err(|_| "CHORUS_WERK_BASE not set".to_string())?);
    // #3315 — ADR-037 approval gate up front. --atomic standalone → canonical DEMANDS
    // $ACCEPTER or refuses; in-flow (no --atomic) records the land's GO as "flow" and
    // never blocks. Record {who, what, when} on prod (canonical) deploys.
    let atomic = argv.iter().any(|a| a == "--atomic");
    let accepter = env::var("ACCEPTER").ok().filter(|s| !s.trim().is_empty());
    let approver = require_approval(atomic, target, accepter)?;
    if target == "canonical" {
        let trace = resolve_trace(card);
        emit_spine(
            &home,
            "deploy.approved",
            &role,
            card,
            &trace,
            &[("approver", approver.as_str()), ("atomic", if atomic { "true" } else { "false" })],
        );
    }
    // #3517 — thread the pipeline's landedCommit (--landedCommit) so deploy_canonical's verify
    // gates deployed-commit == landedCommit. Absent (manual/--atomic recovery) → None → ungated.
    let landed = parse_landed_commit(&argv);
    deploy_with_landed(card, &role, target, &home, &werk_base, landed.as_deref())
}

/// #3092 — werk-deploy env-up <role> [card]
/// Stand up the role's demo environment: build dist per service inside the
/// werk, generate plists, bootstrap launchd variants, smoke, write markers.
/// Idempotent — re-running is the "deploy a change to demo" path.
/// If `card` is given, variants run from that card's werk; else discover the
/// role's first card werk under CHORUS_WERK_BASE.
fn run_env_up(args: &[String]) -> R<String> {
    let role = parse_explicit_role(args)?;
    let werk_base = env::var("CHORUS_WERK_BASE").map_err(|_| "CHORUS_WERK_BASE not set".to_string())?;
    let home = env::var("CHORUS_HOME").map_err(|_| "CHORUS_HOME not set".to_string())?;
    let card = parse_optional_card(args);
    // #3119: witness the standalone env-up path — it was the only verb path that
    // emitted NOTHING (the deploy() TS path already wraps env_up with jsonl).
    // Writes to ops/logs/werk-deploy.jsonl, ingested by promtail job=werk-verbs.
    let card_n = card.unwrap_or(0);
    let trace = resolve_trace(card_n);
    let home_p = Path::new(&home);
    jsonl(home_p, &role, card_n, &trace, "env.up.started", "");
    emit_spine(home_p, "env.up.started", &role, card_n, &trace, &[]);
    let result = crate::demo_env::werk_root_for(&role, card, &werk_base)
        .and_then(|werk_root| crate::demo_env::env_up(&role, &werk_root, &home, card_n, &trace));
    match &result {
        Ok(summary) => {
            let detail = summary.replace('\\', "/").replace('"', "'");
            jsonl(home_p, &role, card_n, &trace, "env.up.completed",
                &format!(",\"detail\":\"{}\"", detail));
            emit_spine(home_p, "env.up.completed", &role, card_n, &trace, &[("detail", &detail)]);
        }
        Err(e) => {
            let err = e.replace('\\', "/").replace('"', "'");
            jsonl(home_p, &role, card_n, &trace, "env.up.failed",
                &format!("{},\"error\":\"{}\"", fail_extra("env-up-fail"), err));
            emit_spine(home_p, "env.up.failed", &role, card_n, &trace,
                &[("reason", "env-up-fail"), ("failureClass", failure_class("env-up-fail")), ("disposition", "died"), ("error", &err)]);
        }
    }
    result
}

/// #3092 — werk-deploy env-down <role>
/// Tear down the role's demo environment. Idempotent. Verifies post-bootout
/// that variants actually exited (retries once on lag).
fn run_env_down(args: &[String]) -> R<String> {
    let role = parse_explicit_role(args)?;
    let home = env::var("CHORUS_HOME").map_err(|_| "CHORUS_HOME not set".to_string())?;
    // #3119: witness env-down (same dark path as env-up).
    let card_n = parse_optional_card(args).unwrap_or(0);
    let trace = resolve_trace(card_n);
    let home_p = Path::new(&home);
    jsonl(home_p, &role, card_n, &trace, "env.down.started", "");
    emit_spine(home_p, "env.down.started", &role, card_n, &trace, &[]);
    let result = crate::demo_env::env_down(&role, &home, card_n, &trace);
    match &result {
        Ok(summary) => {
            let detail = summary.replace('\\', "/").replace('"', "'");
            jsonl(home_p, &role, card_n, &trace, "env.down.completed",
                &format!(",\"detail\":\"{}\"", detail));
            emit_spine(home_p, "env.down.completed", &role, card_n, &trace, &[("detail", &detail)]);
        }
        Err(e) => {
            let err = e.replace('\\', "/").replace('"', "'");
            jsonl(home_p, &role, card_n, &trace, "env.down.failed",
                &format!("{},\"error\":\"{}\"", fail_extra("env-down-fail"), err));
            emit_spine(home_p, "env.down.failed", &role, card_n, &trace,
                &[("reason", "env-down-fail"), ("failureClass", failure_class("env-down-fail")), ("disposition", "died"), ("error", &err)]);
        }
    }
    result
}

/// Require an explicit role arg for env-* (don't fall back to DEPLOY_ROLE)
/// so a stray invocation can't silently spin up a variant from the calling
/// session's env. Caught on the maiden voyage 2026-05-26: a no-args sanity
/// check inherited DEPLOY_ROLE=silas and accidentally fired env_start.
fn parse_explicit_role(args: &[String]) -> R<String> {
    args.iter()
        .find(|s| !s.starts_with("--") && s.parse::<u64>().is_err())
        .cloned()
        .ok_or_else(|| {
            "env-*: role required as explicit positional arg (silas/kade/wren). \
             DEPLOY_ROLE fallback intentionally disabled so a stray invocation \
             can't spin up a variant. Pass the role: `werk-deploy env-up silas`".to_string()
        })
}

fn parse_optional_card(args: &[String]) -> Option<u64> {
    args.iter().find_map(|s| s.parse::<u64>().ok())
}

/// The whole verb, all inputs explicit (testable: deps injected via PATH — real or
/// shimmed werk-build / chorus-bin-install / launchctl / codesign).
pub fn deploy(card: u64, role: &str, target: &str, home: &Path, werk_base: &Path) -> R<String> {
    // #3517 — manual/test/--atomic-recovery deploys carry NO pipeline landedCommit → ungated
    // (None = skip the one-sha gate; there's no pipeline-landed sha to verify against).
    deploy_with_landed(card, role, target, home, werk_base, None)
}

/// #3517 — deploy with the pipeline's landedCommit threaded for the one-sha verify gate.
/// `landed_commit`: None = manual/recovery (skip gate); Some(sha) = pipeline land (deploy_canonical
/// gates deployed-commit == landedCommit); Some("") = pipeline-passed-but-capture-failed (RED).
#[allow(clippy::too_many_arguments)]
pub fn deploy_with_landed(card: u64, role: &str, target: &str, home: &Path, werk_base: &Path, landed_commit: Option<&str>) -> R<String> {
    let trace = resolve_trace(card);
    let branch = branch_name(role, card);
    let werk = werk_base.join(format!("{}-{}", role, card));
    let werk_s = path(&werk)?.to_string();

    jsonl(home, role, card, &trace, "deploy.started", &format!(",\"target\":\"{}\"", target));

    // no-werk-refuse guard (ADR-032 §4): never deploy from canonical.
    if !werk.is_dir() {
        jsonl(home, role, card, &trace, "deploy.refused", &fail_extra("no-werk"));
        return Err(format!("no werk at {} — pull #{} first (deploy never touches canonical source)", werk.display(), card));
    }
    let cur = run_env(Some(&werk_s), &[], "git", &["-C", &werk_s, "rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    if cur.trim() != branch {
        jsonl(home, role, card, &trace, "deploy.refused", &fail_extra("branch-mismatch"));
        return Err(format!("werk {} is on '{}', not '{}'", werk.display(), cur.trim(), branch));
    }

    // #4522 — a target repo's werk (#3842 repo:<name>) ships its product, never chorus units.
    // Neither chorus nor plainly a target (no manifest, unreadable) is refused (Kade 10:07).
    match werk_kind(&werk, home) {
        WerkKind::Chorus => {}
        WerkKind::Target(product) if target == "werk" => {
            return deploy_product_demo(home, &werk_s, role, card, &trace, &product);
        }
        WerkKind::Target(product) => {
            return product_release::deploy_product_prod(home, &werk_s, role, card, &trace, &product, landed_commit);
        }
        WerkKind::Refused(why) => {
            jsonl(home, role, card, &trace, "deploy.refused", &fail_extra("werk-kind"));
            return Err(format!("deploy refused: {why}"));
        }
    }

    // #3222 — target=canonical no longer builds from the werk. It builds the card's
    // crate(s) from CANONICAL ff-synced to origin/main (werk-build --target canonical
    // --only <crates>, the one structural build tool) and installs/verifies via the single
    // prod path (chorus-deploy --target canonical). This RETIRES the werk-sourced canonical
    // build (the merged≠live root) — and with it the #3186 werk-stale guard the from-werk
    // path needed: a build of main can't ship a stale werk tree, so there is nothing to be
    // stale against. The werk is still read here, but ONLY to derive which crates changed.
    if target == "canonical" {
        return deploy_canonical(home, &werk_s, role, card, &trace, landed_commit);
    }

    // serialize all system mutation under one lock.
    let _lock = lock(&werk, Duration::from_secs(180))
        .map_err(|e| died(home, role, card, &trace, "lock-timeout", e))?;
    jsonl(home, role, card, &trace, "lock.acquired", "");

    // #5060 AC2 — build once, promote. The cicd run's werk-build step already built this
    // commit and wrote its bundle; the demo installs those units and compiles nothing.
    // No bundle for HEAD, or one whose files no longer match its manifest, fails the
    // demo: it never builds instead. (Before #5060 this called werk-build a second time,
    // so the demoed binary was a different build from the one werk-test ran.)
    let built: Vec<(String, String)> = match head_bundle(&werk_s) {
        Ok((dir, entries)) => {
            jsonl(home, role, card, &trace, "deploy.bundle.read",
                &format!(",\"dir\":\"{}\",\"units\":{}", dir, entries.len()));
            demo_units_from_bundle(&entries)
        }
        Err(e) => {
            return Err(died(home, role, card, &trace, "no-bundle",
                format!("{} — run werk-build for this commit first; the demo never builds", e)));
        }
    };
    if built.is_empty() {
        // #3817 — two states, separable by the same classifiers the canonical
        // no-op (deploy_canonical, "no-service-crates") already trusts:
        //   empty because nothing buildable changed (config/docs-only card,
        //   normal since #3783's scoped build) → clean no-op, demo proceeds;
        //   empty despite buildable changes → the build broke or scoping
        //   under-built → DIE, exactly as before. The no-op must never
        //   swallow a real failure.
        let wdiff = run_env(Some(&werk_s), &[], "git",
            &["-C", &werk_s, "diff", "--name-only", "origin/main...HEAD"]).unwrap_or_default();
        if empty_summary_is_config_only(&wdiff) {
            jsonl(home, role, card, &trace, "deploy.completed",
                ",\"target\":\"werk\",\"deployed\":\"\",\"reason\":\"config-only-no-op\"");
            return Ok("nothing to deploy (config-only card) target=werk".to_string());
        }
        // #3846 (ADR-058, Jeff's option-A call 2026-08-14) — a MODEL-ONLY diff
        // (model sources changed, zero crates/TS) no longer dies here: the
        // model deploys at land (#3736, deploy_canonical), and the variant's
        // demo proves the model with athena-validate output instead of a
        // rebuilt binary. Pre-3846 this branch refused, which left every pure
        // model card with NO proving path — the dropped-proving-steps gap the
        // athena stream reconcile closes. A diff with buildable changes that
        // produced no pairs still DIES below, exactly as before.
        if empty_summary_is_model_only(&wdiff) {
            jsonl(home, role, card, &trace, "deploy.completed",
                ",\"target\":\"werk\",\"deployed\":\"\",\"reason\":\"model-only-deploys-at-land\"");
            return Ok("nothing to deploy (model-only card — model deploys at land, demo proves via athena-validate) target=werk".to_string());
        }
        return Err(died(home, role, card, &trace, "empty-summary",
            "werk-build produced no crate=cdhash pairs — nothing to deploy".to_string()));
    }
    jsonl(home, role, card, &trace, "rebuilt", &format!(",\"built\":\"{}\"", summary(&built)));

    // install + (prod) kickstart + verify, per unit, all-or-nothing.
    // #3092: dispatch by target_class so each kind (Rust service / TS service / CLI verb)
    // walks its own deploy path; no class enum on the verb's top level, just per-unit
    // dispatch (Jeff's framing: deploy all things that got built).
    // #4119 — env_up brings up the WHOLE werk environment: it creates the werk
    // store, runs athena-deploy-model over it, and posts the instance rows. It
    // takes no service name and does the same work whoever asks for it. It was
    // being called once per built TS-service unit, so a build with four of them
    // seeded the entire store four times: measured on run 11 as four identical
    // rounds at 06:44:32, 06:46:42, 06:49:05 and 06:51:17, ~2m25s each, ~100s
    // of every round spent posting 476 rows one at a time — and the fourth round
    // ran into the 600s exec wall, which is what "deploy-werk hangs" has been.
    // Collect the TS units here; bring the environment up ONCE after the loop.
    let mut ts_werk_units: Vec<String> = Vec::new();
    for (name, built_identity) in &built {
        // #3132 — classify STRUCTURALLY from the werk (no name allowlist).
        let class = target_class_in(name, &werk)?;
        match &class {
            TargetClass::RustService { svc, bin } => {
                deploy_rust_service(
                    home, &werk_s, role, card, target, &trace, name, built_identity, svc, bin,
                )?;
            }
            TargetClass::TsService { svc, dist_dir_rel, smoke_url } => {
                if target == "werk" {
                    // deferred: one env_up for all of them, after the loop
                    ts_werk_units.push(name.clone());
                } else {
                    deploy_ts_service(
                        home, &werk_s, role, card, target, &trace, name, built_identity, svc,
                        dist_dir_rel, smoke_url,
                    )?;
                }
            }
            TargetClass::CliVerb { bin } => {
                deploy_cli_verb(
                    home, &werk_s, role, card, target, &trace, name, built_identity, bin,
                )?;
            }
            TargetClass::SharedLib { name: lib, lib_dist_rel } => {
                deploy_shared_lib(
                    home, &werk_s, role, card, target, &trace, lib, built_identity, lib_dist_rel,
                )?;
            }
            TargetClass::TsPackage { name: pkg, dist_dir_rel } => {
                deploy_ts_package(
                    home, &werk_s, role, card, target, &trace, pkg, built_identity, dist_dir_rel,
                )?;
            }
        }
        let _ = register_gh(&werk_s, card, role, &trace, name, built_identity, target);
    }

    // #4925 round 3 — record what the demo slot now holds, one cdhash per binary, so the
    // land proves every binary it promotes (the record used to name one per crate: for
    // chorus-hooks the signed shim, never the daemon).
    if target == "werk" {
        let slot = demo_slot_dir(&werk_s, role);
        let mut recs: Vec<(String, String)> = Vec::new();
        for (name, _) in &built {
            let dir = werk.join(crate_rel_dir(&werk, name));
            if !dir.join("Cargo.toml").is_file() { continue; }
            for b in crate_binaries_in(&dir) {
                if let Some(h) = demo_slot_file(&slot, &b).and_then(|f| file_cdhash(&f)) {
                    recs.push((format!("{}/{}", name, b), h));
                }
            }
        }
        if !recs.is_empty() {
            jsonl(home, role, card, &trace, "deploy.demo.bins", &format!(",\"bins\":\"{}\"", summary(&recs)));
        }
    }

    // #4119 — the single environment bring-up. env_up is service-agnostic, so one
    // call covers every TS unit in ts_werk_units; the names are logged so the
    // record still says which units this bring-up stands for.
    if env_up_call_count(target, ts_werk_units.len()) == 1 {
        let canonical_root = canonical_root_path(home);
        let names = ts_werk_units.join(",");
        jsonl(home, role, card, &trace, "deploy.ts.env-up", &format!(",\"units\":\"{}\",\"count\":{}", names, ts_werk_units.len()));
        let started = crate::demo_env::env_up(role, &werk_s, &canonical_root, card, &trace)
            .map_err(|e| format!("env_up for {} failed: {}", names, e))?;
        jsonl(home, role, card, &trace, "deploy.ts.env-up-done", &format!(",\"units\":\"{}\",\"detail\":\"{}\"", names, started.replace('"', "'")));
    }

    let joined = summary(&built);
    jsonl(home, role, card, &trace, "deploy.completed", &format!(",\"target\":\"{}\",\"deployed\":\"{}\"", target, joined));
    Ok(format!("{} target={}", joined, target))
}

/// #4522 AC12 — deploy-demo for a target repo's card: the commit's bundle must hold the
/// product (werk-build builds it); its record is what the land proves. env-up starts it
/// (product_env). A bundle with no product unit is red, never "nothing to deploy" (Kade
/// 10:08: a model-only or config-only reading of the diff used to make this green).
fn deploy_product_demo(home: &Path, werk_s: &str, role: &str, card: u64, trace: &str, product: &str) -> R<String> {
    let (binary, hash) = product_env::bundled_product(werk_s)
        .map_err(|e| died(home, role, card, trace, "no-product-in-bundle", e))?;
    let name = Path::new(&binary).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    jsonl(home, role, card, trace, "deploy.demo.bins", &format!(",\"bins\":\"{}/{}={}\",\"product\":\"{}\"", product, name, hash, product));
    jsonl(home, role, card, trace, "deploy.completed",
        &format!(",\"target\":\"werk\",\"deployed\":\"{}={}\",\"product\":\"{}\"", name, hash, product));
    Ok(format!("{name}={hash} target=werk (product {product}; env-up starts it)"))
}

// === #3317 — NATIVE canonical deploy engine (absorbs bash chorus-deploy) ===
// The shell-out seam to platform/scripts/chorus-deploy is gone; install/verify/
// kickstart/smoke for canonical deploys is native Rust, driven by structural
// discovery (crate_binaries_in / target_class_in) — no KNOWN_CRATES allowlist.

/// #5060 AC4 — the bundle's dist folder and sha256 for TS package `pkg`, if it holds it.
pub fn bundle_dist(bundle: &(String, Vec<BundleEntry>), pkg: &str) -> Option<(String, String)> {
    bundle.1.iter().find(|e| e.kind == "ts" && e.name == pkg)
        .map(|e| (format!("{}/{}", bundle.0, e.rel), e.hash.clone()))
}


/// #5060 AC4 — place the bundle's dist at `dst` (an APFS clone) and refuse unless the
/// placed tree's sha256 is the bundle's. `dst` must not exist (the caller set the old
/// dist aside). On refusal the copy is removed.
pub fn promote_dist(src: &str, dst: &str, sha: &str) -> Result<(), String> {
    let o = std::process::Command::new("cp").args(["-c", "-R", src, dst]).output()
        .map_err(|e| format!("cp: {}", e))?;
    if !o.status.success() {
        return Err(format!("copy {} -> {}: {}", src, dst, String::from_utf8_lossy(&o.stderr).trim()));
    }
    let now = tree_sha(dst)?;
    if now != sha {
        let _ = fs::remove_dir_all(dst);
        return Err(format!("dist at {} hashes {}, the bundle's is {}: refused, not shipped", dst, now, sha));
    }
    Ok(())
}

/// #5060 — the bundle's file for binary `bin`, if the bundle holds it.
pub fn bundle_file(bundle: &(String, Vec<BundleEntry>), bin: &str) -> Option<String> {
    let rel = format!("rust/{}", bin);
    bundle.1.iter().find(|e| e.kind == "rust" && e.rel == rel).map(|e| format!("{}/{}", bundle.0, e.rel))
}

/// #5060 AC2 — the (unit, identity) pairs the demo installs, from a checked bundle.
/// A TS unit's bundle file name is its service path with '/' as '_'; the manifest
/// keeps the service name itself, so the pairs read exactly as werk-build's summary.
/// A crate with several binaries has one entry per binary, the signed one first;
/// the crate is one unit, named once, with that first entry's cdhash.
pub fn demo_units_from_bundle(entries: &[BundleEntry]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for e in entries {
        if !out.iter().any(|(n, _)| n == &e.name) {
            out.push((e.name.clone(), e.hash.clone()));
        }
    }
    out
}

/// #4119 — how many times the werk environment is brought up in one deploy.
///
/// env_up takes no service name and seeds the whole store, so the answer is at
/// most ONE per deploy no matter how many TS services were built. The rule this
/// replaced returned the unit COUNT, which is how a four-TS-service build spent
/// four rounds of ~2m25s re-seeding the same store into the 600s exec wall.
/// target=canonical does its own per-unit install and never calls env_up.
pub fn env_up_call_count(target: &str, ts_service_units: usize) -> usize {
    if target == "werk" && ts_service_units > 0 { 1 } else { 0 }
}

/// Card id from a commit subject ("silas: #3317 (#534)" → 3317). Bash parity:
/// first `#NNNN` wins; 0 when absent (hand-edited commits).
pub fn card_from_subject(subject: &str) -> u64 {
    let bytes = subject.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let digits: String = subject[i + 1..].chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                return digits.parse().unwrap_or(0);
            }
        }
        i += 1;
    }
    0
}

/// #3270 port — is what's now live actually origin/main? true only when HEAD is
/// neither behind nor ahead. Pure half, unit-testable.
pub fn live_main_flag(behind: u64, ahead: u64) -> &'static str {
    if behind == 0 && ahead == 0 { "true" } else { "false" }
}

/// #3517 — the one-sha invariant gate, PURE half (inc1). `deployed` = the origin/main HEAD the
/// build/deploy ran against; `landed` = the trigger's landedCommit threaded forward through
/// werk.yml. RED (false) when they differ (main advanced between trigger and build = drift) OR
/// when `landed` is EMPTY (the werk.yml capture failed → unresolvable → "unknown"=RED, never
/// silent-pass — the claimed≠verified rule at the anchor layer). The one-sha invariant is proven
/// HERE at the verify, not via a risky checkout (#2706 shared-HEAD / detached-HEAD class).
pub fn landed_commit_ok(deployed: &str, landed: &str) -> bool {
    !landed.trim().is_empty() && deployed.trim() == landed.trim()
}

/// #3517 inc2 — the running-proof verdict (the 2026-06-04 stale-daemon catcher), PURE core.
#[derive(Debug, PartialEq, Eq)]
pub enum RunVerdict {
    /// running == built — the daemon restarted onto the built file, or it's a one-shot CLI verb.
    Ok,
    /// installed != built — a broken install → rollback + Err (regardless of process state).
    Mismatch,
    /// the daemon did NOT restart since the deploy (old inode) → kickstart -k ONCE → re-decide.
    Stale,
    /// PID / start-time unresolvable → RED (the contract's "unknown" = RED).
    Unknown,
}

/// #3517 inc2 — decide whether the ACTUALLY-RUNNING binary is the one we built. macOS exposes NO
/// CLI to read a running process's in-memory cdhash: codesign reads the FILE at a path, and an
/// atomic-move install makes codesign(program-path) == built REGARDLESS of whether the daemon
/// restarted. So path-cdhash ALONE false-passes a stale (non-restarted) daemon — exactly the
/// 2026-06-04 outage. "running == built" can only be proven as (installed == built) AND (the
/// process RESTARTED onto that file). `restarted` — not the codesign — is what actually catches
/// stale. CLI verbs are one-shot (no running process) → install-verify (inc1) is their proof → Ok.
/// `restarted` is computed in the thin shell (start_epoch >= install_epoch, from LC_ALL=C
/// lstart→date-j); None = unresolvable PID → Unknown (RED). Pure so the 5 branches unit-test hard.
pub fn running_verdict(
    class_is_daemon: bool,
    built: &str,
    installed: &str,
    restarted: Option<bool>,
) -> RunVerdict {
    if !class_is_daemon {
        return RunVerdict::Ok; // one-shot CLI — no live process; install-verify already gated it
    }
    if installed != built {
        return RunVerdict::Mismatch; // broken install, regardless of the process state
    }
    match restarted {
        None => RunVerdict::Unknown,        // can't resolve the live process → RED
        Some(true) => RunVerdict::Ok,       // restarted onto the built file
        Some(false) => RunVerdict::Stale,   // did not restart = old inode = stale (06-04)
    }
}

fn live_main(root: &str) -> &'static str {
    if run_env(Some(root), &[], "git", &["-C", root, "rev-parse", "--verify", "-q", "origin/main"]).is_err() {
        return "unknown";
    }
    let count = |range: &str| -> u64 {
        run_env(Some(root), &[], "git", &["-C", root, "rev-list", "--count", range])
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(1)
    };
    live_main_flag(count("HEAD..origin/main"), count("origin/main..HEAD"))
}

/// #4710 AC4 — prod deploys only what GitHub's main holds. Borg Queen's bypass
/// 2 (10-23): a prod deploy ran from LOCAL main, so a commit made on this Mac
/// and never pushed could ship. The deploy now refuses when canonical holds a
/// commit origin/main does not, or when origin/main holds no commit for this
/// card. Pure half: `ahead` is origin/main..HEAD on canonical, `origin_subjects`
/// the subjects of origin/main's recent commits.
pub fn prod_source_verdict(ahead: u64, origin_subjects: &[&str], card: u64) -> R<()> {
    if ahead > 0 {
        return Err(format!(
            "prod-source: canonical holds {} commit(s) that origin/main does not; a prod deploy ships only what GitHub's main holds (#4710)",
            ahead
        ));
    }
    if card == 0 || !origin_subjects.iter().any(|s| card_from_subject(s) == card) {
        return Err(format!(
            "prod-source: origin/main holds no merge commit for #{}; land it first (#4710)",
            card
        ));
    }
    Ok(())
}

/// #4710 AC4 — the thin shell: fetch, then ask canonical's git.
pub fn prod_source_gate(root: &str, card: u64) -> R<()> {
    run_env(Some(root), &[], "git", &["-C", root, "fetch", "-q", "origin", "main"])
        .map_err(|e| format!("prod-source: cannot fetch origin/main, so cannot prove the deploy source: {}", e))?;
    let ahead = run_env(Some(root), &[], "git", &["-C", root, "rev-list", "--count", "origin/main..HEAD"])
        .ok().and_then(|s| s.trim().parse::<u64>().ok())
        .ok_or_else(|| "prod-source: cannot count canonical against origin/main".to_string())?;
    let log = run_env(Some(root), &[], "git", &["-C", root, "log", "-n", "200", "--format=%s", "origin/main"])
        .map_err(|e| format!("prod-source: cannot read origin/main: {}", e))?;
    let subjects: Vec<&str> = log.lines().collect();
    prod_source_verdict(ahead, &subjects, card)
}

/// #3181 port — canonical build-source must be synced BEFORE building/installing.
/// Fast-forward canonical to origin/main; REFUSE (don't force) when it can't ff
/// cleanly (ahead/diverged/dirty). No-ops without git / origin/main (can't determine
/// sync state → don't block). This was the merged≠live engine: canonical sat 13
/// commits behind and a deploy shipped a stale daemon while reporting success.
pub fn canonical_ff_sync(root: &str) -> R<()> {
    if run_env(Some(root), &[], "git", &["-C", root, "rev-parse", "--git-dir"]).is_err() {
        return Ok(());
    }
    let _ = run_env(Some(root), &[], "git", &["-C", root, "fetch", "-q", "origin", "main"]);
    if run_env(Some(root), &[], "git", &["-C", root, "rev-parse", "--verify", "-q", "origin/main"]).is_err() {
        return Ok(());
    }
    let count = |range: &str| -> u64 {
        run_env(Some(root), &[], "git", &["-C", root, "rev-list", "--count", range])
            .ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
    };
    let behind = count("HEAD..origin/main");
    let ahead = count("origin/main..HEAD");
    // #4710 AC4 — a canonical ahead of origin/main holds local-only commits;
    // it used to pass here whenever it was not also behind.
    if behind == 0 && ahead > 0 {
        return Err(format!(
            "canonical holds {} commit(s) that origin/main does not; prod builds only what GitHub's main holds. Run 'werk-sync recover'.",
            ahead
        ));
    }
    if behind == 0 {
        return Ok(());
    }
    let dirty = run_env(Some(root), &[], "git", &["-C", root, "status", "--porcelain"])
        .map(|s| !s.trim().is_empty()).unwrap_or(false);
    if ahead > 0 || dirty {
        return Err(format!(
            "canonical is {} behind origin/main but can't ff cleanly (ahead={}, dirty={}). Run 'werk-sync recover', then re-deploy.",
            behind, ahead, dirty
        ));
    }
    run_env(Some(root), &[], "git", &["-C", root, "merge", "--ff-only", "origin/main"])
        .map(|_| ())
        .map_err(|e| format!("ff to origin/main failed; run 'werk-sync recover': {}", e))
}

fn smoke_timeout() -> Duration {
    Duration::from_secs(
        env::var("CHORUS_MCP_SMOKE_TIMEOUT_S").ok().and_then(|s| s.parse().ok()).unwrap_or(30),
    )
}

/// #3375 — is this health body healthy? Pure half of the TS health smoke.
/// chorus-api answers {"status":"healthy",...}; pulse and clearing (added to the
/// same smoke by #3352) answer {"status":"ok",...}. The old check required the
/// literal "healthy" string, so both new daemons false-negatived every deploy:
/// 30s of polling against a service answering in 0.17s, then a bare "timeout"
/// refusal (blocked #3366's land 3x, 2026-06-12). Anchored on the status KEY —
/// "ok"/"healthy" elsewhere in the body must not pass (the 6.401ms substring class).
pub fn health_body_ok(body: &str) -> bool {
    let b: String = body.chars().filter(|c| !c.is_whitespace()).collect();
    b.contains("\"status\":\"healthy\"") || b.contains("\"status\":\"ok\"")
}

/// #3375 AC3 — a health-smoke timeout refusal names what it polled, the last
/// body it saw, and the last curl exit — so connection-refused (curl 7) and
/// empty-200 (curl 0, no body) are distinguishable from the refusal alone.
/// "30s timeout" with no evidence made today's false-negative undiagnosable.
pub fn health_timeout_err(
    url: &str,
    timeout: Duration,
    last_body: Option<&str>,
    last_curl_exit: Option<i32>,
) -> String {
    let exit = match last_curl_exit {
        Some(c) => format!("last curl exit: {}", c),
        None => "curl never ran".to_string(),
    };
    let seen = match last_body {
        Some(b) if !b.trim().is_empty() => {
            let snippet: String = b.trim().chars().take(160).collect();
            format!("last body: {} ({})", snippet, exit)
        }
        _ => format!("no response body ({})", exit),
    };
    format!(
        "health smoke at {} timed out after {:?} — {}. If the body looks healthy but isn't matched, the predicate is wrong (werk-deploy health_body_ok), not the service.",
        url, timeout, seen
    )
}

/// Poll a TS daemon's health endpoint until it reports healthy (#2993 port;
/// #3375 shape-tolerant predicate + evidence-carrying refusal).
fn wait_for_api_healthy(url: &str) -> R<()> {
    let deadline = Instant::now() + smoke_timeout();
    let mut last_body: Option<String> = None;
    let mut last_exit: Option<i32> = None;
    loop {
        if let Ok(out) = Command::new("curl").args(["-s", "-m", "2", url]).output() {
            last_exit = out.status.code();
            let body = String::from_utf8_lossy(&out.stdout).to_string();
            if health_body_ok(&body) {
                return Ok(());
            }
            if !body.trim().is_empty() {
                last_body = Some(body);
            }
        }
        if Instant::now() >= deadline {
            return Err(health_timeout_err(url, smoke_timeout(), last_body.as_deref(), last_exit));
        }
        sleep(Duration::from_millis(250));
    }
}

/// #3232 port — a kickstarted daemon is only up once launchctl reports running
/// AND (for com.chorus.hooks) its socket is live. The socket is the liveness the
/// 2026-06-04 outage lacked: launchctl said loaded, the socket was gone, every
/// guard was offline team-wide. Timeout env-overridable for tests.
fn wait_for_service_up(svc: &str) -> R<()> {
    let timeout = Duration::from_secs(
        env::var("CHORUS_DEPLOY_LIVENESS_TIMEOUT_S").ok().and_then(|s| s.parse().ok()).unwrap_or(15),
    );
    wait_for_liveness(svc, timeout)?;
    if svc == "com.chorus.hooks" {
        // #3665 — the daemon's socket moved to the durable run dir in #3631
        // (~/.chorus/run, never /tmp). This verifier kept the retired /tmp
        // default and FALSE-FAILED every chorus-hooks canonical deploy: the
        // daemon came up healthy on the real socket while we watched the dead
        // path, timed out, and rolled back a good deploy (#3665 land, twice).
        // Same stale-path class #3617 fixed in the alert probe — another site.
        let sock = env::var("CHORUS_HOOKS_SOCK").unwrap_or_else(|_| {
            format!(
                "{}/.chorus/run/chorus-hooks.sock",
                env::var("HOME").unwrap_or_else(|_| "/Users/jeffbridwell".to_string())
            )
        });
        let deadline = Instant::now() + timeout;
        while !Path::new(&sock).exists() {
            if Instant::now() >= deadline {
                return Err(format!("{} reports running but its socket {} never came up (the 2026-06-04 outage class)", svc, sock));
            }
            sleep(Duration::from_millis(250));
        }
    }
    Ok(())
}

/// The TS daemons bash chorus-deploy special-cased: (dir_rel, launchd svc,
/// default health URL). #4515 — the old TS MCP server (chorus-mcp) is retired;
/// a diff deleting it must not route a deploy to its gone dir. They live OUTSIDE platform/services/ and are
/// npm-built in place (no dist copy) — the canonical deploy builds them FROM
/// canonical, mirroring the bash branches 1:1.
fn ts_daemon(name: &str) -> Option<(&'static str, &'static str, String)> {
    match name {
        "chorus-api" => Some((
            "platform/api",
            "com.chorus.api",
            env::var("CHORUS_API_HEALTH_URL").unwrap_or_else(|_| "http://localhost:3340/api/chorus/health".to_string()),
        )),
        // #3352 — pulse + clearing were INVISIBLE to deploy discovery (Kade's specimen:
        // #3357's land reported deploy-success while the running pulse stayed stale;
        // the whole 2026-06-11 misdelivery fix needed a hand rebuild + kickstart).
        // Same native TS-daemon path as api: npm-built in place, kickstart, smoke.
        "pulse" => Some((
            "platform/pulse",
            "com.chorus.pulse",
            env::var("CHORUS_PULSE_HEALTH_URL").unwrap_or_else(|_| "http://localhost:3475/health".to_string()),
        )),
        "clearing" => Some((
            "directing/clearing",
            "com.chorus.clearing",
            env::var("CHORUS_CLEARING_HEALTH_URL").unwrap_or_else(|_| "http://localhost:3470/health".to_string()),
        )),
        // #4570 — Clearing v2, always on at :3472 beside the current Clearing; a
        // land that touches it builds dist in canonical (dist is gitignored) and kickstarts.
        "clearing-v2" => Some((
            "directing/clearing-v2",
            "com.chorus.clearing-v2",
            env::var("CHORUS_CLEARING_V2_HEALTH_URL").unwrap_or_else(|_| "http://localhost:3472/health".to_string()),
        )),
        _ => None,
    }
}

/// #4494 — the LaunchAgent that runs the pipelines. Restarting it kills every
/// running pipeline run, the one doing the restart included.
pub const ORCHESTRATOR: &str = "com.chorus.dagu";

/// #4494 — (restart now, restart when idle): the orchestrator always waits.
pub fn split_orchestrator(restarts: Vec<String>) -> (Vec<String>, Vec<String>) {
    restarts.into_iter().partition(|l| l != ORCHESTRATOR)
}

/// #4494 — how many runs dagu is running right now, summed over its queues
/// (`GET /api/v1/queues`). None when the body is not dagu's queue list: an
/// unreadable answer is never read as "idle".
pub fn running_runs(body: &str) -> Option<u64> {
    if !body.contains("\"queues\"") {
        return None;
    }
    let key = "\"runningCount\":";
    let mut total = 0u64;
    let mut seen = false;
    let mut rest = body;
    while let Some(i) = rest.find(key) {
        rest = &rest[i + key.len()..];
        let digits: String = rest.trim_start().chars().take_while(|c| c.is_ascii_digit()).collect();
        total += digits.parse::<u64>().ok()?;
        seen = true;
    }
    seen.then_some(total)
}

fn dagu_url() -> String {
    env::var("CHORUS_DAGU_URL").unwrap_or_else(|_| "http://127.0.0.1:8526".to_string())
}

/// #4494 — start the waiting restart in its own process group, so it outlives
/// the deploy step (and the dagu run) that started it.
fn defer_restart(home: &Path, role: &str, card: u64, trace: &str, label: &str) -> R<u32> {
    use std::os::unix::process::CommandExt;
    let exe = match env::var("WERK_DEPLOY_SELF_BIN") {
        Ok(p) if !p.trim().is_empty() => PathBuf::from(p),
        _ => env::current_exe().map_err(|e| format!("current_exe for the deferred restart failed: {}", e))?,
    };
    let log_dir = home.join("ops/logs");
    let _ = fs::create_dir_all(&log_dir);
    let log = OpenOptions::new().create(true).append(true).open(log_dir.join("werk-deploy-detached.log"))
        .map_err(|e| format!("detached log open failed: {}", e))?;
    let err_log = log.try_clone().map_err(|e| format!("detached log clone failed: {}", e))?;
    let child = Command::new(&exe)
        .args(["restart-when-idle", label, &card.to_string(), role])
        .env("CHORUS_TRACE_ID", trace)
        .stdin(std::process::Stdio::null())
        .stdout(log)
        .stderr(err_log)
        .process_group(0)
        .spawn()
        .map_err(|e| format!("deferred restart of {} could not start: {}", label, e))?;
    Ok(child.id())
}

/// #4494 — `werk-deploy restart-when-idle <label> <card> <role>`: wait until dagu
/// runs nothing, then restart <label>. Gives up loudly after six hours.
fn restart_when_idle(args: &[String]) -> R<String> {
    let label = args.first().ok_or("usage: werk-deploy restart-when-idle <label> <card> <role>")?.clone();
    let card: u64 = args.get(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let role = args.get(2).cloned().unwrap_or_else(|| "system".to_string());
    let home = PathBuf::from(env::var("CHORUS_HOME").unwrap_or_else(|_| format!("{}/CascadeProjects/chorus", env::var("HOME").unwrap_or_default())));
    let trace = env::var("CHORUS_TRACE_ID").unwrap_or_default();
    let url = format!("{}/api/v1/queues", dagu_url());
    let deadline = std::time::Instant::now() + Duration::from_secs(6 * 3600);
    while std::time::Instant::now() < deadline {
        let body = Command::new("curl").args(["-s", "-m", "5", &url]).output()
            .ok().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
        if running_runs(&body) == Some(0) {
            kickstart_prod(&label)
                .map_err(|e| format!("restart of {} failed: {}", label, e))?;
            jsonl(&home, &role, card, &trace, "deploy.restarted",
                &format!(",\"target\":\"canonical\",\"service\":\"{}\",\"reason\":\"code-changed-restarted-when-idle\"", label));
            return Ok(format!("{} restarted (dagu idle)", label));
        }
        std::thread::sleep(Duration::from_secs(20));
    }
    jsonl(&home, &role, card, &trace, "deploy.restart.abandoned",
        &format!(",\"target\":\"canonical\",\"service\":\"{}\",\"reason\":\"never-idle-in-6h\"", label));
    Err(format!("{} not restarted: dagu was never idle in 6h — restart it by hand when no run is running", label).into())
}

// #4515 — the #3320 self-deploy detach is gone: it fired only when the old TS
// MCP server deployed itself, and that server is retired.

/// #4960 (folds #4961) — a land that writes store rows deploys the card's model first. Not
/// only this diff's model: a card that landed before may have a model that never deployed
/// (#4960's first land stopped at deploy-prod), and athena-land reads every land of the
/// card, saying result=none when there is nothing. Pure.
pub fn model_before_rows(has_rows: bool) -> bool {
    has_rows
}

/// #4889 — the card's own store-write script, on every land of that card. #4977: it once ran
/// only when the land's diff touched it, so a fix-forward that changed only a helper
/// (chorus-icd-load.sh, 2026-11-15 06:05) landed "nothing to deploy" and its rows, ICD load
/// and rules never ran, while a role account cannot run them by hand (no store login). A rows
/// script is idempotent by contract (plan, SAME), and keyed on the card: another card's script
/// never runs. Pure.
pub fn land_rows_script(canon: &Path, card: u64) -> Option<PathBuf> {
    Some(canon.join(format!("platform/scripts/land-{card}-rows"))).filter(|p| p.is_file())
}

/// Run a land-rows script with --apply; Err with its last lines when it refuses or fails.
pub fn run_land_rows(script: &Path) -> R<String> {
    let o = Command::new("python3").arg(script).arg("--apply").output()
        .map_err(|e| format!("{} could not run: {}", script.display(), e))?;
    let out = format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    if !o.status.success() {
        let tail: Vec<&str> = out.lines().rev().take(3).collect();
        return Err(format!("{} --apply refused (exit {:?}): {}", script.display(), o.status.code(),
            tail.into_iter().rev().collect::<Vec<_>>().join(" | ")).into());
    }
    Ok(out)
}

/// #4511 — the packages a TS daemon runs are the ones its lockfile pins. The
/// deploy only ever ran `npm run build`, so a lock change (the 1.31.0 MCP SDK
/// security pin, #4468) never reached node_modules: canonical ran 1.29.0 for
/// days. `npm ls` exits non-zero when what is installed does not satisfy
/// package.json; then the lock is installed into a staging dir beside the live
/// tree and swapped in, so the running server never reads a half-installed
/// node_modules. `npm ls` must pass on the swapped tree, or the old tree is put
/// back and the deploy stops before the build and the restart. Returns whether
/// it reinstalled. `npm` is the binary to call (the tests hand in a fake).
pub fn ensure_installed(dir: &str, npm: &str) -> R<bool> {
    if run_env(Some(dir), &[], npm, &["ls", "--depth=0"]).is_ok() {
        return Ok(false);
    }
    let d = Path::new(dir);
    let stage = d.join(".npm-stage");
    let live = d.join("node_modules");
    let prev = d.join(".node_modules.prev");
    let _ = fs::remove_dir_all(&stage);
    fs::create_dir_all(&stage).map_err(|e| format!("cannot make {}: {}", stage.display(), e))?;
    for f in ["package.json", "package-lock.json", ".npmrc"] {
        if d.join(f).is_file() {
            fs::copy(d.join(f), stage.join(f)).map_err(|e| format!("cannot stage {}: {}", f, e))?;
        }
    }
    run_env(Some(&stage.to_string_lossy()), &[], npm, &["ci", "--no-audit", "--no-fund"])
        .map_err(|e| { let _ = fs::remove_dir_all(&stage); format!("npm ci failed for {}: {}", dir, e) })?;
    let _ = fs::remove_dir_all(&prev);
    let had_live = live.exists() || live.is_symlink();
    if had_live {
        fs::rename(&live, &prev).map_err(|e| format!("cannot move {} aside: {}", live.display(), e))?;
    }
    fs::rename(stage.join("node_modules"), &live).map_err(|e| {
        if had_live { let _ = fs::rename(&prev, &live); }
        format!("cannot swap in the new node_modules for {}: {}", dir, e)
    })?;
    let _ = fs::remove_dir_all(&stage);
    if let Err(e) = run_env(Some(dir), &[], npm, &["ls", "--depth=0"]) {
        let _ = fs::remove_dir_all(&live);
        if had_live { let _ = fs::rename(&prev, &live); }
        return Err(format!("after npm ci, what is installed in {} still does not match package.json (old tree put back): {}", dir, e));
    }
    let _ = fs::remove_dir_all(&prev);
    Ok(true)
}

/// The npm a deploy calls: CHORUS_NPM when set (tests), else npm on PATH.
fn npm_bin() -> String {
    env::var("CHORUS_NPM").unwrap_or_else(|_| "npm".to_string())
}

/// #3317 — native canonical deploy of a TS daemon (chorus-api / pulse / clearing), the
/// bash branches ported: preserve dist→dist.prev, npm-build IN canonical, kickstart
/// (warn-only, like bash), smoke-gate deploy.completed, restore dist.prev on build
/// fail. `rollback=true` restores dist.prev + kickstart + smoke instead.
fn deploy_ts_daemon_canonical(
    home: &Path, role: &str, card: u64, trace: &str, name: &str, rollback_mode: bool,
    from_bundle: Option<&(String, String)>,
) -> R<String> {
    let (dir_rel, svc, smoke_url) =
        ts_daemon(name).ok_or_else(|| format!("{} is not a TS daemon", name))?;
    let root = canonical_root_path(home);
    let dir = format!("{}/{}", root, dir_rel);
    let dist = format!("{}/dist", dir);
    let prev = format!("{}.prev", dist);
    if !Path::new(&dir).is_dir() {
        return Err(died(home, role, card, trace, "dir-not-found", format!("{} dir not found at {}", name, dir)));
    }
    let kickstart = || kickstart_prod(&svc);
    let smoke = || wait_for_api_healthy(&smoke_url);

    if rollback_mode {
        if !Path::new(&prev).is_dir() {
            return Err(format!("no dist.prev to rollback to ({} not found) — no prior deploy to restore", prev));
        }
        let _ = fs::remove_dir_all(&dist);
        fs::rename(&prev, &dist).map_err(|e| format!("restore {} → {}: {}", prev, dist, e))?;
        emit_rollback_stop(home, role, card, trace, &svc, "dist.prev restore");
        let _ = kickstart(); // bash parity: warn-only
        smoke().map_err(|e| died(home, role, card, trace, "smoke-timeout-rollback", e))?;
        emit_spine(home, "deploy.rolled_back", role, card, trace, &[("crate", name)]);
        jsonl(home, role, card, trace, "deploy.rolled_back", &format!(",\"name\":\"{}\",\"kind\":\"ts-daemon\"", name));
        return Ok(format!("{} rolled back", name));
    }

    // preserve current dist for rollback, then build from canonical source.
    if Path::new(&dist).is_dir() {
        let _ = fs::remove_dir_all(&prev);
        fs::rename(&dist, &prev).map_err(|e| format!("preserve {} → {}: {}", dist, prev, e))?;
    }
    // #4511 — install what the lock pins before building against it. A failed
    // install stops here: dist is restored and nothing is restarted.
    if let Err(e) = ensure_installed(&dir, &npm_bin()) {
        if Path::new(&prev).is_dir() {
            let _ = fs::remove_dir_all(&dist);
            let _ = fs::rename(&prev, &dist);
        }
        emit_spine(home, "deploy.failed", role, card, trace, &[("crate", name), ("reason", "npm-ci-fail"), ("failureClass", failure_class("npm-ci-fail"))]);
        return Err(died(home, role, card, trace, "npm-ci-fail", e));
    }
    // #5060 AC4 — at the land the dist is the bundle's, promoted by sha256, never rebuilt
    // by npm: the dist the tests ran and the demo served. A copy whose sha is not the
    // bundle's is refused and the prior dist put back. (A hand deploy, no bundle, still
    // builds here.)
    let placed = match from_bundle {
        Some((src, sha)) => promote_dist(src, &dist, sha).map_err(|e| ("dist-sha-mismatch", e)),
        None => run_env(Some(&dir), &[], "npm", &["run", "build"]).map(|_| ())
            .map_err(|e| ("npm-build-fail", format!("npm run build failed for {}: {}", name, e))),
    };
    if let Err((reason, e)) = placed {
        // restore disk to match the still-running prior code.
        let _ = fs::remove_dir_all(&dist);
        if Path::new(&prev).is_dir() {
            let _ = fs::rename(&prev, &dist);
        }
        emit_spine(home, "deploy.failed", role, card, trace, &[("crate", name), ("reason", reason), ("failureClass", failure_class(reason))]);
        return Err(died(home, role, card, trace, reason, e));
    }
    if let Some((_, sha)) = from_bundle {
        jsonl(home, role, card, trace, "deploy.promoted",
            &format!(",\"target\":\"canonical\",\"crate\":\"{}\",\"sha256\":\"{}\"", name, sha));
    }
    // #4895 — the smoke alone cannot tell new code from old: the running process answers
    // healthy either way. #4889's land reported pulse deploy.completed while pid 91234
    // ran the old code until the next day. The pid must change, or the land is red.
    let before = service_pid(&svc);
    let (installed, kicked) = kickstart_prod_reporting(&svc);
    if let Err(e) = smoke() {
        if matches!(installed, Ok(AgentInstall::Installed)) {
            let bootout = |l: &str| run_env(None, &[], "launchctl", &["bootout", &format!("gui/{}/{}", uid(), l)]);
            let _ = uninstall_agent(&svc, &launch_agents_dir(), &bootout);
        }
        emit_spine(home, "deploy.failed", role, card, trace, &[("crate", name), ("reason", "smoke-timeout"), ("failureClass", failure_class("smoke-timeout"))]);
        return Err(died(home, role, card, trace, "smoke-timeout", format!("{} smoke failed after deploy: {}", name, e)));
    }
    if let Err(why) = restart_verdict(before, service_pid(&svc), kicked.as_ref().err().map(String::as_str)) {
        // the old process still runs: put the disk back to match it, as the npm failures do
        if Path::new(&prev).is_dir() {
            let _ = fs::remove_dir_all(&dist);
            let _ = fs::rename(&prev, &dist);
        }
        emit_spine(home, "deploy.failed", role, card, trace, &[("crate", name), ("reason", "not-restarted"), ("failureClass", failure_class("not-restarted"))]);
        // Kade's review: a land run from a role account kickstarts in ITS gui domain, where
        // the owner's agent is not loaded; the domain is named so that cause reads at once
        return Err(died(home, role, card, trace, "not-restarted", format!("{} {} [kickstart domain gui/{}/{}]", name, why, uid(), svc)));
    }
    jsonl(home, role, card, trace, "installed", &format!(",\"name\":\"{}\",\"kind\":\"ts-daemon\",\"target\":\"canonical\"", name));
    Ok(format!("{} deployed", name))
}

/// #3317 — native canonical deploy of ONE unit (the per-crate engine that replaces
/// `chorus-deploy --target canonical <crate>`). Dispatches: TS daemons → npm-build
/// path; Rust crates → the same install/verify/kickstart path the werk slot uses
/// (deploy_rust_service / deploy_cli_verb), rooted at CANONICAL (where werk-build
/// --target canonical just built). Emits the #3270 deploy.completed envelope.
fn deploy_crate_canonical(home: &Path, role: &str, card: u64, trace: &str, name: &str,
    ts_from: Option<&(String, String)>) -> R<String> {
    let start = Instant::now();
    let root = canonical_root_path(home);
    let artifact_class;
    if ts_daemon(name).is_some() {
        deploy_ts_daemon_canonical(home, role, card, trace, name, false, ts_from)?;
        artifact_class = "ts-daemon";
    } else {
        let class = target_class_in(name, Path::new(&root))?;
        match &class {
            TargetClass::RustService { svc, bin } => {
                let built = file_cdhash(&built_binary(&root, &current_account(), bin))
                    .unwrap_or_default();
                deploy_rust_service(home, &root, role, card, "canonical", trace, name, &built, svc, bin)?;
                artifact_class = "rust-daemon";
            }
            TargetClass::CliVerb { bin } => {
                let rel = crate_rel_dir(Path::new(&root), name);
                let built = file_cdhash(&built_binary(&root, &current_account(), bin))
                    .ok_or_else(|| format!(
                        "binary missing for {} — run werk-build --target canonical first ({})",
                        name, built_binary(&root, &current_account(), bin)
                    ))?;
                deploy_cli_verb(home, &root, role, card, "canonical", trace, name, &built, bin)?;
                // #3896 — deploy the crate's OTHER binaries too. The #3895 land
                // proved the gap live: crate chorus-model's crate-named bin is the
                // RETIRED STUB, so the deploy shipped the stub and left the real
                // verb (athena-model) stale at ~/.chorus/bin — landed ≠ running.
                // Structural, not a name map: every discovered [[bin]] deploys.
                let crate_dir = Path::new(&root).join(&rel);
                for (sibling, _) in crate_binaries_with_service_in(&crate_dir, name) {
                    if sibling == *bin {
                        continue;
                    }
                    let sib_path = built_binary(&root, &current_account(), &sibling);
                    let sib_built = file_cdhash(&sib_path).ok_or_else(|| format!(
                        "binary missing for {} sibling {} — run werk-build --target canonical first ({})",
                        name, sibling, sib_path
                    ))?;
                    deploy_cli_verb(home, &root, role, card, "canonical", trace, name, &sib_built, &sibling)?;
                }
                artifact_class = "rust-cli";
            }
            other => {
                return Err(format!(
                    "canonical deploy for {:?} is not supported by the native engine yet (unit {}) — TS services/packages deploy via the in-flow path",
                    other, name
                ));
            }
        }
    }
    // #3270 — deploy.completed carries the ground-truth envelope: loaded cdhash,
    // live_main (is what's now live actually origin/main?), artifact_class.
    let commit = run_env(Some(&root), &[], "git", &["-C", &root, "rev-parse", "--short", "HEAD"])
        .map(|s| s.trim().to_string()).unwrap_or_else(|_| "unknown".to_string());
    let cdhash = match target_class_in(name, Path::new(&root)) {
        Ok(TargetClass::RustService { bin, .. }) | Ok(TargetClass::CliVerb { bin }) => {
            file_cdhash(&installed_path("canonical", role, &bin)).unwrap_or_default()
        }
        _ => String::new(),
    };
    let ms = start.elapsed().as_millis().to_string();
    emit_spine(home, "deploy.completed", role, card, trace, &[
        ("verb", "deploy"), ("step", "deploy"), ("outcome", "success"),
        ("artifact_class", artifact_class), ("commit", &commit), ("crate", name),
        ("cdhash", &cdhash), ("deploy_target", "canonical"), ("live_main", live_main(&root)),
        ("duration_ms", &ms),
    ]);
    Ok(name.to_string())
}

/// #3317 — `werk-deploy crate <name> [--rollback]`: the standalone crate-scoped
/// canonical deploy that replaces bash `chorus-deploy <crate> [--rollback]` for
/// operational callers (agent-state.sh deploy/rollback, ops by hand). ff-syncs
/// canonical first (#3181), resolves role from DEPLOY_ROLE/CHORUS_ROLE and card
/// from the latest commit subject (bash parity).
fn run_crate_mode(args: &[String]) -> R<String> {
    let name = args.iter().find(|a| !a.starts_with("--"))
        .ok_or_else(|| "usage: werk-deploy crate <name> [--rollback]".to_string())?
        .clone();
    let rollback_mode = args.iter().any(|a| a == "--rollback");
    let home = PathBuf::from(env::var("CHORUS_HOME").map_err(|_| "CHORUS_HOME not set".to_string())?);
    let root = canonical_root_path(&home);
    let role = env::var("DEPLOY_ROLE").or_else(|_| env::var("CHORUS_ROLE")).unwrap_or_else(|_| "system".to_string());
    let card = run_env(Some(&root), &[], "git", &["-C", &root, "log", "-1", "--pretty=%s"])
        .map(|s| card_from_subject(&s)).unwrap_or(0);
    let trace = resolve_trace(card);
    if !rollback_mode {
        canonical_ff_sync(&root)?;
    }
    if rollback_mode {
        if ts_daemon(&name).is_some() {
            return deploy_ts_daemon_canonical(&home, &role, card, &trace, &name, true, None);
        }
        // Rust crate: restore each binary via chorus-bin-install --rollback, then
        // kickstart + liveness when it's a service.
        let crate_dir = Path::new(&root).join(crate_rel_dir(Path::new(&root), &name));
        let cbi = chorus_bin_install_cmd(&home, &root);
        for (b, _) in crate_binaries_with_service_in(&crate_dir, &name) {
            run_env(Some(&root), &[("CHORUS_ROLE", &role)], &cbi, &["--target", "canonical", "--rollback", &b])
                .map_err(|e| format!("rollback of {} failed: {}", b, e))?;
        }
        if let Ok(TargetClass::RustService { svc, .. }) = target_class_in(&name, Path::new(&root)) {
            emit_rollback_stop(&home, &role, card, &trace, &svc, "crate rollback");
            kickstart_prod(&svc)
                .map_err(|e| format!("kickstart {} after rollback failed: {}", svc, e))?;
            wait_for_service_up(&svc)?;
        }
        emit_spine(&home, "deploy.rolled_back", &role, card, &trace, &[("crate", &name)]);
        // #4773 AC7 / AC3: post rollback manifest to door
        let bin = match target_class_in(&name, Path::new(&root)) {
            Ok(TargetClass::RustService { bin, .. }) | Ok(TargetClass::CliVerb { bin }) => bin,
            _ => name.clone(),
        };
        let machine = env::var("CHORUS_MACHINE").unwrap_or_else(|_| "library".to_string());
        let commit = run_env(Some(&root), &[], "git", &["-C", &root, "rev-parse", "--short", "HEAD"])
            .map(|s| s.trim().to_string()).unwrap_or_else(|_| "unknown".to_string());
        let _ = record_deployment(&home, card, &commit, &name, &bin, &role, &machine, true, &trace);
        return Ok(format!("{} rolled back target=canonical", name));
    }
    jsonl(&home, &role, card, &trace, "deploy.started", &format!(",\"target\":\"canonical\",\"mode\":\"crate\",\"crate\":\"{}\"", name));
    deploy_crate_canonical(&home, &role, card, &trace, &name, None)?;
    // #4773 AC3: record deployment manifest to door for binary crate in crate-mode
    if let Ok(TargetClass::RustService { bin, .. }) | Ok(TargetClass::CliVerb { bin }) = target_class_in(&name, Path::new(&root)) {
        let machine = env::var("CHORUS_MACHINE").unwrap_or_else(|_| "library".to_string());
        let commit = run_env(Some(&root), &[], "git", &["-C", &root, "rev-parse", "--short", "HEAD"])
            .map(|s| s.trim().to_string()).unwrap_or_else(|_| "unknown".to_string());
        let _ = record_deployment(&home, card, &commit, &name, &bin, &role, &machine, false, &trace);
    }
    // Witness the standalone crate deploy in the jsonl (the in-flow path writes its own
    // whole-deploy deploy.completed in deploy_canonical; this is the crate-mode analogue).
    jsonl(&home, &role, card, &trace, "deploy.completed", &format!(",\"target\":\"canonical\",\"mode\":\"crate\",\"deployed\":\"{}\"", name));
    Ok(format!("{} deployed target=canonical", name))
}

/// The card's changed SERVICE crate(s): names under `platform/services/<X>/` in the diff,
/// de-duplicated, order-stable. These are the only units a prod deploy needs to (re)build
/// #4838 — the order a land deploys in: the model door (athena-make) first, then
/// the other crates, then the TS services. A caller that learns a new door query
/// must never restart before the door that answers it (Kade 15:04: an old door
/// answers 400 to an unknown filter).
/// #4838 — the restarts split into the model door's (first, before any TS caller
/// deploys) and the rest (after, sorted as before).
pub fn split_door_restarts(restarts: Vec<String>) -> (Vec<String>, Vec<String>) {
    restarts.into_iter().partition(|l| l == "com.chorus.athena-make")
}

pub fn deploy_order(crates: &[String], ts: &[String]) -> Vec<String> {
    let door = crates.iter().filter(|c| c.as_str() == "athena-make");
    let rest = crates.iter().filter(|c| c.as_str() != "athena-make");
    door.chain(rest).chain(ts.iter()).cloned().collect()
}

/// from canonical + install — everything else on main is already built and deployed.
pub fn changed_service_crates(diff: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in diff.lines() {
        if let Some(rest) = line.trim().strip_prefix("platform/services/") {
            if let Some(name) = rest.split('/').next() {
                if !name.is_empty() && !out.iter().any(|c| c == name) {
                    out.push(name.to_string());
                }
            }
        }
    }
    out
}

/// #4491 — the changed crates in every crate home, by package name, read from
/// the tree at `root` (a product API dir is `api`; its crate is `pulse-api`).
pub fn changed_crates_in(root: &Path, diff: &str) -> Vec<String> {
    let mut out = changed_service_crates(diff);
    for line in diff.lines() {
        let Some(dir) = crate_dir_of_path(line.trim(), &|d: &str| !d.starts_with("platform/services/") && root.join(d).join("Cargo.toml").is_file())
        else { continue };
        let name = fs::read_to_string(root.join(&dir).join("Cargo.toml")).ok()
            .and_then(|t| cargo_package_name(&t))
            .unwrap_or_else(|| dir.rsplit('/').next().unwrap_or(&dir).to_string());
        if !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// #4491 — does the diff touch any crate, in any home (no tree needed).
fn touches_a_crate(diff: &str) -> bool {
    diff.lines().any(|l| crate_dir_of_path(l.trim(), &|_: &str| true).is_some())
}

#[allow(dead_code)] // only scope_declared_edges is used here
mod scope_core { include!("../../shared/scope_units.rs"); }

/// #4412 — the deployable crates plus every binary crate that path-depends,
/// directly or through another lib, on a changed lib-only crate. `edges` are
/// (provider, dependent) dir names from scope_declared_edges.
pub fn with_lib_dependents(root: &Path, crates: &[String], lib_only: &[String], edges: &[(String, String)]) -> Vec<String> {
    let mut out: Vec<String> = crates.to_vec();
    let mut seen: Vec<String> = lib_only.to_vec();
    let mut queue: Vec<String> = lib_only.to_vec();
    while let Some(lib) = queue.pop() {
        for (provider, dependent) in edges {
            if provider != &lib || seen.contains(dependent) { continue; }
            seen.push(dependent.clone());
            let dir = root.join(crate_rel_dir(root, dependent));
            if !dir.join("Cargo.toml").is_file() { continue; }
            if crate_binaries_in(&dir).is_empty() { queue.push(dependent.clone()); }
            else if !out.contains(dependent) { out.push(dependent.clone()); }
        }
    }
    out
}

/// #4446 — a file under platform/services/shared/ is not a crate: it is compiled
/// INSIDE every crate that `include!`s it. Round 2 changed shared/service_lifecycle.rs
/// and the land deployed none of its seven includers, so pair-heartbeat, crawl,
/// the hook shim and werk-test kept round 1's code. Returns the binary crates whose
/// sources name a changed shared file, sorted.
pub fn shared_includers(root: &Path, diff: &str) -> Vec<String> {
    let changed: Vec<&str> = diff.lines().map(str::trim)
        .filter(|l| l.starts_with("platform/services/shared/")).collect();
    if changed.is_empty() { return Vec::new(); }
    // #4499 — the include edges come from the one code-unit generator (the same
    // edges the crawler writes and werk-build/werk-test scope by), not a walk
    // of every crate's sources here
    let mut out: Vec<String> = Vec::new();
    for (provider, dependent) in scope_core::scope_declared_edges(root) {
        if !changed.contains(&provider.as_str()) || out.contains(&dependent) { continue; }
        let dir = root.join(crate_rel_dir(root, &dependent));
        if !crate_binaries_in(&dir).is_empty() { out.push(dependent); }
    }
    out.sort();
    out
}

/// #4446 — every installed com.chorus.* LaunchAgent as (label, plist text).
/// HOME-relative, so a test's fake HOME sees only its own fixtures.
fn installed_agents(home: &Path) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let user_home = env::var("HOME").map(PathBuf::from).unwrap_or_else(|_| home.to_path_buf());
    if let Ok(rd) = fs::read_dir(user_home.join("Library/LaunchAgents")) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            let Some(label) = n.strip_suffix(".plist") else { continue };
            if !label.starts_with("com.chorus.") || label.contains(".werk.") { continue; }
            if let Ok(t) = fs::read_to_string(e.path()) { out.push((label.to_string(), t)); }
        }
    }
    out.sort();
    out
}

/// #4446 — is this LaunchAgent always on? A `KeepAlive` that is anything but
/// `<false/>` (true, or a condition dict like share-guard's) keeps it running, so
/// it holds the code it started with until something restarts it.
pub fn plist_is_daemon(plist: &str) -> bool {
    match plist.find("<key>KeepAlive</key>") {
        Some(i) => !plist[i + "<key>KeepAlive</key>".len()..].trim_start().starts_with("<false/>"),
        None => false,
    }
}

/// #4446 — what a LaunchAgent runs, as repo paths ("platform/scripts/x.js") and
/// installed binaries ("bin:athena-make"). Read from its ProgramArguments and,
/// one level down, from the text of any script it starts: a wrapper names the
/// real program (share-guard-wrapper.sh → chorus-share-guard.py, the eventloop
/// worker → platform/api/dist/eventloop-probe.js, athena-make-launch.sh →
/// ~/.chorus/bin/athena-make). A dist .js also names its src .ts.
pub fn daemon_refs(plist: &str, root: &str, read: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    const TOPS: [&str; 5] = ["platform/", "directing/", "designing/", "config/", "roles/"];
    fn norm(tok: &str, out: &mut Vec<String>) {
        let tok = tok.trim_matches(|c: char| c == '"' || c == '\'' || c == '(' || c == ')' || c == ';');
        if let Some(i) = tok.find(".chorus/bin/") {
            let name = tok[i + ".chorus/bin/".len()..].split(|c: char| c == '"' || c == '\'' || c.is_whitespace()).next().unwrap_or("");
            if !name.is_empty() { out.push(format!("bin:{}", name)); }
            return;
        }
        let Some(i) = TOPS.iter().filter_map(|t| tok.find(t)).min() else { return };
        let rel = tok[i..].split(|c: char| c == '"' || c == '\'' || c.is_whitespace() || c == '}').next().unwrap_or("").to_string();
        if rel.is_empty() || rel.ends_with('/') { return; }
        if let Some(r) = rel.strip_suffix(".js") {
            if let Some((pkg, file)) = r.split_once("/dist/") { out.push(format!("{}/src/{}.ts", pkg, file)); }
        }
        out.push(rel);
    }
    let mut args: Vec<String> = Vec::new();
    if let Some(start) = plist.find("<key>ProgramArguments</key>") {
        let rest = &plist[start..];
        let end = rest.find("</array>").unwrap_or(rest.len());
        let mut r = &rest[..end];
        while let Some(i) = r.find("<string>") {
            let after = &r[i + 8..];
            let j = after.find("</string>").unwrap_or(after.len());
            args.push(after[..j].to_string());
            r = &after[j..];
        }
    }
    let mut out: Vec<String> = Vec::new();
    for a in &args {
        for tok in a.split_whitespace() { norm(tok, &mut out); }
        if a.starts_with('/') && (a.ends_with(".sh") || !a.contains('.')) && !a.contains("/.chorus/bin/") {
            if let Some(text) = read(a) {
                for line in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
                    for tok in line.split_whitespace() { norm(tok, &mut out); }
                }
            }
        } else if a.contains("/.chorus/bin/") && a.ends_with(".sh") {
            if let Some(text) = read(a) {
                for line in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
                    for tok in line.split_whitespace() { norm(tok, &mut out); }
                }
            }
        }
    }
    // one level of imports: a service's own file is rarely what a land changes —
    // the helper it requires is (eventloop-probe.js → chorus-sdk/lifecycle,
    // chorus-share-guard.py → lib/service_lifecycle.py)
    let direct: Vec<String> = out.clone();
    for rel in &direct {
        let Some(text) = read(&format!("{}/{}", root, rel)) else { continue };
        for imp in imports_of(rel, &text) {
            if read(&format!("{}/{}", root, imp)).is_some() { out.push(imp); }
        }
    }
    let mut seen = Vec::new();
    out.retain(|r| if seen.contains(r) { false } else { seen.push(r.clone()); true });
    out
}

/// #4446 — the repo files a JS/TS or Python file imports by a relative path,
/// as candidates (the caller keeps those that exist). `node:` and package
/// imports are not ours and are skipped.
pub fn imports_of(rel: &str, text: &str) -> Vec<String> {
    let dir = rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    let join = |base: &str, spec: &str| -> String {
        let mut parts: Vec<&str> = if base.is_empty() { vec![] } else { base.split('/').collect() };
        for seg in spec.split('/') {
            match seg { "." | "" => {}, ".." => { parts.pop(); }, s => parts.push(s) }
        }
        parts.join("/")
    };
    let mut out = Vec::new();
    if rel.ends_with(".py") {
        for line in text.lines().map(|l| l.trim()) {
            let m = line.strip_prefix("from ").and_then(|r| r.split_whitespace().next())
                .or_else(|| line.strip_prefix("import ").and_then(|r| r.split(|c: char| c == ',' || c.is_whitespace()).next()));
            if let Some(m) = m {
                if m.starts_with('.') || m.is_empty() { continue; }
                let f = m.replace('.', "/");
                out.push(join(dir, &format!("{}.py", f)));
                out.push(join(dir, &format!("lib/{}.py", f)));
            }
        }
    } else if rel.ends_with(".js") || rel.ends_with(".ts") {
        for line in text.lines() {
            for key in ["require(", "from ", "import "] {
                let mut rest = line;
                while let Some(i) = rest.find(key) {
                    rest = &rest[i + key.len()..];
                    let q = rest.trim_start();
                    let Some(qc) = q.chars().next().filter(|c| *c == '\'' || *c == '"') else { continue };
                    let body = &q[1..];
                    let Some(end) = body.find(qc) else { continue };
                    let spec = &body[..end];
                    if !spec.starts_with('.') { continue; }
                    let base = join(dir, spec);
                    for ext in ["", ".js", ".ts", "/index.js", "/index.ts"] { out.push(format!("{}{}", base, ext)); }
                }
            }
        }
    }
    out
}

/// #4446 — the always-on services still running code this land changed: their
/// program (or the script it starts) is in the diff, or they run an installed
/// binary of a crate this deploy rebuilt. `skip` holds the labels the deploy
/// already restarts itself (each crate's own service, the TS daemons). Seven
/// services (bridge-subscribers, share-guard, eventloop-probe, the staging
/// athena-make) sat on old code for days because nothing restarted them.
pub fn daemons_on_changed_code(plists: &[(String, String)], root: &str, diff: &str, bins: &[String], skip: &[String],
                               read: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let changed: Vec<&str> = diff.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    let mut out: Vec<String> = Vec::new();
    for (label, text) in plists {
        if skip.contains(label) || !plist_is_daemon(text) { continue; }
        let hit = daemon_refs(text, root, read).iter().any(|r| match r.strip_prefix("bin:") {
            Some(b) => bins.iter().any(|x| x == b || format!("{}-bin", x) == b),
            None => changed.contains(&r.as_str()),
        });
        if hit && !out.contains(label) { out.push(label.clone()); }
    }
    out.sort();
    out
}

/// #3638 — split a changed-crate list into (deployable, lib-only). A LIB-ONLY crate
/// (Cargo.toml present, `crate_binaries_in` empty — e.g. werk-teardown, #3431) emits
/// no binaries, so deploy_crate_canonical's werk-* CliVerb short-circuit would demand
/// a target/release binary that cannot exist (the exact #3638 land failure). Lib-only
/// crates ship through their dependents' builds; the skip is witnessed by the caller.
/// A MISSING crate dir stays deployable so deploy's own error names it honestly.
pub fn partition_lib_only(root: &Path, crates: &[String]) -> (Vec<String>, Vec<String>) {
    let mut deployable = Vec::new();
    let mut lib_only = Vec::new();
    for c in crates {
        let dir = root.join(crate_rel_dir(root, c));
        // #3821 fallout — a platform/services dir that EXISTS but has no
        // Cargo.toml (shared/: source-include files compiled INSIDE their
        // includers) is not a crate and can never deploy; it rides with
        // lib_only (skipped, named). A dir that does NOT exist stays
        // deployable so deploy's own error names the miss loudly (the prior
        // pin below) — existence is what separates "include dir" from "typo".
        if dir.is_dir() && !dir.join("Cargo.toml").is_file() {
            lib_only.push(c.clone());
        } else if dir.join("Cargo.toml").is_file() && crate_binaries_in(&dir).is_empty() {
            lib_only.push(c.clone());
        } else {
            deployable.push(c.clone());
        }
    }
    (deployable, lib_only)
}

/// #3243 — the card's changed TS SERVICES: chorus-api (`platform/api`), pulse and
/// clearing. #4515 — the retired TS MCP server is no longer one.
/// These live OUTSIDE `platform/services/`, so `changed_service_crates`
/// misses them — the merged≠live hole that made #3239 (env-up forward) and #3241 (the old act pipeline tool)
/// merge to main but stay un-deployed until a manual deploy. They are npm-built in place
/// (dist + kickstart), NOT by `werk-build` (target/release), so deploy_canonical routes
/// them to the native TS-daemon path (#3317) and skips the werk-build step.
pub fn changed_ts_services(diff: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |name: &str| {
        if !out.iter().any(|c| c == name) {
            out.push(name.to_string());
        }
    };
    for line in diff.lines() {
        let l = line.trim();
        if l.starts_with("platform/api/") {
            add("chorus-api");
        } else if l.starts_with("platform/pulse/") {
            // #3352 — see ts_daemon: pulse/clearing join the discovery so a merged
            // change actually deploys (the merged-but-stale class, 3 specimens today).
            add("pulse");
        } else if l.starts_with("directing/clearing/") {
            add("clearing");
        } else if l.starts_with("directing/clearing-v2/") {
            add("clearing-v2");
        }
    }
    out
}

/// #3736 — model sources whose landed change requires the governed model deploy.
/// The MODEL_SET/SECURITY_SET homes are `roles/<role>/ontology/*.ttl` (chorus.ttl,
/// security-model-3618.ttl, domains-*.ttl, board-3654.ttl, werk-domains.ttl, …).
/// A .ttl elsewhere (e.g. platform/api/src/sparql/shapes.ttl) is NOT a model source
/// and must not trigger a deploy. PURE — unit-tested, negative-proven.
/// #4432 — there are no instance-seed homes: rows live in the store (Jeff 2026-10-06).
// #4186 — ONE home for the model predicate (shared/model_scope.rs); athena-deploy
// `scope` and both workflows read the same definition, so the rule cannot drift.
mod model_scope { include!("../../shared/model_scope.rs"); }
pub use model_scope::{changed_model_sources, is_model_source};

/// #3736 — read the store's model stamp (single-request truth): which commit the live
/// ontology graph's model was deployed from. Empty string = no stamp / store unreachable
/// (both fail the gate via landed_commit_ok's non-empty rule on pipeline lands).
// #4186 — read_model_stamp moved to athena.yml's prove leg (the store attests deployedFromCommit there).

/// #3222 — target=canonical: build the card's crate(s) from CANONICAL ff-synced to
/// origin/main (werk-build --target canonical --only), then install/verify/kickstart each
/// via the native engine (deploy_crate_canonical, #3317). The werk is read ONLY to
/// derive which crates changed (merge-base diff — survives the squash-merge: the merge-base
/// is the stable fork point even after origin/main moves ahead). NOTHING is built from the
/// werk: prod binaries are structurally a build of main (the merged≠live fix).
/// #4494 — may prod ship the demo's binary? Only when every input has the same
/// git tree in the card's werk (`werk`) and on main (`main`): then the demo
/// built exactly what main holds. One differing input — another card moved the
/// crate under this one — and prod builds from main, so no change is dropped
/// (Silas, 2026-10-11 09:19; #3517's one-sha rule holds). Pure.
pub fn may_promote(werk: &[(String, String)], main: &[(String, String)]) -> bool {
    !werk.is_empty() && werk.len() == main.len()
        && werk.iter().zip(main).all(|((p1, t1), (p2, t2))| p1 == p2 && !t1.is_empty() && t1 == t2)
}

/// #5018 — may the land install this crate's promoted binaries? Only when they are the
/// build the demo proved: one of the crate's built files has the demo's cdhash for the
/// crate (the demo records one binary per crate — chorus-hooks records the shim — so any
/// of the crate's files may be the one). #4555's land promoted run 8's werk-test
/// (ed73d4f9) while Jeff's demo was run 9's (ec8ee06a), warned, and went green.
#[derive(Debug, PartialEq, Eq)]
pub enum PromoteVerdict {
    /// a file is the demo's binary: ship, with that cdhash
    Ship(String),
    /// the files are not the demo's binary: the land stops before anything is copied
    Refuse { demo: String, file: String },
    /// no demo cdhash recorded for the crate: ship and report it unverified (#3316)
    Unverified(String),
    /// no file's cdhash could be read: rebuild from main rather than ship blind
    Unreadable,
}

/// #5018 — the verdict for crate `krate` whose built files have cdhashes `files`. Pure.
pub fn promote_verdict(demo: &[(String, String)], krate: &str, files: &[Option<String>]) -> PromoteVerdict {
    let read: Vec<&String> = files.iter().flatten().collect();
    let Some(first) = read.first() else { return PromoteVerdict::Unreadable };
    match demo.iter().find(|(c, _)| c == krate) {
        None => PromoteVerdict::Unverified((*first).clone()),
        Some((_, d)) if read.iter().any(|h| *h == d) => PromoteVerdict::Ship(d.clone()),
        Some((_, d)) => PromoteVerdict::Refuse { demo: d.clone(), file: read.iter().map(|h| h.as_str()).collect::<Vec<_>>().join("/") },
    }
}

/// #5018 — every candidate crate's verdict, decided before anything is copied: one Refuse
/// stops the whole land (Err names the crate and both cdhashes), so no crate of a refused
/// land reaches canonical's build folder or an install. Pure.
pub fn promote_plan(demo: &[(String, String)], candidates: &[(String, Vec<Option<String>>)])
    -> Result<Vec<(String, PromoteVerdict)>, String> {
    let named: Vec<PromoteCandidate> = candidates.iter()
        .map(|(c, f)| (c.clone(), f.iter().map(|h| (String::new(), h.clone())).collect()))
        .collect();
    promote_plan_bins(demo, &[], &named)
}

/// #4925 round 3 — a crate's files to promote: (crate, [(binary, cdhash)]).
pub type PromoteCandidate = (String, Vec<(String, Option<String>)>);

/// #4925 round 3 — the demo's per-binary record: the `crate/bin=cdhash` pairs of the last
/// `deploy.demo.bins` event written after the card's last `rebuilt` event (the demo that ran).
/// Empty for a demo older than the record, which then keeps the crate-level rule. Pure.
pub fn demo_bin_cdhashes(jsonl_content: &str, card: u64) -> Vec<(String, String)> {
    let key = format!("\"card_id\":{},", card);
    let mut out = Vec::new();
    for l in jsonl_content.lines().filter(|l| l.contains(&key)) {
        if l.contains("\"event\":\"rebuilt\"") {
            out.clear();
        } else if l.contains("\"event\":\"deploy.demo.bins\"") {
            if let Some(rest) = l.find("\"bins\":\"").map(|s| &l[s + "\"bins\":\"".len()..]) {
                out = rest.find('"').map(|e| parse_build_summary(&rest[..e])).unwrap_or_default();
            }
        }
    }
    out
}

/// #4925 round 3 — the verdict for crate `krate` whose demo-slot files are `files`
/// (binary, cdhash). When the demo recorded the crate's binaries one by one, every
/// recorded binary must match its own record (the chorus-hooks daemon is proven, not
/// only the signed shim); a binary the demo slot never held has no record and is not
/// judged. A demo with no per-binary record keeps #5018's crate-level rule. Pure.
pub fn promote_verdict_bins(demo: &[(String, String)], demo_bins: &[(String, String)], krate: &str,
    files: &[(String, Option<String>)]) -> PromoteVerdict {
    let prefix = format!("{krate}/");
    let hashes: Vec<Option<String>> = files.iter().map(|(_, h)| h.clone()).collect();
    if !demo_bins.iter().any(|(k, _)| k.starts_with(&prefix)) {
        return promote_verdict(demo, krate, &hashes);
    }
    if hashes.iter().all(Option::is_none) {
        return PromoteVerdict::Unreadable;
    }
    let mut judged = 0;
    for (bin, h) in files {
        let Some((_, rec)) = demo_bins.iter().find(|(k, _)| *k == format!("{prefix}{bin}")) else { continue };
        judged += 1;
        if h.as_deref() != Some(rec.as_str()) {
            return PromoteVerdict::Refuse { demo: format!("{bin} {rec}"),
                file: format!("{bin} {}", h.as_deref().unwrap_or("unreadable")) };
        }
    }
    if judged == 0 {
        return PromoteVerdict::Refuse { demo: format!("{krate}: no binary of the crate in the record"),
            file: hashes.iter().flatten().cloned().collect::<Vec<_>>().join("/") };
    }
    let crate_level = demo.iter().find(|(c, _)| c == krate).map(|(_, d)| d.clone())
        .filter(|d| hashes.iter().any(|h| h.as_deref() == Some(d.as_str())));
    PromoteVerdict::Ship(crate_level.unwrap_or_else(|| hashes.iter().flatten().next().cloned().unwrap_or_default()))
}

/// #4925 round 3 — promote_plan over named binaries and the per-binary record. Pure.
pub fn promote_plan_bins(demo: &[(String, String)], demo_bins: &[(String, String)],
    candidates: &[PromoteCandidate]) -> Result<Vec<(String, PromoteVerdict)>, String> {
    let mut plan = Vec::new();
    for (c, files) in candidates {
        match promote_verdict_bins(demo, demo_bins, c, files) {
            PromoteVerdict::Refuse { demo: d, file: f } => return Err(promote_refusal(c, &d, &f)),
            v => plan.push((c.clone(), v)),
        }
    }
    Ok(plan)
}

/// #5018 — the land's stop line for a refused promote: names the crate and both cdhashes. Pure.
pub fn promote_refusal(krate: &str, demo: &str, file: &str) -> String {
    format!("{krate}: the binary the land would install (cdhash {file}) is not the one the demo proved \
(cdhash {demo}); nothing copied or installed. Run the card again so the demo and the land read one build.")
}

/// #4925 round 3 — the role's demo slot: WERK_<ROLE>_BIN when set (installed_path's
/// rule), else `<werk_base>/<role>-bin`, the werk's sibling (the land's env has no slot var).
pub fn demo_slot_dir(werk_s: &str, role: &str) -> PathBuf {
    match env::var(werk_slot_var(role)) {
        Ok(s) if !s.is_empty() => PathBuf::from(s),
        _ => Path::new(werk_s).parent().unwrap_or(Path::new("/")).join(format!("{}-bin", role)),
    }
}

/// #4925 round 3 — the file the demo ran for binary `bin`: the slot's, past a launcher to
/// its Mach-O (`<bin>-bin`, #4773). None when the slot holds no such binary.
pub fn demo_slot_file(slot: &Path, bin: &str) -> Option<String> {
    let p = slot.join(bin);
    p.is_file().then(|| resolve_binary_target_path(&p.to_string_lossy()))
}

/// #4494 — split the card's crates into (promoted pairs, crates to rebuild).
/// A promoted crate's binaries are cloned (cp -c) from the werk into
/// canonical's target/release, where the install path already reads them.
fn promote_crates(home: &Path, werk_s: &str, role: &str, card: u64, trace: &str, canon: &Path, crates: &[String],
    demo: &[(String, String)], demo_bins: &[(String, String)], bundle: &(String, Vec<BundleEntry>)) -> R<(Vec<(String, String)>, Vec<String>)> {
    let mut promoted = Vec::new();
    let mut rebuild = Vec::new();
    let tree = |rev: &str, p: &str| run_env(Some(werk_s), &[], "git", &["-C", werk_s, "rev-parse", &format!("{}:{}", rev, p)])
        .map(|s| s.trim().to_string()).unwrap_or_default();
    let account = current_account();
    // #4925 round 3 copied from the demo's slot because a later cargo build relinked
    // target ad hoc. #5060: the bundle is that build, frozen, so the files come from it.
    // phase 1: which crates may promote, and each one's built files with their cdhashes
    let mut candidates: Vec<PromoteCandidate> = Vec::new();
    let mut files: Vec<(Vec<String>, Vec<String>)> = Vec::new();
    for c in crates {
        let rel = crate_rel_dir(Path::new(werk_s), c);
        let manifest = fs::read_to_string(Path::new(werk_s).join(&rel).join("Cargo.toml")).unwrap_or_default();
        let inputs = build_inputs(&rel, &manifest);
        let werk_trees: Vec<(String, String)> = inputs.iter().map(|p| (p.clone(), tree("HEAD", p))).collect();
        let main_trees: Vec<(String, String)> = inputs.iter().map(|p| (p.clone(), tree("origin/main", p))).collect();
        let bins = crate_binaries_in(&Path::new(werk_s).join(&rel));
        // #5060 — the files shipped are the commit's bundle: the one build the tests ran
        // and the demo installed. A binary the bundle lacks is not shipped from anywhere else.
        let built: Vec<String> = bins.iter()
            .map(|b| bundle_file(bundle, b).unwrap_or_default())
            .collect();
        let ready = !bins.is_empty() && built.iter().all(|b| !b.is_empty() && Path::new(b).is_file());
        if !(ready && may_promote(&werk_trees, &main_trees)) {
            let why = if !ready { "not-in-bundle" } else { "main-moved-under-the-crate" };
            jsonl(home, role, card, trace, "deploy.rebuild",
                &format!(",\"target\":\"canonical\",\"crate\":\"{}\",\"reason\":\"{}\"", c, why));
            rebuild.push(format!("{} ({})", c, why));
            continue;
        }
        candidates.push((c.clone(), bins.iter().zip(&built).map(|(b, f)| (b.clone(), file_cdhash(f))).collect()));
        files.push((bins, built));
    }
    // #5018 — match or stop, for every crate, before anything is copied
    let plan = promote_plan_bins(demo, demo_bins, &candidates).map_err(|why| {
        if let Some((c, d, f)) = refused_parts(demo, demo_bins, &candidates) {
            jsonl(home, role, card, trace, "deploy.cdhash.diverged",
                &format!(",\"crate\":\"{}\",\"demo\":\"{}\",\"prod\":\"{}\",\"stage\":\"promote\"", c, d, f));
            emit_spine(home, "deploy.cdhash.diverged", role, card, trace, &[("crate", &c), ("demo", &d), ("prod", &f)]);
        }
        died(home, role, card, trace, "promote-not-demo", why)
    })?;
    // phase 2: copy the shipped crates into canonical's build folder
    let dst_dir = Path::new(&account_target_dir(&canon.to_string_lossy(), &account)).join("release");
    let _ = fs::create_dir_all(&dst_dir);
    for ((c, verdict), (bins, built)) in plan.into_iter().zip(files) {
        let h = match verdict {
            PromoteVerdict::Ship(h) => h,
            PromoteVerdict::Unverified(h) => {
                jsonl(home, role, card, trace, "deploy.cdhash.unverified",
                    &format!(",\"crate\":\"{}\",\"reason\":\"no-demo-cdhash-for-crate\"", c));
                h
            }
            _ => {
                jsonl(home, role, card, trace, "deploy.rebuild",
                    &format!(",\"target\":\"canonical\",\"crate\":\"{}\",\"reason\":\"cdhash-unreadable\"", c));
                rebuild.push(format!("{} (cdhash-unreadable)", c));
                continue;
            }
        };
        let mut ok = true;
        for (b, src) in bins.iter().zip(&built) {
            let dst = dst_dir.join(b);
            let tmp = dst_dir.join(format!(".{}.promoting", b));
            let _ = fs::remove_file(&tmp);
            ok &= run_env(None, &[], "cp", &["-c", src, &tmp.to_string_lossy()]).is_ok()
                && fs::rename(&tmp, &dst).is_ok();
        }
        if ok {
            jsonl(home, role, card, trace, "deploy.promoted",
                &format!(",\"target\":\"canonical\",\"crate\":\"{}\",\"cdhash\":\"{}\"", c, h));
            promoted.push((c, h));
        } else {
            jsonl(home, role, card, trace, "deploy.rebuild",
                &format!(",\"target\":\"canonical\",\"crate\":\"{}\",\"reason\":\"promote-copy-failed\"", c));
            rebuild.push(format!("{} (promote-copy-failed)", c));
        }
    }
    Ok((promoted, rebuild))
}

/// #5018 — the refused crate's (name, demo cdhash, file cdhashes), for the stop's event.
fn refused_parts(demo: &[(String, String)], demo_bins: &[(String, String)],
    candidates: &[PromoteCandidate]) -> Option<(String, String, String)> {
    candidates.iter().find_map(|(c, f)| match promote_verdict_bins(demo, demo_bins, c, f) {
        PromoteVerdict::Refuse { demo: d, file } => Some((c.clone(), d, file)),
        _ => None,
    })
}

fn deploy_canonical(home: &Path, werk_s: &str, role: &str, card: u64, trace: &str, landed_commit: Option<&str>) -> R<String> {
    prod_source_gate(&canonical_root_path(home), card)
        .map_err(|e| died(home, role, card, trace, "prod-source", e))?;
    let _ = run_env(Some(werk_s), &[], "git", &["-C", werk_s, "fetch", "-q", "origin", "main"]);
    let base = run_env(Some(werk_s), &[], "git", &["-C", werk_s, "merge-base", "origin/main", "HEAD"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let range = if base.is_empty() { "origin/main..HEAD".to_string() } else { format!("{}..HEAD", base) };
    let diff = run_env(Some(werk_s), &[], "git", &["-C", werk_s, "diff", "--name-only", &range])
        .unwrap_or_default();
    // #3638 — lib-only changed crates (werk-teardown class) are partitioned out with a
    // witnessed skip: they emit no binary, and sending them to deploy_crate_canonical
    // dies on a phantom target/release path (this card's own first land failure).
    let all_crates = changed_crates_in(Path::new(werk_s), &diff);
    let (crates, lib_only) = partition_lib_only(Path::new(&canonical_root_path(home)), &all_crates);
    for c in &lib_only {
        jsonl(home, role, card, trace, "deploy.skipped",
            &format!(",\"target\":\"canonical\",\"crate\":\"{}\",\"reason\":\"lib-only-crate\"", c));
    }
    // #4412 — a lib-only crate ships THROUGH its dependents, so they deploy too.
    // chorus-oidc changed on #4412 and athena-make, which links it, was never
    // rebuilt: the live door kept refusing the token the card was built to accept.
    let canon = PathBuf::from(canonical_root_path(home));
    let edges = scope_core::scope_declared_edges(&canon);
    let crates = with_lib_dependents(&canon, &crates, &lib_only, &edges);
    for c in crates.iter().filter(|c| !all_crates.contains(c)) {
        jsonl(home, role, card, trace, "deploy.dependent.added",
            &format!(",\"target\":\"canonical\",\"crate\":\"{}\",\"reason\":\"links-a-changed-lib\"", c));
    }
    // #4446 — a changed shared/ file ships through every crate that include!s it.
    let mut crates = crates;
    for c in shared_includers(&canon, &diff) {
        if crates.contains(&c) { continue; }
        jsonl(home, role, card, trace, "deploy.dependent.added",
            &format!(",\"target\":\"canonical\",\"crate\":\"{}\",\"reason\":\"includes-a-changed-shared-file\"", c));
        crates.push(c);
    }
    // #3243 — TS services (chorus-api at platform/api, pulse, clearing) live
    // OUTSIDE platform/services/, so changed_service_crates misses them. They are npm-built
    // in place by the native TS-daemon path (#3317), WITHOUT a werk-build step.
    let ts = changed_ts_services(&diff);

    // #3736 — the land deploys the MODEL, not just code. A model-only card used to fall
    // into the no-op branch below ("no-service-crates") and land green-but-inert: #3735
    // merged clean, board Done, live chorus:security unchanged until a HAND-RUN deploy.
    let model_files = changed_model_sources(&diff);

    // #3785 — BLOCKING allow-set gate. A deploy that would leave the doors
    // reading an empty allow-set is refused before it commits.
    //
    // athena-make already warned about this at boot on 2026-08-06 — "Principal
    // allow-set is EMPTY" — and the warning went to stderr while nobody was
    // reading it. The symptom surfaced minutes later as a human being told he
    // was not on the team list, three steps from the cause. A warning is not a
    // gate; this refuses.
    //
    // Scoped to deploys that touch identity: the gate asks the STORE what the
    // door would resolve, so running it on every docs card would be noise that
    // teaches people to ignore it.
    if touches_identity(&diff) {
        let gate = format!("{}/platform/scripts/chorus-allow-set-gate", canonical_root_path(home));
        match run_env(Some(werk_s), &[], "bash", &[&gate]) {
            Ok(out) => jsonl(home, role, card, trace, "deploy.allow_set_gate.passed",
                &format!(",\"detail\":\"{}\"", out.trim().replace('"', "'"))),
            Err(e) => {
                // #3788 — classified, not naked. A failure emit without a
                // failureClass cannot be grouped or alerted on, so it becomes a
                // line someone reads once and never aggregates — which is how
                // the empty-allow-set warning went unnoticed on 2026-08-06.
                jsonl(home, role, card, trace, "deploy.allow_set_gate.refused",
                    &format!("{},\"reason\":\"{}\"", fail_extra("allow-set-gate"),
                        e.to_string().replace('"', "'")));
                return Err(format!(
                    "allow-set gate REFUSED — deploying would leave every door failing closed, \
                     for everyone, including whoever would fix it. {}", e).into());
            }
        }
    }

    // #4915 — the repo root's packages (the review and lint tools: dependency-cruiser,
    // eslint) are what the root lock pins. Only a TS daemon's dir was ever installed,
    // so the root sat on its 10-10 tree: #4889 added dependency-cruiser and the
    // architecture review's depcruise was missing in prod (nightly 11-06, exit 127).
    // A no-op when `npm ls` already passes; a failed install stops the land.
    match ensure_installed(&canon.to_string_lossy(), &npm_bin()) {
        Ok(true) => jsonl(home, role, card, trace, "deploy.root_installed", ",\"target\":\"canonical\""),
        Ok(false) => {}
        Err(e) => {
            emit_spine(home, "deploy.failed", role, card, trace, &[("reason", "npm-ci-fail"), ("failureClass", failure_class("npm-ci-fail"))]);
            return Err(died(home, role, card, trace, "npm-ci-fail", e));
        }
    }

    // #4446 — always-on services whose code this land changed, restarted after the
    // installs below (a script daemon has nothing to install: canonical IS its code).
    let bins: Vec<String> = crates.iter()
        .flat_map(|c| crate_binaries_in(&canon.join(crate_rel_dir(&canon, c))))
        .collect();
    let skip: Vec<String> = crates.iter().chain(ts.iter()).map(|c| service_for_crate(c)).collect();
    let restarts = daemons_on_changed_code(&installed_agents(home), &canon.to_string_lossy(), &diff, &bins, &skip,
        &|p: &str| fs::read_to_string(p).ok());

    if crates.is_empty() && ts.is_empty() && model_files.is_empty() && restarts.is_empty()
        && land_rows_script(&canon, card).is_none() {
        // Docs/config-only card — no service and no model to deploy for prod. Clean no-op
        // so the acp chain proceeds (mirrors werk-build's no-build-units case).
        jsonl(home, role, card, trace, "deploy.completed",
            ",\"target\":\"canonical\",\"deployed\":\"\",\"reason\":\"no-service-crates\"");
        return Ok("nothing to deploy (no service crates or model sources changed) target=canonical".to_string());
    }

    // Build the card's RUST crate(s) from canonical@origin/main — the one structural build
    // tool, crate-scoped so a prod deploy never rebuilds the whole tree (no full-repo tsc at
    // acp, no coupling the card's deploy to unrelated crates' health on main). TS services are
    // NOT built here — the native TS-daemon path npm-builds them from canonical below (#3317).
    let mut prod_hashes: Vec<(String, String)> = Vec::new();
    // #4494 — build once: a crate whose inputs are the same in the werk and on
    // main ships the binary the demo ran; any other crate builds from main.
    let record = fs::read_to_string(home.join("ops/logs/werk-deploy.jsonl")).unwrap_or_default();
    let demo = demo_cdhashes(&record, card);
    let demo_bins = demo_bin_cdhashes(&record, card);
    // #5065 AC1 — every binary the land installs, with the bundle's cdhash for it: read
    // back after the installs and restarts, before deploy.completed and the Deployment rows
    let mut land_bins: installed_gate::Expected = Vec::new();
    // #5060 AC2 — deploy-prod ships the commit's bundle and builds nothing. No bundle
    // for the werk's commit refuses the land before anything is copied.
    if !crates.is_empty() {
        let bundle = head_bundle(werk_s).map_err(|e| died(home, role, card, trace, "no-bundle",
            format!("{} — deploy-prod ships the tested build and never builds; nothing installed", e)))?;
        jsonl(home, role, card, trace, "deploy.bundle.read",
            &format!(",\"dir\":\"{}\",\"units\":{}", bundle.0, bundle.1.len()));
        let (promoted, rebuild) = promote_crates(home, werk_s, role, card, trace, &canon, &crates, &demo, &demo_bins, &bundle)?;
        if !rebuild.is_empty() {
            // a crate that cannot ship from the bundle (main moved under it, or the bundle
            // lacks it) is refused; it is never rebuilt here with a warning. Re-run the card.
            return Err(died(home, role, card, trace, "would-rebuild", format!(
                "{} cannot ship from this commit's bundle — deploy-prod never rebuilds; re-run the card's cicd on current main",
                rebuild.join(","))));
        }
        prod_hashes.extend(promoted);
        for c in &crates {
            let bins = crate_binaries_in(&Path::new(werk_s).join(crate_rel_dir(Path::new(werk_s), c)));
            let exp = installed_gate::expected_from_bundle(&bins, &|b| bundle_file(&bundle, b), &|f| file_cdhash(f))
                .map_err(|e| died(home, role, card, trace, "installed-gate-unreadable", format!("{c}: {e}")))?;
            land_bins.extend(exp);
        }
    }
    // #5060 AC4 — each TS daemon this land ships comes from the bundle: its dist and sha.
    let mut ts_dists: Vec<(String, (String, String))> = Vec::new();
    if !ts.is_empty() {
        let bundle = head_bundle(werk_s).map_err(|e| died(home, role, card, trace, "no-bundle",
            format!("{} — deploy-prod promotes the tested dist and never builds; nothing installed", e)))?;
        for c in &ts {
            let pkg = ts_daemon(c).map(|(rel, _, _)| package_name_at(&canon.join(rel))).unwrap_or_default();
            let from = bundle_dist(&bundle, &pkg).ok_or_else(|| died(home, role, card, trace, "not-in-bundle",
                format!("{} (package {:?}) is not in this commit's bundle — deploy-prod never builds it", c, pkg)))?;
            ts_dists.push((c.clone(), from));
        }
    }

    // #3316 — "what you demo is what ships". A promoted crate was already checked against
    // the demo's cdhash before anything was copied (#5018: match or stop). A crate rebuilt
    // from main (main moved under it) is not the demo's binary by definition, and its bytes
    // depend on the build folder (#4555 AC3), so its divergence stays a warning here.
    // Rust crates only — TS dist-SHA determinism is unproven.
    if !prod_hashes.is_empty() {
        if demo.is_empty() {
            jsonl(home, role, card, trace, "deploy.cdhash.unverified",
                ",\"reason\":\"no-demo-baseline\"");
        } else {
            let div = cdhash_divergences(&demo, &prod_hashes);
            if div.is_empty() {
                jsonl(home, role, card, trace, "deploy.cdhash.matched",
                    &format!(",\"crates\":\"{}\"", summary(&prod_hashes)));
                emit_spine(home, "deploy.cdhash.matched", role, card, trace,
                    &[("crates", &summary(&prod_hashes))]);
            } else {
                for (c, dh, ph) in &div {
                    jsonl(home, role, card, trace, "deploy.cdhash.diverged",
                        &format!(",\"crate\":\"{}\",\"demo\":\"{}\",\"prod\":\"{}\"", c, dh, ph));
                    emit_spine(home, "deploy.cdhash.diverged", role, card, trace,
                        &[("crate", c), ("demo", dh), ("prod", ph)]);
                }
            }
        }
    }

    // #3317 — install/verify/kickstart each NATIVELY (the engine that absorbed bash
    // chorus-deploy). Rust crates read the freshly-built canonical target/release
    // (where werk-build --target canonical just built); TS daemons npm-build from
    // canonical. #3181 ff is a no-op here (werk-build already ff-synced canonical;
    // a TS-only card has no werk-build step, so ff-sync canonical first).
    let home_s = canonical_root_path(home);
    if crates.is_empty() {
        canonical_ff_sync(&home_s)
            .map_err(|e| died(home, role, card, trace, "canonical-ff-fail", e))?;
    }
    let mut labels: Vec<String> = Vec::new();
    // #4838 (Kade 15:07) — a binary serves only once its service restarts, and the
    // door (athena-make) restarts from the `restarts` list, not its install. So the
    // crates install first, then the DOOR restarts, then the TS callers deploy:
    // no caller may come up asking a query the old door answers 400.
    let (door_restarts, restarts) = split_door_restarts(restarts);
    let mut door_up = false;
    let mut restart_door = |labels: &mut Vec<String>| -> R<()> {
        for label in &door_restarts {
            kickstart_prod(label)
                .map_err(|e| died(home, role, card, trace, "restart-fail",
                    format!("restart of {} (the door, before its callers) failed: {}", label, e)))?;
            jsonl(home, role, card, trace, "deploy.restarted",
                &format!(",\"target\":\"canonical\",\"service\":\"{}\",\"reason\":\"door-before-callers\"", label));
            labels.push(format!("restart:{}", label));
        }
        Ok(())
    };
    for c in &deploy_order(&crates, &[]) {
        deploy_crate_canonical(home, role, card, trace, c, None)
            .map_err(|e| died(home, role, card, trace, "canonical-deploy-fail",
                format!("canonical deploy of {} failed: {}", c, e)))?;
        labels.push(c.clone());
        // the door is first in deploy_order: restart it before the next crate (chorus-hooks, chorus-principal) can call it
        if c == "athena-make" { restart_door(&mut labels)?; door_up = true; }
    }
    if !door_up { restart_door(&mut labels)?; }
    for c in &ts {
        let from = ts_dists.iter().find(|(n, _)| n == c).map(|(_, f)| f);
        deploy_crate_canonical(home, role, card, trace, c, from)
            .map_err(|e| died(home, role, card, trace, "canonical-deploy-fail",
                format!("canonical deploy of {} failed: {}", c, e)))?;
        labels.push(c.clone());
    }
    // #4446 — restart the always-on services running code this land changed. A
    // restart that fails names its service and fails the deploy (#4452 AC4).
    // #4494 — never restart the orchestrator a pipeline is running on: #4494's own
    // land changed dagu.yaml, restarted dagu, and killed itself at 22:22 (with
    // every other role's run). Its restart waits, detached, until no run is running.
    let (restarts, deferred) = split_orchestrator(restarts);
    for label in &deferred {
        let pid = defer_restart(home, role, card, trace, label)?;
        jsonl(home, role, card, trace, "deploy.restart.deferred",
            &format!(",\"target\":\"canonical\",\"service\":\"{}\",\"reason\":\"orchestrator-waits-for-idle\",\"pid\":{}", label, pid));
        labels.push(format!("restart-when-idle:{}", label));
    }
    for label in &restarts {
        kickstart_prod(&label)
            .map_err(|e| died(home, role, card, trace, "restart-fail",
                format!("restart of {} (its code changed in this land) failed: {}", label, e)))?;
        jsonl(home, role, card, trace, "deploy.restarted",
            &format!(",\"target\":\"canonical\",\"service\":\"{}\",\"reason\":\"code-changed\"", label));
        labels.push(format!("restart:{}", label));
    }

    // #4889 (Kade 20:07: "one touch") — a card that ships platform/scripts/land-<card>-rows
    // has its store writes applied here, after Jeff's go, in the land: no second ask. The
    // script's own dry run is what the go was shown. A refused write stops the land.
    // #4960 — here, AFTER the installs and restarts above: the door the rows write through
    // runs this land's code (#4960's own fix to athena-model's IRI fields was not live when
    // its rows ran before the installs).
    if let Some(script) = land_rows_script(&canon, card) {
        // #4960 (folds #4961) — the model first: rows are written against shapes and grants
        // the land itself ships (#4960's rows 422/403'd at 14:26 against the old model).
        // athena-land deploys this land's commit now; the success handler's later call
        // finds it deployed and does nothing (athena-land marks the commit).
        if model_before_rows(true) {
            let al = canon.join("platform/scripts/athena-land");
            let canon_s = canon.to_string_lossy().to_string();
            match run_env(Some(&canon_s), &[("CHORUS_HOME", canon_s.as_str())], "bash", &[&al.to_string_lossy(), &card.to_string(), role]) {
                Ok(out) => jsonl(home, role, card, trace, "deploy.model_before_rows",
                    &format!(",\"target\":\"canonical\",\"result\":\"{}\"", out.lines().last().unwrap_or("").replace('"', "'"))),
                Err(e) => {
                    emit_spine(home, "deploy.failed", role, card, trace, &[("reason", "model-before-rows"), ("failureClass", failure_class("model-before-rows"))]);
                    return Err(died(home, role, card, trace, "model-before-rows", e));
                }
            }
        }
        match run_land_rows(&script) {
            Ok(out) => jsonl(home, role, card, trace, "deploy.rows_applied",
                &format!(",\"target\":\"canonical\",\"script\":\"{}\",\"plan\":\"{}\"",
                    script.display(), out.lines().last().unwrap_or("").replace('"', "'"))),
            Err(e) => {
                emit_spine(home, "deploy.failed", role, card, trace, &[("reason", "land-rows"), ("failureClass", failure_class("land-rows"))]);
                return Err(died(home, role, card, trace, "land-rows", e));
            }
        }
    }

    // #4186 — the MODEL and SEED legs left this verb. Jeff, 2026-09-16: "athena and
    // werk are conjoined twins we need to separate them". They ran here from #3736
    // (model) and #4096 (seed), restarting athena-make and seeding against it before
    // it answered: POST → 0 on six lands across #4175 and #4179. The model now runs as
    // .github/workflows/athena.yml (scope → validate → deploy → serve → prove),
    // triggered by the land event in the old MCP server's werk-merge case (#4177; that
    // server is retired by #4515); the seed leg
    // is gone (#4432: rows live in the store). This verb ships CODE only; it says so on
    // the spine when the diff carried model sources so the hand-off is witnessed.
    if !model_files.is_empty() {
        jsonl(home, role, card, trace, "model.handoff.athena",
            &format!(",\"target\":\"canonical\",\"modelFiles\":\"{}\",\"pipeline\":\"athena.yml\"",
                model_files.join(",")));
        labels.push(format!("athena-handoff[model={}]", model_files.len()));
    }

    // #5065 AC1 — read back every binary this land installed, after every install and
    // restart: a binary that is not the bundle's stops the land here, so no deploy.completed
    // and no Deployment row ever names a stale file (#5060 and #4522 left chorus-make and
    // chorus-crawl stale, and the row stamped the stale cdhash, so the prover said Proven).
    if !crates.is_empty() {
        let read = |b: &str| file_cdhash(&resolve_binary_target_path(&installed_path("canonical", role, b)));
        match installed_gate::installed_verdict(&land_bins, &read) {
            Ok(n) => jsonl(home, role, card, trace, "verified",
                &format!(",\"kind\":\"land-installed\",\"target\":\"canonical\",\"binaries\":{}", n)),
            Err(why) => {
                emit_spine(home, "deploy.failed", role, card, trace, &[("reason", "installed-cdhash-mismatch"),
                    ("failureClass", failure_class("installed-cdhash-mismatch"))]);
                return Err(died(home, role, card, trace, "installed-cdhash-mismatch", why));
            }
        }
    }

    let only = labels.join(",");

    // #3517 — the one-sha invariant GATE (AC5). The canonical deploy built origin/main HEAD;
    // verify it == the trigger's landedCommit so "what ran == the card's landed sha", end to end.
    // None = manual/--atomic recovery deploy (no pipeline sha to verify against → ungated).
    // Some(landed): commitVerified iff deployed-HEAD == landed AND landed non-empty.
    let root = canonical_root_path(home);
    let deployed_commit = run_env(Some(root.as_str()), &[], "git",
        &["-C", root.as_str(), "rev-parse", "origin/main"])
        .unwrap_or_default().trim().to_string();
    let commit_verified = match landed_commit {
        None => true, // ungated manual/recovery deploy — nothing to verify against
        Some(landed) => landed_commit_ok(&deployed_commit, landed),
    };
    jsonl(home, role, card, trace, "deploy.completed",
        &format!(",\"target\":\"canonical\",\"deployed\":\"{}\",\"landedCommit\":\"{}\",\"deployedCommit\":\"{}\",\"commitVerified\":{}",
            only, landed_commit.unwrap_or(""), deployed_commit, commit_verified));
    if !commit_verified {
        // Commit-DRIFT (deployed = valid newer-main != landedCommit) or EMPTY landedCommit (the
        // werk.yml capture failed) → RED the card, Err-ONLY (NO rollback). Principle (Kade, #3517):
        // ROLLBACK IS FOR A BROKEN RUNTIME, NOT FOR A VALID-BUT-NOT-MY-EXACT-SHA — degrading a valid
        // newer-main binary to an older one over a metadata/claim problem is strictly worse. The
        // cdhash-MISMATCH (broken install) case keeps its per-unit rollback above; this is distinct.
        // Self-heals: the idempotent re-trigger resolves landedCommit = current HEAD → green on re-run.
        return Err(format!(
            "one-sha gate RED: deployed origin/main HEAD '{}' != landedCommit '{}' (commit drift, or empty = werk.yml capture failed) — card not verified against its landed sha; runtime left valid, re-run to self-heal",
            deployed_commit, landed_commit.unwrap_or("")
        ));
    }
    // #4773 AC3: post deployment manifest for each deployed crate
    let machine = env::var("CHORUS_MACHINE").unwrap_or_else(|_| "library".to_string());
    for c in &crates {
        let bin = match target_class_in(c, Path::new(root.as_str())) {
            Ok(TargetClass::RustService { bin, .. }) | Ok(TargetClass::CliVerb { bin }) => bin,
            _ => c.to_string(),
        };
        let _ = record_deployment(home, card, &deployed_commit, c, &bin, role, &machine, false, trace);
    }
    Ok(format!("{} target=canonical", only))
}

fn summary(built: &[(String, String)]) -> String {
    built.iter().map(|(c, h)| format!("{}={}", c, h)).collect::<Vec<_>>().join(",")
}

/// #3092 — deploy a Rust SERVICE crate (chorus-hooks/inject/runner).
/// Existing pre-#3092 behavior, extracted: chorus-bin-install → kickstart →
/// codesign cdhash verify running==built. The stale-build guard (cdhash-divergence
/// refuse) fires only on canonical (where there's a running binary to compare).
#[allow(clippy::too_many_arguments)]
/// codesign cdhash of a binary file (the linker's ad-hoc signature is enough to read
/// one). None if the file is absent / unsigned. #3179 — per-binary cdhash, computed
/// from the werk's built files, replacing reliance on the build summary's single
/// per-crate hash (which for chorus-hooks was the shim's).
fn file_cdhash(path: &str) -> Option<String> {
    run_env(None, &[], "codesign", &["-d", "--verbose=4", path])
        .ok()
        .and_then(|o| extract_running_cdhash(&o))
}

/// #3517 — current unix epoch (seconds). The install_epoch baseline for the inc2 running-proof.
fn now_epoch() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// #4773 AC3 — compute sha256 of installed binary file
pub fn file_sha256(path: &str) -> Option<String> {
    if !Path::new(path).is_file() {
        return None;
    }
    run_env(None, &[], "shasum", &["-a", "256", path])
        .ok()
        .and_then(|out| out.split_whitespace().next().map(|s| s.to_string()))
}

/// #4773 AC3 — format current UTC timestamp in ISO 8601
pub fn iso8601_now() -> String {
    run_env(None, &[], "date", &["-u", "+%Y-%m-%dT%H:%M:%SZ"])
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

/// #4773 AC8 — resolve deployer token (mint via chorus-identity-token deployer)
pub fn resolve_deployer_token(home: &Path) -> Option<String> {
    let script = home.join("platform/scripts/chorus-identity-token");
    if script.is_file() {
        run_env(None, &[], script.to_str().unwrap(), &["deployer"])
            .ok()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
    } else {
        None
    }
}

/// #5065 (Borg Queen guard B) — does a row name `dep-<card>-<unit>-<epoch>` name this unit?
/// The unit is everything between the card and the epoch, so a hyphenated binary
/// (wine-diary-api) matches whole; the old split read only its last part ("api"). Pure.
pub fn deployment_name_names_unit(name: &str, unit: &str) -> bool {
    name.strip_prefix("dep-")
        .and_then(|r| r.split_once('-'))
        .filter(|(card, _)| !card.is_empty() && card.chars().all(|c| c.is_ascii_digit()))
        .and_then(|(_, r)| r.rsplit_once('-'))
        .filter(|(_, epoch)| !epoch.is_empty() && epoch.chars().all(|c| c.is_ascii_digit()))
        .is_some_and(|(u, _)| u == unit)
}

/// #4773 AC3 / AC6 — look up latest Deployment row for this binary
pub fn latest_deployment_for_binary(door_url: &str, bin: &str) -> Option<String> {
    // #5102 — filter server-side by unit. The unfiltered list is paged (100/page, >200 rows live,
    // not date-ordered — Kade 06:12), so a page-1 scan misses the row; the door really filters
    // (athena-make 10, wine-diary-api 32, bogus unit 0, no next link), returning the unit's whole
    // small history in one page. A unit exceeding one page would need next-follow (not a live
    // concern). The client-side filter below is kept as a defensive catch for a name-encoded unit.
    let url = format!("{}/v1/cicd/deployments?deployedUnit={}", door_url.trim_end_matches('/'), bin);
    let out = Command::new("curl")
        .args(["-s", "-S", "-m", "5", &url])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let data = v.get("data")?.as_array()?;

    let mut matching: Vec<&serde_json::Value> = data
        .iter()
        .filter(|row| {
            if let Some(unit) = row.get("deployedUnit").and_then(|u| u.as_str()) {
                unit == bin
            } else if let Some(name) = row.get("name").and_then(|n| n.as_str()) {
                deployment_name_names_unit(name, bin)
            } else {
                false
            }
        })
        .collect();

    matching.sort_by_key(|row| row.get("deployedAt").and_then(|d| d.as_str()).unwrap_or(""));
    matching.last().and_then(|row| row.get("name")?.as_str().map(|s| s.to_string()))
}

/// #5102 — a deployment manifest's fields, minted name included. The caller mints the name ONCE
/// (mint_dep_id) and reuses it across every retry attempt, so a 502-after-commit answered by the
/// door cannot become a second row (Kade's dupe hazard, 2026-12-13).
pub struct Manifest<'a> {
    pub name: &'a str,
    pub card: u64,
    pub commit: &'a str,
    pub bin: &'a str,
    pub cdhash: &'a str,
    pub sha256: &'a str,
    pub role: &'a str,
    pub machine: &'a str,
    pub previous: Option<&'a str>,
    pub rollback_of: Option<&'a str>,
}

/// #5102 — the classified result of ONE POST attempt. Transient = the door is still starting (no
/// HTTP response, or 502/503/504) -> retry. Permanent = a real reject (any other non-2xx) -> fail
/// now, never retried, so a rejected payload is never mistaken for a cold door. Conflict = 409.
#[derive(Debug)]
pub enum PostAttempt {
    Landed,
    Conflict,
    Transient(String),
    Permanent(String),
}

/// #5102 — mint a Deployment row name once (dep-<card>-<bin>-<epoch>); the caller reuses it across
/// retries so the door can dedup on it.
pub fn mint_dep_id(card: u64, bin: &str) -> String {
    format!("dep-{}-{}-{}", card, bin, now_epoch())
}

fn manifest_body(m: &Manifest) -> String {
    let landed_for = if m.role.is_empty() || m.role == "system" {
        None
    } else if let Some(stripped) = m.role.strip_prefix("role-") {
        Some(stripped.to_string())
    } else {
        Some(m.role.to_string())
    };
    let machine = if m.machine.is_empty() { "library" } else { m.machine };

    let mut obj = serde_json::Map::new();
    obj.insert("name".into(), serde_json::Value::String(m.name.to_string()));
    obj.insert("cardId".into(), serde_json::Value::String(m.card.to_string()));
    obj.insert("deployedCommit".into(), serde_json::Value::String(m.commit.to_string()));
    obj.insert("deployedUnit".into(), serde_json::Value::String(m.bin.to_string()));
    obj.insert("cdhash".into(), serde_json::Value::String(m.cdhash.to_string()));
    obj.insert("sha256".into(), serde_json::Value::String(m.sha256.to_string()));
    obj.insert("deployedAt".into(), serde_json::Value::String(iso8601_now()));
    obj.insert("deployedBy".into(), serde_json::Value::String("deployer".to_string()));
    if let Some(lf) = landed_for {
        obj.insert("landedFor".into(), serde_json::Value::String(lf));
    }
    obj.insert("targetMachine".into(), serde_json::Value::String(machine.to_string()));
    if let Some(prev) = m.previous {
        if !prev.is_empty() {
            obj.insert("previous".into(), serde_json::Value::String(prev.to_string()));
        }
    }
    if let Some(rb) = m.rollback_of {
        if !rb.is_empty() {
            obj.insert("rollbackOf".into(), serde_json::Value::String(rb.to_string()));
        }
    }
    serde_json::Value::Object(obj).to_string()
}

/// #5102 — POST the manifest once and classify. A connection failure (curl exit 7/28 -> no HTTP
/// response, code 0) and a 502/503/504 are both "door still starting" = Transient. 409 is Conflict.
/// 2xx is Landed. Anything else is a Permanent reject.
pub fn post_manifest_once(door_url: &str, token: Option<&str>, m: &Manifest) -> PostAttempt {
    let url = format!("{}/v1/cicd/deployments", door_url.trim_end_matches('/'));
    let body = manifest_body(m);

    let mut cmd = Command::new("curl");
    cmd.args([
        "-s", "-S", "-m", "5", "-X", "POST", "-H", "Content-Type: application/json", "-w", "\n%{http_code}",
    ]);
    let stdin_payload = match token {
        Some(tok) if !tok.is_empty() => {
            cmd.args(["-K", "-"]);
            Some(format!("header = \"Authorization: Bearer {}\"\n", tok))
        }
        _ => None,
    };
    cmd.args(["-d", &body, &url]);

    let out = if let Some(cfg) = stdin_payload {
        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return PostAttempt::Transient(format!("curl spawn failed: {}", e)),
        };
        if let Some(mut si) = child.stdin.take() {
            use std::io::Write;
            let _ = si.write_all(cfg.as_bytes());
        }
        match child.wait_with_output() {
            Ok(o) => o,
            Err(e) => return PostAttempt::Transient(format!("curl wait failed: {}", e)),
        }
    } else {
        match cmd.output() {
            Ok(o) => o,
            Err(e) => return PostAttempt::Transient(format!("curl output failed: {}", e)),
        }
    };

    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let lines: Vec<&str> = text.trim().rsplitn(2, '\n').collect();
    let code = lines.first().and_then(|s| s.parse::<u16>().ok()).unwrap_or(0);
    let resp_body = if lines.len() > 1 { lines[1] } else { "" };
    match code {
        200 | 201 => PostAttempt::Landed,
        409 => PostAttempt::Conflict,
        0 | 502 | 503 | 504 => PostAttempt::Transient(format!("door not ready (code {}): {}", code, resp_body)),
        other => PostAttempt::Permanent(format!("POST {} returned {}: {}", url, other, resp_body)),
    }
}

/// #5102 — POST retry backoff (sleep BETWEEN attempts): 1,2,4,8,16s -> 6 attempts, each already
/// bounded by curl -m5. Covers a cold Rust door start plus fuseki warmup (the 502 source).
const POST_BACKOFF: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(16),
];

/// #5102 — door-ready probe backoff: its OWN small bound (1,2,4s -> 4 probes) so it can never add
/// a second ~31s window to a deploy.
const DOOR_PROBE_BACKOFF: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];

/// #5102 — POST with bounded retry while the door (athena-make :3360) is still starting. `backoff`
/// is the sleep BETWEEN attempts; attempts = backoff.len()+1. Tests pass zero-duration delays so
/// the suite never sleeps. The name in `m` is minted once by the caller and reused every attempt,
/// so a 409 after an earlier transient is our own landed row (confirmed by GET-by-name), not a
/// duplicate. A 409 with no prior transient is a real conflict -> Err. A door that never answers
/// fails loudly -> Err, never a silent drop.
pub fn post_manifest_retrying(door_url: &str, token: Option<&str>, m: &Manifest, backoff: &[Duration]) -> R<String> {
    let max = backoff.len() + 1;
    let mut had_transient = false;
    for i in 0..max {
        match post_manifest_once(door_url, token, m) {
            PostAttempt::Landed => return Ok(m.name.to_string()),
            PostAttempt::Conflict => {
                if had_transient && door_has_deployment_named(door_url, m.name) {
                    return Ok(m.name.to_string());
                }
                return Err(format!("deployment name conflict for {} (not our landed row)", m.name));
            }
            PostAttempt::Transient(e) => {
                had_transient = true;
                if i + 1 < max {
                    sleep(backoff[i]);
                    continue;
                }
                return Err(format!("door not ready after {} attempts: {}", max, e));
            }
            PostAttempt::Permanent(e) => return Err(e),
        }
    }
    Err("post_manifest_retrying: no attempts".to_string())
}

/// #5102 — does the door hold a Deployment row with this exact name? GET /v1/cicd/deployments/<name>
/// (200 = yes, 404 = no), confirmed live. The LIST endpoint is paged (100/page, >200 rows live, not
/// date-ordered — Kade 06:12), so scanning page 1 misses a just-landed row; the by-name lookup is
/// O(1) and exact, which is what makes the 409-after-transient "landed" check trustworthy.
pub fn door_has_deployment_named(door_url: &str, name: &str) -> bool {
    let url = format!("{}/v1/cicd/deployments/{}", door_url.trim_end_matches('/'), name);
    match Command::new("curl")
        .args(["-s", "-S", "-m", "5", "-o", "/dev/null", "-w", "%{http_code}", &url])
        .output()
    {
        Ok(o) => String::from_utf8_lossy(&o.stdout).trim() == "200",
        Err(_) => false,
    }
}

/// #5102 — poll the door until a GET /v1/cicd/deployments answers 2xx, so the pre-POST GET for the
/// `previous` link isn't silently lost to a cold door. Its OWN bound (separate from the POST
/// backoff) so it can never add a second long window. Returns false if the door never answers.
pub fn wait_for_door_ready(door_url: &str, probe_backoff: &[Duration]) -> bool {
    let url = format!("{}/v1/cicd/deployments", door_url.trim_end_matches('/'));
    let max = probe_backoff.len() + 1;
    for i in 0..max {
        if let Ok(o) = Command::new("curl")
            .args(["-s", "-S", "-m", "5", "-o", "/dev/null", "-w", "%{http_code}", &url])
            .output()
        {
            let code = String::from_utf8_lossy(&o.stdout).trim().parse::<u16>().unwrap_or(0);
            if (200..300).contains(&code) {
                return true;
            }
        }
        if i + 1 < max {
            sleep(probe_backoff[i]);
        }
    }
    false
}

/// #4773 AC3 — post verifiable deployment manifest to the door (/v1/cicd/deployments). Single
/// attempt; mints the row name. The land path (record_deployment) uses post_manifest_retrying,
/// which mints once and retries while the door starts (#5102).
pub fn post_deployment_manifest(
    door_url: &str,
    token: Option<&str>,
    card: u64,
    commit: &str,
    bin_name: &str,
    cdhash: &str,
    sha256: &str,
    role: &str,
    target_machine: &str,
    previous: Option<&str>,
    rollback_of: Option<&str>,
) -> R<String> {
    let name = mint_dep_id(card, bin_name);
    let m = Manifest {
        name: &name,
        card,
        commit,
        bin: bin_name,
        cdhash,
        sha256,
        role,
        machine: target_machine,
        previous,
        rollback_of,
    };
    match post_manifest_once(door_url, token, &m) {
        PostAttempt::Landed => Ok(name),
        PostAttempt::Conflict => Err(format!("deployment name conflict for {}", name)),
        PostAttempt::Transient(e) | PostAttempt::Permanent(e) => Err(e),
    }
}

/// #4773 — resolve binary target path for codesign cdhash: prefers `<bin_path>-bin` if that file exists,
/// falling back to `<bin_path>`. Unsigned wrapper scripts hand off to compiled Mach-O `<bin>-bin` binaries.
pub fn resolve_binary_target_path(bin_path: &str) -> String {
    let candidate = format!("{}-bin", bin_path);
    if Path::new(&candidate).is_file() {
        candidate
    } else {
        bin_path.to_string()
    }
}

/// #4773 AC3 — record deployment manifest for a deployed binary (new deploy or rollback)
pub fn record_deployment(
    home: &Path,
    card: u64,
    commit: &str,
    crate_name: &str,
    bin: &str,
    role: &str,
    target_machine: &str,
    rollback: bool,
    trace: &str,
) -> R<String> {
    let bin_path = installed_path("canonical", role, bin);
    let target_path = resolve_binary_target_path(&bin_path);
    let cdhash = file_cdhash(&target_path).unwrap_or_default();
    let sha256 = file_sha256(&target_path).unwrap_or_default();
    let door = env::var("CHORUS_DOOR").unwrap_or_else(|_| "http://127.0.0.1:3360".to_string());
    let token = resolve_deployer_token(home);

    // #5102 — mint the row name ONCE; every retry attempt reuses it so a 502-after-commit
    // cannot become a second row.
    let name = mint_dep_id(card, bin);
    // #5102 — wait (its own bound) for the door to answer before the GET, so `previous` is not
    // lost to a cold :3360. The 11-18/12-08 loss was a single POST against a door still starting.
    let door_ready = wait_for_door_ready(&door, &DOOR_PROBE_BACKOFF);
    if !door_ready {
        // #5102 — the door never answered within its own bound, so the previous-link GET is skipped
        // and the row ships with previous=None (previous was always best-effort). Warn on stderr so
        // it is never silent; the POST below still retries on its own backoff, which is the real
        // guarantee the row lands. No event string here — a registered spine/jsonl event for this
        // rare deploy-internal degradation is not worth the readers it would need to describe it.
        eprintln!("werk-deploy: warning: door {} not ready before the previous-link GET for {}; previous=None (the POST still retries)", door, crate_name);
    }
    let latest = if door_ready { latest_deployment_for_binary(&door, bin) } else { None };
    let (previous, rollback_of) = if rollback {
        (None, latest.as_deref())
    } else {
        (latest.as_deref(), None)
    };
    let manifest = Manifest {
        name: &name,
        card,
        commit,
        bin,
        cdhash: &cdhash,
        sha256: &sha256,
        role,
        machine: target_machine,
        previous,
        rollback_of,
    };

    // #5102 — POST with bounded retry while the door starts; mint-once makes it exactly one row.
    match post_manifest_retrying(&door, token.as_deref(), &manifest, &POST_BACKOFF) {
        Ok(dep_id) => {
            emit_spine(
                home,
                "deployment.manifest.posted",
                role,
                card,
                trace,
                &[
                    ("crate", crate_name),
                    ("deployment_id", &dep_id),
                    ("cdhash", &cdhash),
                    ("rollback", if rollback { "true" } else { "false" }),
                ],
            );
            Ok(dep_id)
        }
        Err(e) => {
            emit_spine(
                home,
                "deployment.manifest.failed",
                role,
                card,
                trace,
                &[("crate", crate_name), ("reason", &e), ("failureClass", "tooling")],
            );
            eprintln!("werk-deploy: warning: failed to post deployment manifest: {}", e);
            Err(e)
        }
    }
}

/// #3517 inc2 — did the daemon's LIVE process restart onto the just-installed file? Impure
/// (launchctl/ps/date), thin wrapper over the pure `running_verdict`. None = PID unresolvable
/// (→ Unknown → RED). Resolves an ABSOLUTE start_epoch via LC_ALL=C lstart→date-j (verified across
/// hooks/api/clearing; LC_ALL=C pins the %a/%b parse so it can't locale-drift), then compares
/// start_epoch >= install_epoch. macOS exposes no in-memory cdhash, so restart-after-install is the
/// actual proof that the running binary == the built one (path-codesign alone false-passes stale).
fn resolve_restarted(svc: &str, install_epoch: u64) -> Option<bool> {
    let print = run_env(None, &[], "launchctl", &["print", &format!("gui/{}/{}", uid(), svc)])
        .unwrap_or_default();
    let pid = print
        .lines()
        .find_map(|l| l.trim().strip_prefix("pid = ").map(|s| s.trim().to_string()))?;
    let lstart = run_env(None, &[("LC_ALL", "C")], "ps", &["-p", &pid, "-o", "lstart="]).unwrap_or_default();
    let lstart = lstart.trim();
    if lstart.is_empty() {
        return None;
    }
    let start_epoch: u64 = run_env(None, &[("LC_ALL", "C")], "date",
        &["-j", "-f", "%a %b %d %H:%M:%S %Y", lstart, "+%s"])
        .ok()
        .and_then(|s| s.trim().parse().ok())?;
    Some(start_epoch >= install_epoch)
}

// ADR-032 §1 testable-core: every input explicit (no hidden env/global reads) so the
// deploy path is exercisable against a temp repo with shimmed CLIs — hence the arg count.
#[allow(clippy::too_many_arguments)]
fn deploy_rust_service(
    home: &Path, werk_s: &str, role: &str, card: u64, target: &str, trace: &str,
    crate_name: &str, built_summary_cdhash: &str, svc: &str, bin: &str,
) -> R<()> {
    // #3179/#3317 — install EVERY binary the crate emits, discovered STRUCTURALLY from
    // the crate's own Cargo.toml + src/bin (no hardcoded list to drift). `werk_s` is the
    // SOURCE ROOT the built artifacts live under — the card's werk for in-werk deploys,
    // canonical for build-from-main canonical deploys (#3317).
    let rel = crate_rel_dir(Path::new(werk_s), crate_name);
    let crate_dir = Path::new(werk_s).join(&rel);
    let bins = crate_binaries_with_service_in(&crate_dir, crate_name);
    let account = current_account();
    let built_path = |b: &str| built_binary(werk_s, &account, b);

    // AC2 stale-build guard + #3132 hash-gate (canonical only). Skip install+kickstart
    // only when EVERY binary is already installed == built AND source unchanged.
    if target == "canonical" {
        let all_match = bins.iter().all(|(b, _)| {
            let built = file_cdhash(&built_path(b));
            built.is_some() && built == file_cdhash(&installed_path(target, role, b))
        });
        if all_match {
            if crate_source_changed(werk_s, crate_name) {
                // All binaries match the installed cdhash but source changed this card.
                // #4200 (Jeff 2026-09-17, "do whatever"): the question is whether the
                // REBUILD TOOK, not whether source changed. A test-only or comment-only
                // change relinks to a byte-identical binary; that is the compiler proving
                // the change has no effect, and the deploy is a no-op. A built binary
                // OLDER than the newest changed source file means cargo never relinked:
                // that is the stale build this guard exists for. Refuse only then.
                let built_mtime = bins.iter().filter_map(|(b, _)| file_mtime(&built_path(b))).max();
                let source_mtime = newest_changed_source_mtime(werk_s, crate_name);
                if rebuild_took(built_mtime, source_mtime) {
                    jsonl(home, role, card, trace, "deploy.skipped",
                        &format!(",\"name\":\"{}\",\"kind\":\"rust-service\",\"reason\":\"identical-rebuild\",\"cdhash\":\"{}\"", crate_name, built_summary_cdhash));
                    return Ok(());
                }
                jsonl(home, role, card, trace, "deploy.refused", &fail_extra("cdhash-divergence"));
                return Err(format!(
                    "cdhash-divergence: rebuild of {} matches the installed cdhash and the built binary is older than its changed source — cargo never relinked, stale build, refusing",
                    crate_name
                ));
            }
            jsonl(home, role, card, trace, "deploy.skipped",
                &format!(",\"name\":\"{}\",\"kind\":\"rust-service\",\"reason\":\"unchanged\",\"cdhash\":\"{}\"", crate_name, built_summary_cdhash));
            return Ok(());
        }
    }

    let cbi = chorus_bin_install_cmd(home, werk_s);
    for (b, _) in &bins {
        // #4380 — this function restarts the service once, below, after every
        // binary is installed; the installer must not restart it per binary
        if let Err(e) = run_env(
            Some(werk_s), &[("CHORUS_ROLE", role), ("CHORUS_BIN_CALLER_RESTARTS", "1")], &cbi,
            &["--target", target, &built_path(b), b],
        ) {
            rollback(home, werk_s, role, card, trace, target, b, "install-fail");
            return Err(format!("install of {} failed; rolled back: {}", b, e));
        }
        jsonl(home, role, card, trace, "installed",
            &format!(",\"name\":\"{}\",\"bin\":\"{}\",\"kind\":\"rust-service\",\"target\":\"{}\"", crate_name, b, target));
    }

    // #3517 inc2 — timestamp the atomic-move complete. A live process whose start-epoch >= this
    // loaded the just-installed binary; captured BEFORE kickstart so a real restart is strictly after.
    let install_epoch = now_epoch();

    if target == "canonical" {
        // #4452 — a SCHEDULED job is deployed by installing it: its next run execs the
        // installed file. Kickstarting it to judge the deploy ran the job now and read
        // the job's own exit code as the deploy's verdict — athena-validate exits 1 on a
        // dirty graph, so #4446 round 1 rolled back a good install. Only a daemon is
        // restarted and liveness-checked; an unreadable print keeps the strict path.
        let is_daemon = daemon_class(
            run_env(None, &[], "launchctl", &["print", &format!("gui/{}/{}", uid(), svc)]).ok().as_deref(),
        );
        if is_daemon {
            if let Err(e) = kickstart_prod(&svc) {
                rollback(home, werk_s, role, card, trace, target, bin, "kickstart-fail");
                return Err(format!("kickstart {} failed; rolled back: {}", svc, e));
            }
            // #3317 (bash #3232 port) — verify the daemon actually came UP. `launchctl
            // kickstart` returns BEFORE the daemon binds, so a crash-on-start otherwise
            // ships green while the service is down (the 2026-06-04 chorus-hooks outage:
            // launchctl said loaded, the socket was gone). launchctl liveness for every
            // service; for com.chorus.hooks additionally require its socket to be live.
            if let Err(e) = wait_for_service_up(svc) {
                rollback(home, werk_s, role, card, trace, target, bin, "not-running");
                return Err(format!("{} did not come up after kickstart; rolled back: {}", svc, e));
            }
        }
        // #3179 — verify the DAEMON (service) binary specifically: `bin` is the
        // is_service binary com.chorus.<svc> runs. Installed cdhash == its built
        // cdhash. Targeting the shim here was the false-green that left the daemon stale.
        let built = file_cdhash(&built_path(bin));
        let installed = file_cdhash(&installed_path(target, role, bin));
        match (&built, &installed) {
            (Some(b), Some(i)) if b == i => {
                // inc1 install-verify passed (installed == built file). #3517 inc2 — the RUNNING-proof:
                // also require the daemon RESTARTED onto it. installed==built ALONE false-passes a stale
                // daemon (codesign reads the file, not the live process — the 2026-06-04 outage). Bounded
                // reload ONCE; record restartedAfterInstall (the auditable catcher) on the spine.
                // #4396 — a scheduled job (athena-validate, 07:00 and exit) has no process
                // to be stale: each run execs the installed file, so installed==built is
                // the proof. #4226 taught the liveness step this; this step still asked
                // for a pid and held #4336 unaccepted after its merge (09-28 09:49).
                match running_verdict(is_daemon, b, i, resolve_restarted(svc, install_epoch)) {
                    RunVerdict::Ok => {
                        jsonl(home, role, card, trace, "verified",
                            &format!(",\"name\":\"{}\",\"bin\":\"{}\",\"cdhash\":\"{}\",\"installedCdhash\":\"{}\",\"equal\":true,\"restartedAfterInstall\":true", crate_name, bin, i, i));
                    }
                    RunVerdict::Stale => {
                        // started before the install (old inode) → force-reload ONCE, re-decide. No loop.
                        let _ = kickstart_prod(&svc);
                        let _ = wait_for_service_up(svc);
                        match running_verdict(is_daemon, b, i, resolve_restarted(svc, install_epoch)) {
                            RunVerdict::Ok => {
                                jsonl(home, role, card, trace, "verified",
                                    &format!(",\"name\":\"{}\",\"bin\":\"{}\",\"cdhash\":\"{}\",\"equal\":true,\"restartedAfterInstall\":true,\"reloaded\":true", crate_name, bin, i));
                            }
                            _ => {
                                // still stale after one reload = real failure. Err, NOT rollback: the file
                                // is good; restoring an OLDER binary can't fix a stale-RUNNING daemon.
                                jsonl(home, role, card, trace, "deploy.stale",
                                    &format!(",\"name\":\"{}\",\"bin\":\"{}\",\"installedCdhash\":\"{}\",\"equal\":true,\"restartedAfterInstall\":false", crate_name, bin, i));
                                return Err(format!(
                                    "daemon {} did not reload onto the built binary after kickstart -k (stale-running, 06-04 class) — RED; runtime left as-is (rollback can't fix stale-running)",
                                    svc
                                ));
                            }
                        }
                    }
                    RunVerdict::Unknown => {
                        // installed==built but the live PID/start-time is unresolvable → can't PROVE
                        // running==built. RED (unknown=RED). No rollback — the install itself is good.
                        jsonl(home, role, card, trace, "deploy.unverifiable",
                            &format!(",\"name\":\"{}\",\"bin\":\"{}\",\"installedCdhash\":\"{}\",\"equal\":true,\"restartedAfterInstall\":\"unknown\"", crate_name, bin, i));
                        return Err(format!(
                            "could not resolve {}'s running process to verify running==built (unknown=RED) — install good, runtime unverified",
                            svc
                        ));
                    }
                    // installed==built is guaranteed by the match guard → Mismatch can't arise here.
                    RunVerdict::Mismatch => unreachable!("installed==built guaranteed by the (Some(b),Some(i)) if b==i guard"),
                }
            }
            _ => {
                rollback(home, werk_s, role, card, trace, target, bin, "cdhash-mismatch");
                return Err(format!(
                    "running != built for daemon binary {} of {}: built={:?} installed={:?} — rolled back (stale-binary guard)",
                    bin, crate_name, built, installed
                ));
            }
        }
    }
    Ok(())
}

/// #3092 — deploy a TS SERVICE (chorus-api today).
/// Net new path: copy dist/ to canonical, preserve dist.prev for rollback,
/// kickstart com.chorus.<svc>, wait on health smoke, identity-verify installed
/// dist sha == built dist sha. Mirrors v1 chorus-deploy.sh's chorus-api branch
/// (#2831 install pattern + #2925 AC4 dist.prev preservation + #2993 ready smoke).
///
/// target=werk: build is already done; the role-slot has no separate chorus-api
/// service today (one launchd unit, shared by all roles), so install + kickstart
/// are skipped — the build itself is the "test-in-demo" surface. Logged with a
/// named reason so the no-op is intentional, not a silent skip.
#[allow(clippy::too_many_arguments)]
fn deploy_ts_service(
    home: &Path, werk_s: &str, role: &str, card: u64, target: &str, trace: &str,
    svc_name: &str, built_dist_sha: &str, svc: &str, dist_dir_rel: &str, smoke_url: &str,
) -> R<()> {
    // #3092 — target=werk: spin up a per-role werk-api LaunchAgent on a
    // role-scoped port, running from the werk's dist. This makes "test in demo"
    // REAL for chorus-api: the role's session resolves to its werk port (via
    // chorus-env-setup.sh's CHORUS_API_PORT marker check), so the role tests
    // its own code in isolation while canonical :3340 stays serving everyone
    // else. The plist/marker/bootstrap logic lives in demo_env so chorus-api,
    // clearing and the Rust variants share one substrate.
    //
    // dist_dir_rel and the per-service smoke URL are owned by demo_env::env_services,
    // not by this call site — that's the encapsulation point Jeff named.
    if target == "werk" {
        let _ = (dist_dir_rel, smoke_url, built_dist_sha); // owned by demo_env now
        let canonical_root = canonical_root_path(home);
        jsonl(home, role, card, trace, "deploy.ts.env-up", &format!(",\"name\":\"{}\"", svc_name));
        let started = crate::demo_env::env_up(role, werk_s, &canonical_root, card, trace)
            .map_err(|e| format!("env_up for {} failed: {}", svc_name, e))?;
        jsonl(home, role, card, trace, "deploy.ts.env-up-done", &format!(",\"name\":\"{}\",\"detail\":\"{}\"", svc_name, started.replace('"', "'")));
        // env_up's smoke (per-service GET on the role port) IS the deploy
        // verify for target=werk. The dist IS the source for the werk variant
        // (no separate installed copy to hash); the running variant serving
        // 200 on its endpoint is the proof.
        return Ok(());
    }

    // target=canonical: dist install + kickstart + smoke + identity verify.
    let canonical_root = canonical_root_path(home);
    let canonical_dist = format!("{}/{}", canonical_root, dist_dir_rel);
    let canonical_dist_prev = format!("{}.prev", canonical_dist);
    let werk_dist = format!("{}/{}", werk_s, dist_dir_rel);

    if !Path::new(&werk_dist).is_dir() {
        return Err(died(home, role, card, trace, "dist-not-found", format!(
            "TS service deploy: werk dist not found at {} (werk-build should have produced it)",
            werk_dist
        )));
    }

    // #3132 HASH-GATE: if the live canonical dist already hashes to the just-built
    // identity, this service DID NOT CHANGE — skip the copy AND the kickstart. This is
    // the "don't restart everything every card" fix: build is global, but a unchanged
    // service is never bounced. The gate is keyed on byte-identity vs what's running,
    // computed fresh — it can't go stale and it can't be forgotten (unlike a path list).
    if let Ok(live_sha) = dist_sha(&canonical_dist) {
        if live_sha == built_dist_sha {
            jsonl(home, role, card, trace, "deploy.skipped",
                &format!(",\"name\":\"{}\",\"kind\":\"ts-service\",\"reason\":\"unchanged\",\"identity\":\"{}\"", svc_name, built_dist_sha));
            return Ok(());
        }
    }

    // Preserve current canonical dist (v1 #2925 AC4 pattern). Best-effort —
    // a non-existent canonical/dist just means this is a fresh install.
    if Path::new(&canonical_dist).is_dir() {
        let _ = fs::remove_dir_all(&canonical_dist_prev);
        if let Err(e) = fs::rename(&canonical_dist, &canonical_dist_prev) {
            return Err(format!("preserve {} → {} failed: {}", canonical_dist, canonical_dist_prev, e));
        }
    }

    // Copy werk dist → canonical dist. `cp -R` matches v1's atomic intent.
    if let Err(e) = run_env(None, &[], "cp", &["-R", &werk_dist, &canonical_dist]) {
        // Restore previous dist on failed install — keep canonical consistent.
        if Path::new(&canonical_dist_prev).is_dir() {
            let _ = fs::remove_dir_all(&canonical_dist);
            let _ = fs::rename(&canonical_dist_prev, &canonical_dist);
        }
        jsonl(home, role, card, trace, "deploy.rolled_back", ",\"reason\":\"ts-install-fail\"");
        return Err(format!("install of {} dist failed; restored prev: {}", svc_name, e));
    }
    jsonl(home, role, card, trace, "installed", &format!(",\"name\":\"{}\",\"kind\":\"ts-service\",\"target\":\"{}\"", svc_name, target));

    // #3092 — identity verify BEFORE kickstart (maiden-voyage bug fix).
    // The cp -R has just landed the dist bytes; the canonical dist tree is now a
    // snapshot of the built artifact. Hash it NOW, before the node process starts
    // and writes transient files (sourcemap cache, runtime state) into dist that
    // would shift the hash without changing what was installed. The "installed
    // == built" assertion is about the bytes we copied, not about what the
    // running process leaves on disk afterwards.
    // #3092 — relative-path hash (werk-build/deploy must produce the SAME hash
    // for byte-identical content even though werk + canonical sit at different
    // absolute paths). Mirrors werk-build's `build_ts_service`.
    let installed_sha = tree_sha(&canonical_dist).unwrap_or_default();
    if installed_sha != built_dist_sha {
        // Bytes don't match what werk-build hashed — cp corrupted something or
        // the source dist mutated mid-copy. Roll back BEFORE kickstart so the
        // running process never sees the bad install.
        let _ = fs::remove_dir_all(&canonical_dist);
        if Path::new(&canonical_dist_prev).is_dir() {
            let _ = fs::rename(&canonical_dist_prev, &canonical_dist);
        }
        jsonl(home, role, card, trace, "deploy.rolled_back", ",\"reason\":\"ts-identity-mismatch-pre-kickstart\"");
        return Err(format!(
            "installed dist sha != built for {} (pre-kickstart snapshot): built={} installed={} — rolled back, prev preserved",
            svc_name, built_dist_sha, installed_sha
        ));
    }
    jsonl(home, role, card, trace, "verified", &format!(",\"name\":\"{}\",\"dist_sha\":\"{}\",\"phase\":\"pre-kickstart\"", svc_name, installed_sha));

    // Kickstart the LaunchAgent. v1 uses `launchctl kickstart -k gui/<uid>/<svc>`.
    if let Err(e) = kickstart_prod(&svc) {
        // Rollback: restore prev dist + re-kickstart so the prior version stays up.
        let _ = fs::remove_dir_all(&canonical_dist);
        if Path::new(&canonical_dist_prev).is_dir() {
            let _ = fs::rename(&canonical_dist_prev, &canonical_dist);
        }
        let _ = kickstart_prod(&svc);
        jsonl(home, role, card, trace, "deploy.rolled_back", ",\"reason\":\"ts-kickstart-fail\"");
        return Err(format!("kickstart {} failed; restored prev dist: {}", svc, e));
    }

    // #3132 — VERIFY the restart took. If the service self-declared a health URL,
    // smoke it (proves it SERVES the new code — the strong proof, e.g. chorus-api).
    // Otherwise fall back to launchd LIVENESS (proves the process came up and isn't
    // crash-looping). A MISSING health declaration NEVER fails the deploy — it only
    // downgrades the proof. (Kade's #3132 floor: optional metadata must not gate the
    // structural deploy, or "not declared" becomes the new "not on the list → stale".)
    let verify = if smoke_url.is_empty() {
        jsonl(home, role, card, trace, "deploy.verify.liveness", &format!(",\"name\":\"{}\",\"svc\":\"{}\"", svc_name, svc));
        wait_for_liveness(svc, Duration::from_secs(15))
    } else {
        jsonl(home, role, card, trace, "deploy.verify.smoke", &format!(",\"name\":\"{}\",\"url\":\"{}\"", svc_name, smoke_url));
        wait_for_health(smoke_url, Duration::from_secs(30))
    };
    if let Err(e) = verify {
        let _ = fs::remove_dir_all(&canonical_dist);
        if Path::new(&canonical_dist_prev).is_dir() {
            let _ = fs::rename(&canonical_dist_prev, &canonical_dist);
        }
        let _ = kickstart_prod(&svc);
        jsonl(home, role, card, trace, "deploy.rolled_back", ",\"reason\":\"ts-verify-fail\"");
        return Err(format!("post-restart verify for {} failed; restored prev dist: {}", svc_name, e));
    }

    // #3092 — identity verify happens BEFORE kickstart (above). The running
    // node process writes transient files into dist (sourcemap cache, runtime
    // artifacts), which would shift a post-kickstart hash and produce a false
    // mismatch (caught on the maiden voyage of #3096 against the new substrate
    // 2026-05-26: a clean install verified-out-of-date because the kickstarted
    // process had already touched dist before the re-hash ran). Pre-kickstart
    // snapshot is the right "installed == built" assertion; post-kickstart the
    // dist tree is the running process's working set, not a build artifact.
    Ok(())
}

/// #3092 — deploy a Rust CLI VERB (werk-* binaries).
/// No LaunchAgent, no kickstart. Install to a slot, verify installed cdhash
/// matches built cdhash. The "running" notion doesn't apply — CLI verbs run
/// once per invocation; identity is just installed-cdhash matching built.
///
/// #3101 — for `target=canonical`, install at `$CHORUS_BIN/<name>-bin` and
/// write a thin wrapper at `$CHORUS_BIN/<name>` that exec's
/// `$WERK_<ROLE>_BIN/<name>` first when CHORUS_ROLE is set + the slot binary
/// exists, else falls through to the canonical `-bin`. This makes the demo-er
/// actually run their new code mid-demo when paired with a self-reexec in the
/// orchestrator after build+deploy (Wren's lane on werk-demo). For
/// `target=werk` the installed binary IS the role's slot binary; no wrapper
/// (a wrapper there would loop into itself).
/// #3376 — role slots owed a refresh when a verb lands canonical. The #3101
/// wrapper routes CHORUS_ROLE to $WERK_<ROLE>_BIN/<bin> FIRST; without refresh
/// a role keeps running last week's verb after every land (the merged≠live
/// class one layer down — kade-bin/werk-demo predated #3352/#3365 live on
/// 2026-06-12 while canonical was current). Refresh every role slot holding
/// the binary EXCEPT a role with a live werk containing this crate's source —
/// that slot is an ACTIVE demo variant and is owned by the demo (#3101).
pub fn slots_to_refresh(werk_base: &str, crate_name: &str, bin: &str) -> Vec<String> {
    slots_to_refresh_with(werk_base, crate_name, bin, &werk_diff_touches_crate)
}

/// Pure-decidable core: `is_variant(werk_dir, crate)` answers "is this live werk
/// actually MODIFYING this crate?" — injected so tests can model full checkouts
/// honestly (the first cut checked crate-dir-EXISTS, which is true for EVERY
/// crate in EVERY werk since werks are full checkouts: the exception swallowed
/// the rule and the refresh was a production no-op — caught by cold-eyes before
/// land, 2026-06-12).
pub fn slots_to_refresh_with(
    werk_base: &str,
    crate_name: &str,
    bin: &str,
    is_variant: &dyn Fn(&str, &str) -> bool,
) -> Vec<String> {
    let mut out = Vec::new();
    for role in demo_env::known_roles().iter().copied() {
        let slot = Path::new(werk_base).join(format!("{}-bin", role)).join(bin);
        if !slot.is_file() {
            continue;
        }
        let has_live_variant = fs::read_dir(werk_base)
            .ok()
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .filter(|e| {
                        let n = e.file_name().to_string_lossy().to_string();
                        n.starts_with(&format!("{}-", role)) && !n.ends_with("-bin")
                    })
                    .any(|e| is_variant(&e.path().to_string_lossy(), crate_name))
            })
            .unwrap_or(false);
        if !has_live_variant {
            out.push(role.to_string());
        }
    }
    out
}

/// A werk is a VARIANT of a crate iff its branch diff vs origin/main touches
/// `platform/services/<crate>/` — modification, not presence. Unreadable werk /
/// git failure → NOT a variant (refresh proceeds): a true variant's own next
/// pipeline run re-installs its slot via target=werk anyway, so the cost of a
/// wrong refresh is one re-deploy; the cost of wrongly protecting is the exact
/// stale-slot class this card exists to kill.
pub fn werk_diff_touches_crate(werk_dir: &str, crate_name: &str) -> bool {
    let needle = format!("{}/", crate_rel_dir(Path::new(werk_dir), crate_name));
    std::process::Command::new("git")
        .args(["-C", werk_dir, "diff", "--name-only", "origin/main...HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|out| out.lines().any(|l| l.trim().starts_with(&needle)))
        .unwrap_or(false)
}

/// Execute the #3376 refresh after a verified canonical install: copy the
/// canonical `-bin` content over each owed slot (atomic via tmp+rename), emit
/// slot.refreshed per slot. Best-effort per slot — a failed slot refresh is
/// LOUD on the witness but does not fail the deploy (canonical is the truth;
/// the wrapper's fall-through still serves it if a slot copy is lost).
fn refresh_role_slots(home: &Path, role: &str, card: u64, trace: &str, crate_name: &str, bin: &str, canonical_path: &str) {
    let werk_base = env::var("CHORUS_WERK_BASE").unwrap_or_else(|_| {
        format!("{}/CascadeProjects/chorus-werk", env::var("HOME").unwrap_or_default())
    });
    for slot_role in slots_to_refresh(&werk_base, crate_name, bin) {
        let slot = format!("{}/{}-bin/{}", werk_base, slot_role, bin);
        let tmp = format!("{}.refresh-tmp", slot);
        let ok = fs::copy(canonical_path, &tmp).is_ok()
            && run_env(None, &[], "chmod", &["0755", &tmp]).is_ok() // #4853: never 775 under a role umask
            && fs::rename(&tmp, &slot).is_ok();
        if ok {
            jsonl(home, role, card, trace, "slot.refreshed",
                  &format!(",\"bin\":\"{}\",\"slot_role\":\"{}\"", bin, slot_role));
        } else {
            let _ = fs::remove_file(&tmp);
            // A failed refresh must NOT leave the STALE slot executable — the
            // wrapper would keep routing to last week's semantics (silent-drift
            // reborn). Retire it aside so fall-through serves CANONICAL: degrade
            // to current, never to stale. (Cold-eyes probe 3, 2026-06-12.)
            if fs::rename(&slot, format!("{}.stale", slot)).is_ok() {
                jsonl(home, role, card, trace, "slot.retired_stale",
                      &format!(",\"bin\":\"{}\",\"slot_role\":\"{}\"", bin, slot_role));
            } else {
                jsonl(home, role, card, trace, "slot.refresh_failed",
                      &format!(",\"bin\":\"{}\",\"slot_role\":\"{}\"", bin, slot_role));
            }
        }
    }
}

/// Test seam for refresh_role_slots (env-driven werk base; fs side effects).
pub fn refresh_role_slots_for_test(home: &Path, role: &str, card: u64, trace: &str, crate_name: &str, bin: &str, canonical_path: &str) {
    refresh_role_slots(home, role, card, trace, crate_name, bin, canonical_path)
}

#[allow(clippy::too_many_arguments)]
fn deploy_cli_verb(
    home: &Path, werk_s: &str, role: &str, card: u64, target: &str, trace: &str,
    crate_name: &str, built_cdhash: &str, bin: &str,
) -> R<()> {
    let built_path = built_binary(werk_s, &current_account(), bin);

    // target=werk: install raw binary at WERK_<ROLE>_BIN/<name> (existing path).
    // target=canonical: install at CHORUS_BIN/<name>-bin via chorus-bin-install,
    // then overwrite CHORUS_BIN/<name> with the wrapper. chorus-bin-install
    // takes a bin-name and writes to <slot>/<name>; passing `<bin>-bin` makes
    // it land at the -bin suffix path.
    let install_bin_name = if target == "canonical" {
        format!("{}-bin", bin)
    } else {
        bin.to_string()
    };

    if let Err(e) = run_env(
        Some(werk_s),
        &[("CHORUS_ROLE", role)],
        &chorus_bin_install_cmd(home, werk_s),
        &["--target", target, &built_path, &install_bin_name],
    ) {
        rollback(home, werk_s, role, card, trace, target, bin, "install-fail");
        return Err(format!("install of {} failed; rolled back: {}", bin, e));
    }
    jsonl(home, role, card, trace, "installed", &format!(",\"name\":\"{}\",\"kind\":\"cli-verb\",\"target\":\"{}\",\"as\":\"{}\"", crate_name, target, install_bin_name));

    // Identity verify against the INSTALLED binary's cdhash. No kickstart so
    // no "running" cdhash; the contract is install-then-cdhash-match.
    let installed = installed_path(target, role, &install_bin_name);
    let cs = run_env(None, &[], "codesign", &["-d", "--verbose=4", &installed]).unwrap_or_default();
    match extract_running_cdhash(&cs) {
        Some(installed_cdhash) if installed_cdhash == built_cdhash => {
            jsonl(home, role, card, trace, "verified", &format!(",\"name\":\"{}\",\"cdhash\":\"{}\"", crate_name, installed_cdhash));
        }
        other => {
            rollback(home, werk_s, role, card, trace, target, bin, "cdhash-mismatch");
            return Err(format!(
                "installed != built for {}: built={} installed={:?} — rolled back",
                bin, built_cdhash, other
            ));
        }
    }

    // #3101 — for canonical CLI-verb installs, write the role-slot-first
    // wrapper at CHORUS_BIN/<name>. The Rust binary lives at CHORUS_BIN/<name>-bin;
    // the wrapper resolves the role's slot first if present, else falls back.
    if target == "canonical" {
        let chorus_bin = env::var("CHORUS_BIN").unwrap_or_else(|_| {
            format!("{}/.chorus/bin", env::var("HOME").unwrap_or_default())
        });
        let wrapper_path = format!("{}/{}", chorus_bin, bin);
        let bin_path = format!("{}/{}-bin", chorus_bin, bin);
        let wrapper = canonical_wrapper(bin, &bin_path);
        // #4414 (code review) — written beside and renamed over, never in place
        if let Err(e) = atomic_replace(&wrapper_path, &wrapper, 0o755) {
            return Err(died(home, role, card, trace, "wrapper-write",
                format!("deploy_cli_verb: write wrapper {}: {}", wrapper_path, e)));
        }
        jsonl(home, role, card, trace, "wrapper-installed", &format!(",\"name\":\"{}\",\"wrapper\":\"{}\",\"bin\":\"{}\"", crate_name, wrapper_path, bin_path));

        // #3376 — canonical landed: refresh every role slot that holds this verb
        // (except live demo variants). Without this, the wrapper above keeps
        // routing roles to whatever sha their slot last saw — the merged≠live
        // class one layer down, proven live 2026-06-12.
        refresh_role_slots(home, role, card, trace, crate_name, bin, &bin_path);
        // #4414 (Silas 14:07) — a wrapper is rewritten only when its own crate deploys, so a
        // rule change in the wrapper reached one verb. Every canonical install brings every
        // other generated wrapper in this bin dir up to today's text.
        let (done, failed) = refresh_stale_wrappers_report(&chorus_bin);
        for name in done {
            jsonl(home, role, card, trace, "wrapper-refreshed", &format!(",\"name\":{}", serde_json::Value::from(name)));
        }
        for (name, why) in failed {
            // review 2 — both fields JSON-escaped, never hand-quoted
            jsonl(home, role, card, trace, "wrapper-refresh-failed", &format!(",\"name\":{},\"why\":{}", serde_json::Value::from(name), serde_json::Value::from(why)));
        }
    }
    Ok(())
}

/// #4414 — rewrites every generated wrapper in `chorus_bin` whose text is not today's
/// `canonical_wrapper` for it (only files werk-deploy wrote: the #3101 header, and a
/// `<name>-bin` beside them). Returns the names it rewrote. Never touches anything else.
pub fn refresh_stale_wrappers(chorus_bin: &str) -> Vec<String> {
    let (done, failed) = refresh_stale_wrappers_report(chorus_bin);
    for (name, why) in &failed { eprintln!("werk-deploy: wrapper {} stays stale: {}", name, why); }
    done
}

/// Same, returning (rewritten, failed-with-reason) so a failure is never silent.
pub fn refresh_stale_wrappers_report(chorus_bin: &str) -> (Vec<String>, Vec<(String, String)>) {
    use std::os::unix::fs::PermissionsExt;
    let (mut done, mut failed) = (Vec::new(), Vec::new());
    let Ok(rd) = fs::read_dir(chorus_bin) else { return (done, failed) };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.ends_with("-bin") || name.starts_with('.') { continue; }
        let path = format!("{}/{}", chorus_bin, name);
        let bin_path = format!("{}/{}-bin", chorus_bin, name);
        let Ok(text) = fs::read_to_string(&path) else { continue };
        // review 2 — older generated headers share this prefix; match it, not the full line
        if !text.contains(WRAPPER_SENTINEL_PREFIX) || !Path::new(&bin_path).exists() { continue; }
        // review 2 — a symlinked wrapper is left alone (a rename would replace the link)
        if fs::symlink_metadata(&path).map(|m| m.file_type().is_symlink()).unwrap_or(true) { continue; }
        let want = canonical_wrapper(&name, &bin_path);
        if text == want { continue; }
        let mode = fs::metadata(&path).map(|m| m.permissions().mode() & 0o7777).unwrap_or(0o755);
        match atomic_replace(&path, &want, mode) {
            Ok(()) => done.push(name),
            Err(e) => failed.push((name, e.to_string())),
        }
    }
    done.sort();
    (done, failed)
}

/// #3126 — relative-path sha256 of a dist tree (location-independent: werk dist and
/// canonical dist hash equal for byte-identical content). Mirrors werk-build's dist_sha.
fn dist_sha(dist_dir: &str) -> R<String> {
    tree_sha(dist_dir)
}




/// #3126 — a graph-discovered consumer: package name + its dir relative to repo root.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Consumer {
    name: String,
    dir_rel: String,
}

/// #3126 — DISCOVER consumers of `lib_dir_abs` from the dependency graph: every
/// git-tracked package.json declaring a `file:` dep that resolves to the lib dir.
/// NOT a hardcoded list (the rot #3092 left). Sorted by dir for stable ordering.
fn discover_consumers(werk_s: &str, lib_dir_abs: &Path) -> Vec<Consumer> {
    let listing = run_env(Some(werk_s), &[], "git", &["-C", werk_s, "ls-files", "*package.json", "**/package.json"]).unwrap_or_default();
    let mut found: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for rel in listing.lines() {
        let rel = rel.trim();
        if rel.is_empty() {
            continue;
        }
        let abs = format!("{}/{}", werk_s, rel);
        let Ok(content) = fs::read_to_string(&abs) else { continue };
        let pkg_dir = match Path::new(&abs).parent() {
            Some(d) => d.to_path_buf(),
            None => continue,
        };
        for (_dep, target) in extract_file_deps(&content) {
            if let Ok(rc) = fs::canonicalize(pkg_dir.join(&target)) {
                if rc == lib_dir_abs {
                    let dir_rel = Path::new(rel).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                    let name = pkg_name(&content).unwrap_or_else(|| dir_rel.clone());
                    if !name.is_empty() && !dir_rel.is_empty() {
                        found.insert(dir_rel, name);
                    }
                }
            }
        }
    }
    found.into_iter().map(|(dir_rel, name)| Consumer { name, dir_rel }).collect()
}

/// #3126 — deploy a SHARED LIBRARY (chorus-sdk). The fix for the silent-stale-prod
/// class #3092 left open. Steps, all-or-nothing under the deploy lock:
///  1. Install the lib's dist to canonical (preserve .prev), identity-verify
///     installed == built (the merged lib identity H).
///  2. DISCOVER consumers from the dependency graph (never hardcoded) and install
///     each consumer's freshly-rebuilt dist to canonical (preserve .prev).
///  3. AC4 — anti-stale verify: for each consumer, hash the chorus-sdk it RESOLVES
///     at runtime (canonical <consumer>/node_modules/chorus-sdk/dist, following the
///     symlink) and assert it equals H. This is the real "a shared-lib change can no
///     longer merge green while prod runs stale" — a deployed consumer that doesn't
///     resolve the merged identity fails the deploy and rolls everything back.
///
/// No kickstart: a shared lib has no LaunchAgent; consumers (cards CLI) run
/// per-invocation. target=werk is a no-op (the werk dist IS what the role resolves).
#[allow(clippy::too_many_arguments)]
fn deploy_shared_lib(
    home: &Path, werk_s: &str, role: &str, card: u64, target: &str, trace: &str,
    lib: &str, built_identity: &str, lib_dist_rel: &str,
) -> R<()> {
    if target == "werk" {
        // The role's session resolves chorus-sdk through the werk's own symlink to
        // the werk's dist (already built by werk-build) — no canonical mutation.
        jsonl(home, role, card, trace, "deploy.sharedlib.werk-noop", &format!(",\"lib\":\"{}\"", lib));
        return Ok(());
    }

    let canonical_root = canonical_root_path(home);
    let werk_lib_dist = format!("{}/{}", werk_s, lib_dist_rel);
    if !Path::new(&werk_lib_dist).is_dir() {
        return Err(died(home, role, card, trace, "dist-not-found",
            format!("shared-lib deploy: werk dist not found at {} (werk-build should have produced it)", werk_lib_dist)));
    }
    let lib_dir_abs = fs::canonicalize(format!("{}/{}", werk_s, lib_dist_rel).trim_end_matches("/dist"))
        .map_err(|e| format!("cannot canonicalize werk lib dir: {}", e))?;

    // Rollback stack: (canonical_path_we_replaced, its_.prev_backup). Restored in
    // reverse on any failure so a partial cascade never leaves prod half-deployed.
    let mut moved: Vec<(String, String)> = Vec::new();
    let restore = |moved: &[(String, String)]| {
        for (canonical, prev) in moved.iter().rev() {
            let _ = fs::remove_dir_all(canonical);
            if Path::new(prev).is_dir() {
                let _ = fs::rename(prev, canonical);
            }
        }
    };

    // 1. Install lib dist → canonical (preserve .prev).
    let canonical_lib_dist = format!("{}/{}", canonical_root, lib_dist_rel);
    if let Err(e) = install_dist(&werk_lib_dist, &canonical_lib_dist, &mut moved) {
        restore(&moved);
        jsonl(home, role, card, trace, "deploy.rolled_back", ",\"reason\":\"sharedlib-install-fail\"");
        return Err(format!("install of {} dist failed; rolled back: {}", lib, e));
    }
    // identity verify: installed lib dist == built H.
    let installed_lib_sha = dist_sha(&canonical_lib_dist).unwrap_or_default();
    if installed_lib_sha != built_identity {
        restore(&moved);
        jsonl(home, role, card, trace, "deploy.rolled_back", ",\"reason\":\"sharedlib-identity-mismatch\"");
        return Err(format!("installed {} dist sha != built: built={} installed={} — rolled back", lib, built_identity, installed_lib_sha));
    }
    jsonl(home, role, card, trace, "installed", &format!(",\"name\":\"{}\",\"kind\":\"shared-lib\",\"target\":\"{}\",\"identity\":\"{}\"", lib, target, installed_lib_sha));

    // 2. Discover consumers from the graph + install each rebuilt dist → canonical.
    let consumers = discover_consumers(werk_s, &lib_dir_abs);
    jsonl(home, role, card, trace, "sharedlib.consumers.discovered",
        &format!(",\"lib\":\"{}\",\"count\":{},\"consumers\":\"{}\"", lib, consumers.len(),
            consumers.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join("|")));
    for c in &consumers {
        let werk_consumer_dist = format!("{}/{}/dist", werk_s, c.dir_rel);
        let canonical_consumer_dist = format!("{}/{}/dist", canonical_root, c.dir_rel);
        if !Path::new(&werk_consumer_dist).is_dir() {
            restore(&moved);
            jsonl(home, role, card, trace, "deploy.rolled_back", ",\"reason\":\"consumer-dist-missing\"");
            return Err(format!("consumer {} werk dist not found at {} (werk-build cascade should have produced it)", c.name, werk_consumer_dist));
        }
        if let Err(e) = install_dist(&werk_consumer_dist, &canonical_consumer_dist, &mut moved) {
            restore(&moved);
            jsonl(home, role, card, trace, "deploy.rolled_back", ",\"reason\":\"consumer-install-fail\"");
            return Err(format!("install of consumer {} dist failed; rolled back: {}", c.name, e));
        }
        jsonl(home, role, card, trace, "installed", &format!(",\"name\":\"{}\",\"kind\":\"consumer\",\"target\":\"{}\"", c.name, target));
    }

    // 3. AC4 — anti-stale verify: each consumer must RESOLVE the merged lib identity.
    for c in &consumers {
        let resolved_sdk_dist = format!("{}/{}/node_modules/{}/dist", canonical_root, c.dir_rel, lib);
        if !Path::new(&resolved_sdk_dist).exists() {
            restore(&moved);
            jsonl(home, role, card, trace, "deploy.rolled_back", ",\"reason\":\"consumer-cannot-resolve-lib\"");
            return Err(format!(
                "anti-stale: consumer {} cannot resolve {} (no {}); it would run a missing/old lib — rolled back",
                c.name, lib, resolved_sdk_dist
            ));
        }
        let resolved_sha = dist_sha(&resolved_sdk_dist).unwrap_or_default();
        if resolved_sha != built_identity {
            restore(&moved);
            jsonl(home, role, card, trace, "deploy.rolled_back", ",\"reason\":\"consumer-resolves-stale-lib\"");
            return Err(format!(
                "anti-stale: consumer {} resolves {} dist sha {} != merged {} — prod would run STALE, rolled back (#3126)",
                c.name, lib, resolved_sha, built_identity
            ));
        }
        jsonl(home, role, card, trace, "verified", &format!(",\"name\":\"{}\",\"kind\":\"consumer-resolves\",\"lib\":\"{}\",\"identity\":\"{}\"", c.name, lib, resolved_sha));
    }
    Ok(())
}

/// #3126 — copy a werk dist dir to canonical, preserving the prior canonical dist as
/// `<dist>.prev` and recording the move on the rollback stack. cp -R matches the
/// TS-service install's atomic intent.
fn install_dist(werk_dist: &str, canonical_dist: &str, moved: &mut Vec<(String, String)>) -> R<()> {
    let prev = format!("{}.prev", canonical_dist);
    if Path::new(canonical_dist).is_dir() {
        let _ = fs::remove_dir_all(&prev);
        fs::rename(canonical_dist, &prev).map_err(|e| format!("preserve {} → {}: {}", canonical_dist, prev, e))?;
        moved.push((canonical_dist.to_string(), prev.clone()));
    } else {
        // fresh install — record with an empty prev so rollback just removes it.
        if let Some(parent) = Path::new(canonical_dist).parent() {
            let _ = fs::create_dir_all(parent);
        }
        moved.push((canonical_dist.to_string(), prev.clone()));
    }
    run_env(None, &[], "cp", &["-R", werk_dist, canonical_dist]).map(|_| ())
}

/// #3092 — canonical repo root path (where TS service dist gets installed).
/// CHORUS_HOME is the canonical anchor for role sessions; werk_base lives next
/// to it. The TS dist install needs to write THERE, not into the werk.
fn canonical_root_path(home: &Path) -> String {
    env::var("CHORUS_HOME").unwrap_or_else(|_| home.to_string_lossy().to_string())
}

/// #3092 — poll a health URL until 200 or timeout. v1 chorus-deploy uses a
/// shell `curl` loop; we mirror the simplest form (curl -s -f) so a 5xx or
/// connection-refused both fail-fast within the budget.
fn wait_for_health(url: &str, timeout: Duration) -> R<()> {
    let start = Instant::now();
    loop {
        let out = Command::new("curl")
            .args(["-s", "-f", "-o", "/dev/null", "-w", "%{http_code}", "--max-time", "5", url])
            .output();
        if let Ok(o) = out {
            if o.status.success() {
                let code = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if code == "200" {
                    return Ok(());
                }
            }
        }
        if start.elapsed() >= timeout {
            return Err(format!("health smoke {} timed out after {:?}", url, timeout));
        }
        sleep(Duration::from_millis(500));
    }
}

/// #4226 — IS THIS JOB SUPPOSED TO KEEP RUNNING?
///
/// Wren's #4167 merged and was rolled straight back: athena-validate is a
/// StartCalendarInterval job that runs at 07:00 and exits, and the liveness
/// floor below waited fifteen seconds for a pid that will never exist. No
/// scheduled agent could ever pass it, so any card deploying one is stuck at
/// accept.
///
/// A daemon's success is a live process. A scheduled job's success is a clean
/// exit. Asking both the same question is a check that cannot tell "never
/// started" from "already finished" — the same shape that cost the team three
/// separate mornings this week.
///
/// Pure over `launchctl print` output so both readings can be tested.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum JobKind {
    /// RunAtLoad / KeepAlive — expected to stay up.
    Daemon,
    /// StartCalendarInterval / StartInterval — expected to run and exit.
    Scheduled,
}

/// #4396 — does the running==built check apply? A daemon must be running the
/// built binary; a scheduled job is proven by installed==built. A `launchctl
/// print` that could not be read keeps the strict (daemon) check.
pub fn daemon_class(print_out: Option<&str>) -> bool {
    match print_out {
        Some(p) => job_kind(p) == JobKind::Daemon,
        None => true,
    }
}

pub fn job_kind(print_out: &str) -> JobKind {
    let has = |k: &str| print_out.contains(k);
    if has("StartCalendarInterval") || has("StartInterval") || has("com.apple.launchd.calendarinterval") || on_demand(print_out) {
        JobKind::Scheduled
    } else {
        JobKind::Daemon
    }
}

/// #4185 — a job started only on demand (a land kickstarts it) is judged like a
/// scheduled one: finished-clean is up. launchctl lists a daemon's
/// `properties = keepalive | runatload …`; a job with a properties line naming
/// neither never runs by itself. No properties line keeps the strict check.
fn on_demand(print_out: &str) -> bool {
    print_out
        .lines()
        .map(str::trim_start)
        .find(|l| l.starts_with("properties = "))
        .map(|l| !l.contains("keepalive") && !l.contains("runatload"))
        .unwrap_or(false)
}

/// Did the deploy take? Daemon: running with a pid. Scheduled: the plist is
/// loaded and the last run exited 0. A scheduled job that exited NON-zero is
/// still a failure — the point is to stop reading "finished" as "dead", not to
/// stop reading failures.
pub fn deploy_took(print_out: &str) -> bool {
    match job_kind(print_out) {
        JobKind::Daemon => {
            print_out.contains("state = running")
                && print_out.lines().any(|l| l.trim_start().starts_with("pid ="))
        }
        JobKind::Scheduled => {
            let loaded = print_out.contains("state = ") || print_out.contains("program =");
            // The kickstart that a deploy issues starts the job NOW, and a
            // scheduled job can run for minutes (athena-validate sweeps the
            // whole graph). While it runs, launchctl prints
            // `last exit code = (never exited)`. Reading that as a failure
            // re-creates the bug from the other side: the up-check times out
            // at 15s and rolls back a deploy whose job is working correctly.
            // Still running IS the deploy having taken.
            let in_flight = print_out.contains("state = running");
            let last_exit_ok = match print_out
                .lines()
                .find(|l| l.trim_start().starts_with("last exit code ="))
            {
                // "(never exited)" is not a number and is not a failure —
                // it is either never-run-since-load or running right now.
                // Anything else — including a value this does not recognise —
                // is a failure. A check that passes on what it cannot parse
                // cannot separate the two states it exists to separate.
                Some(l) => matches!(
                    l.split('=').nth(1).map(str::trim),
                    Some("0") | Some("(never exited)")
                ),
                // never run since load is not a failure: it is scheduled
                None => true,
            };
            loaded && (in_flight || last_exit_ok)
        }
    }
}

/// #3132 — launchd LIVENESS floor: after a kickstart, poll `launchctl print
/// gui/<uid>/<svc>` until the job reports a running pid, or fail. This is the
/// universal "did the restart take" check for a service that did NOT self-declare a
/// health URL — it proves the process came up and isn't spawn-throttled/crash-looping,
/// without claiming it serves correctly (that's what a health URL would add). Weaker
/// than smoke, but it never blocks a deploy for a missing declaration.
fn wait_for_liveness(svc: &str, timeout: Duration) -> R<()> {
    let label = format!("gui/{}/{}", uid(), svc);
    let start = Instant::now();
    let mut last = String::new();
    loop {
        if let Ok(out) = run_env(None, &[], "launchctl", &["print", &label]) {
            // A live job prints `state = running` and a `pid = <n>`. A crash-looping
            // one prints `state = spawn scheduled`/`waiting` with no pid, or a
            // nonzero `last exit code`. Require a pid + running to pass.
            // #4226 — a scheduled job answers a different question than a daemon.
            if deploy_took(&out) {
                return Ok(());
            }
            last = out;
        }
        if start.elapsed() >= timeout {
            let tail: String = last.lines().take(6).collect::<Vec<_>>().join(" | ");
            return Err(format!("{} not running within {:?} (launchctl: {})", svc, timeout, tail));
        }
        sleep(Duration::from_millis(500));
    }
}

/// #3132 — deploy a plain TS PACKAGE (build script, no LaunchAgent, not a shared lib):
/// a CLI/tool like `cards` or `clearing`. Copy its dist to canonical (preserve .prev),
/// identity-verify installed == built, NO kickstart (nothing to restart). Hash-gated:
/// an unchanged package is skipped (no copy). This closes the stale gap for CLIs that
/// changed on their own (not via a shared-lib cascade) — they were previously
/// unreachable by the deploy verb and silently ran old code.
#[allow(clippy::too_many_arguments)]
fn deploy_ts_package(
    home: &Path, werk_s: &str, role: &str, card: u64, target: &str, trace: &str,
    name: &str, built_dist_sha: &str, dist_dir_rel: &str,
) -> R<()> {
    if target == "werk" {
        // The role's session runs the package from its own werk dist (already built).
        jsonl(home, role, card, trace, "deploy.tspackage.werk-noop", &format!(",\"name\":\"{}\"", name));
        return Ok(());
    }
    let canonical_root = canonical_root_path(home);
    let canonical_dist = format!("{}/{}", canonical_root, dist_dir_rel);
    let werk_dist = format!("{}/{}", werk_s, dist_dir_rel);
    if !Path::new(&werk_dist).is_dir() {
        return Err(died(home, role, card, trace, "dist-not-found",
            format!("TS package deploy: werk dist not found at {} (werk-build should have produced it)", werk_dist)));
    }
    // HASH-GATE: unchanged → skip the copy.
    if let Ok(live_sha) = dist_sha(&canonical_dist) {
        if live_sha == built_dist_sha {
            jsonl(home, role, card, trace, "deploy.skipped",
                &format!(",\"name\":\"{}\",\"kind\":\"ts-package\",\"reason\":\"unchanged\",\"identity\":\"{}\"", name, built_dist_sha));
            return Ok(());
        }
    }
    let mut moved: Vec<(String, String)> = Vec::new();
    if let Err(e) = install_dist(&werk_dist, &canonical_dist, &mut moved) {
        for (canonical, prev) in moved.iter().rev() {
            let _ = fs::remove_dir_all(canonical);
            if Path::new(prev).is_dir() { let _ = fs::rename(prev, canonical); }
        }
        jsonl(home, role, card, trace, "deploy.rolled_back", ",\"reason\":\"tspackage-install-fail\"");
        return Err(format!("install of {} dist failed; rolled back: {}", name, e));
    }
    let installed_sha = dist_sha(&canonical_dist).unwrap_or_default();
    if installed_sha != built_dist_sha {
        for (canonical, prev) in moved.iter().rev() {
            let _ = fs::remove_dir_all(canonical);
            if Path::new(prev).is_dir() { let _ = fs::rename(prev, canonical); }
        }
        jsonl(home, role, card, trace, "deploy.rolled_back", ",\"reason\":\"tspackage-identity-mismatch\"");
        return Err(format!("installed {} dist sha != built: built={} installed={} — rolled back", name, built_dist_sha, installed_sha));
    }
    jsonl(home, role, card, trace, "installed", &format!(",\"name\":\"{}\",\"kind\":\"ts-package\",\"target\":\"{}\",\"identity\":\"{}\"", name, target, installed_sha));
    Ok(())
}

/// The crate's files this card changed (vs origin/main), as paths under `werk_s`.
fn crate_changed_files(werk_s: &str, crate_name: &str) -> Vec<String> {
    let diff = run_env(Some(werk_s), &[], "git", &["-C", werk_s, "diff", "origin/main", "--name-only"]).unwrap_or_default();
    let prefix = format!("{}/", crate_rel_dir(Path::new(werk_s), crate_name));
    diff.lines().map(|l| l.trim().to_string()).filter(|l| l.starts_with(&prefix)).collect()
}

/// Did this card change the crate's source (vs origin/main)? Drives the AC2
/// stale-build guard together with `rebuild_took` (#4200).
fn crate_source_changed(werk_s: &str, crate_name: &str) -> bool {
    !crate_changed_files(werk_s, crate_name).is_empty()
}

/// #4200 — the newest mtime among the crate's changed source files (None when none exist on disk).
fn newest_changed_source_mtime(werk_s: &str, crate_name: &str) -> Option<std::time::SystemTime> {
    crate_changed_files(werk_s, crate_name)
        .iter()
        .filter_map(|rel| file_mtime(&format!("{}/{}", werk_s, rel)))
        .max()
}

fn file_mtime(path: &str) -> Option<std::time::SystemTime> {
    fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

/// #4200 — pure: did cargo relink after the source changed? A built binary at least
/// as new as the newest changed source file means the rebuild took, so an identical
/// cdhash is the compiler's proof of no effect (test-only, comment-only, doc-only
/// changes). A built binary older than the changed source means the rebuild never
/// happened: the stale build the guard exists for. No changed source on disk (files
/// deleted) → treated as took, there is nothing newer to have missed.
pub fn rebuild_took(built: Option<std::time::SystemTime>, newest_source: Option<std::time::SystemTime>) -> bool {
    match (built, newest_source) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(b), Some(s)) => b >= s,
    }
}

/// #4570 — what `ensure_agent_installed` did for a label.
#[derive(Debug, PartialEq)]
pub enum AgentInstall { Loaded, Installed, Missing(PathBuf) }

/// #4570 — Silas: the 4th land (athena-make 08-22, pulse-api 10-10, runner 10-13,
/// clearing-v2 10-16) that failed because prod deploy only kickstarts, and a
/// kickstart cannot start a LaunchAgent nobody loaded. Only demo_env bootstrapped.
/// Now: a label that is not loaded, whose plist is in launchagents-canonical, is
/// copied to the LaunchAgents dir and bootstrapped. No canonical plist → Missing,
/// and the kickstart after it fails loud exactly as before (nothing is invented).
pub fn ensure_agent_installed(
    label: &str, canonical_root: &str, agents_dir: &Path,
    is_loaded: &dyn Fn(&str) -> bool, bootstrap: &dyn Fn(&Path) -> R<String>,
) -> R<AgentInstall> {
    if is_loaded(label) { return Ok(AgentInstall::Loaded); }
    let src = Path::new(canonical_root).join("platform/scripts/launchagents-canonical").join(format!("{}.plist", label));
    if !src.is_file() { return Ok(AgentInstall::Missing(src)); }
    let dst = agents_dir.join(format!("{}.plist", label));
    if let Some(parent) = dst.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::copy(&src, &dst).map_err(|e| format!("install {} → {}: {}", src.display(), dst.display(), e))?;
    bootstrap(&dst)?;
    Ok(AgentInstall::Installed)
}

/// #4570 — Silas's review: a deploy that bootstrapped an agent and then fails its
/// smoke must not leave a crash loop: boot it out and remove the copied plist.
pub fn uninstall_agent(label: &str, agents_dir: &Path, bootout: &dyn Fn(&str) -> R<String>) -> R<()> {
    let _ = bootout(label);
    let dst = agents_dir.join(format!("{}.plist", label));
    if dst.exists() { fs::remove_file(&dst).map_err(|e| format!("remove {}: {}", dst.display(), e))?; }
    Ok(())
}

fn launch_agents_dir() -> PathBuf { PathBuf::from(env::var("HOME").unwrap_or_default()).join("Library/LaunchAgents") }

/// #4570 — install-if-unloaded, then kickstart; says whether it installed.
fn kickstart_prod_reporting(label: &str) -> (R<AgentInstall>, R<String>) {
    let home = env::var("HOME").unwrap_or_default();
    let root = env::var("CHORUS_HOME").unwrap_or_else(|_| format!("{}/CascadeProjects/chorus", home));
    let loaded = |l: &str| run_env(None, &[], "launchctl", &["print", &format!("gui/{}/{}", uid(), l)]).is_ok();
    let boot = |p: &Path| run_env(None, &[], "launchctl", &["bootstrap", &format!("gui/{}", uid()), &p.to_string_lossy()]);
    let installed = ensure_agent_installed(label, &root, &launch_agents_dir(), &loaded, &boot);
    let kicked = run_env(None, &[], "launchctl", &["kickstart", "-k", &format!("gui/{}/{}", uid(), label)]);
    (installed, kicked)
}

/// #4895 — the pid launchd reports for a loaded agent (`pid = N` in `launchctl print`),
/// None when it is not running or not loaded.
pub fn pid_from_print(print: &str) -> Option<u32> {
    print.lines().map(str::trim).find_map(|l| l.strip_prefix("pid = ").and_then(|p| p.trim().parse().ok()))
}

fn service_pid(label: &str) -> Option<u32> {
    let out = run_env(None, &[], "launchctl", &["print", &format!("gui/{}/{}", uid(), label)]).ok()?;
    pid_from_print(&out)
}

/// #4895 — a deploy restarted the service only if a process runs now that did not run
/// before. A kickstart error, no process after, or the same pid is not-restarted.
/// `before` None (it was not running) needs only a process after.
pub fn restart_verdict(before: Option<u32>, after: Option<u32>, kick_err: Option<&str>) -> Result<(), String> {
    match (before, after) {
        (_, None) => Err(format!("not-restarted: no process after the kickstart{}", kick_err.map(|e| format!(" ({})", e)).unwrap_or_default())),
        (Some(b), Some(a)) if a == b => Err(format!("not-restarted: pid {} still running the old code{}", a, kick_err.map(|e| format!(" (kickstart: {})", e)).unwrap_or_default())),
        _ => Ok(()),
    }
}

/// #4570 — every prod kickstart goes through here: install-if-unloaded, then kickstart.
fn kickstart_prod(label: &str) -> R<String> {
    let (installed, kicked) = kickstart_prod_reporting(label);
    installed?;
    kicked
}

fn uid() -> u32 {
    #[cfg(unix)]
    {
        extern "C" {
            fn getuid() -> u32;
        }
        let u = unsafe { getuid() };
        if u != 0 {
            return u;
        }
    }
    // best-effort: $UID or 501 default (the install host).
    env::var("UID").ok().and_then(|s| s.parse().ok()).unwrap_or(501)
}

/// #3101 — the canonical CLI-verb wrapper: the role's werk slot first, else the
/// installed binary. #4444 reopen 3 — the slot var is derived from the role.
/// #4414 — only the role's own account, or a runner with CHORUS_USE_SLOT=1, reaches a slot.
/// #4414 — the header every generated wrapper carries; refresh_stale_wrappers knows a
/// generated file by it (one source: canonical_wrapper writes exactly this line).
pub const WRAPPER_SENTINEL: &str = "# Auto-generated by werk-deploy (#3101). Routes to role-slot first.";
/// The part every generated header has had since #3101 (older ones end differently).
pub const WRAPPER_SENTINEL_PREFIX: &str = "# Auto-generated by werk-deploy (#3101)";

pub fn canonical_wrapper(bin: &str, bin_path: &str) -> String {
    format!(
        "#!/bin/sh\n{sentinel}\n\
# #4444 reopen 3: the slot var is derived from the role (abby-normal -> WERK_ABBY_NORMAL_BIN).\n\
slot=\"\"\n\
case \"${{CHORUS_ROLE:-}}\" in\n\
  *[!a-z0-9-]*|'') ;;\n\
  *) v=\"WERK_$(printf '%s' \"$CHORUS_ROLE\" | tr 'a-z-' 'A-Z_')_BIN\"; eval \"d=\\${{$v:-}}\"; [ -n \"$d\" ] && slot=\"$d/{name}\" ;;\n\
esac\n\
# #4414: a slot answers only the role's own account, or a runner that opts in (CHORUS_USE_SLOT=1).\n\
# Jeff's shell sources chorus-env-setup (every WERK_*_BIN) and never sets it, so a card's build never answers him.\n\
if [ -n \"$slot\" ] && [ \"$(id -un)\" != \"chorus-$CHORUS_ROLE\" ] && [ \"${{CHORUS_USE_SLOT:-}}\" != 1 ]; then slot=\"\"; fi\n\
if [ -n \"$slot\" ] && [ -x \"$slot\" ]; then\n\
  # #4853: a slot runs as whoever calls this wrapper (the runner runs as jeffbridwell).\n\
  # Refuse a symlink, or a slot or dir that group/other can write or that is owned by\n\
  # anyone but this account, root, or the owner of the installed binary. That owner\n\
  # (jeffbridwell, who owns ~/.chorus/bin) lets a role run its runner-installed slot;\n\
  # it never lets the runner run a role-owned one, the runner's own uid is not a role's.\n\
  ok=\" $(id -u) 0 $(stat -f %u \"{bin_path}\" 2>/dev/null) \"\n\
  for p in \"$slot\" \"${{slot%/*}}\"; do\n\
    if [ -L \"$p\" ]; then echo \"refusing $slot: $p is a symlink (#4853)\" >&2; exit 126; fi\n\
    um=$(stat -f '%u %Lp' \"$p\" 2>/dev/null) || {{ echo \"refusing $slot: cannot read $p (#4853)\" >&2; exit 126; }}\n\
    u=${{um% *}}; m=${{um#* }}\n\
    case \"$ok\" in *\" $u \"*) ;; *) echo \"refusing $slot: $p is owned by uid $u, not this account or the installer (#4853)\" >&2; exit 126 ;; esac\n\
    if [ $(( 0$m & 022 )) -ne 0 ]; then echo \"refusing $slot: $p is writable by group or other (mode $m) (#4853)\" >&2; exit 126; fi\n\
  done\n\
  exec \"$slot\" \"$@\"\n\
fi\n\
exec \"{bin_path}\" \"$@\"\n",
        name = bin,
        bin_path = bin_path,
        sentinel = WRAPPER_SENTINEL,
    )
}

/// #4414 (Silas 14:31, code review) — replace a file a hook may exec at any moment: write a
/// temp file beside it with `mode`, then rename over it. Never a half-written script.
pub fn atomic_replace(path: &str, text: &str, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = Path::new(path).parent().map(|p| p.to_string_lossy().to_string()).unwrap_or_else(|| ".".into());
    let name = Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tmp = format!("{}/.{}.replace-{}", dir, name, std::process::id());
    let r = fs::write(&tmp, text)
        .and_then(|_| fs::set_permissions(&tmp, fs::Permissions::from_mode(mode)))
        .and_then(|_| fs::rename(&tmp, path));
    if r.is_err() { let _ = fs::remove_file(&tmp); }
    r
}

/// The env var holding a role's werk bin slot: WERK_<ROLE>_BIN, hyphens as '_'.
pub fn werk_slot_var(role: &str) -> String {
    format!("WERK_{}_BIN", role.to_uppercase().replace('-', "_"))
}

fn installed_path(target: &str, role: &str, bin: &str) -> String {
    let home = env::var("HOME").unwrap_or_default();
    if target == "werk" {
        // #4444 reopen 3 — abby-normal's slot is WERK_ABBY_NORMAL_BIN: a hyphen is
        // not legal in an env name, so it maps to '_' (the same rule chorus-bin-install
        // uses). Without it run 6 of #4530 read "WERK_ABBY-NORMAL_BIN", found nothing,
        // and rolled back a good install as installed=None (14 Oct 19:24).
        let slot = env::var(werk_slot_var(role)).unwrap_or_default();
        format!("{}/{}", slot, bin)
    } else {
        env::var("CHORUS_BIN").map(|d| format!("{}/{}", d, bin)).unwrap_or_else(|_| format!("{}/.chorus/bin/{}", home, bin))
    }
}

/// gh commit-status chorus/deploy/<card> carrying the deployed cdhash + target (best-effort).
fn register_gh(werk_s: &str, card: u64, role: &str, trace: &str, crate_name: &str, cdhash: &str, target: &str) -> R<()> {
    let sha = run_env(Some(werk_s), &[], "git", &["-C", werk_s, "rev-parse", "HEAD"])?.trim().to_string();
    let endpoint = format!("repos/{{owner}}/{{repo}}/statuses/{}", sha);
    let desc = format!("role={} trace={} crate={} cdhash={} target={} status=deployed", role, trace, crate_name, cdhash, target);
    run_env(
        Some(werk_s),
        &[],
        "gh",
        &["api", &endpoint, "-f", "state=success", "-f", &format!("context=chorus/deploy/{}", card), "-f", &format!("description={}", desc)],
    )
    .map(|_| ())
}

/// All-or-nothing rollback (AC4): restore the prior binary atomically. Best-effort but
/// loud — a failed rollback is the worst case (logged for ops). For canonical, restore
/// via chorus-bin-install --rollback (prior binary kept by the install primitive) +
/// re-kickstart; for werk slot, the role slot is disposable so removal suffices.
// All 8 inputs are genuinely needed for an atomic restore + its witness line
// (who/what/where/why); bundling them into a struct would add indirection without
// reducing the real fan-in. The lint is the wrong call for a finalize-step helper.
#[allow(clippy::too_many_arguments)]
fn rollback(home: &Path, werk_s: &str, role: &str, card: u64, trace: &str, target: &str, bin: &str, reason: &str) {
    jsonl(home, role, card, trace, "deploy.rolled_back", &format!(",\"reason\":\"{}\",\"target\":\"{}\"", reason, target));
    let _ = run_env(Some(werk_s), &[("CHORUS_ROLE", role)], &chorus_bin_install_cmd(home, werk_s), &["--target", target, "--rollback", bin]);
    if target == "canonical" {
        let svc = service_for_crate(bin);
        emit_rollback_stop(home, role, card, trace, &svc, reason);
        let _ = kickstart_prod(&svc);
    }
}

/// #4446 — the fields of the service.stopped a rollback writes before it
/// restarts a service. The 2026-10-06 22:23 hooks outage was a rollback that
/// stopped the daemon and said so only in the deploy's own jsonl, never on the
/// spine. Pure so the shape is tested without stopping anything.
pub fn rollback_stop_fields<'a>(svc: &'a str, reason: &str) -> Vec<(&'static str, String)> {
    vec![("service", svc.to_string()), ("reason", format!("rollback: {}", reason)), ("by", "werk-deploy".to_string())]
}

fn emit_rollback_stop(home: &Path, role: &str, card: u64, trace: &str, svc: &str, reason: &str) {
    let fields = rollback_stop_fields(svc, reason);
    let extras: Vec<(&str, &str)> = fields.iter().map(|(k, v)| (*k, v.as_str())).collect();
    emit_spine(home, "service.stopped", role, card, trace, &extras);
}

#[cfg(test)]
mod model_source_tests {
    use super::changed_model_sources;

    #[test]
    fn ontology_ttls_trigger() {
        let diff = "roles/silas/ontology/chorus.ttl\nroles/wren/ontology/board-3654.ttl\nplatform/api/src/server.ts";
        assert_eq!(
            changed_model_sources(diff),
            vec!["roles/silas/ontology/chorus.ttl", "roles/wren/ontology/board-3654.ttl"]
        );
    }

    /// NEGATIVE PROOF (#3734): the states this classifier must NOT fire on — a .ttl
    /// outside the ontology homes, an ADR markdown, a code file. If it fired on
    /// shapes.ttl every api card would run a pointless (and guard-risky) model deploy.
    #[test]
    fn non_model_ttls_and_code_do_not_trigger() {
        let diff = "platform/api/src/sparql/shapes.ttl\nroles/silas/adr/ADR-055-harness-dependency-boundary.md\nroles/silas/next-session.md\nplatform/services/werk-deploy/src/lib.rs";
        assert!(changed_model_sources(diff).is_empty());
    }

    #[test]
    fn staged_retirements_trigger_the_model_deploy() {
        // #3752 — a card whose only model-side change is staging a retirement
        // must still run the model deploy; the retirement section is what
        // executes the staged delete.
        let diff = "designing/schemas/model-retirements.jsonl\nplatform/services/chorus-model/src/tbox.rs";
        assert_eq!(changed_model_sources(diff), vec!["designing/schemas/model-retirements.jsonl"]);
    }

    #[test]
    fn model_only_diff_is_not_a_noop() {
        // The exact #3735 shape: a card whose ONLY change is a model TTL. Pre-#3736 this
        // fell through deploy_canonical's no-op branch; the classifier must catch it.
        let diff = "roles/silas/ontology/security-model-3618.ttl";
        assert_eq!(changed_model_sources(diff).len(), 1);
    }

    #[test]
    fn model_plus_public_page_is_model_only_not_a_death() {
        // #4045 — the exact diff that died at deploy-werk on 2026-09-02 09:03:
        // a shape change, the page that renders the
        // new properties, and a bats test. Nothing here builds.
        let diff = "roles/silas/ontology/chorus.ttl\nplatform/api/public/athena/product.html\nplatform/api/public/athena/products.html\nplatform/tests/4045-spine-product.bats";
        assert!(super::empty_summary_is_model_only(diff), "model + public page must be model-only");
        assert!(!super::empty_summary_is_config_only(diff), "a model change is not config-only");
    }

    /// #4432 (Jeff 2026-10-06: "why do we reload this data as part of our deploy") —
    /// row files are not deployed. The #4080 land diff (row files + a page + bats, no
    /// ontology source) is config-only: nothing replays rows over the store.
    #[test]
    fn row_files_only_diff_deploys_nothing() {
        let diff = "designing/data/document-instances.ttl\ndesigning/data/product-instances.ttl\nplatform/api/public/athena/product.html\nplatform/tests/4080-products-sections.bats";
        assert!(super::changed_model_sources(diff).is_empty());
        assert!(!super::empty_summary_is_model_only(diff), "row files are not a model change");
        assert!(super::empty_summary_is_config_only(diff), "row files deploy nothing");
    }

    #[test]
    fn model_plus_real_ts_change_still_dies() {
        // Negative proof (#3734): the asset drop must not widen into "any chorus-api
        // change is fine". A real TS source beside the model is a buildable change
        // that produced no pairs — that is still the broken/under-scoped build.
        let diff = "roles/silas/ontology/chorus.ttl\nplatform/api/src/handlers/products.ts";
        assert!(!super::empty_summary_is_model_only(diff));
        assert!(!super::empty_summary_is_config_only(diff));
    }
}

#[cfg(test)]
mod running_verdict_tests {
    // #3528 — the running-proof verdict logic (#3517 inc2, the 2026-06-04 stale-daemon
    // catcher) was PURE-by-design but never unit-tested — its only coverage was the
    // macOS-launchd e2e tests, which can't run on the Linux CI runner (BSD date -v/-j).
    // These pure tests exercise all 5 branches cross-platform (no shell), so the safety
    // logic stays covered on every CI push; the e2e tests verify the macOS shelling
    // where the runtime actually lives.
    use super::{daemon_class, running_verdict, RunVerdict};

    const SCHEDULED: &str = "gui/501/com.chorus.athena-validate = {\n\tstate = not running\n\tprogram = /x/athena-validate\n\tevent triggers = {\n\t\tcom.apple.launchd.calendarinterval.501 => {\n\t\t\tStartCalendarInterval = 7:00\n\t\t}\n\t}\n}";
    const DAEMON: &str = "gui/501/com.chorus.hooks = {\n\tstate = running\n\tpid = 123\n\tprogram = /x/chorus-hooks\n}";

    #[test]
    fn scheduled_job_verifies_on_installed_equals_built_without_a_process() {
        // #4396 — athena-validate at 09:49 on 09-28: installed==built, no pid, RED before
        assert_eq!(running_verdict(daemon_class(Some(SCHEDULED)), "SAME", "SAME", None), RunVerdict::Ok);
    }

    /// NEGATIVE PROOF (#3734): a daemon with no resolvable process is still RED
    /// (Unknown), and an unreadable print keeps the strict daemon check.
    #[test]
    fn daemon_or_unreadable_print_without_a_process_stays_unknown() {
        assert_eq!(running_verdict(daemon_class(Some(DAEMON)), "SAME", "SAME", None), RunVerdict::Unknown);
        assert_eq!(running_verdict(daemon_class(None), "SAME", "SAME", None), RunVerdict::Unknown);
    }

    #[test]
    fn one_shot_cli_is_ok_without_a_live_process() {
        // class_is_daemon=false → install-verify already gated it, no running process to prove.
        assert_eq!(running_verdict(false, "AAA", "AAA", None), RunVerdict::Ok);
        assert_eq!(running_verdict(false, "AAA", "BBB", Some(false)), RunVerdict::Ok);
    }

    #[test]
    fn installed_not_equal_built_is_mismatch_regardless_of_process() {
        // a broken install reds before the process state even matters.
        assert_eq!(running_verdict(true, "BUILT", "STALE_INSTALL", Some(true)), RunVerdict::Mismatch);
        assert_eq!(running_verdict(true, "BUILT", "STALE_INSTALL", None), RunVerdict::Mismatch);
    }

    #[test]
    fn daemon_restarted_onto_built_is_ok() {
        assert_eq!(running_verdict(true, "SAME", "SAME", Some(true)), RunVerdict::Ok);
    }

    #[test]
    fn daemon_did_not_restart_is_stale_06_04() {
        // installed==built but the process never restarted onto it → old inode → Stale.
        assert_eq!(running_verdict(true, "SAME", "SAME", Some(false)), RunVerdict::Stale);
    }

    #[test]
    fn unresolvable_pid_is_unknown_red() {
        // PID/start-time unresolvable → Unknown (the contract's unknown=RED; never silent-pass).
        assert_eq!(running_verdict(true, "SAME", "SAME", None), RunVerdict::Unknown);
    }
}

/// #3817 — is an EMPTY build summary explained by the diff (nothing buildable
/// changed)? True only when every classifier the canonical path trusts comes
/// back empty: no service crates, no TS services, no model sources. Anything
/// else means the empty summary is a failure, not a no-op.
/// #3846 (ADR-058) — a diff whose only BUILDABLE content is model sources:
/// zero service crates, zero TS services, at least one model source. Such a
/// card's variant no-ops the deploy (the model deploys at land, #3736) and its
/// demo proves the model via athena-validate. Distinct from config-only: a
/// model diff is real deployable content with a DIFFERENT deploy moment, not
/// an absence of content. Crates/TS present alongside model sources → NOT
/// model-only — the empty build summary still means a broken/under-scoped
/// build and must die.
pub fn empty_summary_is_model_only(diff: &str) -> bool {
    // #4045 — same asset drop as config-only. A model card that also touches a
    // page under platform/api/public/ (the page that RENDERS the new model
    // properties — the normal shape of a model card, not an edge case) read the
    // html as a chorus-api TS change, was neither config-only nor model-only,
    // and died "no crate=cdhash pairs" (#3487 class, hit 08-27 and again here).
    let buildable = drop_build_irrelevant(diff);
    !touches_a_crate(&buildable)
        && changed_ts_services(&buildable).is_empty()
        && !changed_model_sources(&buildable).is_empty()
}

/// Lines that need no build, dropped BEFORE classification (Wren's #3810: a
/// page-only diff like platform/api/public/index.html sits inside the chorus-api
/// dir but needs no build — the variant serves public/ straight from the werk).
/// Mirrors werk-build's build-irrelevant rule so the verbs agree on what an
/// empty summary can explain. Shared by the config-only and model-only checks.
pub fn drop_build_irrelevant(diff: &str) -> String {
    diff.lines()
        .filter(|l| {
            let l = l.trim();
            let asset_ext = [".md", ".html", ".png", ".jpg", ".jpeg", ".gif", ".svg", ".txt", ".pdf"]
                .iter().any(|e| l.ends_with(e));
            let static_dir = l.contains("/public/");
            !(asset_ext || static_dir)
        })
        .map(|l| format!("{}\n", l))
        .collect()
}

pub fn empty_summary_is_config_only(diff: &str) -> bool {
    let buildable = drop_build_irrelevant(diff);
    !touches_a_crate(&buildable)
        && changed_ts_services(&buildable).is_empty()
        && changed_model_sources(&buildable).is_empty()
}


#[cfg(test)]
mod rebuild_took_tests {
    use super::rebuild_took;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn a_fresh_relink_with_an_identical_binary_is_not_stale() {
        let src = UNIX_EPOCH + Duration::from_secs(1_000);
        let built = UNIX_EPOCH + Duration::from_secs(1_060);
        assert!(rebuild_took(Some(built), Some(src)), "binary newer than its changed source: the rebuild took");
        assert!(rebuild_took(Some(src), Some(src)), "same second counts as took");
    }

    #[test]
    fn negative_proof_a_binary_older_than_its_changed_source_is_stale() {
        let src = UNIX_EPOCH + Duration::from_secs(1_000);
        let built = UNIX_EPOCH + Duration::from_secs(940);
        assert!(!rebuild_took(Some(built), Some(src)), "cargo never relinked: refuse");
        assert!(!rebuild_took(None, Some(src)), "no built binary at all: refuse");
    }

    #[test]
    fn changed_source_that_no_longer_exists_cannot_make_a_build_stale() {
        let built = UNIX_EPOCH + Duration::from_secs(1);
        assert!(rebuild_took(Some(built), None));
    }
}

#[cfg(test)]
mod lib_dependents_4412 {
    use super::with_lib_dependents;
    use std::fs;

    fn krate(root: &std::path::Path, name: &str, bin: bool) {
        let d = root.join("platform/services").join(name);
        fs::create_dir_all(d.join("src")).unwrap();
        fs::write(d.join("Cargo.toml"), format!("[package]\nname = \"{name}\"\n")).unwrap();
        fs::write(d.join("src").join(if bin { "main.rs" } else { "lib.rs" }), "").unwrap();
    }
    fn s(v: &[&str]) -> Vec<String> { v.iter().map(|x| x.to_string()).collect() }
    fn e(v: &[(&str, &str)]) -> Vec<(String, String)> { v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() }

    #[test]
    fn a_changed_lib_deploys_every_binary_that_links_it_even_through_another_lib() {
        let t = std::env::temp_dir().join(format!("wd-4412-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        krate(&t, "oidc", false); krate(&t, "mid", false); krate(&t, "make", true); krate(&t, "model", true); krate(&t, "other", true);
        let edges = e(&[("oidc", "make"), ("oidc", "mid"), ("mid", "model")]);
        let got = with_lib_dependents(&t, &s(&["principal"]), &s(&["oidc"]), &edges);
        assert_eq!(got, s(&["principal", "make", "model"]));
        // NEGATIVE PROOF: no changed lib, nothing added; an unrelated binary never rides along
        assert_eq!(with_lib_dependents(&t, &s(&["principal"]), &[], &edges), s(&["principal"]));
        assert!(!got.contains(&"other".to_string()) && !got.contains(&"mid".to_string()));
        let _ = fs::remove_dir_all(&t);
    }
}

#[cfg(test)]
mod rollback_stop_4446 {
    use super::rollback_stop_fields;

    #[test]
    fn a_rollback_names_the_service_it_stopped_and_why() {
        let f = rollback_stop_fields("com.chorus.hooks", "cdhash-mismatch");
        assert!(f.contains(&("service", "com.chorus.hooks".to_string())));
        assert!(f.contains(&("reason", "rollback: cdhash-mismatch".to_string())));
        assert!(f.contains(&("by", "werk-deploy".to_string())));
    }
}

#[cfg(test)]
mod manifest_4773 {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn start_stub_door(expect_fail: bool) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind stub door");
        let port = listener.local_addr().unwrap().port();
        let url = format!("http://127.0.0.1:{}", port);
        let (tx, rx) = std::sync::mpsc::channel();

        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if let Ok(mut s) = stream {
                    let mut buf = [0u8; 4096];
                    let n = s.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let _ = tx.send(req.clone());

                    if req.starts_with("GET ") {
                        let body = r#"{"apiVersion":"v1","kind":"Deployment","data":[{"name":"dep-prior-testbin"}]}"#;
                        let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", body.len(), body);
                        let _ = s.write_all(resp.as_bytes());
                    } else if expect_fail {
                        let body = r#"{"error":"validation","message":"rejected by stub"}"#;
                        let resp = format!("HTTP/1.1 422 Unprocessable Entity\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", body.len(), body);
                        let _ = s.write_all(resp.as_bytes());
                    } else if req.contains("\"deployedBy\":\"principal-") || req.contains("\"landedFor\":\"role-") {
                        let body = r#"{"error":"validation","message":"athena-model: double-prefix: pass the bare name; the mint adds the prefix (ADR-040 Rule 0)"}"#;
                        let resp = format!("HTTP/1.1 422 Unprocessable Entity\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", body.len(), body);
                        let _ = s.write_all(resp.as_bytes());
                    } else {
                        let body = r#"{"status":"created","name":"dep-new"}"#;
                        let resp = format!("HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", body.len(), body);
                        let _ = s.write_all(resp.as_bytes());
                    }
                }
            }
        });

        (url, rx)
    }

    #[test]
    fn test_post_deployment_manifest_to_stub_door() {
        let (door, rx) = start_stub_door(false);
        let res = post_deployment_manifest(&door, Some("mock-token"), 4773, "commit123", "testbin", "cdhash123", "sha256abc", "silas", "library", Some("dep-prior"), None);
        assert!(res.is_ok(), "posting manifest to stub door should succeed: {:?}", res);
        let req = rx.recv().expect("receive request");
        assert!(req.contains("Authorization: Bearer mock-token"), "request must carry token: {req}");
        assert!(req.contains("\"previous\":\"dep-prior\""), "request must carry previous: {req}");
        assert!(req.contains("\"targetMachine\":\"library\""), "request must carry targetMachine: {req}");
        assert!(req.contains("\"deployedBy\":\"deployer\""), "request must carry deployedBy=deployer: {req}");
        assert!(req.contains("\"landedFor\":\"silas\""), "request must carry landedFor=silas: {req}");
        // #4965 — the fields platform/tests/4773 used to grep from a python stub the
        // test never posted to (it posts here, to its own stub)
        assert!(req.contains("\"cdhash\":\"cdhash123\""), "request must carry cdhash: {req}");
        assert!(req.contains("\"deployedCommit\":\"commit123\""), "request must carry deployedCommit: {req}");
        assert!(req.contains("\"sha256\":\"sha256abc\""), "request must carry sha256: {req}");
    }

    #[test]
    fn test_post_manifest_double_prefix_negative_proof() {
        let (door, rx) = start_stub_door(false);
        // 1. Role passed with role- prefix is stripped to bare name so it succeeds
        let res = post_deployment_manifest(&door, Some("mock-token"), 4773, "commit123", "testbin", "cdhash123", "sha256abc", "role-silas", "library", None, None);
        assert!(res.is_ok(), "role with role- prefix should be stripped to bare name: {:?}", res);
        let req = rx.recv().expect("receive request");
        assert!(req.contains("\"landedFor\":\"silas\""), "landedFor must be bare: {req}");

        // 2. Direct POST with double-prefixed value is refused with 422 double-prefix by stub door
        let mut cmd = Command::new("curl");
        cmd.args([
            "-s", "-S", "-m", "5", "-X", "POST",
            "-H", "Content-Type: application/json",
            "-w", "\n%{http_code}",
            "-d", r#"{"deployedBy":"principal-deployer","landedFor":"role-silas"}"#,
            &format!("{}/v1/cicd/deployments", door),
        ]);
        let out = cmd.output().expect("curl stub door");
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("422"), "stub door must return 422 for double-prefix: {text}");
        assert!(text.contains("double-prefix"), "error must mention double-prefix: {text}");
    }



    #[test]
    fn test_resolve_binary_target_path_prefers_bin_suffix() {
        let tmp = std::env::temp_dir().join(format!("test_target_path_{}", now_epoch()));
        std::fs::create_dir_all(&tmp).expect("create tmp dir");
        let script = tmp.join("tool_x");
        let binary = tmp.join("tool_x-bin");
        std::fs::write(&script, "#!/bin/sh\nexec tool_x-bin\n").expect("write script");
        std::fs::write(&binary, "mach-o-binary-content").expect("write binary");

        let resolved = resolve_binary_target_path(script.to_str().unwrap());
        assert_eq!(resolved, binary.to_str().unwrap(), "must prefer <bin>-bin when present");

        let _ = std::fs::remove_file(&binary);
        let resolved_fallback = resolve_binary_target_path(script.to_str().unwrap());
        assert_eq!(resolved_fallback, script.to_str().unwrap(), "must fall back to <bin> when -bin absent");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn test_post_rollback_manifest_to_stub_door() {
        let (door, rx) = start_stub_door(false);
        let res = post_deployment_manifest(&door, Some("mock-token"), 4773, "commit123", "testbin", "cdhash123", "sha256abc", "silas", "library", None, Some("dep-prior"));
        assert!(res.is_ok(), "posting rollback manifest to stub door should succeed: {:?}", res);
        let req = rx.recv().expect("receive request");
        assert!(req.contains("\"rollbackOf\":\"dep-prior\""), "request must carry rollbackOf: {req}");
    }

    #[test]
    fn test_post_manifest_rejection_returns_error() {
        let (door, _) = start_stub_door(true);
        let res = post_deployment_manifest(&door, Some("mock-token"), 4773, "commit123", "testbin", "cdhash123", "sha256abc", "silas", "library", None, None);
        assert!(res.is_err(), "posting to rejected stub door must return Err: {:?}", res);
    }

    #[test]
    fn test_latest_deployment_filters_exact_unit_and_picks_newest() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        let url = format!("http://127.0.0.1:{}", port);

        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if let Ok(mut s) = stream {
                    let mut buf = [0u8; 1024];
                    let _ = s.read(&mut buf);
                    let body = r#"{
                        "apiVersion": "v1",
                        "kind": "Deployment",
                        "data": [
                            {"name": "dep-old-werk", "deployedUnit": "werk", "deployedAt": "2026-11-09T10:00:00Z"},
                            {"name": "dep-old-wd", "deployedUnit": "werk-deploy", "deployedAt": "2026-11-09T10:15:00Z"},
                            {"name": "dep-new-wd", "deployedUnit": "werk-deploy", "deployedAt": "2026-11-09T11:00:00Z"}
                        ]
                    }"#;
                    let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}", body.len(), body);
                    let _ = s.write_all(resp.as_bytes());
                }
            }
        });

        // Exact match for "werk" must NOT return "dep-new-wd"
        let latest_werk = latest_deployment_for_binary(&url, "werk");
        assert_eq!(latest_werk, Some("dep-old-werk".into()));

        // Exact match for "werk-deploy" must return the newest one ("dep-new-wd")
        let latest_wd = latest_deployment_for_binary(&url, "werk-deploy");
        assert_eq!(latest_wd, Some("dep-new-wd".into()));
    }
}
