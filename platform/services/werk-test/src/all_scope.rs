// @domain: builds — placed by chorus-crawl's domain rules (#4538)
//! #4145 — `werk-test --nightly --run-all`: the whole 03:00 run, in the runner.
//! The orchestration half (processes, files, clocks) of what `nightly-suites.sh`
//! did in bash; the pure half is `werk_test::run_record`. The child that runs
//! the suites is THIS binary with `--nightly`, streamed to the lane file and
//! folded live, so the 50-minute middle is unchanged and everything around it
//! is one process that knows its own owners, its own cases and its own clock.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use werk_test::run_record::{crawl_line, json_rows, 
    coverage_row, denominator_row, fail_log_name, fold_unit_line, last_run_rows, load_verdict,
    notify_messages, owner_for, owner_map, parse_floors, run_summary_fields,
    suite_result_fields, unit_slice, SuiteRow,
};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

// #4035 — a stop (TERM/INT) mid-run writes `RUN|stopped`, reaps the child and
// frees the lock. std has no signal API and the crate has no deps (ADR-032
// §1); libc's signal(2) is declared here directly.
static STOP_SIGNAL: AtomicI32 = AtomicI32::new(0);
static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
/// #4540 — the lane child, so a stop reaps it at once: the read loop only
/// sees the flag when the child next prints, and a child mid-suite may not.
static LANE_PID: AtomicI32 = AtomicI32::new(0);
extern "C" {
    fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    fn kill(pid: i32, sig: i32) -> i32;
}
extern "C" fn on_stop(sig: i32) {
    STOP_SIGNAL.store(sig, Ordering::SeqCst);
    STOP_REQUESTED.store(true, Ordering::SeqCst);
    let pid = LANE_PID.load(Ordering::SeqCst);
    if pid > 0 {
        // kill(2) is async-signal-safe
        unsafe { kill(pid, 15) };
    }
}

/// #4253 — a leg row with the time its leg took, unless it already has one,
/// so every SUITE row carries its seconds. Untimed stays unknown, never 0.
fn timed(mut row: SuiteRow, started: Instant) -> SuiteRow {
    if row.millis.is_none() {
        row.millis = Some(started.elapsed().as_millis() as u64);
    }
    row
}
fn install_stop_handler() {
    unsafe {
        signal(15, on_stop); // SIGTERM
        signal(2, on_stop); // SIGINT
    }
}
fn stop_requested() -> bool {
    STOP_REQUESTED.load(Ordering::SeqCst)
}

fn env_or(k: &str, d: &str) -> String {
    std::env::var(k).ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| d.to_string())
}

/// #4251 — launchd's words for why the job last exited. #4562: the nightly is
/// a dagu run now, with no LaunchAgent to ask, so there is no such answer.
fn launchd_exit_reason() -> Option<String> {
    None
}

fn mint_token(root: &str, role: &str) -> Option<String> {
    Command::new(format!("{}/platform/scripts/chorus-identity-token", root))
        .arg(role)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|t| !t.is_empty())
}

fn now_stamp() -> String {
    let out = Command::new("date").arg("+%Y-%m-%dT%H:%M:%S").output().ok();
    out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
}

fn epoch() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

struct Ctx {
    root: String,
    app_root: String,
    home: String,
    log: String,
    fail_dir: String,
    lockdir: String,
    role: String,
    run_id: String,
    owlapi: String,
    api: String,
    ops_nudge: String,
    /// #4957 — a red suite is an AlertCase for its owner, read in their context, never
    /// typed into their pane; a later green run of that suite closes it
    alert_case: String,
    /// the suites with an open nightly case, read once per run, so a green suite closes
    /// only a case it has (never ~650 lookups)
    open_cases: std::cell::RefCell<Option<std::collections::HashSet<String>>>,
    no_nudge: bool,
    owners: HashMap<String, String>,
    /// #4540 — under dagu stdout is the step's log, not the run log: a step
    /// writes the lane's pass-through lines to the run log itself
    tee_log: bool,
    /// #4156 — the graph side of the run record: every SUITE row also lands
    /// as a TestSuiteRun the moment it is written, and the page reads those.
    graph: GraphRows,
}

/// #4156 — where suite rows go in the graph, and the run they belong to.
#[derive(Default)]
struct GraphRows {
    /// off for a werk-rooted run (#3722: a werk never writes prod) and for
    /// WERK_TEST_GRAPH_ROWS=0
    enabled: bool,
    run_ts: std::cell::RefCell<String>,
    order: std::cell::Cell<usize>,
}

impl Ctx {
    fn append_log(&self, line: &str) -> bool {
        if let Some(d) = Path::new(&self.log).parent() {
            let _ = std::fs::create_dir_all(d);
        }
        match OpenOptions::new().create(true).append(true).open(&self.log) {
            Ok(mut f) => writeln!(f, "{}", line).is_ok(),
            Err(_) => false,
        }
    }
    /// One SUITE row, to the run log. #4579 reopen — the graph no longer carries
    /// suite rows (TestSuiteRun, Jeff 10-18 19:10); /nightly reads the log.
    fn record_row(&self, row: &SuiteRow) {
        self.append_log(&row.line());
        if let Some(t) = row.time_line() {
            self.append_log(&t);
        }
    }
    /// #4007 — a unit started or ended. The log keeps both edges, so a run that
    /// dies mid-lane names what was in flight, and /nightly reads the open ones
    /// from it; a start carries the unit's timeout so the page can call a hung
    /// unit WEDGED (#4579 reopen: this was the graph's live row). A start goes
    /// on the spine with the run_id.
    fn unit_mark(&self, edge: &str, item: &str, ms: u128) {
        if edge == "start" {
            self.append_log(&format!("SUITESTART|{}|{}|timeout={}s", item, ms, werk_test::unit_timeout().as_secs()));
            self.spine("test.suite.started", &[("unit".into(), item.into())]);
        } else {
            self.append_log(&format!("SUITEEND|{}|{}", item, ms));
        }
    }
    /// POST one row through athena-make.
    fn post_graph(&self, collection: &str, role: &str, body: &str, cache: &std::cell::RefCell<Option<String>>) -> bool {
        self.send_graph("POST", collection, role, body, cache).starts_with('2')
    }
    /// One write through athena-make; answers the HTTP code. A 401 re-mints
    /// once: a token minted at the start of an hour-long run can expire
    /// before its last row.
    fn send_graph(&self, method: &str, path: &str, role: &str, body: &str, cache: &std::cell::RefCell<Option<String>>) -> String {
        let mut code = String::new();
        for attempt in 0..2 {
            if attempt == 1 || cache.borrow().is_none() {
                *cache.borrow_mut() = mint_token(&self.root, role);
            }
            let Some(tok) = cache.borrow().clone() else {
                return "no-token".into();
            };
            code = Command::new("curl")
                .args(["-s", "--max-time", "10", "-o", "/dev/null", "-w", "%{http_code}", "-X", method])
                .arg(format!("{}/{}", self.owlapi, path))
                .arg("-H")
                .arg(format!("Authorization: Bearer {}", tok))
                .args(["-H", "Content-Type: application/json", "-d", body])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            if code != "401" {
                break;
            }
        }
        if !code.starts_with('2') && code != "409" {
            eprintln!("nightly: graph {} /{} REFUSED HTTP {}", method, path, code);
        }
        code
    }
    fn spine(&self, event: &str, fields: &[(String, String)]) {
        let bin = env_or("CHORUS_LOG_BIN", &format!("{}/platform/scripts/chorus-log", self.root));
        if !Path::new(&bin).is_file() {
            return;
        }
        let mut c = Command::new("bash");
        c.arg(&bin).arg(event).arg(&self.role).arg(format!("run_id={}", self.run_id));
        for (k, v) in fields {
            c.arg(format!("{}={}", k, v));
        }
        let _ = c.stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    fn nudge(&self, to: &str, msg: &str) {
        if self.no_nudge || !Path::new(&self.ops_nudge).is_file() {
            return;
        }
        let _ = Command::new(&self.ops_nudge).arg(to).arg(msg).arg("system").stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    /// #4957 — the alert the nightly's red cases belong to (the #4071 rule)
    const NIGHTLY_ALERT: &'static str = "test-nightly-first-red-nudge-4071";
    /// A red suite opens (or keeps open) its owner's case. Gated like the nudge it
    /// replaces: a werk-rooted run never touches the team's cases.
    fn alert_red(&self, row: &SuiteRow) {
        if self.no_nudge || !Path::new(&self.alert_case).is_file() {
            return;
        }
        let ok = Command::new(&self.alert_case)
            .args(["open", Self::NIGHTLY_ALERT, &row.path, &row.owner, &format!("nightly RED: {} — {}", row.path, row.summary)])
            .stdout(Stdio::null()).stderr(Stdio::null()).status().map(|s| s.success()).unwrap_or(false);
        if !ok {
            eprintln!("nightly: could not record the alert case for {} (alert-case open failed)", row.path);
        }
    }
    /// A green suite with an open case is the measured fix: close it.
    fn alert_green(&self, row: &SuiteRow) {
        if self.no_nudge || !Path::new(&self.alert_case).is_file() {
            return;
        }
        let mut cache = self.open_cases.borrow_mut();
        let open = cache.get_or_insert_with(|| {
            Command::new(&self.alert_case).args(["subjects", Self::NIGHTLY_ALERT]).output().ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).lines().map(str::to_string).collect())
                .unwrap_or_default()
        });
        if open.remove(&row.path) {
            let _ = Command::new(&self.alert_case).args(["close", Self::NIGHTLY_ALERT, &row.path])
                .stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    }
    fn owner(&self, path: &str) -> String {
        owner_for(path, &self.owners, &self.root, &self.app_root)
    }
    fn write_fail_log(&self, row: &SuiteRow, body: &str) {
        let head = format!("# unit: {} ({}) — verdict {}\n# summary: {}\n---\n", row.path, row.kind, row.status, row.summary);
        // #4144 AC5 — also under runs/<run_id>, so the next run cannot overwrite it
        werk_test::run_record::keep_fail_text(&self.fail_dir, &self.run_id, &fail_log_name(&row.kind, &row.path), &format!("{}{}", head, body));
    }
}

/// `sysctl hw.ncpu` × WERK_TEST_LOAD_MAX_PER_CORE (1.5) against the 1-minute load.
fn load_gate() -> (bool, String) {
    let cores: f64 = Command::new("sysctl")
        .args(["-n", "hw.ncpu"])
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
        .unwrap_or(8.0);
    let per: f64 = env_or("WERK_TEST_LOAD_MAX_PER_CORE", "1.5").parse().unwrap_or(1.5);
    let load: f64 = match std::env::var("WERK_TEST_LOAD_STUB").ok().filter(|v| !v.is_empty()) {
        Some(v) => v.parse().unwrap_or(0.0),
        None => Command::new("sysctl")
            .args(["-n", "vm.loadavg"])
            .output()
            .ok()
            .and_then(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().nth(1).and_then(|v| v.parse().ok()))
            .unwrap_or(0.0),
    };
    load_verdict(load, cores, per)
}

// #4152 — run_capped lives in lib.rs (drains pipes while the child runs).
use werk_test::run_capped;

fn stack_up(ctx: &Ctx) -> bool {
    let api = env_or("WERK_TEST_STACK_API_URL", &format!("{}/api/chorus/context/health", ctx.api));
    let fuseki = env_or("WERK_TEST_STACK_FUSEKI_URL", "http://localhost:3030/$/ping");
    let ok = |u: &str| {
        Command::new("curl")
            .args(["-fsS", "-m", "8", "--retry", "2", "--retry-delay", "5", "--retry-all-errors", "-o", "/dev/null", u])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    };
    ok(&api) && ok(&fuseki)
}

// ───────────────────────── phase 1: the pre-checks ─────────────────────────

fn leg_lint(ctx: &Ctx) -> Option<SuiteRow> {
    let root = &ctx.root;
    if !(Path::new(&format!("{}/.eslint-baseline.json", root)).is_file() && Path::new(&format!("{}/eslint.config.js", root)).is_file()) {
        return None;
    }
    let mut c = Command::new("npm");
    c.args(["run", "lint:ratchet", "--silent"]).current_dir(root);
    let (rc, out) = run_capped(c, Duration::from_secs(600));
    let detail = out.lines().last().unwrap_or("").to_string();
    Some(if rc == 0 {
        SuiteRow::new("lint", root, "kade", "pass", &format!("1 pass, 0 fail (lint:ratchet clean — {})", detail))
    } else {
        SuiteRow::new("lint", root, "kade", "fail", &format!("0 pass, 1 fail (lint:ratchet drifted rc={} — {})", rc, detail))
    })
}

fn read_pct_ts(path: &str) -> Option<f64> {
    let s = std::fs::read_to_string(path).ok()?;
    // {"total":{"statements":{"pct":80.05,...
    let i = s.find("\"total\"")?;
    let j = s[i..].find("\"statements\"")? + i;
    let k = s[j..].find("\"pct\"")? + j;
    let rest = &s[k + 5..];
    let num: String = rest.chars().skip_while(|c| *c == ':' || c.is_whitespace()).take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    num.parse().ok()
}

fn read_pct_rust(path: &str) -> Option<f64> {
    let s = std::fs::read_to_string(path).ok()?;
    // {"data":[{"totals":{"lines":{"percent":72.3,...
    let i = s.find("\"totals\"")?;
    let j = s[i..].find("\"lines\"")? + i;
    let k = s[j..].find("\"percent\"")? + j;
    let rest = &s[k + 9..];
    let num: String = rest.chars().skip_while(|c| *c == ':' || c.is_whitespace()).take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    num.parse().ok()
}

fn leg_coverage(ctx: &Ctx) -> Vec<SuiteRow> {
    let floors_path = env_or("WERK_TEST_COVERAGE_FLOORS", &format!("{}/coverage-floors.yml", ctx.root));
    let yaml = match std::fs::read_to_string(&floors_path) {
        Ok(y) => y,
        Err(_) => return Vec::new(),
    };
    let fixtures = std::env::var("WERK_TEST_COVERAGE_FIXTURES").ok().filter(|v| !v.is_empty());
    let cap = Duration::from_secs(env_or("WERK_TEST_COVERAGE_TIMEOUT_S", "600").parse().unwrap_or(600));
    let workers = env_or("WERK_TEST_COVERAGE_WORKERS", "2");
    let mut rows = Vec::new();
    for (lang, rel, floor) in parse_floors(&yaml) {
        let t = Instant::now();
        let owner = ctx.owner(&rel);
        let dir = format!("{}/{}", ctx.root, rel);
        let (rc, pct) = if let Some(fx) = &fixtures {
            let sj = if lang == "ts" { format!("{}/{}/coverage/coverage-summary.json", fx, rel) } else { format!("{}/{}/llvm-cov-summary.json", fx, rel) };
            (0, if lang == "ts" { read_pct_ts(&sj) } else { read_pct_rust(&sj) })
        } else if !Path::new(&dir).is_dir() {
            (127, None)
        } else if lang == "ts" {
            let sj = format!("{}/coverage/coverage-summary.json", dir);
            let prev = std::fs::read(&sj).ok();
            let mut c = Command::new("npx");
            c.args(["--no-install", "jest", "--coverage", "--coverageReporters=json-summary", "--passWithNoTests", "--silent", "--forceExit"])
                .arg(format!("--maxWorkers={}", workers))
                .current_dir(&dir);
            let (rc, _) = run_capped(c, cap);
            if rc != 0 {
                if let Some(p) = prev {
                    let _ = std::fs::write(&sj, p);
                }
            }
            (rc, read_pct_ts(&sj))
        } else {
            let tmp = format!("{}/.llvm-cov-summary.{}.tmp", dir, std::process::id());
            let mut c = Command::new("cargo");
            // #4555 — coverage builds with other flags: its own folder, so it never
            // throws away the workspace's release and test builds
            let cov = format!("{}-cov", werk_test::account_target_dir(&ctx.root, &werk_test::current_account()));
            c.args(["llvm-cov", "--summary-only", "--json"]).env("CARGO_TARGET_DIR", &cov).current_dir(&dir);
            let (rc, out) = run_capped(c, cap);
            let sj = format!("{}/llvm-cov-summary.json", dir);
            if rc == 0 {
                let json_start = out.find('{').unwrap_or(0);
                let _ = std::fs::write(&tmp, &out[json_start..]);
                let _ = std::fs::rename(&tmp, &sj);
            } else {
                let tail: Vec<&str> = out.lines().rev().take(12).collect();
                eprintln!("coverage stderr for {} (rc={}, last 12 lines):\n{}", rel, rc, tail.into_iter().rev().collect::<Vec<_>>().join("\n"));
            }
            let _ = std::fs::remove_file(&tmp);
            (rc, if rc == 0 { read_pct_rust(&sj) } else { None })
        };
        rows.push(timed(coverage_row(&rel, &owner, floor, rc, pct), t));
    }
    let t = Instant::now();
    if let Some(d) = leg_denominator(ctx, &yaml).map(|d| timed(d, t)) {
        rows.push(d);
    }
    rows
}

/// #4318 — the crates the denominator counts: every crate the registry names
/// AND every crate on disk. The registry alone is only as whole as the last
/// crawl: on 2026-09-25 16:38 a partial registry saw 18 of 29 crates, the
/// ratchet wrote a baseline of 10 unconfigured, and the next full reading of
/// 20 went red as "a crate shipped without a floor" when none had.
pub fn denominator_crates(registry: &[String], disk: &[String]) -> Vec<String> {
    let mut c: Vec<String> = registry.iter().chain(disk.iter()).cloned().collect();
    c.sort();
    c.dedup();
    c
}

fn leg_denominator(ctx: &Ctx, floors_yaml: &str) -> Option<SuiteRow> {
    let services = format!("{}/platform/services", ctx.root);
    if !Path::new(&services).is_dir() {
        return None;
    }
    let configured: Vec<String> = parse_floors(floors_yaml).into_iter().filter(|(_, r, _)| r.starts_with("platform/services/")).map(|(_, r, _)| r).collect();
    let registry: Vec<String> = ctx.owners.keys().filter_map(|f| f.strip_prefix("platform/services/")).filter_map(|r| r.split('/').next()).map(String::from).collect();
    if registry.is_empty() {
        eprintln!("coverage-denominator: registry unreachable — counting crates on disk only (LOUD, #3974)");
    }
    let mut disk: Vec<String> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&services) {
        for e in rd.flatten() {
            if e.path().join("Cargo.toml").is_file() {
                disk.push(e.file_name().to_string_lossy().to_string());
            }
        }
    }
    let crates = denominator_crates(&registry, &disk);
    let present: Vec<String> = crates.into_iter().filter(|c| Path::new(&format!("{}/{}/Cargo.toml", services, c)).is_file()).collect();
    if present.is_empty() {
        return None;
    }
    let unconfigured: Vec<String> = present.iter().filter(|c| !configured.contains(&format!("platform/services/{}", c))).cloned().collect();
    let baseline_file = env_or("WERK_TEST_COV_DENOM_BASELINE", &format!("{}/.coverage-denominator-baseline", ctx.root));
    let baseline: usize = std::fs::read_to_string(&baseline_file).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(unconfigured.len());
    let (row, new_baseline) = denominator_row(configured.len(), present.len(), &unconfigured, baseline);
    if let Some(nb) = new_baseline {
        let _ = std::fs::write(&baseline_file, nb.to_string());
    }
    Some(row)
}

