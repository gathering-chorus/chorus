//! werk-build — `/werk/build` v2 logic (card #3061).
//!
//! Self-contained: std only; calls `git`, `gh`, and `build-signed.sh` as
//! subprocesses. No dependency on any other chorus code (ADR-032 §1 blueprint;
//! mirrors werk-pull #3045).
//!
//! Recompile + sign a card's crate IN THE WERK and emit its cdhash.
//! - NO install, no system mutation, no rollback — build is non-mutating
//!   (BUILD_SKIP_INSTALL=1). All install/slot logic lives in werk-deploy (#3062);
//!   build is slot-agnostic (the cdhash is the contract between them).
//! - Build-invariance: same source commit -> same cdhash (the deploy/verify gate).
//! - Refuses if the `<role>/<card>` werk/branch doesn't exist; never builds canonical.
//! - JSONL witness per step: best-effort, NEVER affects the operation.

use std::collections::BTreeSet;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;

// #3513 — the ONE shared failure classifier (failure_class / fail_extra).
// Single source under services/shared, compiled into every verb. Not a crate, not a verb.
include!("../../shared/failure_class.rs");
include!("../../shared/trace_carrier.rs"); // #4771
// #3821 — the ONE diff→units scoping core, shared with werk-test (source-include).
include!("../../shared/scope_units.rs");
include!("../../shared/crate_dirs.rs");
include!("../../shared/target_seed.rs");
include!("../../shared/build_bundle.rs"); // #5060
include!("../../shared/crate_bins.rs"); // #5060 every binary a crate emits
include!("../../shared/pkg_json.rs"); // #5060 one package.json reader
include!("../../shared/target_werk.rs"); // #4522 a target repo's werk
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
    // #4810 — APFS copy-on-write clone of a whole tree in one call (macOS libc).
    fn clonefile(src: *const std::os::raw::c_char, dst: *const std::os::raw::c_char, flags: u32) -> i32;
}
const LOCK_EX_NB: i32 = 0x02 | 0x04; // LOCK_EX | LOCK_NB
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

/// Shared trace per ADR-032 §3: CHORUS_TRACE_ID env -> /tmp/<card>-trace file ->
/// mint-and-persist (write the file so downstream verbs inherit). The file is the
/// cross-process carrier (verbs are separate processes). Unlike werk-pull's
/// fresh-mint (its #3063 drift), this threads one trace across pull->...->accept.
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

pub fn jsonl_line(ts: u128, event: &str, role: &str, card: u64, trace: &str, extra: &str) -> String {
    format!(
        "{{\"ts\":{},\"event\":\"{}\",\"role\":\"{}\",\"card_id\":{},\"trace_id\":\"{}\"{}}}\n",
        ts, event, role, card, trace, extra
    )
}

/// #3092/#3126 — what kind of thing was changed, and what's its identifier. A Rust
/// crate (build-signed.sh, cdhash), a TS service (`npm run build`, sha256-of-dist),
/// or a shared library (`npm run build` + cascade-rebuild every graph-discovered
/// consumer, identity = sha256-of-dist). All flow through the same `<name>=<identity>`
/// summary contract that werk-deploy parses (ADR-032 §1, §5 amended: cdhash and
/// sha256(dist) are both "stable identity hashes").
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum BuildUnit {
    /// Shared library at platform/<name>/ (chorus-sdk) — `npm run build` its dist,
    /// then cascade a rebuild of every consumer that imports it (#3126). Sorts FIRST
    /// so it builds before consumers (a consumer's tsc needs the lib's fresh .d.ts).
    SharedLib(String),
    /// Rust crate in any crate home (crate_dirs.rs, #4491) — cargo+codesign+cdhash.
    RustCrate(String),
    /// TS service at platform/api/ etc. — `npm run build` in service dir, hash dist.
    TsService(String),
}

impl BuildUnit {
    /// Stable display name used in the summary (`<name>=<identity>`).
    pub fn name(&self) -> &str {
        match self {
            BuildUnit::SharedLib(n) | BuildUnit::RustCrate(n) | BuildUnit::TsService(n) => {
                n.as_str()
            }
        }
    }
}