fn leg_smoke(ctx: &Ctx) -> Option<SuiteRow> {
    let sc = format!("{}/platform/scripts/smoke-check.sh", ctx.root);
    if !Path::new(&sc).is_file() {
        return None;
    }
    if !stack_up(ctx) {
        return Some(SuiteRow::new("smoke", &sc, "kade", "skip", "skipped — no live stack (#3557)"));
    }
    let mut c = Command::new("bash");
    c.arg(&sc).arg("--all");
    let (rc, out) = run_capped(c, Duration::from_secs(600));
    let row = if rc == 0 {
        SuiteRow::new("smoke", &sc, "kade", "pass", "1 pass, 0 fail (smoke --all clean)")
    } else {
        SuiteRow::new("smoke", &sc, "kade", "fail", &format!("0 pass, 1 fail (smoke --all rc={})", rc))
    };
    if rc != 0 {
        ctx.write_fail_log(&row, &out);
    }
    Some(row)
}

fn leg_app_eslint(ctx: &Ctx) -> Option<SuiteRow> {
    if !Path::new(&format!("{}/src", ctx.app_root)).is_dir() {
        return None;
    }
    let mut c = Command::new("npx");
    c.args(["eslint", "src/", "--max-warnings", "999"]).current_dir(&ctx.app_root);
    let (rc, out) = run_capped(c, Duration::from_secs(600));
    let detail = out.lines().last().unwrap_or("").to_string();
    Some(if rc == 0 {
        SuiteRow::new("app-eslint", &ctx.app_root, "kade", "pass", &format!("1 pass, 0 fail (app eslint clean — {})", detail))
    } else {
        SuiteRow::new("app-eslint", &ctx.app_root, "kade", "fail", &format!("0 pass, 1 fail (app eslint rc={} — {})", rc, detail))
    })
}

// ───────────────────────── the owner map, once ─────────────────────────

fn fetch_json(url: &str, secs: u32) -> Option<String> {
    let o = Command::new("curl").args(["-sf", "-m", &secs.to_string(), url]).output().ok()?;
    if !o.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Minimal extraction of `"key":"value"` string pairs per object in a `data`
/// array — enough for /tests (filePath, covers) and /domains (name, ownedBy)
/// without a JSON dependency (ADR-032 §1).
fn rows_of(json: &str, a: &str, b: &str) -> Vec<(String, String)> {
    // #4147 — escapes honoured; the first-quote reader cut `has zero =\"//…` at the backslash
    json_rows(json, a, b)
}

/// ONE read of the registry per run (the wrapper did 385): the owner map and
/// the registered (file, name) list for the census come from the same body.
fn read_registry(ctx: &Ctx) -> (HashMap<String, String>, Vec<(String, String)>) {
    // #5090 AC4 — Chorus's own Test rows only: a product's row is never in Chorus's census
    let tests = crate::fetch_chorus_tests_body(&format!("{}/tests?limit=10000", ctx.owlapi))
        .map(|b| String::from_utf8_lossy(&b).into_owned());
    let domains = fetch_json(&format!("{}/domains?limit=200", ctx.owlapi), 15);
    match (tests, domains) {
        (Some(t), Some(d)) => {
            let tv = rows_of(&t, "filePath", "covers");
            let dv = rows_of(&d, "name", "ownedBy");
            let m = owner_map(tv.iter().map(|(a, b)| (a.as_str(), b.as_str())), dv.iter().map(|(a, b)| (a.as_str(), b.as_str())));
            let registered = rows_of(&t, "filePath", "testName");
            eprintln!("owner map: {} file(s) attributed from the model (built once, #4145)", m.len());
            (m, registered)
        }
        _ => {
            eprintln!("!! owner map UNAVAILABLE — registry unreachable; every row falls back to the path rule");
            (HashMap::new(), Vec::new())
        }
    }
}

// ───────────────────────── phase 2: the runner, streamed ─────────────────────────

struct LaneResult {
    /// #4318 — how often the lane waited on the load gate
    gate_holds: usize,
    rows: Vec<SuiteRow>,
    rc: i32,
    /// #4247 — (filePath, testName, result) for every case the lane reported.
    /// #4271 — plus the REGISTERED name that case answers for: a `describe.each`
    /// block generates N cases from one registered row, so identity and join
    /// key are two facts, carried together on the line.
    cases: Vec<(String, String, String, String)>,
    /// #4271 — results the lane actually wrote to the ledger, from its own
    /// `nightly-stored|run|<n> of <m>` line. None when the lane never said,
    /// and the PipelineRun then omits the test grain rather than sending 0.
    stored: Option<usize>,
    /// #4155 — (file, case, kind, reason) for every failed case, from the
    /// lane's own `nightly-why` lines.
    whys: Vec<(String, String, String, String)>,
}

fn run_runner(ctx: &Ctx, box_over_load: bool, pick: Option<&str>) -> LaneResult {
    let exe = env_or("WERK_TEST_RUNNER_CMD", &std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| "werk-test".into()));
    let _ = std::fs::create_dir_all(&ctx.fail_dir);
    let lane_path = format!("{}/_lane-output.log", ctx.fail_dir);
    // #4540 — the perf step adds to the queue step's lane output, never erases it
    let mut lane = if pick == Some("perf") {
        OpenOptions::new().create(true).append(true).open(&lane_path).ok()
    } else {
        OpenOptions::new().create(true).write(true).truncate(true).open(&lane_path).ok()
    };
    let mut cmd = Command::new(&exe);
    if !exe.ends_with(".sh") {
        cmd.arg("lane");
    }
    cmd.env("CHORUS_ROOT", &ctx.root).env("CHORUS_HOME", &ctx.home).env("ROLE", &ctx.role).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.env(werk_test::UNIT_MARKS_ENV, "1");
    // #4540 — the queue step or the perf step: which stages this lane runs
    if let Some(p) = pick {
        cmd.env(werk_test::STAGES_ENV, p);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let row = SuiteRow::new("runner", "werk-test-nightly", "silas", "fail", &format!("0 pass, 1 fail (runner could not start: {} — runner lanes DID NOT RUN, #3920/#3974)", e));
            ctx.append_log(&row.line());
            return LaneResult { gate_holds: 0, rows: vec![row], rc: 127, cases: Vec::new(), stored: None, whys: Vec::new() };
        }
    };
    LANE_PID.store(child.id() as i32, Ordering::SeqCst);
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let err_thread = std::thread::spawn(move || {
        let mut s = String::new();
        for l in BufReader::new(stderr).lines().flatten() {
            eprintln!("{}", l);
            s.push_str(&l);
            s.push('\n');
        }
        s
    });
    let mut rows = Vec::new();
    let mut lane_text = String::new();
    // #4247 — the run's own per-test record, read from the lane's own output.
    let mut cases: Vec<(String, String, String, String)> = Vec::new();
    let mut stored: Option<usize> = None;
    let mut whys: Vec<(String, String, String, String)> = Vec::new();
    let mut nudged: std::collections::HashSet<String> = std::collections::HashSet::new();
    // #4416 — each unit's run time arrives on its own line just before the unit
    let mut unit_ms: HashMap<String, u64> = HashMap::new();
    for line in BufReader::new(stdout).lines().flatten() {
        if stop_requested() {
            let _ = child.kill();
            break;
        }
        if let Some(f) = lane.as_mut() {
            let _ = writeln!(f, "{}", line);
        }
        lane_text.push_str(&line);
        lane_text.push('\n');
        if let Some(c) = werk_test::run_record::parse_case_line(&line) {
            cases.push(c);
        }
        if let Some(n) = werk_test::run_record::parse_run_stored_line(&line) {
            stored = Some(n);
        }
        // #4155 — a failed case's reason goes into the run's log as it arrives
        if let Some(w) = werk_test::why::parse_why_line(&line) {
            ctx.append_log(&line);
            whys.push(w);
        }
        // #4168 — the existence probe is the werk's own tree, resolved from the
        // run's root. A relative path is joined to root; an absolute one is
        // taken as given (the app_root units arrive absolute).
        let exists = |p: &str| {
            let abs = if p.starts_with('/') { p.to_string() } else { format!("{}/{}", ctx.root, p) };
            std::path::Path::new(&abs).exists()
        };
        if let Some((edge, item, ms)) = werk_test::run_record::parse_unit_mark(&line) {
            ctx.unit_mark(edge, &item, ms);
            continue;
        }
        if let Some((key, ms)) = werk_test::run_record::parse_unit_time_line(&line) {
            unit_ms.insert(key, ms);
            continue;
        }
        if let Some((mut row, contradiction)) = fold_unit_line(&line, &|p| ctx.owner(p), box_over_load, &exists) {
            row.millis = werk_test::run_record::unit_line_key(&line).and_then(|k| unit_ms.remove(&k));
            if contradiction {
                eprintln!("nightly: REPORTER CONTRADICTION — row says pass with failures; recording fail (#3753 AC4, row-level)");
                ctx.spine("nightly.reporter.contradiction", &[("suite".into(), row.suite_name().into()), ("kind".into(), row.kind.clone())]);
            }
            // #4071 — a red row reaches its owner the moment it lands, once per unit;
            // #4957 — as an open AlertCase in their context, not a nudge into their pane
            if row.status == "fail" && nudged.insert(row.path.clone()) {
                ctx.alert_red(&row);
            } else if row.status == "pass" {
                ctx.alert_green(&row);
            }
            // append ONLY: under launchd stdout is the log itself, so a println
            // here doubled every row (400 duplicates on the 2026-09-11 19:16 run)
            ctx.record_row(&row);
            rows.push(row);
        } else {
            println!("{}", line);
            if ctx.tee_log {
                ctx.append_log(&line);
            }
        }
    }
    let status = child.wait().ok();
    let err_text = err_thread.join().unwrap_or_default();
    lane_text.push_str(&err_text);
    if let Some(f) = lane.as_mut() {
        let _ = write!(f, "{}", err_text);
    }
    let rc = status.and_then(|s| s.code()).unwrap_or(1);
    // #4540 — the perf step's lane holds only registered perf suites; none is
    // a valid answer there (its legs measure the run), not a dead runner
    // #4540 (Silas 10-16) — two states the perf step keeps apart: no perf
    // suite planned is named and not run, never red; perf suites planned and
    // none reported is UNMEASURED, never green.
    let planned = lane_text.lines().filter(|l| l.starts_with("nightly-plan|")).count();
    if pick == Some("perf") && rows.is_empty() {
        if planned == 0 {
            println!("perf: 0 suites planned — not run (the perf legs still measure the run)");
            ctx.append_log("nightly-perf|0 suites planned — not run");
        } else {
            let row = SuiteRow::new("perf", "stage:perf", "silas", "unmeasured",
                &format!("0 pass, 0 fail (UNMEASURED — {} perf suite(s) planned, none reported, rc={})", planned, rc));
            ctx.record_row(&row);
            rows.push(row);
        }
    }
    if rows.is_empty() && pick != Some("perf") {
        let reason = err_text.lines().last().unwrap_or("no output").to_string();
        let row = SuiteRow::new("runner", "werk-test-nightly", "silas", "fail", &format!("0 pass, 1 fail (runner produced no unit results rc={} — {})", rc, reason));
        ctx.record_row(&row);
        rows.push(row);
    }
    // per-unit failure detail (#4004): this unit's slice, not the whole lane
    for r in rows.iter().filter(|r| r.status == "fail" || r.status == "unmeasured") {
        let unit = r.path.strip_prefix("platform/services/").unwrap_or(&r.path);
        let slice = unit_slice(&lane_text, unit).join("\n");
        ctx.write_fail_log(r, &format!("{}\n# full lane output: {}\n", slice, lane_path));
    }
    LaneResult { gate_holds: gate_holds(&lane_text), rows, rc, cases, stored, whys }
}

// ───────────────────────── phase 3: the census, from the run's own record ─────────────────────────

// #4154 — the census as a RED ROW is gone, and stays gone. It was a second
// crawler inside the runner: the graph's registry is the crawler's to keep
// current (ADR-033), and 33 of the 37 red rows on 2026-09-12 06:00 were that
// row reporting files a land had deleted.
//
// #4247 brings back only the REPORT, never the verdict. Jeff, 2026-09-20:
// "rather than stating everything in a different unit of measure can we be
// consistent" — the run said "31 red" (suites) beside "8,537 ran" (tests) and
// the 154 registered tests with no result were nameless, inferred by matching
// two lists. These lines name them and count in one unit. They are written to
// the log and the spine; no SuiteRow is built, so a stale registry can report
// a gap without turning the night red.
fn report_no_result(
    ctx: &Ctx,
    registered: &[(String, String)],
    cases: &[(String, String, String, String)],
) -> Option<werk_test::run_record::TallyCounts> {
    if registered.is_empty() {
        ctx.append_log("RUN|tally|registry unreadable — the run cannot say what it did not run");
        return None;
    }
    let counts = werk_test::run_record::tally_counts(registered, cases);
    let tally = counts.line();
    ctx.append_log(&format!("RUN|tally|{}", tally));
    eprintln!("nightly: {}", tally);
    let missing = werk_test::run_record::tests_with_no_result(registered, cases);
    for (f, n) in missing.iter().take(200) {
        ctx.append_log(&format!("nightly-no-result|{}|{}", f, n));
    }
    if missing.len() > 200 {
        ctx.append_log(&format!("nightly-no-result|… {} more", missing.len() - 200));
    }
    ctx.spine(
        "nightly.tests.no_result",
        &[
            ("registered".into(), registered.len().to_string()),
            ("ran".into(), cases.len().to_string()),
            ("no_result".into(), missing.len().to_string()),
        ],
    );
    Some(counts)
}

// ───────────────────────── the run ─────────────────────────

/// Read-only modes the script used to answer for live callers:
/// `--last-run` (daily-review-quality), `--load-gate` (load-reclassify),
/// `--lock-probe` (the single-flight tests).
pub fn read_mode(args: &[String]) -> Option<Result<i32, String>> {
    let first = args.first().map(String::as_str);
    let home_dir = env_or("HOME", "/tmp");
    if first == Some("last-run") {
        let log = env_or("WERK_TEST_LOG_PATH", &format!("{}/Library/Logs/Chorus/nightly-suites.log", home_dir));
        let meta = match std::fs::metadata(&log) {
            Ok(m) => m,
            Err(_) => {
                println!("SUITE|meta|{}|silas|fail|0 pass, 1 fail (nightly log MISSING — no run to read, run the 03:00 nightly)", log);
                return Some(Ok(1));
            }
        };
        let _ = &meta;
        let body = std::fs::read_to_string(&log).unwrap_or_default();
        // #4251 — staleness is "has a run finished since the last scheduled
        // slot", read from the job's own plist. The old check was the LOG's
        // mtime against 26h: on 2026-09-21 a 21:11 hand run had written the
        // file, so the mtime was fresh, the 03:00 job had never launched, and
        // the readout showed the night before's four reds as that morning's.
        // #4562 — the slot is the dagu nightly's schedule (the plist is retired)
        let sched = format!("{}/platform/pipelines/nightly.yaml", env_or("CHORUS_HOME", &env_or("CHORUS_ROOT", ".")));
        let slots = werk_test::run_record::slots_from_schedule(&std::fs::read_to_string(&sched).unwrap_or_default());
        let rows = last_run_rows(&body);
        if !slots.is_empty() {
            let reds = rows.iter().filter(|l| l.contains("|fail|")).count();
            let summary = format!("{} red", reds);
            let reason = launchd_exit_reason();
            if let Some(line) = werk_test::run_record::unmeasured_since_slot(
                &now_stamp(),
                &slots,
                werk_test::run_record::last_complete_stamp(&body).as_deref(),
                &summary,
                reason.as_deref(),
            ) {
                // REPLACES the counts — a stale total must never read as current.
                println!("{}", line);
                return Some(Ok(1));
            }
        }
        for l in rows {
            println!("{}", l);
        }
        return Some(Ok(0));
    }
    if first == Some("load-gate") {
        let (ok, line) = load_gate();
        println!("{}", line);
        return Some(Ok(if ok { 0 } else { 1 }));
    }
    // `--classify <verdict> <summary>`: the row-level fold, for the wrapper's
    // tests (#3753 AC2) — timeouts fold to unmeasurable only under load.
    if first == Some("classify") {
        let verdict = args.get(1).cloned().unwrap_or_default();
        let summary = args.get(2).cloned().unwrap_or_default();
        let (ok, _) = load_gate();
        let (v, _) = werk_test::run_record::classify_verdict(&verdict, &summary, !ok);
        println!("{}", v);
        return Some(Ok(0));
    }
    None
}