/// #3132 — recursively collect paths named `filename` under `root`, skipping
/// node_modules / .git / target (build + VCS noise). std-only walk so it's
/// testable against a temp dir without a git repo. Sorted for stable output.
fn find_files(root: &Path, filename: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name();
            let name = name.to_string_lossy();
            if p.is_dir() {
                if name == "node_modules" || name == ".git" || name == "target" {
                    continue;
                }
                stack.push(p);
            } else if name == filename {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// #3132 — does this package.json declare a `build` script? std-only, shape-tolerant:
/// a `build` token appearing after the `scripts` token. (Sufficient for this repo's
/// package.json layout, where the scripts object precedes deps; a dep literally named
/// "build" would be a false positive, but none exists and a global build is harmless
/// anyway — worst case is building a unit with no build step, which `npm run build`
/// itself would reject loudly.)
pub fn has_build_script(pkg_json: &str) -> bool {
    let tokens = quoted_tokens(pkg_json);
    let Some(scripts_at) = tokens.iter().position(|t| t == "scripts") else { return false };
    tokens[scripts_at + 1..].iter().any(|t| t == "build")
}

/// #3132 — STRUCTURAL enumeration: every buildable unit in the werk, discovered by
/// what it IS (a Rust crate / a TS package with a build script), NOT by what a diff
/// touched. This is the fix for the merged-but-stale class (#3126/#3130/#3133): the
/// old `discover_build_units(diff)` only built units whose path matched a hardcoded
/// rule (`ts_service_for_path` / `shared_lib_for_path`), so a service not on the list
/// built NOTHING → merged green → ran stale. There is no list here: if it's a crate or
/// a build-script package, it's a unit. Building everything is cheap — the toolchains
/// no-op unchanged units (~10s TS, 0.07s cargo for an unchanged crate set) — and
/// werk-deploy gates the actual copy+restart on hash-difference, so unchanged units
/// are never bounced. Build-all (nothing missed) + restart-only-what-differs.
///
/// SharedLib vs TsService is itself structural: a TS package that is the target of a
/// `file:` dependency from another package IS a library (its consumers must be
/// cascade-rebuilt on deploy); one that isn't is a service/CLI.
pub fn discover_build_units_in_tree(werk_root: &Path) -> Vec<BuildUnit> {
    let mut units: BTreeSet<BuildUnit> = BTreeSet::new();

    // Rust crates — BINARY crates only.
    // A lib-only sibling (no src/main.rs, no [[bin]], no src/bin/*.rs — e.g.
    // werk-teardown, #3431) is compiled inside its dependents' cargo builds via
    // the path dep; as a standalone unit it has no binary for build-signed.sh
    // to sign, so it can never emit a cdhash and would fail every run.
    // #4491 — every crate home, not only platform/services (crate_dirs.rs).
    for (n, rel) in crate_dirs(werk_root) {
        let dir = werk_root.join(&rel);
        let has_binary_root = dir.join("src/main.rs").is_file()
            || dir.join("src/bin").is_dir()
            || fs::read_to_string(dir.join("Cargo.toml"))
                .map(|t| t.contains("[[bin]]"))
                .unwrap_or(false);
        if has_binary_root {
            units.insert(BuildUnit::RustCrate(n));
        }
    }

    // Shared-lib dirs = canonicalized targets of every `file:` dep in any tracked
    // package.json. Discovered from the dependency graph, never hardcoded.
    let pkg_files = find_files(werk_root, "package.json");
    let mut sharedlib_dirs: BTreeSet<PathBuf> = BTreeSet::new();
    for pj in &pkg_files {
        let Ok(content) = fs::read_to_string(pj) else { continue };
        let pkg_dir = pj.parent().unwrap_or(werk_root);
        for (_dep, target) in extract_file_deps(&content) {
            if let Ok(canon) = fs::canonicalize(pkg_dir.join(&target)) {
                sharedlib_dirs.insert(canon);
            }
        }
    }

    // TS packages with a build script → SharedLib (a file:-dep target) or TsService.
    for pj in &pkg_files {
        let Ok(content) = fs::read_to_string(pj) else { continue };
        if !has_build_script(&content) {
            continue;
        }
        let Some(name) = pkg_name(&content) else { continue };
        let pkg_dir = pj.parent().unwrap_or(werk_root);
        let is_lib = fs::canonicalize(pkg_dir)
            .map(|c| sharedlib_dirs.contains(&c))
            .unwrap_or(false);
        if is_lib {
            units.insert(BuildUnit::SharedLib(name));
        } else {
            units.insert(BuildUnit::TsService(name));
        }
    }

    units.into_iter().collect()
}




// --- side-effecting helpers ---

fn jsonl(home: &Path, role: &str, card: u64, trace: &str, event: &str, extra: &str) {
    let p = home.join("ops/logs/werk-build.jsonl");
    if let Some(d) = p.parent() {
        let _ = fs::create_dir_all(d);
    }
    let ts = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let line = jsonl_line(ts, event, role, card, trace, extra);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&p) {
        let _ = f.write_all(line.as_bytes());
    }
}

/// #3166 — pure arg-builder for a chorus-log spine emit (mirrors werk-pull #3161).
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

/// #3166 — emit an event to the ONE spine via chorus-log (a subprocess, so werk-build
/// stays zero-dep per ADR-032 §6 — NOT a code dep). Best-effort: never affects the build.
fn emit_spine(home: &Path, event: &str, role: &str, card: u64, trace: &str, extras: &[(&str, &str)]) {
    let log = home.join("platform/scripts/chorus-log");
    let log_s = match path(&log) {
        Ok(s) => s,
        Err(_) => return,
    };
    let args = spine_args(event, role, card, trace, extras);
    let mut argv: Vec<&str> = vec![log_s];
    argv.extend(args.iter().map(|s| s.as_str()));
    let _ = run("bash", &argv);
}

/// Run a CLI, capture stdout; any non-zero exit is a typed error.
fn run(cmd: &str, args: &[&str]) -> R<String> {
    let out = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("{} failed to start: {}", cmd, e))?;
    if !out.status.success() {
        return Err(format!("{} {}: {}", cmd, args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Like `run`, with an explicit working dir + extra env (for BUILD_SKIP_INSTALL
/// and so `gh`/`build-signed.sh` resolve the repo + crate from the werk).
/// #4552 — the readable reason for a failed command: stderr, then the last
/// lines of stdout (tsc reports there), trimmed.
pub fn failure_text(stderr: &[u8], stdout: &[u8]) -> String {
    let err = String::from_utf8_lossy(stderr).trim().to_string();
    let out = String::from_utf8_lossy(stdout);
    let tail: Vec<&str> = out.lines().filter(|l| !l.trim().is_empty()).collect();
    let tail = tail[tail.len().saturating_sub(20)..].join("\n");
    match (err.is_empty(), tail.is_empty()) {
        (_, true) => err,
        (true, false) => tail,
        (false, false) => format!("{err}\n{tail}"),
    }
}

/// #4511/#4552 — install a werk package from its own lock: never through a
/// symlink into canonical's tree, and a stamp of the lock makes a re-run a
/// no-op. Ok(true) = installed now, Ok(false) = already installed from this lock.
fn install_from_own_lock(werk_s: &str, rel: &Path, werk_nm: &Path) -> R<bool> {
    let lock = fs::read(Path::new(werk_s).join(rel).join("package-lock.json")).ok();
    let stamp = werk_nm.join(".chorus-installed-lock");
    if !werk_nm.is_symlink() && lock.is_some() && fs::read(&stamp).ok() == lock {
        return Ok(false);
    }
    if werk_nm.is_symlink() {
        fs::remove_file(werk_nm).map_err(|e| format!("cannot unlink {}: {}", werk_nm.display(), e))?;
    }
    let npm = env::var("CHORUS_NPM").unwrap_or_else(|_| "npm".to_string());
    let dir = Path::new(werk_s).join(rel);
    run_in_env(&dir.to_string_lossy(), &[], &npm, &["ci", "--no-audit", "--no-fund"])
        .map_err(|e| format!("the werk cannot borrow canonical's node_modules for {} and npm ci failed: {}", rel.display(), e))?;
    if let Some(lock) = &lock {
        let _ = fs::write(&stamp, lock);
    }
    Ok(true)
}

fn run_in_env(dir: &str, envs: &[(&str, &str)], cmd: &str, args: &[&str]) -> R<String> {
    let mut c = Command::new(cmd);
    c.args(args).current_dir(dir);
    for (k, v) in envs {
        c.env(k, v);
    }
    let out = c.output().map_err(|e| format!("{} failed to start: {}", cmd, e))?;
    if !out.status.success() {
        // #4552 — tsc writes its errors to stdout; a failed `npm run build`
        // showed only "npm run build:" and hid TS5107. Report both streams.
        return Err(format!(
            "{} {}: {}",
            cmd,
            args.join(" "),
            failure_text(&out.stderr, &out.stdout)
        ));
    }
    // build-signed.sh prints cdhash on stdout; callers may need stderr too.
    Ok(format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    ))
}

/// flock guard — auto-releases on drop (and on process exit/crash, kernel-level).
pub struct FlockGuard(std::fs::File);
impl Drop for FlockGuard {
    fn drop(&mut self) {
        unsafe { flock(self.0.as_raw_fd(), LOCK_UN) };
    }
}

/// Lock the WERK's build (not canonical) — two concurrent cargo builds on one
/// target dir race. Build never touches canonical, so the lock lives in the werk.
pub fn lock(werk: &Path, timeout: Duration) -> R<FlockGuard> {
    let p = werk.join(".git-build.lock");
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
            return Err("another build holds the werk lock (timed out after 60s)".to_string());
        }
        sleep(Duration::from_millis(100));
    }
}

fn path(p: &Path) -> R<&str> {
    p.to_str().ok_or_else(|| format!("non-utf8 path: {}", p.display()))
}

/// Extract the cdhash from build-signed.sh output (`build-signed: cdhash=<hash>`).
pub fn extract_cdhash(output: &str) -> Option<String> {
    for line in output.lines() {
        if let Some(rest) = line.trim().strip_prefix("build-signed: cdhash=") {
            let h = rest.trim();
            if !h.is_empty() {
                return Some(h.to_string());
            }
        }
    }
    None
}

// #3092 — `detect_crates` (Rust-only diff scan) retired; replaced by the
// pure `discover_build_units` helper above + a direct git-diff call in `build`.
// One diff query, dispatched through the BuildUnit enum.

/// (identifier, binary-name) for a crate. Mirrors build-signed.sh `resolve_crate`
/// for the signed crates; derives a sensible default otherwise. Needed because the
/// 1-arg `build-signed.sh <crate>` form resolves crate_dir against build-signed.sh's
/// OWN ($ROOT) canonical root — so it builds CANONICAL, not the werk. werk-build must
/// use the 3-arg `<crate-dir> <identifier> <binary>` form with the WERK's crate dir,
/// or "build the card's changes before merge" is defeated (it'd build unchanged main).
pub fn crate_spec(crate_name: &str) -> (String, String) {
    match crate_name {
        "chorus-hooks" => ("com.chorus.hook-shim".to_string(), "chorus-hook-shim".to_string()),
        "chorus-inject" => ("com.chorus.inject".to_string(), "chorus-inject".to_string()),
        other => {
            // convention: binary == crate name; identifier == com.chorus.<name w/o chorus- prefix>.
            let suffix = other.strip_prefix("chorus-").unwrap_or(other);
            (format!("com.chorus.{}", suffix), other.to_string())
        }
    }
}

/// Build + sign ONE crate IN THE WERK, build-only, return its cdhash.
/// 3-arg build-signed.sh form against the werk's crate dir (not $ROOT/canonical);
/// BUILD_SKIP_INSTALL=1 (the flag exists per #2774) — no install, no mutation.
/// #3168 — PATH for an isolated npm build inside the werk. tsc (and other bins) are
/// hoisted to the workspace-root node_modules/.bin; npm does NOT add the root .bin to
/// PATH when building a package subdir, so a bare `tsc` in a build script fails with
/// "tsc: command not found". Prepend the root .bin explicitly. Used by every npm build
/// site — shared-lib, its consumer cascade, and TS services — so they behave identically.
fn npm_path(werk_s: &str) -> String {
    let root_bin = format!("{}/node_modules/.bin", werk_s);
    match env::var("PATH") {
        Ok(p) => format!("{}:{}", root_bin, p),
        Err(_) => root_bin,
    }
}

/// #4494 — seed the werk's build folder from canonical's (target_seed.rs). Never
/// in canonical itself: a prod build keeps its own cache. #4555: one folder per
/// checkout and account (the workspace), so one clone covers every crate.
fn seed_from_canonical(werk_s: &str, target: &str, account: &str) {
    let canonical = env::var("CHORUS_HOME")
        .unwrap_or_else(|_| format!("{}/CascadeProjects/chorus", env::var("HOME").unwrap_or_default()));
    if Path::new(werk_s) != Path::new(&canonical) {
        println!("build-cache: {}", seed_account_target(target, &canonical, account, "workspace"));
    }
}

fn build_crate(werk_s: &str, crate_name: &str) -> R<String> {
    let crate_dir = format!("{}/{}", werk_s, crate_rel_dir(Path::new(werk_s), crate_name));
    let (identifier, binary) = crate_spec(crate_name);
    // #3168 — resolve build-signed.sh by absolute path inside the werk. The build env's
    // PATH does not include platform/scripts where it lives, so a bare "build-signed.sh"
    // fails to start ("No such file or directory") — same daemon-PATH/bare-name class as
    // the #3151 werk-pull fix. Surfaced once the cascade gate above stopped masking the
    // crate-build stage.
    // #4555 — one workspace: every crate builds into the checkout's folder for this
    // account; werk-deploy reads built_binary() from the same place.
    let account = current_account();
    let target = account_target_dir(werk_s, &account);
    // #4494 — start from prod's build cache when this werk has none
    seed_from_canonical(werk_s, &target, &account);
    let build_signed = format!("{}/platform/scripts/build-signed.sh", werk_s);
    let out = run_in_env(
        werk_s,
        &[("BUILD_SKIP_INSTALL", "1"), ("CARGO_TARGET_DIR", target.as_str())],
        &build_signed,
        &[&crate_dir, &identifier, &binary],
    )?;
    extract_cdhash(&out)
        .ok_or_else(|| format!("build of {} produced no cdhash (build-signed.sh output had no 'cdhash=' line)", crate_name))
}

/// #3132 — resolve a TS package's source dir inside the werk by STRUCTURE: find the
/// package.json whose `"name"` matches. No hardcoded name→dir map (the executor-side
/// twin of the old discovery allowlist — the live run of #3132 caught that fixing only
/// discovery left this stale). Errs only if the named package can't be found at all.
fn pkg_dir_for_name(werk_s: &str, name: &str) -> R<String> {
    let root = Path::new(werk_s);
    for pj in find_files(root, "package.json") {
        if let Ok(content) = fs::read_to_string(&pj) {
            if pkg_name(&content).as_deref() == Some(name) {
                let dir = pj.parent().unwrap_or(root);
                return path(dir).map(|s| s.to_string());
            }
        }
    }
    Err(format!("TS package '{}' not found in werk (no package.json with that name)", name))
}

fn ts_service_dir(werk_s: &str, service: &str) -> R<String> {
    pkg_dir_for_name(werk_s, service)
}

/// #3092 — build ONE TS service IN THE WERK, return its identity hash
/// (sha256 of the dist tree). Determinism PROVEN externally (2026-05-26: three
/// back-to-back tsc builds → byte-identical sha) so same source → same hash,
/// build-invariance holds the same way cdhash does for Rust crates.
///
/// Mirrors v1 chorus-deploy.sh's chorus-api branch (`npm run build`) — same
/// command, different caller. The hash uses `find | sort | shasum | shasum`
/// (the same scheme the determinism check used), keying on file CONTENT and
/// file PATHS so a rename or addition shifts the hash.
fn build_ts_service(werk_s: &str, service: &str) -> R<String> {
    let service_dir = ts_service_dir(werk_s, service)?;
    if !Path::new(&service_dir).is_dir() {
        return Err(format!("TS service dir not found at {}", service_dir));
    }
    // npm run build in the service dir (mirrors v1 chorus-deploy.sh #2831 path).
    // #3168 — augment PATH so the service's `tsc` (hoisted to root .bin) resolves.
    let path_env = npm_path(werk_s);
    run_in_env(&service_dir, &[("PATH", path_env.as_str())], "npm", &["run", "build"])?;
    let dist_dir = format!("{}/dist", service_dir);
    if !Path::new(&dist_dir).is_dir() {
        return Err(format!("expected dist/ after `npm run build` at {}", dist_dir));
    }
    // sha256 of dist tree, RELATIVE PATHS so the hash is location-independent:
    // werk-build hashes the werk's dist; werk-deploy hashes the canonical dist
    // after cp. Both MUST produce the same hash for byte-identical content even
    // though the dirs sit at different absolute paths. (Maiden-voyage bug #3092
    // 2026-05-26: `find $abs_dir -type f` bakes the absolute path into each
    // shasum line, so faithfully-identical content at different paths produced
    // different outer hashes. Use `cd $dir && find . -type f` so the shasum
    // lines all start with "./relpath" — location-independent.)
    tree_sha(&dist_dir).map_err(|e| format!("{} after build of {}", e, service))
}

/// #3126 — sha256 of a dist tree, RELATIVE PATHS so the hash is location-independent
/// (werk-build hashes the werk's dist; werk-deploy hashes canonical's after cp —
/// both MUST agree for byte-identical content at different absolute paths). Same
/// scheme as `build_ts_service` and werk-deploy's identity verify.
fn dist_sha(dist_dir: &str) -> R<String> {
    tree_sha(dist_dir)
}

/// #3132 — source dir of a shared lib inside the werk, resolved structurally by
/// package name (mirrors ts_service_dir; no hardcoded chorus-sdk rule).
fn shared_lib_dir(werk_s: &str, lib: &str) -> R<String> {
    pkg_dir_for_name(werk_s, lib)
}

/// A graph-discovered consumer of a shared lib: its package `name` (deploy identity)
/// and its directory relative to the repo root (where dist lives, where to build).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Consumer {
    pub name: String,
    pub dir_rel: String,
}

/// #3126 — DISCOVER every consumer of `lib` from the dependency graph: walk all
/// package.json files in the werk (git-tracked, so node_modules is excluded), and
/// for each that declares a `file:` dep resolving to the lib's directory, record it.
/// The bundler set is therefore DISCOVERED, never a hardcoded list that rots — the
/// exact failure #3092 left open. Returns consumers sorted by name (stable summary).
pub fn discover_consumers(werk_s: &str, lib: &str) -> R<Vec<Consumer>> {
    let lib_dir = shared_lib_dir(werk_s, lib)?;
    let lib_canon = fs::canonicalize(&lib_dir)
        .map_err(|e| format!("cannot canonicalize lib dir {}: {}", lib_dir, e))?;
    // git-tracked package.json files only (excludes node_modules, which is untracked).
    let listing = run("git", &["-C", werk_s, "ls-files", "*package.json", "**/package.json"])?;
    let mut consumers: BTreeSet<(String, String)> = BTreeSet::new();
    for rel in listing.lines() {
        let rel = rel.trim();
        if rel.is_empty() {
            continue;
        }
        let abs = format!("{}/{}", werk_s, rel);
        let Ok(content) = fs::read_to_string(&abs) else { continue };
        // skip the lib's own package.json.
        let pkg_dir = Path::new(&abs).parent().map(|p| p.to_path_buf());
        for (_dep, target) in extract_file_deps(&content) {
            let Some(ref dir) = pkg_dir else { continue };
            let resolved = dir.join(&target);
            if let Ok(rc) = fs::canonicalize(&resolved) {
                if rc == lib_canon {
                    let name = pkg_name(&content).unwrap_or_else(|| {
                        // fall back to the dir name if "name" is absent.
                        dir.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
                    });
                    let dir_rel = Path::new(rel).parent()
                        .map(|p| p.to_string_lossy().to_string())
                        .unwrap_or_default();
                    if !name.is_empty() && !dir_rel.is_empty() {
                        consumers.insert((name, dir_rel));
                    }
                }
            }
        }
    }
    Ok(consumers.into_iter().map(|(name, dir_rel)| Consumer { name, dir_rel }).collect())
}

/// #3168 — pure: did the shared lib's SOURCE change? Given the repo-relative paths
/// from `git diff --name-only origin/main` and the lib's repo-relative dir, true iff a
/// changed path is under the lib dir but NOT under its generated `dist/`. The consumer
/// cascade (rebuild every consumer to catch a breaking change) only needs to run when
/// the lib actually changed — an unchanged lib yields a byte-identical dist so nothing
/// can break against it. Gating the CASCADE on this (the lib still builds unconditionally)
/// keeps #3132's build-everything while not turning an untouched lib into a phantom
/// "breaking change, refusing" on every unrelated card.
pub fn lib_source_changed(changed_paths: &[String], lib_rel_dir: &str) -> bool {
    let base = lib_rel_dir.trim_end_matches('/');
    if base.is_empty() {
        return false;
    }
    let under = format!("{}/", base);
    let dist = format!("{}/dist/", base);
    changed_paths.iter().any(|p| {
        let p = p.trim();
        (p == base || p.starts_with(&under)) && !p.starts_with(&dist)
    })
}

/// #3126 — build ONE shared lib IN THE WERK and CASCADE-rebuild its consumers.
/// (1) `npm run build` the lib → its dist; identity = sha256(dist).
/// (2) DISCOVER consumers from the graph; for each, `npm install` (refresh the
///     `file:` link so a bundler/linker sees the new dist) + `npm run build`
///     (re-bundle/re-transpile against it). A consumer that can't build against the
///     new lib is a real breaking change — it fails the build LOUDLY (the whole
///     point: no silent stale prod).
/// Returns the LIB's identity hash — the contract werk-deploy keys the anti-stale
/// verify on. Consumer dists are produced here (in the werk) for werk-deploy to copy.
fn build_shared_lib(home: &Path, role: &str, card: u64, trace: &str, werk_s: &str, lib: &str) -> R<String> {
    let lib_dir = shared_lib_dir(werk_s, lib)?;
    if !Path::new(&lib_dir).is_dir() {
        return Err(format!("shared lib dir not found at {}", lib_dir));
    }
    let lib_path_env = npm_path(werk_s);
    run_in_env(&lib_dir, &[("PATH", lib_path_env.as_str())], "npm", &["run", "build"])?;
    let lib_dist = format!("{}/dist", lib_dir);
    let identity = dist_sha(&lib_dist)?;
    jsonl(home, role, card, trace, "sharedlib.built", &format!(",\"lib\":\"{}\",\"identity\":\"{}\"", lib, identity));

    // #3168 — only cascade-rebuild consumers when the lib's SOURCE actually changed vs
    // origin/main. An unchanged lib -> byte-identical dist -> no consumer can break, so
    // the (env-fragile) consumer rebuild is pointless and was turning every unrelated card
    // into a phantom "chorus-sdk breaking change, refusing". The lib itself still built
    // above; this gates the CASCADE only, leaving #3132's build-everything intact.
    let lib_rel = Path::new(&lib_dir)
        .strip_prefix(werk_s)
        .map(|p| p.to_string_lossy().trim_start_matches('/').to_string())
        .unwrap_or_else(|_| lib.to_string());
    let changed: Vec<String> = run("git", &["-C", werk_s, "diff", "--name-only", "origin/main"])?
        .lines()
        .map(|s| s.to_string())
        .collect();
    if !lib_source_changed(&changed, &lib_rel) {
        jsonl(home, role, card, trace, "sharedlib.cascade.skipped",
            &format!(",\"lib\":\"{}\",\"reason\":\"lib-source-unchanged\"", lib));
        return Ok(identity);
    }

    let consumers = discover_consumers(werk_s, lib)?;
    jsonl(
        home, role, card, trace, "sharedlib.consumers.discovered",
        &format!(",\"lib\":\"{}\",\"count\":{},\"consumers\":\"{}\"", lib,
            consumers.len(),
            consumers.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join("|")),
    );
    if consumers.is_empty() {
        // A shared lib with zero consumers is suspicious (why is it shared?) but not
        // an error — log it loudly so a real "consumers vanished from the graph"
        // regression is visible rather than silent.
        jsonl(home, role, card, trace, "sharedlib.consumers.none", &format!(",\"lib\":\"{}\"", lib));
    }
    // #3168 — consumers resolve `tsc` (and other bins) from the workspace-root
    // node_modules/.bin (hoisted); npm does not add the root .bin to PATH when building an
    // isolated package dir, so the cascade died on "tsc: command not found" even for a real
    // lib change. Prepend the root .bin explicitly so the rebuild can actually run.
    let cascade_path = npm_path(werk_s);
    for c in &consumers {
        let cdir = format!("{}/{}", werk_s, c.dir_rel);
        jsonl(home, role, card, trace, "consumer.rebuild.started", &format!(",\"name\":\"{}\",\"dir\":\"{}\"", c.name, c.dir_rel));
        // refresh the file: link, then rebuild against the new lib dist.
        run_in_env(&cdir, &[("PATH", cascade_path.as_str())], "npm", &["install", "--no-audit", "--no-fund"])
            .map_err(|e| format!("consumer {} npm install failed (cascade): {}", c.name, e))?;
        run_in_env(&cdir, &[("PATH", cascade_path.as_str())], "npm", &["run", "build"])
            .map_err(|e| format!("consumer {} rebuild failed against new {} — breaking change, refusing: {}", c.name, lib, e))?;
        jsonl(home, role, card, trace, "consumer.rebuild.completed", &format!(",\"name\":\"{}\"", c.name));
    }
    Ok(identity)
}

/// gh: set chorus/build/<card> success on the werk HEAD carrying the cdhash, and
/// carry prior chorus/*/<card> statuses forward onto this SHA (ADR-032 §5).
/// Best-effort: gh failure does not fail a successful build (build is non-mutating;
/// the cdhash is already produced — gh is observability of the process state).
fn register_gh(werk_s: &str, card: u64, role: &str, trace: &str, cdhash: &str) {
    let sha = match run("git", &["-C", werk_s, "rev-parse", "HEAD"]) {
        Ok(s) => s.trim().to_string(),
        Err(_) => return,
    };
    let endpoint = format!("repos/{{owner}}/{{repo}}/statuses/{}", sha);
    let desc = format!("role={} trace={} cdhash={} status=built", role, trace, cdhash);
    let _ = run_in_env(
        werk_s,
        &[],
        "gh",
        &[
            "api",
            &endpoint,
            "-f",
            "state=success",
            "-f",
            &format!("context=chorus/build/{}", card),
            "-f",
            &format!("description={}", desc),
        ],
    );
    // carry-forward: re-apply any chorus/*/<card> statuses from origin/main's HEAD
    // (where pull set its status pre-commit) onto this new SHA, so the whole chain
    // reads on one commit. Best-effort, never fatal.
    carry_forward(werk_s, card, &sha);
}

/// Re-apply prior chorus/*/<card> commit-statuses onto `sha` (ADR-032 §5).
fn carry_forward(werk_s: &str, card: u64, sha: &str) {
    let base = match run("git", &["-C", werk_s, "rev-parse", "origin/main"]) {
        Ok(s) => s.trim().to_string(),
        Err(_) => return,
    };
    if base == sha {
        return;
    }
    let listing = run_in_env(
        werk_s,
        &[],
        "gh",
        &["api", &format!("repos/{{owner}}/{{repo}}/commits/{}/statuses", base)],
    )
    .unwrap_or_default();
    let needle = format!("/{}", card);
    // crude scan for our card's chorus/* contexts already present on base.
    for ctx_line in listing.split('"') {
        if ctx_line.starts_with("chorus/") && ctx_line.ends_with(&needle) && ctx_line != format!("chorus/build/{}", card) {
            let endpoint = format!("repos/{{owner}}/{{repo}}/statuses/{}", sha);
            let _ = run_in_env(
                werk_s,
                &[],
                "gh",
                &[
                    "api",
                    &endpoint,
                    "-f",
                    "state=success",
                    "-f",
                    &format!("context={}", ctx_line),
                    "-f",
                    "description=carried-forward",
                ],
            );
        }
    }
}

/// Parse `--target werk|canonical` (default werk — the legacy demo build). canonical =
/// build-from-main for prod, the converge target #3222 routes werk-deploy through.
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
    Ok("werk")
}