/// The run's context: where its log, failures and graph rows go, and who it
/// nudges. #4540: built the same by every nightly step.
fn build_ctx(root: &str) -> Ctx {
    let root = root.to_string();
    let home = env_or("CHORUS_HOME", &root);
    let home_dir = env_or("HOME", "/tmp");
    let mut ctx = Ctx {
        app_root: env_or("APP_ROOT", "/Users/jeffbridwell/CascadeProjects/jeff-bridwell-personal-site"),
        log: env_or("WERK_TEST_LOG_PATH", &format!("{}/Library/Logs/Chorus/nightly-suites.log", home_dir)),
        fail_dir: env_or("WERK_TEST_FAIL_DIR", &format!("{}/.chorus/nightly-failures", home_dir)),
        lockdir: env_or("WERK_TEST_LOCKDIR", &format!("{}/chorus-nightly-suites.lock.d", env_or("TMPDIR", "/tmp").trim_end_matches('/'))),
        role: env_or("DEPLOY_ROLE", &env_or("CHORUS_ROLE", "system")),
        run_id: env_or("WERK_TEST_RUN_ID", &format!("nr-{}-{}", epoch(), std::process::id())),
        owlapi: env_or("OWLAPI", "http://localhost:3360"),
        api: env_or("WERK_TEST_API", "http://localhost:3340"),
        ops_nudge: env_or("OPS_NUDGE", &format!("{}/platform/scripts/ops-nudge", root)),
        alert_case: env_or("ALERT_CASE", &format!("{}/platform/scripts/alert-case", root)),
        open_cases: Default::default(),
        no_nudge: std::env::var("WERK_TEST_NO_NUDGE").map(|v| v == "1").unwrap_or(false),
        owners: HashMap::new(),
        tee_log: false,
        graph: GraphRows {
            enabled: werk_test::run_record::graph_rows_enabled(
                &root,
                std::env::var("WERK_TEST_GRAPH_ROWS").ok().as_deref(),
            ),
            ..Default::default()
        },
        root: root.clone(),
        home,
    };
    // #3722 — a werk-rooted run never writes the team's log or nudges the team
    if ctx.root.contains("/chorus-werk/") {
        if std::env::var("WERK_TEST_LOG_PATH").map(|v| v.is_empty()).unwrap_or(true) {
            ctx.log = format!("/tmp/nightly-{}.log", Path::new(&ctx.root).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
        }
        ctx.no_nudge = true;
        eprintln!("nightly: WERK RUN — isolated to {}, team nudge suppressed, graph rows {} (#3722)", ctx.log, if ctx.graph.enabled { "to the named store" } else { "off" });
    }
    ctx
}

/// #4536 (Silas 08:32–08:33) — a Test the nightly never ran is unmeasured
/// "did not run in <trace>", not left showing an old pass. Only a COMPLETED
/// run gets here (the stop path exits before), so a killed run can never blank
/// good results; and a werk root never writes prod rows (graph rows off).
/// The seed script reads every lane's case events for the run's one trace.
fn mark_unseen_unmeasured(ctx: &Ctx) {
    if !ctx.graph.enabled {
        return;
    }
    let trace = std::env::var("CHORUS_TRACE_ID").unwrap_or_default();
    let seed = format!("{}/platform/scripts/test-latest-seed", ctx.root);
    let ok = Command::new(&seed).args([trace.as_str(), "--unseen-only", "--apply"]).status()
        .map(|s| s.success()).unwrap_or(false);
    eprintln!("nightly: unseen Test rows marked unmeasured — {} (#4536)", if ok { "done" } else { "FAILED, rows keep their last result" });
    ctx.spine("nightly.unseen.marked", &[("trace".into(), trace), ("ok".into(), ok.to_string())]);
}

fn emit_pipeline_run(
    ctx: &Ctx,
    rows: &[SuiteRow],
    duration_ms: u128,
    started_at: &str,
    tests: Option<werk_test::run_record::RunTestCounts>,
    rec: &werk_test::run_record::RunRecord,
) {
    // #4156 — a werk-rooted run writes no prod run record either (#3722)
    if !ctx.graph.enabled {
        eprintln!("nightly: pipeline-run emit SKIPPED — graph rows off for this run");
        return;
    }
    let name = werk_test::run_record::pipeline_run_name(started_at);
    let trace = env_or("CHORUS_TRACE_ID", &format!("nightly-{}", epoch()));
    let body = werk_test::run_record::pipeline_run_record_body(rows, &name, &trace, duration_ms, tests, rec);
    let failed = rows.iter().filter(|r| r.status == "fail").count();
    let token = std::cell::RefCell::new(None);
    if ctx.post_graph("pipelineruns", &env_or("WERK_TEST_PIPELINE_ROLE", "wren"), &body, &token) {
        eprintln!("nightly: pipeline-run recorded ({}, {} suites, {} failed)", if failed == 0 { "green" } else { "red" }, rows.len(), failed);
    } else {
        eprintln!("nightly: pipeline-run emit REFUSED or no token");
    }
}

fn deliver_readout(ctx: &Ctx) {
    let url = format!("{}/api/chorus/nightly/runs/latest?format=text", ctx.api);
    let o = Command::new("curl").args(["-s", "--max-time", "15", "-w", "\n%{http_code}", &url]).output().ok();
    let (text, code) = o
        .map(|o| {
            let s = String::from_utf8_lossy(&o.stdout).into_owned();
            let (t, c) = s.rsplit_once('\n').unwrap_or(("", "000"));
            (t.to_string(), c.trim().to_string())
        })
        .unwrap_or_default();
    if code == "200" && !text.trim().is_empty() {
        eprintln!("nightly: readout delivered to jeff:\n{}", text);
        ctx.nudge("jeff", &text);
    } else {
        eprintln!("nightly: readout UNAVAILABLE — {} answered HTTP {}; nudging jeff without numbers", ctx.api, code);
        ctx.nudge("jeff", &format!("nightly finished but its readout could not be built ({} answered HTTP {}). No numbers until the api answers: {}/nightly", ctx.api, code, ctx.api));
    }
}

// ───────────────────────────── #4278 — production lanes ─────────────────────────────
//
// UI (Playwright), bdd (cucumber-js), and two perf lines (agent uptime across
// the run, run duration vs budget). The pure parsers below are what the unit
// tests prove; the legs are thin shells around a seam command so a fixture
// can stand in for the real tool.

/// `launchctl list` rows for com.chorus.* → label → pid (None when '-').
pub fn parse_launchctl(out: &str) -> std::collections::BTreeMap<String, Option<u32>> {
    let mut m = std::collections::BTreeMap::new();
    for l in out.lines() {
        let cols: Vec<&str> = l.split('\t').collect();
        if cols.len() < 3 || !cols[2].starts_with("com.chorus.") { continue; }
        m.insert(cols[2].trim().to_string(), cols[0].trim().parse::<u32>().ok());
    }
    m
}

/// Agents that were running at the start and are not the same process at the
/// end — restarted (pid changed) or gone (no pid). Agents that were not running
/// at the start are not this line's business (a one-shot job is allowed to run).
pub fn daemon_restarts(
    start: &std::collections::BTreeMap<String, Option<u32>>,
    end: &std::collections::BTreeMap<String, Option<u32>>,
) -> Vec<String> {
    let mut out = Vec::new();
    for (label, pid0) in start {
        let Some(p0) = pid0 else { continue };
        match end.get(label).copied().flatten() {
            Some(p1) if p1 == *p0 => {}
            Some(p1) => out.push(format!("{} restarted (pid {} → {})", label, p0, p1)),
            None => out.push(format!("{} gone (was pid {})", label, p0)),
        }
    }
    out
}

/// Run duration against its budget. kind=perf, so the page folds a fail to
/// "slow (speed, not breakage)" (#4136) — over budget is a perf red, not a
/// product red.
/// #4318 — the load-gate waits a lane reported: each pool's heartbeat carries
/// its running count (`-- pool heartbeat: 82/209 done, 2 in flight, 432 gate
/// hold(s) --`), so the run's total is the sum of each pool's last count.
pub fn gate_holds(lane_text: &str) -> usize {
    let mut per_pool: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for l in lane_text.lines() {
        let Some(rest) = l.trim().strip_prefix("-- pool heartbeat: ") else { continue };
        let pool = rest.split(" done").next().and_then(|d| d.split('/').nth(1)).unwrap_or("").to_string();
        let holds = rest
            .split(", ")
            .find_map(|seg| seg.strip_suffix(" gate hold(s) --").and_then(|n| n.trim().parse::<usize>().ok()));
        if let Some(h) = holds {
            let e = per_pool.entry(pool).or_insert(0);
            *e = (*e).max(h);
        }
    }
    per_pool.values().sum()
}

/// The duration verdict, and why a long run was long when the run knows:
/// a run that waited on the load gate says so, in words the readout files
/// under the machine's condition rather than a product break.
pub fn duration_verdict_with_load(secs: u64, budget_secs: u64, holds: usize) -> (&'static str, String) {
    // 2026-10-02 — a long run is not explained by load; the summary says how
    // far over budget it was and nothing about the box
    let _ = holds;
    duration_verdict(secs, budget_secs)
}

pub fn duration_verdict(secs: u64, budget_secs: u64) -> (&'static str, String) {
    if secs <= budget_secs {
        ("pass", format!("1 pass, 0 fail (run took {}s, budget {}s)", secs, budget_secs))
    } else {
        ("fail", format!("0 pass, 1 fail (run took {}s, over the {}s budget by {}s)", secs, budget_secs, secs - budget_secs))
    }
}

fn sample_daemons() -> std::collections::BTreeMap<String, Option<u32>> {
    let cmd = env_or("WERK_TEST_LAUNCHCTL", "launchctl list");
    let out = Command::new("bash").arg("-c").arg(&cmd).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let agents = env_or("WERK_TEST_AGENT_DIR", &format!("{}/Library/LaunchAgents", env_or("HOME", "/tmp")));
    let mut m = parse_launchctl(&out);
    m.retain(|label, _| {
        std::fs::read_to_string(format!("{agents}/{label}.plist"))
            .map(|p| stays_up(&p))
            .unwrap_or(true)
    });
    m
}

/// #4185 — only an agent launchd keeps up is a daemon this line watches. A
/// job that runs to completion (com.chorus.crawl-nightly, started by a land)
/// finishing mid-run is not a death: 2026-09-30's run read "crawl-nightly gone
/// (was pid 12627)" for a pass that ended cleanly. A plist that cannot be read
/// keeps the agent in the sample.
pub fn stays_up(plist: &str) -> bool {
    plist.contains("<key>KeepAlive</key>")
}

fn leg_daemons(
    _ctx: &Ctx,
    start: &std::collections::BTreeMap<String, Option<u32>>,
    end: &std::collections::BTreeMap<String, Option<u32>>,
) -> SuiteRow {
    let steady = start.values().filter(|p| p.is_some()).count();
    if steady == 0 {
        return SuiteRow::new("perf", "daemons:com.chorus.*", "silas", "unmeasured",
            "0 pass, 0 fail (UNMEASURED — launchctl listed no running com.chorus.* agent at run start)");
    }
    let restarts = daemon_restarts(start, end);
    if restarts.is_empty() {
        SuiteRow::new("perf", "daemons:com.chorus.*", "silas", "pass",
            &format!("1 pass, 0 fail ({} agents kept their pid across the run)", steady))
    } else {
        SuiteRow::new("perf", "daemons:com.chorus.*", "silas", "fail",
            &format!("0 pass, 1 fail ({} of {} agents did not survive the run: {})", restarts.len(), steady, restarts.join("; ")))
    }
}

/// #4290 — crawler-validate: the crawler's own read-only reconcile, both
/// directions, every crawler-generated domain, as a nightly lane. Jeff,
/// 2026-09-24: "its our data quality control for crawler - git and graph in
/// tight synch on all domains generated from crawler"; "its not an ad hoc
/// query its a control report that shows gaps in both directions". The lane
/// reads the VALIDATE| lines the crawler prints (one per domain) and is red
/// on any gap, UNMEASURED when a domain could not be read or no lines came.
fn leg_crawler_validate(ctx: &Ctx) -> SuiteRow {
    let bin = env_or(
        "WERK_TEST_CRAWL_BIN",
        &format!("{}/.chorus/bin/chorus-crawl", env_or("HOME", "/tmp")),
    );
    let path = "chorus-crawl --validate";
    if !Path::new(&bin).is_file() {
        return SuiteRow::new(
            "crawler-validate",
            path,
            "kade",
            "unmeasured",
            &format!("0 pass, 0 fail (UNMEASURED — no crawler binary at {bin})"),
        );
    }
    let mut c = Command::new(&bin);
    // #4318 — Jeff's note, line one: "prereq: all tests current + in graph".
    // The validate ran at 03:00 against a graph the crawler only refreshes at
    // 04:30, so any file changed during the day read as a gap (2026-09-26: 2
    // log files). #4568 — each land's crawl now keeps the graph current, so
    // every run validates only and writes nothing; a gap here means a land's
    // crawl did not write.
    c.args(crawler_args(ctx.graph.enabled))
        .envs(crawler_env(ctx.graph.enabled))
        .env("CHORUS_ROOT", &ctx.root)
        .env("CHORUS_ROLE", env_or("WERK_TEST_CRAWL_ROLE", "kade"))
        .current_dir(&ctx.root);
    // #4568 — what each land's crawl did since last night, read before this run appends
    let crawl_log = env_or("CRAWL_WERK_TEST_LOG", &format!("{}/Library/Logs/Chorus/crawl-nightly.log", env_or("HOME", "/tmp")));
    let lands = land_crawl_line(&std::fs::read_to_string(&crawl_log).unwrap_or_default());
    let (rc, out) = run_capped(c, Duration::from_secs(1200));
    // #4185 — the nightly's check joins the crawler's own log: crawler-stale
    // and the nightly's TOTAL line read that file. Only a prod run writes it.
    if ctx.graph.enabled {
        let log = env_or("CRAWL_WERK_TEST_LOG", &format!("{}/Library/Logs/Chorus/crawl-nightly.log", env_or("HOME", "/tmp")));
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log) {
            use std::io::Write;
            let _ = writeln!(f, "chorus-crawl: (the 03:00 nightly's read-only check, run by werk-test)\n{out}");
        }
    }
    let (status, summary) = crawler_validate_verdict(rc, &out);
    let summary = format!("{summary} · {lands}");
    let row = SuiteRow::new("crawler-validate", path, "kade", status, &summary);
    if status != "pass" {
        ctx.write_fail_log(&row, &out);
    }
    row
}

/// #4568 — the land crawls since the last nightly, against the ones before:
/// each write pass logs `wrote=N failed=N · elapsed=Ns`, and a refused land
/// crawl leaves a `chorus-runner call:` or `nothing ran` line. Ten days of
/// refusals (10-17..10-19) were hidden behind the nightly's own write pass.
pub fn land_crawl_line(log: &str) -> String {
    let lines: Vec<&str> = log.lines().collect();
    let cut = lines.iter().rposition(|l| l.starts_with("chorus-crawl: (the 03:00 nightly's")).map(|i| i + 1).unwrap_or(0);
    let field = |l: &str, k: &str| -> Option<u64> {
        let at = l.find(k)? + k.len();
        l[at..].chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().ok()
    };
    let passes = |ls: &[&str]| -> Vec<(u64, u64, u64)> {
        ls.iter()
            .filter_map(|l| Some((field(l, "elapsed=")?, field(l, "wrote=").unwrap_or(0), field(l, "failed=").unwrap_or(0))))
            .collect()
    };
    let now = passes(&lines[cut..]);
    let refused = lines[cut..].iter().filter(|l| l.starts_with("chorus-runner call:") || l.contains("nothing ran")).count();
    let mut before: Vec<u64> = passes(&lines[..cut]).into_iter().rev().take(20).map(|p| p.0).collect();
    before.sort_unstable();
    let median = before.get(before.len() / 2).map(|m| format!("median {m}s over the {} before", before.len())).unwrap_or_else(|| "no earlier pass".into());
    let did = if now.is_empty() {
        "no land crawl since last night".to_string()
    } else {
        format!(
            "land crawls since last night: {} (wrote {}, failed {}, longest {}s; {median})",
            now.len(),
            now.iter().map(|p| p.1).sum::<u64>(),
            now.iter().map(|p| p.2).sum::<u64>(),
            now.iter().map(|p| p.0).max().unwrap_or(0)
        )
    };
    if refused > 0 { format!("{did} · {refused} refused") } else { did }
}

#[cfg(test)]
mod land_crawls_4568 {
    use super::*;

    #[test]
    fn the_land_crawls_since_last_night_are_counted_against_the_ones_before() {
        let log = "chorus-crawl: wrote=10 failed=0 · elapsed=40s rate=1/s\n\
                   chorus-crawl: wrote=12 failed=0 · elapsed=60s rate=1/s\n\
                   chorus-crawl: (the 03:00 nightly's read-only check, run by werk-test)\n\
                   chorus-crawl: wrote=5 failed=1 · elapsed=30s rate=1/s\n\
                   chorus-crawl: wrote=7 failed=0 · elapsed=90s rate=1/s\n";
        assert_eq!(land_crawl_line(log), "land crawls since last night: 2 (wrote 12, failed 1, longest 90s; median 60s over the 2 before)");
    }

    /// NEGATIVE PROOF — 10-19: every land crawl refused reads as refused, never as a quiet day
    #[test]
    fn refused_land_crawls_are_named() {
        let log = "chorus-crawl: (the 03:00 nightly's full pass, run by werk-test)\n\
                   chorus-runner call: kade may not run herald-run: it runs as silas\n";
        assert_eq!(land_crawl_line(log), "no land crawl since last night · 1 refused");
        assert_eq!(land_crawl_line(""), "no land crawl since last night");
    }
}

/// #4318 — the crawler's arguments for the nightly's first leg: a full pass
/// (write, then validate) when the run may write the graph, validate-only
/// when it may not.
/// #4568 (Jeff 10-16 "ok do that") — the nightly only checks that the store
/// matches the code; each land's crawl writes what it changed. Until then the
/// nightly's full write pass hid a land crawl refused on every land since
/// 10-16, and re-read every store row each night.
pub fn crawler_args(_may_write: bool) -> Vec<&'static str> {
    vec!["--validate"]
}

/// #4185 — the write pass must be a FULL pass: the crawler prints its
/// VALIDATE| lines only after a full pass, and without this the graph's
/// watermark made it a delta (2026-09-30 08:33: "delta becf31089..9760be75a",
/// no VALIDATE lines, the lane UNMEASURED). An empty watermark is the
/// crawler's "full pass requested by the job", as the 04:30 job asks.
pub fn crawler_env(_may_write: bool) -> Vec<(&'static str, &'static str)> {
    Vec::new()
}

/// One parsed `VALIDATE|domain|class|tree=|graph=|missing=|stale=|measured` line.
struct ValidateLine {
    domain: String,
    class: String,
    missing: usize,
    stale: usize,
    measured: bool,
}

fn parse_validate_lines(out: &str) -> Vec<ValidateLine> {
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.trim().strip_prefix("VALIDATE|")?.split('|').collect();
            if f.len() < 7 {
                return None;
            }
            let num = |s: &str, k: &str| s.strip_prefix(k).and_then(|v| v.parse::<usize>().ok());
            Some(ValidateLine {
                domain: f[0].to_string(),
                class: f[1].to_string(),
                missing: num(f[4], "missing=")?,
                stale: num(f[5], "stale=")?,
                measured: f[6] == "measured",
            })
        })
        .collect()
}

/// pass = every domain measured and 0/0 and the crawler exited 0; fail = any
/// gap; unmeasured = a domain the graph could not answer for, or no lines at
/// all (a clean verdict over nothing read is the hollow gate, #3734).
fn crawler_validate_verdict(rc: i32, out: &str) -> (&'static str, String) {
    let rows = parse_validate_lines(out);
    // #4562 (Silas) — a crawl stopped at its cap is named as cut short, never
    // read as clean or as a crawler that printed nothing for its own reasons
    if rows.is_empty() && rc == 124 {
        return ("unmeasured", "0 pass, 0 fail (UNMEASURED — the crawl was cut short at its 1200s cap before it validated; tonight's test plan used the test list as of the last finished crawl)".to_string());
    }
    if rows.is_empty() {
        return (
            "unmeasured",
            format!("0 pass, 0 fail (UNMEASURED — the crawler printed no VALIDATE rows, rc={rc})"),
        );
    }
    let detail: Vec<String> = rows
        .iter()
        .map(|r| {
            if r.measured {
                format!("{} {}/{}", r.domain, r.missing, r.stale)
            } else {
                format!("{} UNMEASURED", r.domain)
            }
        })
        .collect();
    let unread: Vec<String> = rows
        .iter()
        .filter(|r| !r.measured)
        .map(|r| format!("{} ({})", r.domain, r.class))
        .collect();
    if !unread.is_empty() {
        return (
            "unmeasured",
            format!(
                "0 pass, 0 fail (UNMEASURED — {} row(s) the graph could not answer for: {})",
                unread.len(),
                unread.join(", ")
            ),
        );
    }
    let gaps: usize = rows.iter().map(|r| r.missing + r.stale).sum();
    if gaps == 0 && rc == 0 {
        (
            "pass",
            format!(
                "1 pass, 0 fail ({} domain rows, git = graph both ways: {})",
                rows.len(),
                detail.join(" · ")
            ),
        )
    } else {
        (
            "fail",
            format!(
                "0 pass, 1 fail ({gaps} gap(s) git↔graph as missing/stale: {}; rc={rc})",
                detail.join(" · ")
            ),
        )
    }
}

fn leg_duration(ctx: &Ctx, secs: u64, holds: usize) -> SuiteRow {
    // #4277 — the budget is a regression guard, so it sits above the measured
    // run, not at a wish: the two full runs of 2026-09-23 took 67 and 71 min
    // (4033s, 4252s) and the first budget (3600s) went red on a normal night.
    let budget: u64 = env_or("WERK_TEST_RUN_BUDGET_S", "5400").parse().unwrap_or(5400);
    let (status, mut summary) = duration_verdict_with_load(secs, budget, holds);
    if status == "fail" {
        let log = std::fs::read_to_string(&ctx.log).unwrap_or_default();
        summary = format!("{summary} · {}", grew_line(&suite_growth(&log, 7)));
    }
    SuiteRow::new("perf", "nightly:duration", "kade", status, &summary)
}

/// #4645 — the duration red was red six nights running (6,642–11,329 s) and
/// said only "over budget by N s", so nobody could act on it. A red now names
/// the suites that grew most against their own median over the last `nights`
/// runs: (suite, seconds tonight, median seconds before). Suites with fewer
/// than 3 earlier timings, or that grew under 60 s, are left out.
pub fn suite_growth(log: &str, nights: usize) -> Vec<(String, f64, f64)> {
    let mut runs: Vec<std::collections::HashMap<String, f64>> = Vec::new();
    for line in log.lines() {
        if line.starts_with("RUN|start|") {
            runs.push(std::collections::HashMap::new());
        } else if let (Some(run), Some(rest)) = (runs.last_mut(), line.strip_prefix("SUITETIME|")) {
            let mut f = rest.rsplitn(2, '|');
            if let (Some(s), Some(name)) = (f.next().and_then(|s| s.parse::<f64>().ok()), f.next()) {
                run.insert(name.to_string(), s);
            }
        }
    }
    let Some(now) = runs.pop() else { return Vec::new() };
    let before: Vec<_> = runs.iter().rev().filter(|r| !r.is_empty()).take(nights).collect();
    let mut grew: Vec<(String, f64, f64)> = now
        .iter()
        .filter_map(|(name, &s)| {
            let mut past: Vec<f64> = before.iter().filter_map(|r| r.get(name).copied()).collect();
            if past.len() < 3 {
                return None;
            }
            past.sort_by(|a, b| a.total_cmp(b));
            let median = past[past.len() / 2];
            (s - median >= 60.0).then(|| (name.clone(), s, median))
        })
        .collect();
    grew.sort_by(|a, b| (b.1 - b.2).total_cmp(&(a.1 - a.2)).then(a.0.cmp(&b.0)));
    grew.truncate(3);
    grew
}