/// #3308 — `--atomic`: the seven-verb free-group contract flag (mirrors werk-commit's).
/// werk-build is ALREADY standalone-explicit (card/role/--target/--only), so --atomic is
/// the uniform "standalone build" marker, NOT a new path — and it's free (build is local +
/// reversible; no approval gate, per ADR-037). Detected anywhere in argv; must be parsed so
/// it can't fall through to positional and break the card-id parse.
pub fn parse_atomic(args: &[String]) -> bool {
    args.iter().any(|a| a == "--atomic")
}

/// Entry: `werk-build <card> <role> [--target werk|canonical] [--atomic]` (role falls back to
/// $DEPLOY_ROLE). --target is positional-agnostic and stripped before reading card/role.
pub fn run_build() -> R<String> {
    let argv: Vec<String> = env::args().skip(1).collect();
    let target = parse_target(&argv)?;
    let only = parse_only(&argv);
    // #3308 — recognize --atomic (free; no behavior delta, build is unconditionally
    // local/reversible per ADR-037). Bound so the flag is an accepted contract marker.
    let _atomic = parse_atomic(&argv);
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < argv.len() {
        if argv[i] == "--target" || argv[i] == "--only" {
            i += 2; // skip flag + value
            continue;
        }
        if argv[i] == "--atomic" {
            i += 1; // #3308 — valueless flag; skip so it can't pollute positionals
            continue;
        }
        positional.push(argv[i].clone());
        i += 1;
    }
    let card_arg = positional
        .first()
        .ok_or_else(|| "usage: werk-build <card> <role> [--target werk|canonical] [--atomic]".to_string())?;
    let card: u64 = card_arg.parse().map_err(|_| format!("card id is not a number: {}", card_arg))?;
    let role = positional
        .get(1)
        .cloned()
        .or_else(|| env::var("DEPLOY_ROLE").ok())
        .ok_or_else(|| "usage: werk-build <card> <role> (or set DEPLOY_ROLE)".to_string())?;
    let werk_base =
        PathBuf::from(env::var("CHORUS_WERK_BASE").map_err(|_| "CHORUS_WERK_BASE not set".to_string())?);
    let home = PathBuf::from(env::var("CHORUS_HOME").map_err(|_| "CHORUS_HOME not set".to_string())?);
    build(card, &role, &home, &werk_base, target, &only)
}

/// Parse `--only a,b,c` → the crate-scope filter (comma-separated unit names). Absent or
/// empty = build-all (the demo path). werk-deploy --target canonical passes the card's
/// changed crate(s) so a prod build is scoped to them.
pub fn parse_only(args: &[String]) -> Vec<String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--only" {
            return args
                .get(i + 1)
                .map(|v| v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
                .unwrap_or_default();
        }
        i += 1;
    }
    Vec::new()
}

/// The whole verb, all inputs explicit so it is testable against a real temp repo
/// (deps injected via PATH: real `git`, shimmed `build-signed.sh`/`gh`).
/// Returns a comma-joined `crate=cdhash` summary.
/// #3166 — build one unit; on failure emit build.failed to the ONE spine (+ jsonl
/// witness) with disposition/kind/name, then propagate the Err unchanged. Without this,
/// compile/sign/tsc failures were a stderr exit only — invisible to Loki + the #3165
/// rollup (the build-blindness that hid merged≠live all day). Extracted so build()'s
/// loop stays under the cog-complexity limit.
fn build_unit(home: &Path, role: &str, card: u64, trace: &str, werk_s: &str, unit: &BuildUnit) -> R<String> {
    let (kind, name): (&str, &str) = match unit {
        BuildUnit::SharedLib(n) => ("sharedlib", n.as_str()),
        BuildUnit::RustCrate(n) => ("rust", n.as_str()),
        BuildUnit::TsService(n) => ("ts", n.as_str()),
    };
    let res = match unit {
        BuildUnit::SharedLib(l) => build_shared_lib(home, role, card, trace, werk_s, l),
        BuildUnit::RustCrate(c) => build_crate(werk_s, c),
        BuildUnit::TsService(s) => build_ts_service(werk_s, s),
    };
    res.inspect_err(|e| {
        let reason: String = e.chars().take(80).collect();
        emit_spine(home, "build.failed", role, card, trace, &[("disposition", "fail"), ("kind", kind), ("name", name), ("failureClass", failure_class("build-fail"))]);
        jsonl(
            home, role, card, trace, "build.failed",
            &format!(",\"kind\":\"{}\",\"name\":\"{}\",\"reason\":\"{}\",\"failureClass\":\"{}\"", kind, name, reason.replace('"', "'"), failure_class("build-fail")),
        );
    })
}