fn grew_line(grew: &[(String, f64, f64)]) -> String {
    if grew.is_empty() {
        return "no suite grew 60 s or more against its median: the run is slow across the board".to_string();
    }
    let parts: Vec<String> = grew
        .iter()
        .map(|(n, s, m)| format!("{} {:.0}s (median {:.0}s)", n.rsplit('/').next().unwrap_or(n), s, m))
        .collect();
    format!("grew most: {}", parts.join(", "))
}

#[cfg(test)]
mod all_scope_root_4965 {
    use super::*;

    fn a(v: &[&str]) -> Vec<String> { v.iter().map(|s| s.to_string()).collect() }
    const CANON: &str = "/c/chorus";
    const BASE: &str = "/c/chorus-werk";
    fn werk_exists(p: &str) -> bool { p == "/c/chorus-werk/kade-4965" }

    #[test]
    fn a_card_run_tests_the_cards_werk() {
        assert_eq!(all_scope_root(&a(&["4965", "kade", "--scope=all"]), BASE, CANON, &werk_exists).unwrap(),
                   "/c/chorus-werk/kade-4965");
    }

    #[test]
    fn the_nightly_names_no_card_and_tests_canonical() {
        assert_eq!(all_scope_root(&a(&["--scope=all"]), BASE, CANON, &werk_exists).unwrap(), CANON);
        assert_eq!(all_scope_root(&a(&["", "", "--scope=all"]), BASE, CANON, &werk_exists).unwrap(), CANON);
    }

    /// NEGATIVE PROOF — the 11-13 shape: a card run that would read canonical is refused
    #[test]
    fn a_card_without_its_werk_is_refused_never_canonical() {
        let e = all_scope_root(&a(&["4966", "kade", "--scope=all"]), BASE, CANON, &werk_exists).unwrap_err();
        assert!(e.contains("no werk at /c/chorus-werk/kade-4966"), "{e}");
        assert!(all_scope_root(&a(&["4965", "kade"]), "", CANON, &werk_exists).is_err());
        assert!(all_scope_root(&a(&["4965", "--scope=all"]), BASE, CANON, &werk_exists).is_err());
    }
}

#[cfg(test)]
mod duration_growth_4645 {
    use super::*;

    fn night(times: &[(&str, f64)]) -> String {
        let mut s = String::from("RUN|start|2026-10-18T03:00:03|pid=1\n");
        for (n, t) in times {
            s.push_str(&format!("SUITETIME|bats|platform/tests/{n}|{t}\n"));
        }
        s
    }

    #[test]
    fn a_suite_that_jumped_is_named_with_its_median() {
        let mut log = String::new();
        for _ in 0..4 {
            log.push_str(&night(&[("a.bats", 100.0), ("b.bats", 50.0)]));
        }
        log.push_str(&night(&[("a.bats", 400.0), ("b.bats", 55.0)]));
        let g = suite_growth(&log, 7);
        assert_eq!(g, vec![("bats|platform/tests/a.bats".to_string(), 400.0, 100.0)]);
        assert_eq!(grew_line(&g), "grew most: a.bats 400s (median 100s)");
    }

    /// NEGATIVE PROOF — steady times, or a suite with too little history, name nothing
    #[test]
    fn steady_suites_and_new_suites_are_not_named() {
        let mut log = String::new();
        for _ in 0..4 {
            log.push_str(&night(&[("a.bats", 100.0)]));
        }
        log.push_str(&night(&[("a.bats", 130.0), ("new.bats", 900.0)]));
        assert!(suite_growth(&log, 7).is_empty());
        assert!(grew_line(&[]).contains("slow across the board"));
        assert!(suite_growth("", 7).is_empty());
    }
}

#[cfg(test)]
mod crawl_first_4318 {
    use super::*;

    /// #4568 — the team run writes nothing: each land's crawl writes, the nightly checks
    #[test]
    fn the_team_run_only_validates() {
        assert_eq!(crawler_args(true), vec!["--validate"]);
        assert!(crawler_env(true).is_empty(), "--validate is always full; no watermark to override");
    }

    /// NEGATIVE PROOF — a run that may not write prod (a werk) never crawls.
    #[test]
    fn a_werk_run_only_validates() {
        assert_eq!(crawler_args(false), vec!["--validate"]);
        assert!(crawler_env(false).is_empty(), "--validate is always full; no watermark to override");
    }
}

#[cfg(test)]
mod denominator_4318 {
    use super::*;

    fn v(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_partial_registry_does_not_shrink_the_denominator() {
        let disk = v(&["a", "b", "c", "d"]);
        assert_eq!(denominator_crates(&v(&["a", "b"]), &disk), disk);
        assert_eq!(denominator_crates(&[], &disk), disk);
    }

    /// NEGATIVE PROOF — the registry alone (the rule this replaces) loses the
    /// crates a partial crawl did not see.
    #[test]
    fn the_registry_alone_undercounts() {
        let registry_only = denominator_crates(&v(&["a", "b"]), &[]);
        assert_eq!(registry_only.len(), 2);
        assert_ne!(registry_only.len(), denominator_crates(&v(&["a", "b"]), &v(&["a", "b", "c", "d"])).len());
    }
}

#[cfg(test)]
mod duration_4318 {
    use super::*;

    const LANE: &str = "-- pool heartbeat: 8/29 done, 2 in flight, 5 gate hold(s) --\n\
-- pool heartbeat: 12/29 done, 2 in flight, 140 gate hold(s) --\n\
x\n\
-- pool heartbeat: 82/209 done, 2 in flight, 432 gate hold(s) --\n\
-- pool heartbeat: 0/1 done, 1 in flight, 0 gate hold(s) --\n";

    #[test]
    fn holds_are_each_pools_last_count_summed() {
        assert_eq!(gate_holds(LANE), 140 + 432);
        assert_eq!(gate_holds("no heartbeats here"), 0);
    }

    #[test]
    fn a_long_run_is_red_and_blames_nothing() {
        // 2026-10-02 — Jeff: load is almost never the cause; the summary
        // reports how far over budget the run was, never the box
        let (st, s) = duration_verdict_with_load(10140, 5400, 572);
        assert_eq!(st, "fail", "still red: the run was over budget");
        assert!(!s.contains("load"), "{s}");
    }

    /// NEGATIVE PROOF — a long run with no waits is not blamed on load, and a
    /// run inside budget carries no load note.
    #[test]
    fn no_waits_no_load_story() {
        let (_, s) = duration_verdict_with_load(10140, 5400, 0);
        assert!(!s.contains("under load"), "{s}");
        let (st, s) = duration_verdict_with_load(3000, 5400, 99);
        assert_eq!(st, "pass");
        assert!(!s.contains("under load"), "{s}");
    }
}

#[cfg(test)]
mod lanes_4278 {
    use super::*;

    #[test]
    fn launchctl_rows_and_restarts() {
        let start = parse_launchctl("17630\t0\tcom.chorus.api\n-\t0\tcom.chorus.index-artifacts\n5020\t0\tcom.chorus.hooks\n99\t0\tcom.gathering.app\n");
        assert_eq!(start.len(), 3, "only com.chorus.* rows: {start:?}");
        assert_eq!(start["com.chorus.api"], Some(17630));
        assert_eq!(start["com.chorus.index-artifacts"], None);
        // steady
        let same = start.clone();
        assert!(daemon_restarts(&start, &same).is_empty());
        // NEGATIVE PROOF: the 2026-09-23 shape — hooks restarted, api steady
        let end = parse_launchctl("17630\t0\tcom.chorus.api\n-\t0\tcom.chorus.index-artifacts\n79676\t0\tcom.chorus.hooks\n");
        let r = daemon_restarts(&start, &end);
        assert_eq!(r, vec!["com.chorus.hooks restarted (pid 5020 → 79676)".to_string()]);
        // gone entirely
        let gone = parse_launchctl("17630\t0\tcom.chorus.api\n-\t0\tcom.chorus.hooks\n");
        assert_eq!(daemon_restarts(&start, &gone), vec!["com.chorus.hooks gone (was pid 5020)".to_string()]);
        // a one-shot that was not running at the start is not a restart
        let started_later = parse_launchctl("17630\t0\tcom.chorus.api\n4242\t0\tcom.chorus.index-artifacts\n5020\t0\tcom.chorus.hooks\n");
        assert!(daemon_restarts(&start, &started_later).is_empty());
    }

    // #4185 — a run-to-completion job is not in the daemon sample; a KeepAlive
    // agent is. NEGATIVE PROOF: the hooks plist shape stays watched.
    #[test]
    fn only_keepalive_agents_are_watched_as_daemons() {
        let crawl = "<dict><key>Label</key><string>com.chorus.crawl-nightly</string><key>RunAtLoad</key><false/></dict>";
        let hooks = "<dict><key>Label</key><string>com.chorus.hooks</string><key>KeepAlive</key><true/></dict>";
        assert!(!stays_up(crawl));
        assert!(stays_up(hooks));
    }

    /// #4290 NEGATIVE PROOF (#3734): the lane must go red on the state it
    /// exists to catch — one file in git without a row and one row without a
    /// file — and must name the domain with its two counts.
    #[test]
    fn crawler_validate_is_red_on_a_missing_file_and_a_stale_row() {
        let out = "chorus-crawl: reconcile: clean\nVALIDATE|code|CodeFile|tree=6310|graph=6310|missing=0|stale=0|measured\nVALIDATE|tests|Test (files)|tree=1094|graph=1094|missing=1|stale=1|measured\n";
        let (v, s) = crawler_validate_verdict(1, out);
        assert_eq!(v, "fail");
        assert!(s.contains("2 gap(s)"), "{s}");
        assert!(s.contains("tests 1/1"), "{s}");
        assert!(s.contains("code 0/0"), "{s}");
    }

    /// Control: every row 0/0, measured, rc 0 → pass, and the pass line still
    /// carries the rows so a reader sees what was compared.
    #[test]
    fn crawler_validate_passes_only_when_every_row_is_zero_both_ways() {
        let out = "VALIDATE|code|CodeFile|tree=6310|graph=6310|missing=0|stale=0|measured\nVALIDATE|tests|Test (files)|tree=1094|graph=1094|missing=0|stale=0|measured\n";
        let (v, s) = crawler_validate_verdict(0, out);
        assert_eq!(v, "pass");
        assert!(s.contains("2 domain rows"), "{s}");
        // rc 1 with zero gaps is not a pass either: the crawler saw something the lines did not carry
        assert_eq!(crawler_validate_verdict(1, out).0, "fail");
    }

    /// NEGATIVE PROOF: zero gaps over a domain the graph could not answer for
    /// is UNMEASURED, never pass; and no VALIDATE lines at all is UNMEASURED
    /// even at rc 0 (a deleted or renamed check must fail loudly).
    #[test]
    fn crawler_validate_never_passes_on_nothing_read() {
        let out = "VALIDATE|code|CodeFile|tree=6310|graph=6310|missing=0|stale=0|measured\nVALIDATE|logs|LogSource|tree=133|graph=0|missing=0|stale=0|UNMEASURED\n";
        let (v, s) = crawler_validate_verdict(0, out);
        assert_eq!(v, "unmeasured");
        assert!(s.contains("logs (LogSource)"), "{s}");
        // #4562 NEGATIVE PROOF: a crawl cut short at the cap is unmeasured and says so
        let (cv, cs) = crawler_validate_verdict(124, "SUITE TIMEOUT rc=124 after 1200s\n");
        assert_eq!(cv, "unmeasured");
        assert!(cs.contains("cut short"), "{cs}");
        let (v, s) = crawler_validate_verdict(0, "chorus-crawl: reconcile: clean — the graph matches the tree\n");
        assert_eq!(v, "unmeasured");
        assert!(s.contains("no VALIDATE rows"), "{s}");
        assert_eq!(parse_validate_lines("VALIDATE|x|y|tree=a|graph=1|missing=z|stale=0|measured").len(), 0, "a malformed line is not a row");
    }

    #[test]
    fn duration_is_a_perf_line_with_a_budget() {
        assert_eq!(duration_verdict(3420, 3600).0, "pass");
        // NEGATIVE PROOF: over budget reads fail (the page folds perf fail to slow)
        let (v, s) = duration_verdict(4020, 3600);
        assert_eq!(v, "fail");
        assert!(s.contains("over the 3600s budget by 420s"), "{s}");
    }