/// #3169 — node_modules ensure (the build preamble, single owner): give every werk
/// package canonical's complete tree, replacing a stale partial real dir or a symlink.
/// Idempotent. #4810: a CLONE of canonical's tree (APFS copy-on-write), never a
/// symlink into it — `npm ci` through the symlink emptied canonical twice (10-21,
/// 10-30). A tree stamped with the werk's lock (werk-pull's clone) is kept. In-werk
/// tsc still resolves @types exactly like canonical. This is what lets the verbs build TS services/chorus-hooks in-werk
/// instead of being hand-deployed. Returns the count of (re)linked packages.
/// (Open item flagged on #3169: build_shared_lib's cascade `npm install` fights a
/// symlinked consumer when chorus-sdk actually changes — rare path, not resolved here.)
pub fn ensure_node_modules(werk_s: &str, home: &Path) -> R<usize> {
    let mut linked = 0usize;
    // #3783 reopen — the packages are the package.json files git TRACKS in the
    // werk, not every file on disk: walking canonical read 752,757 files (721,162
    // in untracked platform/backups) and took 2m14s of a build that built nothing.
    // git cannot list them → the build refuses; never a silent fall back to a walk.
    let tracked = run("git", &["-C", werk_s, "ls-files", "--", "package.json", "*/package.json"])
        .map_err(|e| format!("cannot list the werk's package.json files from git: {}", e))?;
    for rel_pj in tracked.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Some(rel) = Path::new(rel_pj).parent() else { continue };
        let canon_nm = home.join(rel).join("node_modules");
        let werk_nm = Path::new(werk_s).join(rel).join("node_modules");
        if !werk_nm.parent().map(|p| p.is_dir()).unwrap_or(false) {
            continue; // package not present in the werk
        }
        // #4552 — a package canonical never installed (Clearing v2 the day it
        // landed) used to be skipped here, so the werk built it with no deps and
        // every later card's run died on it. It installs from its own lock.
        if !canon_nm.is_dir() {
            if Path::new(werk_s).join(rel).join("package-lock.json").is_file() && install_from_own_lock(werk_s, rel, &werk_nm)? {
                linked += 1;
            }
            continue;
        }
        // #4511 — a werk whose lockfile differs from canonical's (a dependency
        // bump, a new dependency) cannot borrow canonical's tree: it would build
        // and demo against the old versions. It gets its own install from its own
        // lock. The symlink is removed first, so npm never writes through it into
        // canonical's live tree. A stamp of the lock it was installed from makes a
        // re-run a no-op.
        // Canonical's tree is borrowed only when it satisfies the werk's lock:
        // the same lockfile AND `npm ls` passing on canonical. On 2026-10-13 the
        // locks matched (1.31.0) while canonical still ran 1.29.0, so a lock
        // compare alone would have demoed the old version.
        let werk_lock = fs::read(Path::new(werk_s).join(rel).join("package-lock.json")).ok();
        let canon_lock = fs::read(home.join(rel).join("package-lock.json")).ok();
        let npm = env::var("CHORUS_NPM").unwrap_or_else(|_| "npm".to_string());
        let canon_ok = || run_in_env(&home.join(rel).to_string_lossy(), &[], &npm, &["ls", "--depth=0"]).is_ok();
        if werk_lock.is_some() && (werk_lock != canon_lock || !canon_ok()) {
            if install_from_own_lock(werk_s, rel, &werk_nm)? {
                linked += 1;
            }
            continue;
        }
        // The stamp is the lock the tree was made from (empty for a package with none);
        // an unstamped real dir is a stale partial and is replaced.
        let want = werk_lock.clone().unwrap_or_default();
        let stamp = fs::read(werk_nm.join(".chorus-installed-lock")).ok();
        if !werk_nm.is_symlink() && werk_nm.is_dir() && stamp.as_ref() == Some(&want) {
            continue; // already canonical's tree, from this lock — idempotent
        }
        if werk_nm.is_symlink() {
            let _ = fs::remove_file(&werk_nm);
        } else if werk_nm.exists() {
            let _ = fs::remove_dir_all(&werk_nm);
        }
        if clone_tree(&canon_nm, &werk_nm) {
            let _ = fs::write(werk_nm.join(".chorus-installed-lock"), &want);
            linked += 1;
        } else if werk_lock.is_some() && install_from_own_lock(werk_s, rel, &werk_nm)? {
            linked += 1;
        }
    }
    Ok(linked)
}

fn clone_tree(src: &Path, dst: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let (Ok(s), Ok(d)) = (
        std::ffi::CString::new(src.as_os_str().as_bytes()),
        std::ffi::CString::new(dst.as_os_str().as_bytes()),
    ) else { return false };
    unsafe { clonefile(s.as_ptr(), d.as_ptr(), 0) == 0 }
}

/// The unit's name (crate / TS-package / shared-lib name) — the filter key for `only`.
fn unit_name(u: &BuildUnit) -> &str {
    match u {
        BuildUnit::SharedLib(n) | BuildUnit::RustCrate(n) | BuildUnit::TsService(n) => n.as_str(),
    }
}

pub fn build(card: u64, role: &str, home: &Path, werk_base: &Path, target: &str, only: &[String]) -> R<String> {
    let trace = resolve_trace(card);
    jsonl(home, role, card, &trace, "build.started", &format!(",\"target\":\"{}\"", target));

    // #3222 — ONE structural build tool, two roots (Jeff: "one head, not two"). The unit
    // discovery + per-unit build below are root-agnostic; only the build ROOT and its
    // preamble differ:
    //   target=werk      → build the card's werk (test-in-demo, isolated slot).
    //   target=canonical → build CANONICAL ff-synced to origin/main (test-in-prod) — the
    //                      SAME build-source chorus-deploy installs from. This is what
    //                      retires the werk-sourced canonical build (the merged≠live root):
    //                      prod binaries are now structurally a build of main, not the werk.
    let build_root: PathBuf = if target == "canonical" {
        let home_s = path(home)?.to_string();
        // ff-sync canonical to origin/main BEFORE building, or refuse if it can't ff
        // cleanly (#3181, mirrored here so the build-source guarantee is structural — not
        // dependent on a separate prior sync). Never build prod from a stale canonical.
        let _ = run("git", &["-C", &home_s, "fetch", "-q", "origin", "main"]);
        let behind = run("git", &["-C", &home_s, "rev-list", "--count", "HEAD..origin/main"])
            .unwrap_or_default().trim().parse::<u64>().unwrap_or(0);
        if behind > 0 {
            let ahead = run("git", &["-C", &home_s, "rev-list", "--count", "origin/main..HEAD"])
                .unwrap_or_default().trim().parse::<u64>().unwrap_or(0);
            let dirty = !run("git", &["-C", &home_s, "status", "--porcelain"]).unwrap_or_default().trim().is_empty();
            if ahead > 0 || dirty {
                jsonl(home, role, card, &trace, "build.refused", &fail_extra("canonical-unsyncable"));
                return Err(format!(
                    "canonical is {} behind origin/main but can't ff cleanly (ahead={}, dirty={}) — run werk-sync recover, then re-deploy",
                    behind, ahead, dirty
                ));
            }
            run("git", &["-C", &home_s, "merge", "--ff-only", "origin/main"]).map_err(|e| {
                jsonl(home, role, card, &trace, "build.refused", &fail_extra("canonical-ff-failed"));
                format!("canonical ff to origin/main failed: {}", e)
            })?;
        }
        home.to_path_buf()
    } else {
        let branch = branch_name(role, card);
        let werk = werk_base.join(format!("{}-{}", role, card));
        let werk_s = path(&werk)?.to_string();
        // no-werk-refuse guard (ADR-032 §4): the werk path never builds canonical.
        if !werk.is_dir() {
            jsonl(home, role, card, &trace, "build.refused", &fail_extra("no-werk"));
            return Err(format!("no werk at {} — pull #{} first (build never touches canonical)", werk.display(), card));
        }
        let cur = run("git", &["-C", &werk_s, "rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
        if cur.trim() != branch {
            jsonl(home, role, card, &trace, "build.refused", &fail_extra("branch-mismatch"));
            return Err(format!("werk {} is on '{}', not '{}'", werk.display(), cur.trim(), branch));
        }
        // #4522 AC12 — a target repo's werk builds its product, generated from its model:
        // none of chorus's units live there (no node_modules to borrow, no crates).
        match werk_kind(&werk, home) {
            WerkKind::Chorus => {}
            WerkKind::Target(product) => return build_product(home, role, card, &trace, &werk_s, &product),
            WerkKind::Refused(why) => {
                jsonl(home, role, card, &trace, "build.refused", &fail_extra("werk-kind"));
                return Err(format!("build refused: {why}"));
            }
        }
        // #3169/#4810 — node_modules ensure (werk only): clone canonical's complete tree
        // into each werk package so in-werk tsc resolves @types. Canonical builds from
        // its own real node_modules, so this is skipped for target=canonical.
        let nm_linked = ensure_node_modules(&werk_s, home).map_err(|e| {
            jsonl(home, role, card, &trace, "build.refused", &fail_extra("package-list-unreadable"));
            e
        })?;
        jsonl(home, role, card, &trace, "node-modules.ensured", &format!(",\"linked\":{}", nm_linked));
        werk
    };
    let build_root_s = path(&build_root)?.to_string();

    // #3132 — STRUCTURAL enumeration: build EVERY unit in the root (Rust crate + TS
    // package with a build script), NOT a diff-filtered subset. The diff-driven
    // `discover_build_units` was a second incrementality layer on top of the one
    // cargo/tsc already do natively — it saved ~nothing and was the source of
    // merged-but-stale prod (a unit not matching a hardcoded path rule built NOTHING).
    // Building everything is cheap (toolchains no-op unchanged units) and can't miss a
    // unit; werk-deploy gates the actual copy+restart on hash-difference so nothing
    // unchanged is bounced. Build-all + restart-only-what-differs.
    let mut units = discover_build_units_in_tree(&build_root);
    // #3222 — optional crate-scope filter (`--only a,b`). Empty = build-all (the demo
    // path: build the whole werk). Non-empty = build ONLY the named units — used by
    // werk-deploy --target canonical so a prod deploy rebuilds just the CARD's crate(s)
    // from canonical, NOT the whole tree (no full-repo tsc at every acp, no coupling the
    // card's deploy to unrelated crates' health on main).
    if !only.is_empty() {
        units.retain(|u| only.iter().any(|n| n == unit_name(u)));
    } else if target == "werk" {
        // #3783 — change-scoped build: the werk path scopes to the DIFF + declared
        // dependents (5.7min of build for a 2-file card, measured on #3781 — none
        // of it scaling with the change). FULL is the loud escape, never the
        // silent default: an unmapped build-relevant file, an unreadable diff,
        // and WERK_BUILD_FULL=1 all widen with a named reason on the spine.
        let force_full = env::var("WERK_BUILD_FULL").map(|v| v == "1").unwrap_or(false);
        match werk_changed_files(&build_root_s) {
            Ok(files) => {
                let map = discover_unit_dirs(&build_root);
                let edges = declared_edges(&build_root);
                match scope_units(&files, &map, &edges, force_full) {
                    ScopeDecision::Scoped(scoped) => {
                        jsonl(home, role, card, &trace, "build.scoped", &format!(
                            ",\"changed\":{},\"scoped\":{},\"of\":{}",
                            files.len(), scoped.len(), units.len()));
                        units = scoped;
                    }
                    ScopeDecision::Full(reason) => {
                        jsonl(home, role, card, &trace, "build.scope.escaped", &format!(
                            ",\"reason\":\"{}\",\"changed\":{}", reason, files.len()));
                    }
                }
            }
            Err(e) => {
                jsonl(home, role, card, &trace, "build.scope.escaped", &format!(
                    ",\"reason\":\"diff-unreadable\",\"detail\":\"{}\"", e));
            }
        }
    }
    if units.is_empty() {
        // No buildable units (degenerate root) OR none matched the filter (e.g. a
        // docs/config-only card has no crate to build for prod). Clean no-op so the
        // demo/acp chain proceeds (#3107); werk-deploy treats empty summary as "nothing
        // to deploy to canonical".
        let reason = if only.is_empty() { "no-build-units" } else { "no-filter-match" };
        jsonl(home, role, card, &trace, "build.skipped", &format!(",\"reason\":\"{}\"", reason));
        // #5060 — a commit with nothing to build still has its (empty) bundle, so the
        // steps after it find one and know there is nothing to ship. Only a whole build
        // of the commit writes it: an --only build that matched nothing says nothing
        // about the commit, and an empty bundle from it would be kept for the commit.
        if writes_bundle(target, only) {
            let dir = write_commit_bundle(&build_root_s, &[], &[]).map_err(|e| {
                jsonl(home, role, card, &trace, "build.refused", &fail_extra("bundle-unwritable"));
                format!("bundle: {}", e)
            })?;
            jsonl(home, role, card, &trace, "bundle.written", &format!(",\"dir\":\"{}\",\"units\":0", dir));
        }
        jsonl(home, role, card, &trace, "build.completed", ",\"built\":\"\"");
        return Ok(String::new());
    }

    // one lock around all builds (cargo can't race the target dir; npm builds also
    // serialize naturally per-service, but the lock is the cross-unit guarantee).
    let _lock = lock(&build_root, Duration::from_secs(120))?;
    jsonl(home, role, card, &trace, "lock.acquired", "");

    let build_started = Instant::now();
    let mut summary: Vec<String> = Vec::new();
    for unit in &units {
        let unit_started = Instant::now();
        let (kind_str, name) = match unit {
            BuildUnit::SharedLib(n) => ("sharedlib", n.as_str()),
            BuildUnit::RustCrate(n) => ("rust", n.as_str()),
            BuildUnit::TsService(n) => ("ts", n.as_str()),
        };
        jsonl(
            home,
            role,
            card,
            &trace,
            "unit.build.started",
            &format!(",\"kind\":\"{}\",\"name\":\"{}\"", kind_str, name),
        );
        // Dispatch by unit kind. Each returns the unit's stable identity hash
        // (cdhash for Rust, sha256-of-dist for TS — same contract, different forms,
        // per ADR-032 §1/§5 widened: "stable identity hash").
        // #3166: build_unit emits build.failed to the spine on compile/sign/tsc failure,
        // then propagates — so a failure is Loki-queryable, not just a stderr exit.
        let identity = build_unit(home, role, card, &trace, &build_root_s, unit)?;
        jsonl(
            home,
            role,
            card,
            &trace,
            "unit.build.completed",
            // #3783 AC4 — per-unit duration so /cws and the trace viewer can show
            // where build time actually goes, before/after scoping.
            &format!(
                ",\"kind\":\"{}\",\"name\":\"{}\",\"identity\":\"{}\",\"duration_ms\":{}",
                kind_str, name, identity, unit_started.elapsed().as_millis()
            ),
        );
        // gh status per unit (last write wins for the chorus/build/<card> context;
        // the summary line carries every name=identity pair for werk-deploy).
        register_gh(&build_root_s, card, role, &trace, &identity);
        summary.push(format!("{}={}", name, identity));
    }

    // #5060 AC1 — the werk's build is written once as a bundle keyed by its commit;
    // the steps after it read the bundle and compile nothing. An --only build is part
    // of the commit, so it writes none (a bundle is kept once written for a commit).
    if writes_bundle(target, only) {
        let dir = write_commit_bundle(&build_root_s, &units, &summary).map_err(|e| {
            jsonl(home, role, card, &trace, "build.refused", &fail_extra("bundle-unwritable"));
            format!("bundle: {}", e)
        })?;
        jsonl(home, role, card, &trace, "bundle.written", &format!(",\"dir\":\"{}\"", dir));
        println!("bundle: {}", dir);
    }

    let joined = summary.join(",");
    jsonl(home, role, card, &trace, "build.completed", &format!(
        ",\"built\":\"{}\",\"duration_ms\":{},\"units\":{}",
        joined, build_started.elapsed().as_millis(), units.len()));
    Ok(joined)
}

/// #4522 AC12 — where a target repo's generated API is written: under the repo's
/// `target/`, which the repo must ignore, so the generation never dirties the werk
/// (werk-accept refuses a dirty werk).
pub const PRODUCT_API_DIR: &str = "target/api";

/// #4522 AC12 — build a target repo's product: athena-gen generates its API crate from
/// the repo's model (product = the repo's name, the `repo:<name>` a card carries), cargo
/// builds it into this account's folder, and the binary is the commit's bundle. A model
/// that does not generate, or a crate that does not compile, fails the build by name.
fn build_product(home: &Path, role: &str, card: u64, trace: &str, werk_s: &str, product: &str) -> R<String> {
    let werk = Path::new(werk_s);
    let fail = |kind: &str, e: String| -> String {
        jsonl(home, role, card, trace, "build.failed", &format!(",\"kind\":\"product\",\"reason\":\"{}\",\"failureClass\":\"{}\"", kind, failure_class("build-fail")));
        emit_spine(home, "build.failed", role, card, trace, &[("disposition", "fail"), ("kind", "product"), ("name", kind), ("failureClass", failure_class("build-fail"))]);
        e
    };
    // the generated crate must not show as a change in the werk
    let ignored = Command::new("git").args(["-C", werk_s, "check-ignore", "-q", PRODUCT_API_DIR]).status().map(|s| s.success()).unwrap_or(false);
    if !ignored {
        return Err(fail("api-dir-not-ignored", format!("{product}: {PRODUCT_API_DIR} is not ignored by the repo's .gitignore, so generating the API would dirty the werk; add `target/` to it")));
    }
    let out_dir = werk.join(PRODUCT_API_DIR);
    let _ = fs::remove_dir_all(&out_dir); // a stale generation never survives into this build
    // the generator is an input of the binary (Kade 10:11/10:13): resolved once, before it
    // runs, and the build is red when it cannot say which generator it used
    // Kade 10:45 — one pinned generator (shared/target_werk.rs), the same one the land hashes
    let (athena_gen, gen_hash) = pinned_generator()
        .map_err(|e| fail("generator-unmeasured", format!("{product}: {e}")))?;
    let verifier = home.join("platform/services/chorus-oidc");
    let out_s = path(&out_dir)?.to_string();
    let verifier_s = path(&verifier)?.to_string();
    run_in_env(werk_s, &[], &athena_gen, &["generate", "--root", werk_s, "--product", &product, "--out", &out_s, "--verifier", &verifier_s])
        .map_err(|e| fail("generate", format!("{product}: athena-gen could not generate the API from the model: {e}")))?;
    let manifest = fs::read_to_string(out_dir.join("Cargo.toml")).map_err(|e| fail("generate", format!("{product}: athena-gen wrote no Cargo.toml: {e}")))?;
    let binary = cargo_package_name_of(&manifest).ok_or_else(|| fail("generate", format!("{product}: the generated Cargo.toml names no package")))?;
    let account = current_account();
    let target = account_target_dir(werk_s, &account);
    // the lock lives under the ignored target/: chorus ignores .git-build.lock, a target repo need not
    let lock_dir = werk.join("target");
    fs::create_dir_all(&lock_dir).map_err(|e| format!("cannot make {}: {e}", lock_dir.display()))?;
    let _lock = lock(&lock_dir, Duration::from_secs(120))?;
    let started = Instant::now();
    run_in_env(&out_s, &[("CARGO_TARGET_DIR", target.as_str())], "cargo", &["build", "--release", "--quiet"])
        .map_err(|e| fail("compile", format!("{product}: the generated API does not compile: {e}")))?;
    let src = built_binary(werk_s, &account, &binary);
    // #5078 AC4 (Jeff 19:51) — ad hoc, with a stable identifier: the signature macOS accepts for
    // the product's launchd daemon (the #5070 certificate made launchd refuse it at launch)
    sign_product_binary(&src, &binary).map_err(|e| fail("sign", format!("{product}: {e}")))?;
    if let Some(why) = product_signature_refused(&codesign_display(&src), &binary) {
        return Err(fail("sign", format!("{product}: {why}")));
    }
    let hash = signed_cdhash(&src).map_err(|e| fail("cdhash", format!("{product}: {e}")))?;
    // #5078 AC3 — the page is built with the API: the demo and the release both need web/dist
    let page = build_product_page(werk_s).map_err(|e| fail("page", format!("{product}: {e}")))?;
    // #5169 — and the data drop, parallel to the page: a product with a data step writes its
    // release drop to target/release-data/data.trig, which the prod deploy then ships (#5168).
    let data = build_product_data(werk_s).map_err(|e| fail("data", format!("{product}: {e}")))?;
    // the land reads which generator built the binary from the bundle itself, as an
    // entry the bundle check hashes (Kade 10:14): an edited record fails verify_bundle
    let gen_dir = lock_dir.join(format!("generator-{}", std::process::id()));
    let _ = fs::remove_dir_all(&gen_dir);
    fs::create_dir_all(&gen_dir).map_err(|e| format!("cannot make {}: {e}", gen_dir.display()))?;
    fs::write(gen_dir.join(PRODUCT_GENERATOR_FILE), format!("{athena_gen}\t{gen_hash}\n"))
        .map_err(|e| fail("bundle-unwritable", format!("generator record: {e}")))?;
    let gen_dir_s = path(&gen_dir)?.to_string();
    let gen_tree = tree_sha(&gen_dir_s).map_err(|e| fail("generator-unmeasured", format!("{product}: {e}")))?;
    let built = vec![
        BuiltUnit { kind: "product".into(), name: binary.clone(), hash: hash.clone(), src, file: binary.clone() },
        BuiltUnit { kind: "generator".into(), name: "athena-gen".into(), hash: gen_tree, src: gen_dir_s, file: "athena-gen".into() },
    ];
    let commit = bundle_commit(werk_s)?;
    // Kade 19:54 — a bundle kept for this commit whose product is not signed ad hoc (the #5068
    // 44e446e bundle, cert-signed) is set aside, so this build's ad hoc binary is the one kept
    if let Some(note) = set_aside_refused_bundle(werk_s, &commit, &binary).map_err(|e| fail("bundle-unwritable", format!("{product}: {e}")))? {
        println!("bundle: {note}");
    }
    let written = write_bundle(werk_s, &commit, &built);
    let _ = fs::remove_dir_all(&gen_dir);
    let dir = written.map_err(|e| fail("bundle-unwritable", format!("bundle: {e}")))?;
    jsonl(home, role, card, trace, "bundle.written", &format!(",\"dir\":\"{}\",\"units\":2", dir));
    println!("bundle: {}", dir);
    if let Some(p) = &page { println!("page: {p}"); }
    if let Some(d) = &data { println!("data: {d}"); }
    let summary = format!("{binary}={hash}");
    let gen_path = athena_gen.as_str();
    jsonl(home, role, card, trace, "build.completed", &format!(
        ",\"built\":\"{}\",\"duration_ms\":{},\"units\":1,\"product\":\"{}\",\"generator\":\"{}\",\"generator_sha256\":\"{}\"",
        summary, started.elapsed().as_millis(), product, gen_path, gen_hash));
    Ok(summary)
}

/// #5078 AC3 (Jeff 17:54) — a target repo with a page (web/package.json) builds it: `npm ci`
/// then `npm run build` in web/, and the build must leave web/dist/index.html (the demo
/// serves it, the prod release ships it). Ok(None): the product has no page. Err names the
/// step that failed, or the missing page.
pub fn build_product_page(werk_s: &str) -> R<Option<String>> {
    let web = Path::new(werk_s).join("web");
    if !web.join("package.json").is_file() { return Ok(None); }
    let web_s = path(&web)?.to_string();
    let dist = web.join("dist");
    let _ = fs::remove_dir_all(&dist); // a stale page never survives into this build
    let npm = env::var("CHORUS_NPM").unwrap_or_else(|_| "npm".to_string());
    run_in_env(&web_s, &[], &npm, &["ci", "--no-audit", "--no-fund"]).map_err(|e| format!("web: npm ci: {e}"))?;
    run_in_env(&web_s, &[], &npm, &["run", "build"]).map_err(|e| format!("web: npm run build: {e}"))?;
    if !dist.join("index.html").is_file() {
        return Err(format!("web: npm run build left no {}/index.html, so there is no page to serve or ship", dist.display()));
    }
    Ok(Some(path(&dist)?.to_string()))
}

/// #5169 — a target repo with a data step (designing/tools/build-release-data.sh) builds its
/// release data drop, parallel to the page: werk-build runs the script with the repo root and the
/// output path, and on exit 0 with the file written, target/release-data/data.trig is the drop the
/// prod deploy ships (werk-deploy's product_data_drop reads exactly that path). A stale drop from an
/// earlier build never survives into this one. Ok(None): the product has no data step. Err names the
/// step that failed, or the missing drop.
pub fn build_product_data(werk_s: &str) -> R<Option<String>> {
    let rd = Path::new(werk_s).join("target/release-data");
    // a stale drop never survives into this build (#5169 AC2). A removal that FAILS for any reason
    // other than "nothing there" is fatal — swallowing it would leave the old drop on disk, and the
    // no-script path below would then return Ok(None) while that stale file still sits where the
    // deploy reads it (a silent stale ship). NotFound (nothing to clear) is the ordinary case.
    match fs::remove_dir_all(&rd) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("data: cannot clear a stale {}: {e}", rd.display())),
    }
    let script = Path::new(werk_s).join("designing/tools/build-release-data.sh");
    if !script.is_file() { return Ok(None); } // the product has no data step
    fs::create_dir_all(&rd).map_err(|e| format!("data: cannot make {}: {e}", rd.display()))?;
    let out = rd.join("data.trig");
    let (sc, o) = (path(&script)?, path(&out)?);
    run_in_env(werk_s, &[], "bash", &[sc, werk_s, o]).map_err(|e| format!("data: build-release-data.sh failed: {e}"))?;
    // the drop must exist AND be non-empty: a script that exits 0 but writes nothing, or a
    // zero-byte/truncated file, is not a data drop and must never ship as the release's data.
    match fs::metadata(&out) {
        Ok(m) if m.len() > 0 => {}
        _ => return Err(format!("data: build-release-data.sh produced no usable drop at {} (missing or empty), so there is nothing to ship", out.display())),
    }
    Ok(Some(path(&out)?.to_string()))
}