    fn ctx_for(root: &str) -> Ctx {
        Ctx {
            root: root.to_string(), app_root: root.to_string(), home: root.to_string(),
            log: format!("{}/nightly.log", root), fail_dir: format!("{}/fails", root),
            lockdir: format!("{}/lock.d", root), role: "kade".into(), run_id: "test".into(),
            owlapi: "http://localhost:1".into(), api: "http://localhost:1".into(),
            ops_nudge: "/usr/bin/true".into(), alert_case: "/usr/bin/true".into(), open_cases: Default::default(), no_nudge: true, owners: HashMap::new(), tee_log: false,
            graph: GraphRows::default(),
        }
    }

    // #4185 — the nightly's full pass is the crawler's one full pass, so its
    // output lands in the crawler's log (crawler-stale reads it). NEGATIVE PROOF:
    // a run that may not write prod (a werk) leaves that log alone.
    #[test]
    fn the_full_pass_writes_the_crawler_log_only_when_the_run_may_write() {
        let dir = std::env::temp_dir().join(format!("wt-4185-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("crawl-stub.sh");
        std::fs::write(&bin, "#!/bin/sh\necho 'chorus-crawl: full (stub)'\necho 'VALIDATE|code|CodeFile|tree=1|graph=1|missing=0|stale=0|measured'\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let log = dir.join("crawl-nightly.log");
        std::env::set_var("WERK_TEST_CRAWL_BIN", &bin);
        std::env::set_var("CRAWL_WERK_TEST_LOG", &log);
        let root = dir.to_str().unwrap();
        let werk = ctx_for(root);
        leg_crawler_validate(&werk);
        assert!(!log.exists(), "a werk run wrote the crawler log");
        let mut prod = ctx_for(root);
        prod.graph.enabled = true;
        leg_crawler_validate(&prod);
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains("chorus-crawl: full (stub)") && text.contains("03:00 nightly"), "{text}");
        std::env::remove_var("WERK_TEST_CRAWL_BIN");
        std::env::remove_var("CRAWL_WERK_TEST_LOG");
    }

    // #4007 — the run names the suite in flight. A runner that dies with one
    // unit started and not ended leaves the log saying which. NEGATIVE PROOF:
    // the unit that ended is closed, so the two states stay separable.
    #[test]
    fn a_runner_that_dies_mid_unit_leaves_the_unit_in_flight_in_the_log() {
        let dir = std::env::temp_dir().join(format!("wt-4007-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let stub = dir.join("runner-stub.sh");
        std::fs::write(&stub, format!(
            "#!/bin/sh\n[ \"${}\" = 1 ] || exit 9\necho 'nightly-unit-start|a.bats|1000'\necho 'nightly-unit-end|a.bats|2000'\necho 'nightly-unit-start|b.bats|3000'\nexit 137\n",
            werk_test::UNIT_MARKS_ENV)).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("WERK_TEST_RUNNER_CMD", &stub);
        let root = dir.to_str().unwrap();
        let ctx = ctx_for(root);
        let _ = run_runner(&ctx, false, None);
        std::env::remove_var("WERK_TEST_RUNNER_CMD");
        let log = std::fs::read_to_string(&ctx.log).unwrap_or_default();
        assert!(log.contains("SUITESTART|a.bats|1000") && log.contains("SUITEEND|a.bats|2000"), "{log}");
        assert!(log.contains("SUITESTART|b.bats|3000|timeout="), "the unit in flight is named, with its timeout (#4579): {log}");
        assert!(!log.contains("SUITEEND|b.bats"), "a unit that never ended reads ended: {log}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unit_marks_parse_and_other_unit_lines_do_not() {
        use werk_test::run_record::parse_unit_mark;
        assert_eq!(parse_unit_mark("nightly-unit-start|platform/tests/x.bats|1700"), Some(("start", "platform/tests/x.bats".into(), 1700)));
        assert_eq!(parse_unit_mark("nightly-unit-end|werk-test#units|9"), Some(("end", "werk-test#units".into(), 9)));
        // NEGATIVE PROOF: the time line and the result line are not marks
        assert_eq!(parse_unit_mark("nightly-unit-time|bats|x.bats|5"), None);
        assert_eq!(parse_unit_mark("nightly-unit|bats|x.bats|pass|1 pass, 0 fail"), None);
        assert_eq!(parse_unit_mark("nightly-unit-start||5"), None);
        // what the runner child prints is what the parent reads
        let (edge, item, ms) = parse_unit_mark(&werk_test::unit_mark_line("start", "c.bats")).expect("round trip");
        assert!(edge == "start" && item == "c.bats" && ms > 1_700_000_000_000, "{ms}");
    }

}

#[cfg(test)]
mod leg_times_4253 {
    use super::*;

    #[test]
    fn a_leg_row_carries_the_time_its_leg_took() {
        let t = Instant::now();
        std::thread::sleep(Duration::from_millis(20));
        let r = timed(SuiteRow::new("lint", "/x", "kade", "pass", "1 pass, 0 fail"), t);
        assert!(r.millis.is_some_and(|ms| ms >= 20), "{:?}", r.millis);
        assert!(r.time_line().is_some(), "the row writes its SUITETIME line");
    }

    #[test]
    fn negative_proof_a_row_already_timed_keeps_its_own_time() {
        let mut row = SuiteRow::new("bats", "a.bats", "kade", "pass", "1 pass, 0 fail");
        row.millis = Some(531_000);
        assert_eq!(timed(row, Instant::now()).millis, Some(531_000));
    }
}

// ───────────────────────── #4540 — the nightly as steps ─────────────────────────
//
// The 03:00 run is the same steps a card runs, with scope = all (Jeff 10-15:
// "card runs and the nightly run the same steps; only the scope differs").
// dagu runs them: scope, prepare, run (the one queue, every type but perf, in
// Jeff's order), run --test-type=perf (alone, a quiet box), report, verdict,
// and notify on exit. What one step hands the next is in the run folder,
// keyed on the trace (CHORUS_TRACE_ID = the dag run id).

fn runs_folder() -> Result<werk_test::run_dir::RunDir, String> {
    let trace = std::env::var("CHORUS_TRACE_ID").unwrap_or_default();
    let base = werk_test::run_dir::runs_base();
    werk_test::run_dir::RunDir::create(werk_test::run_dir::folder_for(&base, &trace)?)
}

fn rows_lines(rows: &[SuiteRow]) -> Vec<String> {
    rows.iter().map(|r| format!("{}\t{}", r.millis.map(|m| m.to_string()).unwrap_or_default(), r.line())).collect()
}

fn suite_rows_of(lines: &[String]) -> Vec<SuiteRow> {
    lines.iter().filter_map(|l| {
        let (ms, line) = l.split_once('\t')?;
        let mut r = werk_test::run_record::parse_suite_line(line)?;
        r.millis = ms.parse().ok();
        Some(r)
    }).collect()
}

fn cases_lines(c: &[(String, String, String, String)]) -> Vec<String> {
    use werk_test::run_dir::field;
    c.iter().map(|(a, b, r, g)| format!("{}\t{}\t{}\t{}", field(a), field(b), field(r), field(g))).collect()
}

fn cases_of(lines: &[String]) -> Vec<(String, String, String, String)> {
    lines.iter().filter_map(|l| {
        let mut it = l.splitn(4, '\t');
        Some((it.next()?.into(), it.next()?.into(), it.next()?.into(), it.next().unwrap_or("").into()))
    }).collect()
}

/// #4965 (Jeff 09:34, option B) — which tree an all-scope step tests. The
/// nightly names no card and tests canonical (CHORUS_ROOT). A run a card
/// started (`run <card> <role> --scope=all`) tests that card's werk: on 11-13
/// run 034wsUGV tested canonical for #4965 and every fix in the werk read red.
/// A card named without its werk is refused, never quietly tested on canonical.
pub(crate) fn all_scope_root(
    args: &[String],
    werk_base: &str,
    env_root: &str,
    is_repo: &dyn Fn(&str) -> bool,
) -> Result<String, String> {
    let pos: Vec<&str> = args.iter().map(String::as_str)
        .filter(|a| !a.starts_with("--") && !a.trim().is_empty()).collect();
    match pos.as_slice() {
        [] => Ok(env_root.to_string()),
        [card, role, ..] => {
            if werk_base.is_empty() {
                return Err(format!("card {card} names no werk: CHORUS_WERK_BASE is unset"));
            }
            let werk = format!("{}/{}-{}", werk_base.trim_end_matches('/'), role, card);
            if is_repo(&werk) { Ok(werk) } else { Err(format!("card {card} has no werk at {werk}")) }
        }
        [one] => Err(format!("an all-scope run names a card and a role, or neither; got only {one:?}")),
    }
}

/// The context for a step: the run's log and graph rows pick up where the
/// last step left them (its start stamp and the graph row count).
fn step_ctx(d: &werk_test::run_dir::RunDir, args: &[String]) -> Result<Ctx, String> {
    let env_root = std::env::var("CHORUS_ROOT").or_else(|_| std::env::var("CHORUS_HOME"))
        .unwrap_or_else(|_| "/Users/jeffbridwell/CascadeProjects/chorus".into());
    let root = all_scope_root(args, &env_or("CHORUS_WERK_BASE", ""), &env_root, &|p| Path::new(p).join(".git").exists())?;
    // every suite the run starts reads CHORUS_ROOT, so the children test the same tree
    std::env::set_var("CHORUS_ROOT", &root);
    eprintln!("werk-test: all-scope root {root}");
    werk_test::set_repo_root(Path::new(&root));
    let mut ctx = build_ctx(&root);
    ctx.tee_log = true;
    if let Some(ts) = d.get("run-ts").and_then(|l| l.first().cloned()) {
        *ctx.graph.run_ts.borrow_mut() = ts;
    }
    if let Some(n) = d.get("graph-order").and_then(|l| l.first().and_then(|v| v.parse().ok())) {
        ctx.graph.order.set(n);
    }
    ctx.owners = werk_test::run_dir::pairs_of(&d.get("owners").unwrap_or_default()).into_iter().collect();
    Ok(ctx)
}

fn keep_order(ctx: &Ctx, d: &werk_test::run_dir::RunDir) -> Result<(), String> {
    d.put("graph-order", &[ctx.graph.order.get().to_string()])
}

fn first_of(d: &werk_test::run_dir::RunDir, name: &str) -> Option<String> {
    d.get(name).and_then(|l| l.first().cloned()).filter(|v| !v.is_empty())
}

/// One nightly step (scope = all).
pub fn step_all(
    step: &str,
    args: &[String],
    all_args: &[String],
    pin: &dyn Fn(&werk_test::run_dir::RunDir, Option<&str>, &[String]) -> Result<Option<i32>, String>,
) -> Result<i32, String> {
    let d = runs_folder()?;
    // #4540 — one run, one binary (scope pins it; later steps run the copy)
    if let Some(code) = pin(&d, Some(step), all_args)? {
        return Ok(code);
    }
    let ctx = step_ctx(&d, args)?;
    match step {
        "scope" => {
            let started_at = now_stamp();
            if !ctx.append_log(&format!("RUN|start|{}|pid={}", started_at, std::process::id())) {
                eprintln!("nightly: WARNING — cannot append to {}; this run's results reach NOBODY", ctx.log);
            }
            let (owners, registered) = read_registry(&ctx);
            d.put("run-ts", &[started_at])?;
            // #4965 AC7 — the tree and commit this run tested, so a check reading the
            // run can refuse one that tested another tree or an older head
            d.put("root", &[ctx.root.clone()])?;
            let head = Command::new("git").args(["-C", &ctx.root, "rev-parse", "HEAD"]).output().ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .unwrap_or_default();
            d.put("head", &[head])?;
            d.put("owners", &werk_test::run_dir::pair_lines(owners.iter()))?;
            d.put("registered", &werk_test::run_dir::pair_lines(registered.iter().map(|(a, b)| (a, b))))?;
            // #4278 — every com.chorus.* agent's pid at the start; perf compares the end
            let daemons = sample_daemons();
            d.put("daemons", &daemons.iter().map(|(k, v)| format!("{}\t{}", k, v.map(|p| p.to_string()).unwrap_or_default())).collect::<Vec<_>>())?;
            d.put("clock", &[epoch().to_string()])?;
            crate::note_type_order(&d)?;
            keep_order(&ctx, &d)?;
            Ok(0)
        }
        "prepare" => {
            // #3753 — a loaded box defers, then declares the night unmeasurable
            let defer_max: u64 = env_or("WERK_TEST_LOAD_DEFER_SECS", "900").parse().unwrap_or(900);
            let recheck: u64 = env_or("WERK_TEST_LOAD_RECHECK_SECS", "60").parse().unwrap_or(60);
            let (mut ok, mut lg) = load_gate();
            let mut deferred = 0u64;
            while !ok && deferred < defer_max {
                eprintln!("nightly: box loaded ({}) — deferring {}s ({}/{}s used, #3753)", lg, recheck, deferred, defer_max);
                std::thread::sleep(Duration::from_secs(recheck));
                deferred += recheck;
                let g = load_gate();
                ok = g.0;
                lg = g.1;
            }
            if !ok {
                ctx.append_log(&format!("RUN|unmeasurable|{}|{}|deferred={}s", now_stamp(), lg, deferred));
                ctx.spine("nightly.run.unmeasurable", &[("deferred_s".into(), deferred.to_string()), ("reason".into(), "load".into())]);
                d.put("unmeasurable", &[format!("{} after {}s", lg, deferred)])?;
                eprintln!("nightly: UNMEASURABLE — {} after {}s defer; zero-red bar NOT measured tonight (#3753)", lg, deferred);
            }
            Ok(0)
        }
        "run" => {
            if d.get("unmeasurable").is_some() {
                eprintln!("nightly: the box never got quiet — nothing runs (#3753)");
                return Ok(0);
            }
            let perf = args.iter().any(|a| a == "--test-type=perf");
            let side = if perf { "perf" } else { "queue" };
            let mut rows: Vec<SuiteRow> = Vec::new();
            let push = |ctx: &Ctx, r: SuiteRow, rows: &mut Vec<SuiteRow>| {
                ctx.record_row(&r);
                rows.push(r);
            };
            let legs = std::env::var("WERK_TEST_LEGS_NOOP").is_err();
            if !perf && legs {
                // #4290 — first: is the graph what git is, on every crawler domain?
                // #4562 (Jeff 10-16 "doing crawl after seems off") — first, because
                // the crawl registers today's new tests and the plan reads that
                // registry; after the tests, a new test waits a night to run.
                // Crawl-on-land (#4568) takes it out of the nightly's path.
                let t = Instant::now();
                push(&ctx, timed(leg_crawler_validate(&ctx), t), &mut rows);
                // #4160 — Jeff's order: coverage, then lint, then smoke; the queue runs the rest
                for r in leg_coverage(&ctx) {
                    push(&ctx, r, &mut rows);
                }
                for leg in [leg_lint as fn(&Ctx) -> Option<SuiteRow>, leg_app_eslint, leg_smoke] {
                    let t = Instant::now();
                    if let Some(r) = leg(&ctx) {
                        push(&ctx, timed(r, t), &mut rows);
                    }
                }
            }
            // #4540 — the queue starts types in the model's order
            crate::use_type_order(&d);
            // a dagu stop (TERM) reaps the lane child; the abort handler writes RUN|stopped
            install_stop_handler();
            let (over, _) = load_gate();
            let lane = run_runner(&ctx, !over, Some(side));
            if stop_requested() {
                std::process::exit(if STOP_SIGNAL.load(Ordering::SeqCst) == 2 { 130 } else { 143 });
            }
            rows.extend(lane.rows.iter().cloned());
            if perf && legs {
                // #4278 — did an agent die under the run; did the run keep its budget
                let start: std::collections::BTreeMap<String, Option<u32>> = d.get("daemons").unwrap_or_default().iter()
                    .filter_map(|l| l.split_once('\t')).map(|(k, v)| (k.to_string(), v.parse().ok())).collect();
                let t = Instant::now();
                push(&ctx, timed(leg_daemons(&ctx, &start, &sample_daemons()), t), &mut rows);
                let began: u64 = first_of(&d, "clock").and_then(|v| v.parse().ok()).unwrap_or_else(epoch);
                let holds = first_of(&d, "holds-queue").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0) + lane.gate_holds;
                let t = Instant::now();
                push(&ctx, timed(leg_duration(&ctx, epoch().saturating_sub(began), holds), t), &mut rows);
            }
            d.put(&format!("suites-{}", side), &rows_lines(&rows))?;
            d.put(&format!("cases-{}", side), &cases_lines(&lane.cases))?;
            d.put(&format!("whys-{}", side), &cases_lines(&lane.whys))?;
            d.put(&format!("holds-{}", side), &[lane.gate_holds.to_string()])?;
            d.put(&format!("stored-{}", side), &[lane.stored.map(|n| n.to_string()).unwrap_or_default()])?;
            keep_order(&ctx, &d)?;
            Ok(0)
        }
        "report" => step_report_all(&ctx, &d, args.iter().any(|a| a == "--stopped")),
        "verdict" => {
            let rows = all_rows(&d);
            let red = rows.iter().filter(|r| r.status == "fail").count();
            let unmeasured = rows.iter().filter(|r| r.status == "unmeasured").count();
            let v = if d.get("unmeasurable").is_some() {
                werk_test::Verdict::Unmeasured(vec!["the box never got quiet (#3753)".into()])
            } else if red > 0 {
                werk_test::Verdict::Red
            } else if rows.is_empty() {
                werk_test::Verdict::Unmeasured(vec!["ran nothing".into()])
            } else if unmeasured > 0 {
                werk_test::Verdict::Unmeasured(vec![format!("{} suite(s) unmeasured", unmeasured)])
            } else {
                werk_test::Verdict::Clean
            };
            println!("verdict: {} — {} suites, {} red, {} unmeasured", v.label(), rows.len(), red, unmeasured);
            Ok(v.exit_code())
        }
        "notify" => {
            if ctx.no_nudge {
                return Ok(0);
            }
            let rows = all_rows(&d);
            let errors = first_of(&d, "errors").unwrap_or_default();
            let sec_owner = env_or("WERK_TEST_SECURITY_OWNER", "silas");
            // #4180 — the crawler's last scheduled pass rides the TOTAL line
            let crawl_log = env_or("CRAWL_WERK_TEST_LOG", &format!("{}/Library/Logs/Chorus/crawl-nightly.log", env_or("HOME", "/tmp")));
            let crawl = crawl_line(std::fs::read_to_string(&crawl_log).ok().as_deref());
            let msgs = notify_messages(&rows, &sec_owner, &crawl);
            let last_kade = msgs.iter().rposition(|(to, _)| to == "kade");
            for (i, (to, msg)) in msgs.iter().enumerate() {
                // #4155 — the summary nudge carries the run's error counts
                if Some(i) == last_kade && !errors.is_empty() {
                    ctx.nudge(to, &format!("{} — {}", msg, errors));
                } else {
                    ctx.nudge(to, msg);
                }
            }
            deliver_readout(&ctx);
            Ok(0)
        }
        other => Err(format!("unknown step {:?}", other)),
    }
}

/// Every suite row the run's steps wrote, the queue's before perf's.
fn all_rows(d: &werk_test::run_dir::RunDir) -> Vec<SuiteRow> {
    ["queue", "perf"].iter().flat_map(|s| suite_rows_of(&d.get(&format!("suites-{}", s)).unwrap_or_default())).collect()
}

/// #4540 report — the run's record: tally, errors, the log's completion line,
/// the failure text it keeps, the PipelineRun, the Test rows it never ran, and
/// one event per suite. `--stopped`: the dag was stopped; the record says so.
fn step_report_all(ctx: &Ctx, d: &werk_test::run_dir::RunDir, stopped: bool) -> Result<i32, String> {
    let rows = all_rows(d);
    let started_at = ctx.graph.run_ts.borrow().clone();
    let began: u64 = first_of(d, "clock").and_then(|v| v.parse().ok()).unwrap_or_else(epoch);
    let duration_ms = epoch().saturating_sub(began) as u128 * 1000;
    if stopped {
        let stopped_at = now_stamp();
        ctx.append_log(&format!("RUN|stopped|{}|signal=dagu pid={}", stopped_at, std::process::id()));
        let rec = werk_test::run_record::RunRecord {
            run_ts: started_at.clone(), completed_at: stopped_at, outcome: Some("stopped".into()), tally: None, errors: None,
        };
        emit_pipeline_run(ctx, &rows, duration_ms, &started_at, None, &rec);
        return Ok(0);
    }
    if d.get("unmeasurable").is_some() {
        ctx.spine("nightly.run.summary", &[("suites".into(), "0".into()), ("failed".into(), "0".into()), ("unmeasurable".into(), "all".into()), ("zero_red".into(), "unmeasurable".into())]);
        return Ok(0);
    }
    let both = |name: &str| -> Vec<(String, String, String, String)> {
        ["queue", "perf"].iter().flat_map(|s| cases_of(&d.get(&format!("{}-{}", name, s)).unwrap_or_default())).collect()
    };
    let cases = both("cases");
    let whys = both("whys");
    let stored: Option<usize> = ["queue", "perf"].iter()
        .filter_map(|s| first_of(d, &format!("stored-{}", s)).and_then(|v| v.parse::<usize>().ok()))
        .reduce(|a, b| a + b);
    let registered = werk_test::run_dir::pairs_of(&d.get("registered").unwrap_or_default());
    // #4247 — the census from the run's own record, before the completion line
    let tally = report_no_result(ctx, &registered, &cases);
    // #4155 — errors and exceptions as counts from the run's own reason lines
    let error_counts = werk_test::why::error_counts(&whys);
    let errors = error_counts.line();
    ctx.append_log(&format!("RUN|errors|{}", errors));
    d.put("errors", &[errors])?;
    let completed_at = now_stamp();
    ctx.append_log(&format!("RUN|complete|{}|suites={}", completed_at, rows.len()));
    // #4144 AC5 — the lane's whole output stays with its run; two weeks kept
    let run_dir = werk_test::run_record::run_fail_dir(&ctx.fail_dir, &ctx.run_id);
    let _ = std::fs::create_dir_all(&run_dir);
    let _ = std::fs::copy(format!("{}/_lane-output.log", ctx.fail_dir), format!("{}/_lane-output.log", run_dir));
    let pruned = werk_test::run_record::prune_run_dirs(&ctx.fail_dir, 14);
    eprintln!("nightly: failure text kept in {} ({} older run folder(s) pruned, #4144)", run_dir, pruned);
    let rec = werk_test::run_record::RunRecord { run_ts: started_at.clone(), completed_at, outcome: None, tally, errors: Some(error_counts) };
    ctx.spine("nightly.run.summary", &run_summary_fields(&rows));
    emit_pipeline_run(ctx, &rows, duration_ms, &started_at, werk_test::run_record::run_test_counts(&cases, stored), &rec);
    mark_unseen_unmeasured(ctx);
    for r in &rows {
        let reason = if r.status == "fail" {
            let p = format!("{}/{}", ctx.fail_dir, fail_log_name(&r.kind, &r.path));
            std::fs::read_to_string(&p).ok().and_then(|t| {
                t.lines()
                    .find(|l| l.starts_with("!! ") && (l.contains("FAILED:") || l.contains("killed") || l.contains("FAIL LOUD") || l.contains("unavailable")))
                    .or_else(|| t.lines().rev().find(|l| ["error", "panic", "fail", "assert"].iter().any(|k| l.to_ascii_lowercase().contains(k))))
                    .map(|l| l.replace(['|', '"', '\n'], " ").chars().take(200).collect::<String>())
            })
        } else {
            None
        };
        let (fields, contradiction) = suite_result_fields(r, reason.as_deref());
        if contradiction {
            ctx.spine("nightly.reporter.contradiction", &[("suite".into(), r.suite_name().into()), ("kind".into(), r.kind.clone())]);
        }
        ctx.spine("test.suite.result", &fields);
    }
    Ok(0)
}