/// #4522 — the file in a product bundle's generator entry naming the generator that
/// built it: `path\tsha256` (bundle path `generator/athena-gen/generator.tsv`).
pub const PRODUCT_GENERATOR_FILE: &str = "generator.tsv";

pub fn product_signing_identifier(binary: &str) -> String {
    format!("com.chorus.product.{binary}")
}

/// #5078 AC4 (Jeff 19:51) — sign a product binary ad hoc with its stable identifier. Never a
/// certificate: launchd refused the Chorus Local Signing-signed wine-diary-api at launch
/// (OS_REASON_CODESIGNING, #5068 land 19:00), and that self-signed cert never earned the
/// firewall's signed-software allow either. `CHORUS_SIGNING_IDENTITY` is not read here.
pub fn sign_product_binary(binary_path: &str, binary_name: &str) -> R<()> {
    if !cfg!(target_os = "macos") {
        return Ok(());
    }
    let identifier = product_signing_identifier(binary_name);
    let o = Command::new("codesign")
        .args(["--force", "--sign", "-", "--identifier", &identifier, binary_path])
        .output()
        .map_err(|e| format!("codesign failed to start: {e}"))?;
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
        return Err(format!("codesign --sign - --identifier {identifier} failed: {err}"));
    }
    Ok(())
}

/// #5078 AC4 (Kade 19:54) — a bundle already kept for `commit` whose product binary fails
/// product_signature_refused is renamed to `<dir>.refused-<pid>`, so write_bundle keeps the
/// fresh build instead. Ok(Some(note)) when one was set aside; Ok(None) when there is none,
/// or it is signed right.
pub fn set_aside_refused_bundle(werk_s: &str, commit: &str, binary: &str) -> R<Option<String>> {
    let kept = bundle_dir(werk_s, commit);
    let bin = format!("{kept}/product/{binary}");
    if !Path::new(&bin).is_file() { return Ok(None); }
    let Some(why) = product_signature_refused(&codesign_display(&bin), binary) else { return Ok(None) };
    let aside = format!("{kept}.refused-{}", std::process::id());
    fs::rename(&kept, &aside).map_err(|e| format!("the kept bundle {kept} is refused ({why}) and could not be set aside: {e}"))?;
    Ok(Some(format!("the kept {kept} was refused ({why}); set aside as {aside}")))
}

/// `codesign -dvv` of a binary, both streams (codesign writes the display to stderr).
fn codesign_display(binary_path: &str) -> String {
    Command::new("codesign").args(["-dvv", binary_path]).output()
        .map(|o| format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
        .unwrap_or_default()
}

/// #5078 AC4 — Some(why) when a product binary's `codesign -dvv` is not ad hoc with the stable
/// identifier: a certificate (an `Authority=` line) or any other identifier is refused. Pure.
pub fn product_signature_refused(codesign_dv: &str, binary_name: &str) -> Option<String> {
    if !cfg!(target_os = "macos") { return None; }
    if let Some(a) = codesign_dv.lines().find_map(|l| l.strip_prefix("Authority=")) {
        return Some(format!("{binary_name} is signed with a certificate ({a}); product binaries are signed ad hoc, or launchd refuses them at launch"));
    }
    let want = format!("Identifier={}", product_signing_identifier(binary_name));
    if !codesign_dv.lines().any(|l| l.trim() == want) || !codesign_dv.contains("Signature=adhoc") {
        return Some(format!("{binary_name} is not signed ad hoc as {}", product_signing_identifier(binary_name)));
    }
    None
}

/// The `[package] name` of a Cargo.toml (the first `name = "…"` line).
pub fn cargo_package_name_of(manifest: &str) -> Option<String> {
    manifest.lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("name").map(str::trim).and_then(|r| r.strip_prefix('=')).map(str::trim))
        .map(|v| v.trim_matches('"').to_string())
        .filter(|v| !v.is_empty())
}

/// #5060 — only a whole build of the werk writes the commit's bundle. A canonical build
/// is prod's, and an `--only` build covers part of the commit: a bundle from it would be
/// kept for the commit (write_bundle keeps the first) and ship too little.
pub fn writes_bundle(target: &str, only: &[String]) -> bool {
    target == "werk" && only.is_empty()
}

/// #5060 AC1 — the shipped units this build produced (Rust binaries, TS dists),
/// as the bundle's inputs. Shared libs are inputs to other units, not shipped.
fn write_commit_bundle(checkout: &str, units: &[BuildUnit], summary: &[String]) -> R<String> {
    let account = current_account();
    let mut built = Vec::new();
    for (unit, line) in units.iter().zip(summary) {
        let hash = line.split_once('=').map(|(_, h)| h.to_string()).unwrap_or_default();
        match unit {
            BuildUnit::RustCrate(c) => {
                // #5060 — every binary the crate emits ships, so every one goes in the
                // bundle, the signed one first (its cdhash is the build's own report;
                // the others are read from the files cargo just wrote).
                let (_, binary) = crate_spec(c);
                built.push(BuiltUnit { kind: "rust".into(), name: c.clone(), hash,
                    src: built_binary(checkout, &account, &binary), file: binary.clone() });
                let dir = Path::new(checkout).join(crate_rel_dir(Path::new(checkout), c));
                for b in crate_binaries_in(&dir).into_iter().filter(|b| *b != binary) {
                    let src = built_binary(checkout, &account, &b);
                    let hash = signed_cdhash(&src).map_err(|e| format!("crate {} binary {}: {}", c, b, e))?;
                    built.push(BuiltUnit { kind: "rust".into(), name: c.clone(), hash, src, file: b });
                }
            }
            BuildUnit::TsService(s) => {
                built.push(BuiltUnit { kind: "ts".into(), name: s.clone(), hash,
                    src: format!("{}/dist", ts_service_dir(checkout, s)?), file: s.replace('/', "_") });
            }
            BuildUnit::SharedLib(_) => {}
        }
    }
    write_bundle(checkout, &bundle_commit(checkout)?, &built)
}

// ── #3783 — change-scoped build: units from the DIFF + the declared dependency
// graph, with a loud FULL escape for anything the mapping can't own. This is
// NOT the pre-#3132 hardcoded path list coming back: scoping is derived from
// the same structural discovery (#3132) plus DECLARED edges (file: deps for TS,
// cargo path deps for Rust), and any build-relevant file outside every unit
// escapes to FULL with a named reason — under-build is unrepresentable by
// construction, the #3092/#3126 silent-stale defense.

/// A build unit with its werk-relative directory (no trailing slash).
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct UnitMap {
    pub unit: BuildUnit,
    pub dir: String,
}

/// The scoping decision: a (possibly empty) scoped unit set, or FULL with the
/// reason the caller must log (never a silent widen).
#[derive(Debug, PartialEq, Eq)]
pub enum ScopeDecision {
    Scoped(Vec<BuildUnit>),
    Full(String),
}

/// Files that can never change build OUTPUT: prose, rendered assets, role
/// state, dashboards. Everything else is build-relevant until mapped.
fn build_irrelevant(f: &str) -> bool {
    // #3821 — delegates to the shared core so build and test agree on what a
    // diff can affect.
    scope_irrelevant(f)
}

/// The scope name for platform/tests in werk-build: no build unit has it.
const NO_BUILD_TEST_SPECS: &str = "no-build:platform/tests";

/// Pure scoping core (#3783). `edges` are DECLARED provider→dependent pairs by
/// unit/dir name (TS `file:` deps + cargo path deps); the cascade is their
/// transitive closure. `force_full` is the operator escape hatch.
pub fn scope_units(
    changed: &[String],
    map: &[UnitMap],
    edges: &[(String, String)],
    force_full: bool,
) -> ScopeDecision {
    // #3821 — thin adapter over the shared scoping core (scope_unit_names),
    // the same code werk-test compiles: one answer, asked twice.
    let mut units: Vec<ScopeUnit> = map
        .iter()
        .map(|m| ScopeUnit { name: unit_name(&m.unit).to_string(), dir: m.dir.clone() })
        .collect();
    // #3783 reopened (Silas #4409, 2026-10-03) — platform/tests is the test-spec
    // package (chorus-gate-specs): werk-test runs it, nothing BUILDS it. A step
    // definition there matched no build unit and escaped to FULL — ~27 crates,
    // killed at the 600s cap. Here it is a unit no build carries, so its files
    // scope to nothing to build; werk-test's own map still runs the package.
    units.push(ScopeUnit { name: NO_BUILD_TEST_SPECS.to_string(), dir: "platform/tests".to_string() });
    match scope_unit_names(changed, &units, edges, force_full) {
        ScopeVerdict::Full(r) => ScopeDecision::Full(r),
        ScopeVerdict::Scoped(names) => ScopeDecision::Scoped(
            map.iter()
                .filter(|m| names.contains(&unit_name(&m.unit).to_string()))
                .map(|m| m.unit.clone())
                .collect(),
        ),
    }
}

/// Discover each unit's werk-relative dir (the fs twin of
/// `discover_build_units_in_tree`, carrying WHERE each unit lives).
pub fn discover_unit_dirs(werk_root: &Path) -> Vec<UnitMap> {
    let mut out = Vec::new();
    for unit in discover_build_units_in_tree(werk_root) {
        match &unit {
            BuildUnit::RustCrate(n) => {
                out.push(UnitMap { unit: unit.clone(), dir: crate_rel_dir(werk_root, n) });
            }
            BuildUnit::SharedLib(n) | BuildUnit::TsService(n) => {
                for pj in find_files(werk_root, "package.json") {
                    let Ok(content) = fs::read_to_string(&pj) else { continue };
                    if pkg_name(&content).as_deref() == Some(n.as_str()) {
                        if let Some(dir) = pj.parent().and_then(|p| p.strip_prefix(werk_root).ok()) {
                            out.push(UnitMap {
                                unit: unit.clone(),
                                dir: dir.to_string_lossy().trim_end_matches('/').to_string(),
                            });
                        }
                        break;
                    }
                }
            }
        }
    }
    out
}

/// DECLARED dependency edges, provider→dependent by unit/dir name: every TS
/// `file:` dep (consumer rebuilds when the lib changes, #3126) and every cargo
/// path dep between platform/services crates (a binary rebuilds when a lib-only
/// sibling it path-deps on changes).
pub fn declared_edges(werk_root: &Path) -> Vec<(String, String)> {
    // #3821 — shared core owns edge discovery.
    scope_declared_edges(werk_root)
}

/// #3783 — the card's changed files vs origin/main (merge-base three-dot), the
/// same diff the test gate scopes on. Committed werk state only — build runs
/// post-commit in the pipeline.
fn werk_changed_files(werk_s: &str) -> R<Vec<String>> {
    let out = run("git", &["-C", werk_s, "diff", "--name-only", "origin/main...HEAD"])?;
    Ok(out.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
}
