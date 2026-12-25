// @domain: tests — placed by chorus-crawl's domain rules (#4538)
//! werk-test — the test gate as a werk verb (#3190).
//!
//! Promotes #3397's inline `werk.yml` test step into a real verb (ADR-032 §1:
//! zero-dep, std-only; git/cargo/jest/tsc/clippy/doc-coherence are subprocesses,
//! never code deps). Three things the inline step could not do:
//!   1. BLOCKING — a red floor stops the land (the inline step was advisory:
//!      "No exit 1 here on purpose").
//!   2. Bootstrap escape — a card that modifies the test gate's OWN surface
//!      (`werk.yml` or this crate) runs ADVISORY, so it can't deadlock against
//!      the CANONICAL `werk.yml` it is trying to fix (#3397 deadlock class:
//!      the old act pipeline ran `-W $CHORUS_HOME/.github/workflows/werk.yml`,
//!      so a self-modifying card never validates on its own run).
//!   3. Affected-unit detection on the card's DIFF, not the whole workspace.
//!
//! The pure decision core (`affected_units` / `is_self_modifying` / `gate_outcome`)
//! is unit-tested with no subprocess; the git-diff + runners wire on top.
//!
//! #5128 — a card's tests extend an existing domain or test-type suite instead of creating a per-card test file.
//! An AC's `check: test <file> <case>` names a case inside such a suite, which this gate records per case
//! (`test.case.*`, carrying `file` and `case` apart — never the file alone) for borg-prove to match.

pub mod run_record;
pub mod why;
pub mod run_dir;
pub mod rerun;

/// Known TS packages with their own jest config + node_modules (matches #3397's
/// hardcoded set — the only packages whose tests are runnable in the werk).
///
/// #4424 — TS packages are discovered on disk, the way Rust crates already
/// are: a directory with a package.json that has a "test" script, outside
/// node_modules/dist/target. This replaced the hand-kept TS_PACKAGES list,
/// which needed a code edit for every new package (Jeff: "why is this a code
/// change"). Sorted, repo-relative, the repo root itself excluded.
pub fn discover_ts_packages(root: &std::path::Path) -> Vec<String> {
    // #4455 — in a git tree, ask git for the package.json files instead of
    // walking the disk: the nightly's tree holds untracked runtime data
    // (platform/backups/graph-retirements, 581k files) that the walk listed on
    // every call. The walk stays for trees with no git (fixtures).
    git_ts_packages(root).unwrap_or_else(|| walk_ts_packages(root))
}

/// The disk walk: a directory with a package.json that has a "test" script,
/// up to 5 deep, outside dot/node_modules/dist/target/coverage directories.
pub fn walk_ts_packages(root: &std::path::Path) -> Vec<String> {
    fn walk(root: &std::path::Path, dir: &std::path::Path, depth: usize, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for e in entries.flatten() {
            // #4455 — the entry's own type, never a stat per file: the nightly's
            // tree holds platform/backups/graph-retirements (581k files), and a
            // stat for each made every caller of this walk take 35-47 s.
            if !e.file_type().is_ok_and(|t| t.is_dir()) { continue; }
            let path = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || ["node_modules", "dist", "target", "coverage"].contains(&name.as_str()) { continue; }
            let has_test = std::fs::read_to_string(path.join("package.json")).ok()
                .and_then(|t| t.find("\"scripts\"").map(|i| t[i..].to_string()))
                .is_some_and(|scripts| scripts.split('}').next().is_some_and(|block| block.contains("\"test\"")));
            if has_test {
                if let Ok(rel) = path.strip_prefix(root) { out.push(rel.to_string_lossy().to_string()); }
            }
            if depth > 1 { walk(root, &path, depth - 1, out); }
        }
    }
    let mut out = Vec::new();
    walk(root, root, 5, &mut out);
    out.sort();
    out
}

/// The TS packages git knows about: tracked package.json files with a "test"
/// script, at most 5 directories deep, outside dot/node_modules/dist/target/
/// coverage directories — the same rule as the disk walk. None when `root` is
/// not a git work tree.
pub fn git_ts_packages(root: &std::path::Path) -> Option<Vec<String>> {
    if !root.join(".git").exists() { return None; }
    let out = std::process::Command::new("git")
        .arg("-C").arg(root)
        .args(["ls-files", "-z", "--", "package.json", "*/package.json"])
        .output().ok()?;
    if !out.status.success() { return None; }
    let skip = |c: &str| c.starts_with('.') || ["node_modules", "dist", "target", "coverage"].contains(&c);
    let mut found: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter_map(|f| f.strip_suffix("/package.json"))
        .filter(|dir| { let parts: Vec<&str> = dir.split('/').collect(); parts.len() <= 5 && !parts.iter().any(|c| skip(c)) })
        .filter(|dir| std::fs::read_to_string(root.join(dir).join("package.json")).ok()
            .and_then(|t| t.find("\"scripts\"").map(|i| t[i..].to_string()))
            .is_some_and(|scripts| scripts.split('}').next().is_some_and(|block| block.contains("\"test\""))))
        .map(str::to_string)
        .collect();
    found.sort();
    found.dedup();
    Some(found)
}

static REPO_ROOT: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
/// The tree werk-test is testing; main sets it to the card's werk.
pub fn set_repo_root(root: &std::path::Path) {
    let _ = REPO_ROOT.set(root.to_path_buf());
}
/// The TS packages of the tree under test (the repo root found by walking up
/// to `.git` when main has not named one, e.g. in unit tests).
pub fn ts_packages() -> Vec<String> {
    // #4420 — the walk ran once per selected test (unit_for_test), so a 338-file
    // selection walked the whole tree hundreds of times: Silas's #4432 run 14
    // spun 13 min at 99.6% CPU in discover_ts_packages. The tree does not change
    // during a run, so the answer is computed once per process.
    static CACHE: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    CACHE.get_or_init(ts_packages_uncached).clone()
}

fn ts_packages_uncached() -> Vec<String> {
    repo_root().map(|r| discover_ts_packages(&r)).unwrap_or_default()
}

/// The tree under test: the root main named, else CHORUS_ROOT/CHORUS_HOME, else
/// the repo found by walking up from the cwd.
fn repo_root() -> Option<std::path::PathBuf> {
    let env_root = std::env::var("CHORUS_ROOT").or_else(|_| std::env::var("CHORUS_HOME")).ok();
    let cwd = std::env::current_dir().unwrap_or_default();
    resolve_repo_root(REPO_ROOT.get().cloned(), env_root, &cwd)
}

/// #4925 round 2 — a crate's repo-relative home by its package name (athena-gen lives in
/// designing/services, pulse-api in directing/products/pulse/api); platform/services/<name>
/// when the tree cannot be read or does not hold it. Suite rows, typed binaries and a
/// card's changed-binary pick all name the crate by this, never by a hard-coded prefix.
pub fn crate_home(krate: &str) -> String {
    repo_root().map(|r| crate_rel_dir(&r, krate)).unwrap_or_else(|| format!("platform/services/{}", krate))
}

/// #4925 — the Cargo package name of the crate `path` sits in, outside
/// platform/services, when that crate's Cargo.toml is in `root`. None when the
/// path is in no crate.
pub fn crate_name_in_tree(root: &std::path::Path, path: &str) -> Option<String> {
    let dir = crate_dir_of_path(path, &|d: &str| root.join(d).join("Cargo.toml").is_file())?;
    let manifest = std::fs::read_to_string(root.join(&dir).join("Cargo.toml")).ok()?;
    Some(cargo_package_name(&manifest).unwrap_or_else(|| dir.rsplit('/').next().unwrap_or(&dir).to_string()))
}

/// #4440 reopen — which of a crate's test binaries a card runs. A change under
/// src/ is exercised by every test that links the crate, so the whole crate
/// runs (empty = all). A card that changed only tests/<stem>.rs files runs just
/// those binaries: the crate list decides what to BUILD, not what to run.
pub fn cargo_only_bins(krate: &str, changed: &[String]) -> Vec<String> {
    let prefix = format!("{}/", crate_home(krate));
    let mine: Vec<&str> = changed.iter().filter_map(|f| f.strip_prefix(&prefix)).collect();
    let stems: Vec<String> = mine.iter()
        .filter_map(|r| r.strip_prefix("tests/").and_then(|t| t.strip_suffix(".rs")))
        .filter(|stem| !stem.contains('/'))
        .map(|s| s.to_string())
        .collect();
    if mine.is_empty() || stems.len() != mine.len() { Vec::new() } else { stems }
}

/// #4539 — the changed test binaries a card run still runs: `only` minus the
/// ones excluded (nightly only, or needs-stack with the stack down). Empty when
/// every changed binary is excluded — the caller must then run nothing, not
/// fall back to the whole crate. Pure.
pub fn only_bins_kept(only: &[String], excluded: &[String]) -> Vec<String> {
    only.iter().filter(|b| !excluded.contains(b)).cloned().collect()
}

#[cfg(test)]
mod only_bins_kept_4539 {
    use super::only_bins_kept;
    fn v(xs: &[&str]) -> Vec<String> { xs.iter().map(|x| x.to_string()).collect() }

    #[test]
    fn an_edited_nightly_binary_leaves_the_only_list() {
        assert_eq!(only_bins_kept(&v(&["perf_suite", "units"]), &v(&["perf_suite"])), v(&["units"]));
    }

    /// NEGATIVE PROOF: editing only the nightly binary leaves nothing to run —
    /// an empty list, which the caller reads as "run nothing", never "whole crate".
    #[test]
    fn negative_proof_only_a_nightly_binary_edited_runs_nothing() {
        assert!(only_bins_kept(&v(&["perf_suite"]), &v(&["perf_suite"])).is_empty());
        assert_eq!(only_bins_kept(&v(&["units"]), &[]), v(&["units"]), "control: nothing excluded");
    }
}

#[cfg(test)]
mod cargo_only_bins_4440 {
    use super::cargo_only_bins;
    fn v(xs: &[&str]) -> Vec<String> { xs.iter().map(|x| x.to_string()).collect() }

    #[test]
    fn a_card_that_changed_only_test_files_runs_only_those_binaries() {
        let ch = v(&["platform/services/werk-test/tests/a_4440.rs", "platform/services/werk-test/tests/b.rs", "docs/x.md"]);
        assert_eq!(cargo_only_bins("werk-test", &ch), v(&["a_4440", "b"]));
    }

    #[test]
    fn negative_proof_a_src_change_runs_the_whole_crate() {
        let ch = v(&["platform/services/werk-test/tests/a_4440.rs", "platform/services/werk-test/src/lib.rs"]);
        assert!(cargo_only_bins("werk-test", &ch).is_empty());
        // a helper module under tests/ is shared by every binary: whole crate
        assert!(cargo_only_bins("werk-test", &v(&["platform/services/werk-test/tests/common/mod.rs"])).is_empty());
        assert!(cargo_only_bins("werk-test", &v(&["platform/services/werk-test/Cargo.toml"])).is_empty());
    }
}

/// #4440 reopen — the nightly's npm lane planned no package while the tree
/// has TS packages: the run measured none of them. One line naming it, or None.
pub fn npm_lane_unmeasured(discovered: &[String], planned: &[String]) -> Option<String> {
    if planned.is_empty() && !discovered.is_empty() {
        Some(format!("UNMEASURED: npm lane planned 0 of {} TS packages ({}) — no TS test ran",
            discovered.len(), discovered.join(", ")))
    } else {
        None
    }
}

/// #4440 reopen — which tree's TS packages a run sees. The nightly runs under
/// launchd with no working directory (cwd `/`) and never named its root, so
/// the walk up to `.git` found nothing: since #4424 (10-05) every unattended
/// nightly planned 0 npm units and ran no TS test, the old MCP server included. Order:
/// the root a mode named, then CHORUS_ROOT/CHORUS_HOME, then the cwd walk.
pub fn resolve_repo_root(
    named: Option<std::path::PathBuf>,
    env_root: Option<String>,
    cwd: &std::path::Path,
) -> Option<std::path::PathBuf> {
    if named.is_some() {
        return named;
    }
    if let Some(r) = env_root.map(std::path::PathBuf::from).filter(|r| r.join(".git").exists()) {
        return Some(r);
    }
    let mut d = cwd.to_path_buf();
    loop {
        if d.join(".git").exists() { return Some(d); }
        if !d.pop() { return None; }
    }
}

/// The test gate's OWN surface. A card whose diff touches these is "self-
/// modifying": it cannot be hard-gated by the canonical `werk.yml` it is fixing,
/// so the gate degrades to advisory (the #3397 bootstrap-deadlock escape). A
/// trailing `/` means "this path prefix"; no slash means an exact file match.
pub const SELF_SURFACE: &[&str] = &[
    ".github/workflows/werk.yml",
    "platform/services/werk-test/",
    // #3787 — the ESLint-ratchet surface: a card fixing the ratchet itself must
    // run advisory, not deadlock on its own gate (#3197 bootstrap lesson).
    "platform/scripts/lint-ratchet.js",
    "eslint.config.js",
    ".eslint-baseline.json",
];

/// A unit whose tests must run because the card's diff touched it.
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum TestUnit {
    /// Rust crate at `platform/services/<name>/` — `cargo test --lib --bins`.
    RustCrate(String),
    /// TS package (found by `discover_ts_packages`) — its test runner in the package dir.
    TsPackage(String),
    /// Bats suite under `platform/tests/` — `bats <path>` (#3917). Before this
    /// existed a bats-only diff selected nothing and the gate exited 0.
    BatsSuite(String),
}

/// Classify the card's changed files into the test units that must run.
///
/// ⚠️ TRANSITIONAL BRIDGE (#3190 re-scope, Jeff 2026-06-21). Hardcoded git-diff path
/// matching — the PRE-graph approach. The coherent end-state gets the test list from the
/// TESTS-DOMAIN GRAPH: card's changed services → the `Test` instances that cover them
/// (`Test covers Service` / `Test inFile SourceFile`) → run those, at the tier their
/// `pyramidLayer` + `hermeticity` declare. That's stage 2 (= #3148 semantic blast-radius,
/// the query-from-model thesis), gated on #2818 populating the 489 Test instances + `covers`
/// edges. Do NOT let this hardcoded core (also `check_plan`) calcify into a
/// hand-maintained list that drifts — it is a stepping stone the graph query replaces.
///
/// Mirrors #3397's git-diff heuristic, made deterministic: Rust crates first
/// (sorted, deduped by crate name), then TS packages in sorted order. A
/// path is a Rust crate iff it sits under `platform/services/<name>/`; the runner
/// later confirms a `Cargo.toml` exists (a pure fn can't touch the fs). A TS
/// package matches iff a changed file is under `<pkg>/`.
pub fn affected_units(changed: &[String]) -> Vec<TestUnit> {
    let mut crates: Vec<String> = Vec::new();
    for f in changed {
        if let Some(rest) = f.strip_prefix("platform/services/") {
            if let Some(name) = rest.split('/').next() {
                if !name.is_empty() && !crates.iter().any(|c| c == name) {
                    crates.push(name.to_string());
                }
            }
        }
    }
    crates.sort();
    let mut units: Vec<TestUnit> = crates.into_iter().map(TestUnit::RustCrate).collect();
    for pkg in ts_packages() {
        // #3974 — a changed .bats file selects its SUITE unit, never the
        // package around it (platform/tests holds both the cucumber package
        // and dozens of bats suites; editing one suite must not rerun all).
        if changed.iter().any(|f| f.starts_with(&format!("{}/", pkg)) && !f.ends_with(".bats")) {
            units.push(TestUnit::TsPackage(pkg.clone()));
        }
    }
    units
}

/// #4442 — set on the card's own werk-test when the installed one hands over,
/// so the handed-to build never hands over again.
pub const OWN_BUILD_ENV: &str = "WERK_TEST_OWN_BUILD";

/// #4442 — a card that changes werk-test is tested by the werk-test built from
/// that card's werk, never by the installed one (which would judge the change by
/// the code it replaces). `Ok(Some(path))` = hand over to that build;
/// `Ok(None)` = this binary is the right one; `Err` = the card changes werk-test
/// and its own build is missing, which blocks rather than test with the old one.
pub fn own_build_to_run(
    werk: &str,
    changed: &[String],
    current: &std::path::Path,
    already_own: bool,
    exists: &dyn Fn(&std::path::Path) -> bool,
) -> Result<Option<std::path::PathBuf>, String> {
    if already_own || !changed.iter().any(|f| f.starts_with("platform/services/werk-test/")) {
        return Ok(None);
    }
    // #4555 — the workspace build of werk-test, in the checkout's folder for this account
    let own = std::path::PathBuf::from(built_binary(werk, &current_account(), "werk-test"));
    // a binary that runs from inside this werk was built from this werk: it is the
    // card's own build, wherever in the werk the build put it (#4555: the first run
    // of this card is built by the installed werk-build, into the old crate folder)
    if current == own || current.starts_with(werk) {
        return Ok(None);
    }
    if !exists(&own) {
        return Err(format!(
            "this card changes werk-test, and its own build is missing at {} — run werk-build first; the installed werk-test cannot judge the change",
            own.display()
        ));
    }
    Ok(Some(own))
}

/// Does the diff touch the test gate's own surface? #4442: this no longer makes
/// a red advisory — a red blocks every card. It is reported on the run line so
/// a reader knows the gate judged a change to itself.
pub fn is_self_modifying(changed: &[String]) -> bool {
    changed.iter().any(|f| {
        SELF_SURFACE.iter().any(|s| match s.strip_suffix('/') {
            Some(dir) => f.starts_with(&format!("{}/", dir)),
            None => f == s,
        })
    })
}

/// The blocking gate decision (#3190 advisory→blocking).
#[derive(Debug, PartialEq, Eq)]
pub enum GateOutcome {
    /// No affected units — nothing to test; passes.
    NoUnits,
    /// All affected units passed.
    Pass,
    /// A unit failed and the gate BLOCKS the land (exit 1).
    Block,
}

/// #3983 — what a card run proves about the card's OWN tests: how many cases
/// of registered tests covering its diff ran. Recorded with the verdict, shown
/// on the demo and carried by accept. The states are typed, never a silence:
/// - `registry-unreadable` — the tests registry did not answer, so nothing can
///   be said about coverage (the plan fell back to lanes)
/// - `no-code` — the diff touched no testable unit
/// - `zero-coverage` — it touched units and no registered test of theirs ran
/// - `covered` — N registered cases ran
pub fn card_coverage(plan_source: &str, units: usize, registered_ran: usize) -> (&'static str, usize) {
    if plan_source != "model" {
        ("registry-unreadable", registered_ran)
    } else if units == 0 {
        ("no-code", 0)
    } else if registered_ran == 0 {
        ("zero-coverage", 0)
    } else {
        ("covered", registered_ran)
    }
}

/// Decide the gate outcome. A failure blocks the land, on every card. #4442
/// removed the #3397 advisory escape for cards that change the gate: such a
/// card is tested by its own build (own_build_to_run), so there is no deadlock
/// to escape. No affected units → nothing to prove → passes.
pub fn gate_outcome(unit_count: usize, any_failed: bool) -> GateOutcome {
    if unit_count == 0 {
        GateOutcome::NoUnits
    } else if !any_failed {
        GateOutcome::Pass
    } else {
        GateOutcome::Block
    }
}

/// #4536 — the one result a run ends in. A red means the product broke; anything
/// that could not run is UNMEASURED with its reason; a run that never started is
/// REFUSED. Jeff's rule: a clean run is 0 failed, 0 skipped, 0 unmeasured.
#[derive(Debug, PartialEq, Eq, Clone)]
pub enum Verdict {
    /// Every selected case ran and passed.
    Clean,
    /// At least one case failed. Wins over UNMEASURED; the unmeasured list still prints.
    Red,
    /// Nothing failed, but something could not run. Each item names its reason.
    Unmeasured(Vec<String>),
    /// The run itself could not start (no werk, bad args). Not a test result.
    Refused(String),
}

/// Decide the verdict from what ran. Zero cases is "ran nothing", never clean.
pub fn verdict(cases_ran: usize, any_failed: bool, unmeasured: &[String]) -> Verdict {
    if any_failed {
        Verdict::Red
    } else if !unmeasured.is_empty() {
        Verdict::Unmeasured(unmeasured.to_vec())
    } else if cases_ran == 0 {
        Verdict::Unmeasured(vec!["ran nothing".into()])
    } else {
        Verdict::Clean
    }
}

impl Verdict {
    /// CLEAN 0 · RED 1 · UNMEASURED 2 · REFUSED 3.
    pub fn exit_code(&self) -> i32 {
        match self {
            Verdict::Clean => 0,
            Verdict::Red => 1,
            Verdict::Unmeasured(_) => 2,
            Verdict::Refused(_) => 3,
        }
    }

    pub fn label(&self) -> String {
        match self {
            Verdict::Clean => "CLEAN".into(),
            Verdict::Red => "RED".into(),
            Verdict::Unmeasured(r) => format!("UNMEASURED — {}", r.join("; ")),
            Verdict::Refused(why) => format!("REFUSED — {}", why),
        }
    }
}

/// #4536 — a lane that yields test cases (cargo, jest, bats) and passed with
/// zero of them proved nothing. Lanes with no cases by design (tsc, ratchets,
/// doc-coherence) are never "ran nothing".
pub fn ran_nothing(kind: CheckKind, ok: bool, cases_ran: usize) -> bool {
    ok && cases_ran == 0 && matches!(kind, CheckKind::CargoTest | CheckKind::Jest | CheckKind::Bats)
}

/// #4536 run 15 — does this unit report cases at all? A shell suite in the
/// bats lane (`test-*.sh`, `*.test.sh`) prints its own "=== Results: N passed"
/// and is judged by its exit, never by TAP lines: 8 of them passed in run 15
/// and read as "ran nothing". A .bats file and the cargo/jest lanes do. Pure.
pub fn reports_cases(kind: CheckKind, target: &str) -> bool {
    !(kind == CheckKind::Bats && target.ends_with(".sh"))
}

/// #4536 — unmeasured entries read "<unit> — <reason>"; is this entry the unit's?
pub fn unmeasured_is(entry: &str, unit: &str) -> bool {
    entry == unit || entry.starts_with(&format!("{} — ", unit))
}

/// #4536 — results that were not stored get their own line and never touch the
/// verdict: storage is not the product (#4532 run 1 went red on one HTTP 000).
pub fn storage_line(expected: usize, stored: usize) -> Option<String> {
    let lost = results_lost(expected, stored);
    (lost > 0).then(|| format!("results not stored: {} of {}", lost, expected))
}

/// A single check the verb runs. Per-unit checks carry their unit; workspace-level
/// ratchets (`ClippyRatchet`, `DocCoherence`) run once with `unit == None`.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum CheckKind {
    /// `cargo test --lib --bins` — per Rust crate.
    CargoTest,
    /// `npx tsc --noEmit` — per TS package.
    Tsc,
    /// `jest --ci` — per TS package.
    Jest,
    /// `clippy-ratchet.sh` — per-lint counts only decrease; workspace-wide, once.
    ClippyRatchet,
    /// `lint-ratchet.js` — per-rule ESLint counts only decrease (#3787); workspace-wide, once.
    LintRatchet,
    /// `doc-coherence-ratchet.test.sh` — doc-inventory floor; workspace-wide, once.
    DocCoherence,
    /// `bats <suite>` — per changed bats suite (#3917).
    Bats,
    /// #3920 — `npx playwright test <registered ui files>` — workspace-level, once.
    UiFlows,
}

impl CheckKind {
    pub fn label(self) -> &'static str {
        match self {
            CheckKind::CargoTest => "cargo-test",
            CheckKind::Tsc => "tsc",
            CheckKind::Jest => "jest",
            CheckKind::ClippyRatchet => "clippy-ratchet",
            CheckKind::LintRatchet => "lint-ratchet",
            CheckKind::DocCoherence => "doc-coherence",
            CheckKind::Bats => "bats",
            CheckKind::UiFlows => "ui-flows",
        }
    }
}

/// One planned check: its kind + the unit it runs against (None = workspace-level).
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct PlannedCheck {
    pub unit: Option<TestUnit>,
    pub kind: CheckKind,
}

/// Build the full check plan from the affected units (#3190 — #3397's cargo+jest
/// PLUS the three it didn't wire: tsc, clippy-ratchet, doc-coherence). Per unit: a
/// Rust crate → `cargo-test`; a TS package → `tsc` + `jest`. Workspace-level, once:
/// `clippy-ratchet` iff any Rust crate changed; `doc-coherence` iff anything is
/// affected (the repo-wide doc floor). Deterministic order: per-unit checks in
/// `units` order, then clippy, then doc-coherence.
///
/// ⚠️ TRANSITIONAL BRIDGE (see `affected_units`): the per-unit check mapping is
/// hardcoded here. Stage 2 derives which gate runs at which tier from the model
/// (`pyramidLayer` + `hermeticity`) rather than this fixed table — Silas's #3540
/// selection is the first wedge. Deterministic by design either way (same units →
/// same plan), per #3190's governing bar.
pub fn check_plan(units: &[TestUnit]) -> Vec<PlannedCheck> {
    let mut plan = Vec::new();
    let mut any_rust = false;
    for u in units {
        match u {
            TestUnit::RustCrate(_) => {
                any_rust = true;
                plan.push(PlannedCheck { unit: Some(u.clone()), kind: CheckKind::CargoTest });
            }
            TestUnit::TsPackage(_) => {
                plan.push(PlannedCheck { unit: Some(u.clone()), kind: CheckKind::Tsc });
                plan.push(PlannedCheck { unit: Some(u.clone()), kind: CheckKind::Jest });
            }
            TestUnit::BatsSuite(_) => {
                plan.push(PlannedCheck { unit: Some(u.clone()), kind: CheckKind::Bats });
            }
        }
    }
    if any_rust {
        plan.push(PlannedCheck { unit: None, kind: CheckKind::ClippyRatchet });
    }
    // #3787 — the ESLint mirror of clippy-ratchet: any TS change runs the
    // workspace lint ratchet once, so drift refuses at land instead of
    // surfacing as an anonymous 03:55 nightly red.
    if units.iter().any(|u| matches!(u, TestUnit::TsPackage(_))) {
        plan.push(PlannedCheck { unit: None, kind: CheckKind::LintRatchet });
    }
    if !units.is_empty() {
        plan.push(PlannedCheck { unit: None, kind: CheckKind::DocCoherence });
    }
    plan
}

/// A test case quarantined out of the BLOCKING gate: flaky, with a tracked reason
/// and an expiry (#2530, absorbed into #2819). Quarantine is the governed middle
/// path between "a flaky test blocks everyone" and "someone silently comments it
/// out and it rots": the gate SKIPS it (a quarantined case can't block a land), the
/// nightly still RUNS it to collect flakiness signal and reports it separately, and
/// an expiry query (`until` < today) auto-files a card so it can't be forgotten.
///
/// This is a value in the `validityClass` family on `chorus:Test` (the field is
/// already on TestShape, empty today), written via the DAL authored lane with audit
/// stamps. `case` matches the test's `testName` — the handle cargo/jest recognize.
#[derive(Debug, PartialEq, Eq, Clone, Default)]
pub struct Quarantined {
    pub case: String,
    pub reason: String,
    pub until: String,
    /// #4539 — the row's filePath, so one name in two files is not held twice.
    /// Empty on a row that names no file: that hold matches by name alone.
    pub file: String,
}

/// #4022 — same args with an explicit `--test-threads N`. nextest's default is
/// one thread per core, and the nightly runs several crates at once, so the
/// default multiplied: 3 crates × 8 threads on an 8-core box before a single
/// jest or bats process started. The runner now hands each crate its share.
pub fn nextest_run_args_threads(quarantined: &[&str], exclude_bins: &[&str], threads: Option<usize>) -> Vec<String> {
    let mut v: Vec<String> = ["nextest", "run", "--no-tests=fail"]
        .iter().map(|s| s.to_string()).collect();
    if let Some(t) = threads {
        v.push("--test-threads".to_string());
        v.push(t.max(1).to_string());
    }
    let mut terms: Vec<String> = quarantined.iter()
        .map(|c| format!("not test(={})", c)).collect();
    // #3919 — stack-down: needs-stack integration binaries excluded, typed skip
    terms.extend(exclude_bins.iter().map(|b| format!("not binary(={})", b)));
    if !terms.is_empty() {
        v.push("-E".to_string());
        v.push(terms.join(" and "));
    }
    v
}

/// Parse the pinned nextest version out of `.config/nextest.toml` — the ONE
/// home of the pin (Wren's call, 2026-08-20). None = file missing or no
/// `nextest-version` line, which the caller must treat as a refusal, not a
/// free pass: an unpinned lane cannot prove it runs what the team pinned.
pub fn parse_nextest_pin(toml: &str) -> Option<(u32, u32, u32)> {
    let line = toml.lines().map(str::trim)
        .find(|l| l.starts_with("nextest-version"))?;
    let ver = line.split('"').nth(1)?;
    let mut it = ver.split('.').map(|p| p.parse::<u32>().ok());
    Some((it.next()??, it.next()??, it.next()??))
}

/// Classify a `cargo nextest --version` probe against the pin. Absence and
/// staleness are both LOUD refusals — there is no fallback lane to plain
/// `cargo test` (Silas's ruling on the card: never a vacuous whole-crate green).
pub fn classify_nextest_probe(ok: bool, out: &str, pin: (u32, u32, u32)) -> Result<(), String> {
    let pin_s = format!("{}.{}.{}", pin.0, pin.1, pin.2);
    if !ok {
        if out.contains("no such command") {
            return Err(format!(
                "nextest-missing: cargo has no `nextest` subcommand — install with \
                 `cargo install cargo-nextest --locked --version {}`; the cargo lane \
                 refuses rather than fall back to whole-crate `cargo test`", pin_s));
        }
        return Err(format!("nextest-probe-failed: {}",
            out.lines().next().unwrap_or("(no output)")));
    }
    let ver = out.split_whitespace().nth(1).unwrap_or("");
    let mut it = ver.split('.').filter_map(|p| p.parse::<u32>().ok());
    let got = (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0));
    if got < pin {
        return Err(format!("nextest-older-than-pin: installed {} < pinned {}", ver, pin_s));
    }
    Ok(())
}

/// #4063 — the same lines, keeping the FULL nextest path
/// (`hooks::log_first_gate::tests::allows_non_code_files`) instead of the bare
/// fn name. The module path is what tells two same-named fns apart: seven hook
/// modules each carry `allows_non_code_files`, and the bare-name join refused
/// all of them as ambiguous every night (22 never-stored cargo cases, all
/// passing).
pub fn parse_nextest_case_paths(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| {
            let t = l.trim();
            let verdict = if t.starts_with("PASS ") { "pass" }
                else if t.starts_with("FAIL ") { "fail" }
                else if t.starts_with("SKIP ") { "skip" }
                else { return None };
            let after = t.split(']').nth(1)?.trim();
            let path = after.split_whitespace().last()?;
            Some((path.to_string(), verdict.to_string()))
        })
        .collect()
}

/// #4453 — a cargo unit's progress while it runs, read from nextest's live
/// lines: the planned case count ("Starting N tests across M binaries") and
/// each case's PASS/FAIL as it finishes. Jeff, 2026-10-10 20:20 (#4235 run 4):
/// chorus-hooks ran 15 minutes with no count visible. A case nextest prints
/// twice (live, then in the failure summary) counts once.
#[derive(Debug, Default)]
pub struct CargoProgress {
    pub total: Option<u64>,
    pub passed: u64,
    pub failed: u64,
    seen: std::collections::HashSet<String>,
}

impl CargoProgress {
    pub fn feed(&mut self, line: &str) {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Starting ") {
            if let Some(n) = rest.split_whitespace().next().and_then(|x| x.parse().ok()) {
                self.total = Some(n);
            }
            return;
        }
        let pass = t.starts_with("PASS ");
        if !pass && !t.starts_with("FAIL ") {
            return;
        }
        let Some(path) = t.split(']').nth(1).and_then(|a| a.split_whitespace().last()) else { return };
        if self.seen.insert(path.to_string()) {
            if pass { self.passed += 1 } else { self.failed += 1 }
        }
    }

    /// `12 passed · 1 failed of 476` (or `… so far` before nextest says how many).
    pub fn line(&self) -> String {
        let of = self.total.map(|n| format!(" of {}", n)).unwrap_or_else(|| " so far".to_string());
        format!("{} passed · {} failed{}", self.passed, self.failed, of)
    }
}

/// #4454 reopen — the same lines as `parse_nextest_case_paths`, in the same
/// order, also keeping the nextest binary id (`chorus-hooks`,
/// `chorus-hooks::bin/chorus-hooks`, `chorus-hooks::pulse_roles_4077`). A crate
/// that builds one source file into two targets runs its tests twice; the
/// binary id is what tells the two runs apart.
pub fn parse_nextest_case_runs(out: &str) -> Vec<(String, String, String)> {
    out.lines()
        .filter_map(|l| {
            let t = l.trim();
            let verdict = if t.starts_with("PASS ") { "pass" }
                else if t.starts_with("FAIL ") { "fail" }
                else if t.starts_with("SKIP ") { "skip" }
                else { return None };
            let after = t.split(']').nth(1)?.trim();
            let mut words = after.split_whitespace().rev();
            let path = words.next()?;
            let target = words.next().unwrap_or("");
            Some((path.to_string(), target.to_string(), verdict.to_string()))
        })
        .collect()
}

/// The bare fn name of a nextest case path.
pub fn nextest_bare_name(path: &str) -> &str {
    path.rsplit("::").next().unwrap_or(path)
}

/// Parse the `curl … | jq -r '… | @tsv'` output (one `testName\treason\tuntil`
/// row per quarantined case) into `Quarantined`. Pure, so the read-wiring is
/// testable rather than a thin shell. A row with a blank case (no `testName`)
/// can't be `--skip`'d by name, so it's dropped — better to run a mis-recorded
/// hold than to skip the wrong thing.
pub fn parse_quarantine_rows(tsv: &str) -> Vec<Quarantined> {
    tsv.lines()
        .filter_map(|line| {
            let mut f = line.split('\t');
            let case = f.next().unwrap_or("").trim();
            if case.is_empty() {
                return None;
            }
            Some(Quarantined {
                case: case.to_string(),
                reason: f.next().unwrap_or("").to_string(),
                until: f.next().unwrap_or("").trim().to_string(),
                file: f.next().unwrap_or("").trim().to_string(),
            })
        })
        .collect()
}

/// #4045 — the ui-flows leg honoured no quarantine at all: `quarantined_cases()`
/// fed `run_cargo` only, so a playwright spec ruled a known red (the Clearing
/// scroll-follow, the Team Pulse "0 cards" count defect) blocked every card whose
/// diff touched a page, with no governed way out. Playwright's `--grep-invert`
/// matches the full title path (project › file › suite › title), and the tests
/// domain registers ui specs at FILE granularity with `testName` = the file's
/// basename, so a quarantined row excludes its whole file. Regex-escaped, alternated.
/// None when nothing is quarantined — no flag, nothing hidden.
pub fn playwright_grep_invert(quarantined: &[Quarantined]) -> Option<String> {
    let mut terms: Vec<String> = quarantined
        .iter()
        .map(|q| q.case.trim())
        .filter(|c| !c.is_empty())
        .map(|c| c.chars().map(|ch| {
            if "\\.^$|?*+()[]{}/".contains(ch) { format!("\\{}", ch) } else { ch.to_string() }
        }).collect::<String>())
        .collect();
    if terms.is_empty() {
        return None;
    }
    terms.sort();
    terms.dedup();
    Some(terms.join("|"))
}

/// #4539 — the same line, split on `today`: the holds that apply, then the
/// ones that expired or carry no expiry, which RUN. The split is `active_holds`'s.
pub fn quarantine_report_on(q: &[Quarantined], today: &str) -> String {
    if q.is_empty() {
        return "quarantined: none".to_string();
    }
    let active = active_holds(q, today);
    let held: Vec<&Quarantined> = q.iter().filter(|x| active.contains(x)).collect();
    let runs: Vec<&Quarantined> = q.iter().filter(|x| !held.contains(x)).collect();
    let fmt = |x: &&Quarantined| {
        let until = if x.until.is_empty() { "no expiry".to_string() } else { format!("until {}", x.until) };
        format!("{} ({}, {})", x.case, x.reason, until)
    };
    let mut line = if held.is_empty() {
        "quarantined: none".to_string()
    } else {
        format!("quarantined ({} held): {}", held.len(),
            held.iter().map(fmt).collect::<Vec<_>>().join("; "))
    };
    if !runs.is_empty() {
        line.push_str(&format!(" | quarantine expired, runs ({}): {}", runs.len(),
            runs.iter().map(fmt).collect::<Vec<_>>().join("; ")));
    }
    line
}

/// #4539 — the holds a run honours: `until` is today or later. An expired hold
/// RUNS, and so does a hold with no `until` (SHACL refuses one, so it is bad
/// data, never a silent skip). Both kinds are named by `quarantine_report`.
pub fn active_holds(q: &[Quarantined], today: &str) -> Vec<Quarantined> {
    if today.is_empty() {
        return Vec::new(); // no clock: nothing can be shown to be in date, so all run
    }
    q.iter()
        .filter(|x| !x.until.is_empty() && x.until.as_str() >= today)
        .cloned()
        .collect()
}

/// #4539 — the holds that live in one unit: a crate dir, a jest package dir or
/// one suite file (repo-relative). A hold that names no file is in no unit; the
/// report line names it, and cargo still skips it by name.
pub fn holds_in<'a>(holds: &'a [Quarantined], unit_path: &str) -> Vec<&'a Quarantined> {
    let dir = format!("{}/", unit_path.trim_end_matches('/'));
    holds.iter()
        .filter(|h| !h.file.is_empty() && (h.file == unit_path || h.file.starts_with(&dir)))
        .collect()
}

/// #4539 — of a crate's holds, the ones in a test binary this run would have
/// run: not in a binary it left out (`excluded`: nightly only, stack down),
/// and, when it ran only some binaries (`only`), in one of those. A hold in a
/// binary the run never selected did not stop anything, so it is not named.
/// A hold in the crate's src (no tests/ binary) stays. Pure.
pub fn holds_in_ran_bins<'a>(holds: &[&'a Quarantined], crate_dir: &str, only: &[String], excluded: &[String]) -> Vec<&'a Quarantined> {
    let prefix = format!("{}/tests/", crate_dir.trim_end_matches('/'));
    holds.iter().copied().filter(|h| {
        match h.file.strip_prefix(&prefix).and_then(|r| r.strip_suffix(".rs")).filter(|s| !s.contains('/')) {
            Some(stem) => !excluded.iter().any(|e| e == stem) && (only.is_empty() || only.iter().any(|o| o == stem)),
            None => true,
        }
    }).collect()
}

/// #4539 — the holds whose case the werk still has: its file still names the
/// case. A hold on a case the card moved or deleted stopped nothing in this
/// run (#4539 run 1: pulse_runs_under_budget moved to perf_suite.rs, its row
/// still said pulse_service.rs). A file the run cannot read keeps the hold. Pure.
pub fn holds_still_present<'a>(holds: &[&'a Quarantined], text_of: &dyn Fn(&str) -> Option<String>) -> Vec<&'a Quarantined> {
    holds.iter().copied().filter(|h| text_of(&h.file).is_none_or(|t| t.contains(h.case.as_str()))).collect()
}

#[cfg(test)]
mod holds_in_ran_bins_4539 {
    use super::*;
    fn h(file: &str) -> Quarantined {
        Quarantined { case: "c".into(), reason: "r".into(), until: "2099-01-01".into(), file: file.into() }
    }

    /// #4539 run 1: the card ran only pulse_service; the hold was on a case
    /// that moved out of it. Not named.
    #[test]
    fn a_hold_in_a_binary_the_run_did_not_select_is_not_named() {
        let a = h("platform/services/chorus-hooks/tests/pulse_service.rs");
        let b = h("platform/services/chorus-hooks/tests/perf_suite.rs");
        let held = vec![&a, &b];
        let got = holds_in_ran_bins(&held, "platform/services/chorus-hooks", &["units".into()], &[]);
        assert!(got.is_empty());
        let got = holds_in_ran_bins(&held, "platform/services/chorus-hooks", &[], &["perf_suite".into()]);
        assert_eq!(got.len(), 1, "a whole-crate run names the pulse_service hold, not the nightly binary's");
    }

    #[test]
    fn a_hold_on_a_case_the_card_moved_away_is_not_named() {
        let a = h("platform/services/chorus-hooks/tests/pulse_service.rs");
        let mut moved = a.clone();
        moved.case = "pulse_runs_under_budget".into();
        let held = vec![&moved];
        let gone = |_: &str| Some("fn pulse_nudges_per_role() {}".to_string());
        assert!(holds_still_present(&held, &gone).is_empty());
        // NEGATIVE PROOF: the case is still in its file, or the file is unreadable — named
        let there = |_: &str| Some("fn pulse_runs_under_budget() {}".to_string());
        assert_eq!(holds_still_present(&held, &there).len(), 1);
        let unread = |_: &str| -> Option<String> { None };
        assert_eq!(holds_still_present(&held, &unread).len(), 1);
    }

    /// NEGATIVE PROOF: a hold in a binary the run did run is still named.
    #[test]
    fn negative_proof_a_hold_in_a_ran_binary_is_named() {
        let a = h("platform/services/chorus-hooks/tests/pulse_service.rs");
        let s = h("platform/services/chorus-hooks/src/lib.rs");
        let held = vec![&a, &s];
        assert_eq!(holds_in_ran_bins(&held, "platform/services/chorus-hooks", &["pulse_service".into()], &[]).len(), 2);
        assert_eq!(holds_in_ran_bins(&held, "platform/services/chorus-hooks", &[], &[]).len(), 2);
    }
}

/// #4539 — the line each held case gets: UNMEASURED, never green or red.
pub fn hold_lines(unit: &str, holds: &[&Quarantined]) -> Vec<String> {
    holds.iter()
        .map(|h| format!("{} — quarantined until {}: {} ({})", unit, h.until, h.case, h.reason))
        .collect()
}

fn regex_escape(c: &str) -> String {
    c.chars().map(|ch| {
        if "\\.^$|?*+()[]{}/".contains(ch) { format!("\\{}", ch) } else { ch.to_string() }
    }).collect()
}

/// #4539 — jest's `--testNamePattern` that runs every case except the held
/// ones. jest matches a case's full name ("describe … title"), so a held name
/// matches as the END of the full name. None = nothing held, no flag.
pub fn jest_hold_pattern(holds: &[&Quarantined]) -> Option<String> {
    let mut terms: Vec<String> = holds.iter().map(|h| h.case.trim()).filter(|c| !c.is_empty())
        .map(regex_escape).collect();
    if terms.is_empty() {
        return None;
    }
    terms.sort();
    terms.dedup();
    Some(format!("^(?!.*(?:{})$)", terms.join("|")))
}

/// #4539 — the `@test` names in a bats file, in order.
pub fn bats_case_names(content: &str) -> Vec<String> {
    content.lines().filter_map(|l| {
        let rest = l.trim_start().strip_prefix("@test")?.trim_start();
        let q = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let body = &rest[1..];
        body.find(q).map(|end| body[..end].to_string())
    }).collect()
}

/// #4539 — what a bats suite runs once its holds are out.
#[derive(Debug, PartialEq, Eq)]
pub enum BatsKeep {
    /// nothing held here: no flag
    All,
    /// `--filter` with this pattern: only the unheld cases run
    Only(String),
    /// every case is held: the suite does not run
    Nothing,
}

/// #4539 — bats has no exclude, so the filter names the cases that DO run,
/// each anchored and escaped (bats matches it as an extended regex).
pub fn bats_keep(names: &[String], holds: &[&Quarantined]) -> BatsKeep {
    let held = |n: &String| holds.iter().any(|h| h.case == *n);
    if !names.iter().any(held) {
        return BatsKeep::All;
    }
    let keep: Vec<String> = names.iter().filter(|n| !held(n)).map(|n| regex_escape(n)).collect();
    if keep.is_empty() {
        BatsKeep::Nothing
    } else {
        BatsKeep::Only(format!("^({})$", keep.join("|")))
    }
}

/// Pure arg-builder for a chorus-log spine emit (mirrors werk-build #3166). The
/// verb emits a typed `test.failed` per failed check on the inherited trace
/// (#3162), so a red gate is queryable, not just a pipeline exit code.
pub fn spine_args(event: &str, role: &str, card: &str, trace: &str, extras: &[(&str, &str)]) -> Vec<String> {
    let mut v = vec![
        event.to_string(),
        role.to_string(),
        format!("card={}", card),
        format!("trace={}", trace),
    ];
    // #4255 — a failure logs at `level: error`. This is derived from the event
    // name at the ONE place every werk-test emit passes through, so a *.failed
    // event added later cannot be born at info by omission. An explicit
    // `level=` in extras still wins.
    if level_for_event(event) == "error" && !extras.iter().any(|(k, _)| *k == "level") {
        v.push("level=error".to_string());
    }
    for (k, val) in extras {
        v.push(format!("{}={}", k, val));
    }
    v
}

/// #4255 gate — every `emit_spine("<something>.failed", ...)` in the runner's
/// own source must carry a `message`. `level` is derived from the event name so
/// it cannot be forgotten; `message` cannot be derived, so it is checked here.
/// Returns the event name of each emit that is missing one — empty means clean.
///
/// Scans from each `emit_spine(` to the call's closing `);`, so a multi-line
/// call reads as one unit.
pub fn failed_emits_missing_message(src: &str) -> Vec<String> {
    let mut missing = Vec::new();
    let mut rest = src;
    while let Some(i) = rest.find("emit_spine(") {
        let after = &rest[i + "emit_spine(".len()..];
        let end = after.find(");").map(|e| e + 2).unwrap_or(after.len());
        let call = &after[..end];
        // the event name is the first string literal in the call
        let event = call
            .split_once('"')
            .and_then(|(_, r)| r.split_once('"').map(|(e, _)| e.to_string()));
        if let Some(ev) = event {
            if ev.ends_with(".failed") && !call.contains("(\"message\"") {
                missing.push(ev);
            }
        }
        rest = &after[end..];
    }
    missing
}

/// #4255 — the sentence that rides a failed unit's spine event. The contract
/// requires `message`; before this the event named a check and a unit and left
/// a reader to guess what the words meant.
pub fn unit_failure_message(check: &str, unit: &str) -> String {
    format!("{} unit {} failed its checks", check, unit)
}

/// #4265 — a suite that exits 2 AND says UNMEASURED in its own output is
/// declaring "nothing was measured here", the same family as the rc=3
/// self-refusal (#4016). Two suites already do this: the generated-API quartet
/// refuses to write to production, and declared-home refuses a prod target.
/// Scoring them as failures put reds on the board for runs that never happened
/// — Jeff, 2026-09-02: a box-dependent test reports UNMEASURED, never red.
///
/// The exit code alone is NOT enough — a suite can exit 2 for its own reasons.
/// Both halves are required; the negative proof beside this tests exactly that.
pub fn self_declared_unmeasured(code: Option<i32>, text: &str) -> bool {
    code == Some(2) && text.contains("UNMEASURED")
}

/// #4255 — the severity a spine event carries, from its name. The Structured
/// Logging Contract (roles/silas/system-architecture.md) requires `level` to be
/// one of info|warn|error, but `error` was not in chorus-log's allowed set, so
/// every failure the runner emitted was written as info: 24h of the spine held
/// 2,536 failure-shaped events — 1,552 info, 976 warn, zero error. Deriving it
/// here means the name and the severity cannot drift apart.
pub fn level_for_event(event: &str) -> &'static str {
    if event.ends_with(".failed") {
        "error"
    } else {
        "info"
    }
}

/// #3621 — the canonical wide `test.completed` field set, emitted on EVERY run.
/// Green earns evidence too: werk-test used to emit only `test.failed`, so a
/// passing blocking gate left zero spine trace — "all tests passed" and "the
/// step never ran" were indistinguishable (the #3609 trace-visibility gap).
/// Pure builder → unit-testable; the impure emit stays in main.
pub fn completed_extras(
    outcome: &GateOutcome,
    units: usize,
    checks_run: usize,
    checks_failed: usize,
    duration_ms: u128,
    self_modifying: bool,
) -> Vec<(String, String)> {
    let mut v = vec![
        ("verdict".to_string(), outcome.label().to_string()),
        ("units".to_string(), units.to_string()),
        ("checks_run".to_string(), checks_run.to_string()),
        ("checks_failed".to_string(), checks_failed.to_string()),
        ("duration_ms".to_string(), duration_ms.to_string()),
    ];
    if checks_failed > 0 {
        v.push(("failureClass".to_string(), "change".to_string()));
    }
    if self_modifying {
        v.push(("self_modifying".to_string(), "true".to_string()));
    }
    v
}

impl GateOutcome {
    /// Human label for the verb's summary line + the gh status description.
    pub fn label(&self) -> &'static str {
        match self {
            // #3917 AC4 — "no-affected-units" read as green for months. It is
            // not a pass; it is the absence of a measurement, and the label now
            // says so out loud.
            GateOutcome::NoUnits => "SELECTED 0 UNITS — nothing was measured",
            GateOutcome::Pass => "pass",
            GateOutcome::Block => "BLOCK",
        }
    }
}

// ── #3634 — model-driven plan from the tests domain ────────────────────────

/// One row of the tests-domain read: which file a test lives in, which domain
/// it covers. Fetched via curl|jq at the boundary (the quarantine pattern,
/// ADR-032 §6) and handed here as TSV `filePath\tcovers`.
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct TestRow {
    pub file_path: String,
    pub covers: String,
    /// #3661 — the model's pyramidLayer (unit/integration/bdd/e2e). Empty on a
    /// 2-col legacy row; scoping by --type needs the 3-col fetch.
    pub pyramid_layer: String,
    /// #3919 — the model's hermeticity ("hermetic" / "needs-stack"). Empty on
    /// legacy rows; only the literal "needs-stack" gates on the live stack.
    pub hermeticity: String,
    /// #3920 — the model's testConcern ("ui"/"security"/…). Empty on legacy rows;
    /// "ui" routes the file into the browser lane.
    pub test_concern: String,
    /// #4539 — the model's testNeeds ("machine" / "nightly"), or empty. A card
    /// run never selects a row that has one; the nightly selects every row.
    pub needs: String,
}

/// #3661 AC2 — filter the declared set by domain (`covers`) and/or type
/// (`pyramidLayer`). `None` on either axis means no filter on that axis.
pub fn scope_rows(rows: &[TestRow], domain: Option<&str>, ttype: Option<&str>) -> Vec<TestRow> {
    rows.iter()
        .filter(|r| domain.is_none_or(|d| r.covers == d))
        .filter(|r| ttype.is_none_or(|t| r.pyramid_layer == t))
        .cloned()
        .collect()
}

/// #3661 AC1 — the units a set of DECLARED tests live in: a scoped plan derives
/// from the model rows, not from filesystem globs. Deterministic order (crates
/// sorted, then packages), deduped; rows outside any known unit are ignored
/// (this runner can't run them — the gap surface names such files instead).
pub fn plan_units_from_rows(rows: &[TestRow]) -> Vec<TestUnit> {
    let mut units: Vec<TestUnit> = rows.iter().filter_map(|r| unit_of_path(&r.file_path)).collect();
    units.sort_by_key(|u| match u {
        TestUnit::RustCrate(n) => (0, n.clone()),
        TestUnit::TsPackage(p) => (1, p.clone()),
        TestUnit::BatsSuite(s) => (2, s.clone()),
    });
    units.dedup();
    units
}

/// #3661 AC2 guard — a scoped run (--domain/--type) can only be honored by the
/// model: the scope is a model predicate, and the legacy lanes can't evaluate
/// it. Scoped + non-model plan ⇒ refuse loudly; unscoped keeps the degrade path.
pub fn scoped_requires_model(scoped: bool, plan_source: &str) -> bool {
    scoped && plan_source != "model"
}

/// #3661 AC3 — the on-disk-but-undeclared diff: test files present in the werk
/// that the tests domain does not declare. Sorted + deduped so the report (and
/// its spine event) is deterministic. Tagging SURFACES gaps, never spawns
/// structure — these are named, not auto-registered and not silently run.
pub fn undeclared_gaps(on_disk: &[String], declared: &[TestRow]) -> Vec<String> {
    let mut gaps: Vec<String> = on_disk
        .iter()
        .filter(|f| !declared.iter().any(|r| &r.file_path == *f))
        .cloned()
        .collect();
    gaps.sort();
    gaps.dedup();
    gaps
}

/// #3661 AC3 — visible either way, mirroring `quarantine_report`'s explicit-none.
pub fn gap_report(gaps: &[String]) -> String {
    if gaps.is_empty() {
        return "undeclared: none".to_string();
    }
    format!("undeclared ({} on disk, absent from the tests domain): {}", gaps.len(), gaps.join("; "))
}

/// The unit a test file lives in — same classification rules as `affected_units`.
pub fn unit_of_path(path: &str) -> Option<TestUnit> {
    if let Some(rest) = path.strip_prefix("platform/services/") {
        if let Some(name) = rest.split('/').next() {
            if !name.is_empty() {
                return Some(TestUnit::RustCrate(name.to_string()));
            }
        }
    }
    // #4925 — a crate in any other home (designing/services/athena-gen,
    // directing/products/pulse/api, shaping/domains/principles/api). The card
    // path finds them since #4491 (main.rs crate_of); the nightly plan did not,
    // so 200 registered tests in those three crates never ran: "no result" every night.
    if let Some(name) = repo_root().and_then(|r| crate_name_in_tree(&r, path)) {
        return Some(TestUnit::RustCrate(name));
    }
    // #3974 — script suites resolve BEFORE the package loop: platform/tests
    // holds both bats suites (script units) and the cucumber package; a .bats
    // path must never collapse into the package unit.
    if path.ends_with(".bats") {
        return Some(TestUnit::BatsSuite(path.to_string()));
    }
    // Shell suites ride the BatsSuite variant: both are "a script path run as a
    // suite"; the executor picks bats vs bash by extension.
    // #4106 — this used to be `platform/scripts/test-*.sh` with no subdirectory,
    // which left 56 suites in platform/tests/, 10 in proving/scripts/ and the
    // whole `*.test.sh` naming convention with NO LANE. They were registered,
    // never planned, and read as "never ran" every night — accurately, because
    // nothing ran them. Resolved before the package loop so a shell suite under
    // a TS package root never collapses into the package unit.
    if is_shell_suite(path) {
        return Some(TestUnit::BatsSuite(path.to_string()));
    }
    // #4292 — two more file suites, resolved before the package loop so
    // platform/tests (the cucumber package) never swallows them: a .feature
    // in the bdd lane's directory runs alone under cucumber, and a unittest
    // file runs under `python3 -m unittest`. Both report per case.
    if is_feature_suite(path) || is_unittest_suite(path) {
        return Some(TestUnit::BatsSuite(path.to_string()));
    }
    // Longest match first, so a nested package wins over its parent.
    let mut pkgs = ts_packages();
    pkgs.sort_by_key(|p| std::cmp::Reverse(p.len()));
    for pkg in pkgs {
        if path.starts_with(&format!("{}/", pkg)) {
            return Some(TestUnit::TsPackage(pkg));
        }
    }
    None
}

/// #4106 — which runner executes this suite. The extension was the only
/// signal, and three suites in platform/tests are named `*.test.sh` while
/// their shebang says `#!/usr/bin/env bats`. Handed to bash they die on the
/// first `@test "..." {` with "syntax error near unexpected token `}`" — they
/// could never have passed, in any lane, ever. The shebang is what the file
/// says it is; the extension is only a fallback.
pub fn runner_for(first_line: &str, path: &str) -> &'static str {
    if first_line.starts_with("#!") && first_line.contains("bats") {
        return "bats";
    }
    if path.ends_with(".sh") { "bash" } else { "bats" }
}

/// `runner_for` against a suite on disk; an unreadable file falls back to the
/// extension rule, never to a panic.
pub fn suite_runner(path: &str) -> &'static str {
    let first = std::fs::read_to_string(path)
        .ok()
        .and_then(|c| c.lines().next().map(|l| l.to_string()))
        .unwrap_or_default();
    runner_for(&first, path)
}

/// #4392 — what a suite runs that the werk must build first. On 2026-09-27 all
/// four #4335 pipeline runs were red because suites ran code the werk never
/// built from its own tree: no release binaries (7 red), a Clearing dist older
/// than main (1 red). A suite names what it runs by path, so the path says what
/// to build.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum BuildTarget {
    /// `platform/services/<crate>` — `cargo build --release` in the werk
    Crate(String),
    /// #4555 — a binary of the workspace: `cargo build --release --bin <name>` at the
    /// werk's root (the workspace knows which crate builds it)
    Bin(String),
    /// a package dir with a `build` script — `npm run build` in the werk
    Package(String),
}

/// #4555 — how to build a binary a suite runs. `workspace_bins` are the bins the
/// repo-root workspace builds; `outside_crate` is `platform/services/<name>` when that
/// crate has a Cargo.toml but sits outside the workspace (chorus-inject: own lock, lto).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BinBuild {
    /// `cargo build --release --bin <name>` at the werk's root
    Workspace,
    /// `cargo build --release` in that crate's dir, into the same account folder
    OwnCrate(String),
    /// no crate here builds it (a test's stub name, e.g. `fake-bin`): nothing to build;
    /// a suite that truly needs it fails on its own, measured
    Nothing,
}

pub fn bin_build_plan(name: &str, workspace_bins: &[String], outside_crate: Option<String>) -> BinBuild {
    if workspace_bins.iter().any(|b| b == name) {
        BinBuild::Workspace
    } else if let Some(dir) = outside_crate {
        BinBuild::OwnCrate(dir)
    } else {
        BinBuild::Nothing
    }
}

/// #5060 AC2 — the bundle unit a suite's build target is, if the commit's bundle
/// holds it. A target the bundle holds is never rebuilt by the test step: the suite
/// runs the bundled build. Rust by binary file (`rust/<bin>`) or crate name; a TS
/// package by its package.json name (`pkg_name_of(dir)`), which is what the bundle
/// names it by: platform/api is chorus-api, platform/pulse is chorus-messaging.
pub fn bundle_unit_for<'a>(t: &BuildTarget, entries: &'a [BundleEntry], pkg_name_of: &dyn Fn(&str) -> String)
    -> Option<&'a BundleEntry> {
    let pkg = match t { BuildTarget::Package(p) => pkg_name_of(p), _ => String::new() };
    entries.iter().find(|e| match (t, e.kind.as_str()) {
        (BuildTarget::Bin(b), "rust") => e.rel == format!("rust/{}", b),
        (BuildTarget::Crate(c), "rust") => &e.name == c,
        (BuildTarget::Package(_), "ts") => !pkg.is_empty() && e.name == pkg,
        _ => false,
    })
}

/// #4392 — the build targets a suite's text names. `packages` are the werk's
/// package dirs that have a build script (relative, e.g. `directing/clearing`);
/// a package counts when the suite names its `dist/`.
pub fn suite_build_targets(text: &str, packages: &[String]) -> Vec<BuildTarget> {
    let mut out = std::collections::BTreeSet::new();
    // #4555 — one workspace: a suite runs `target/<account>/release/<bin>` (or a bare
    // `target/release/<bin>`); the binary's name is what to build
    let marker = "/release/";
    for (i, _) in text.match_indices(marker) {
        // `.../target/release/` or `.../target/<one segment>/release/`
        let before = &text[..i];
        let in_target = before.ends_with("/target")
            || before.rsplit_once("/target/").is_some_and(|(_, seg)| !seg.is_empty() && !seg.contains('/'));
        if !in_target {
            continue;
        }
        let rest = &text[i + marker.len()..];
        let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
        if !name.is_empty() && name != "deps" && name != "build" && name != "incremental" {
            out.insert(BuildTarget::Bin(name));
        }
    }
    for p in packages {
        if text.contains(&format!("{}/dist", p)) {
            out.insert(BuildTarget::Package(p.clone()));
        }
    }
    // #4392 rule 3 (Jeff + Kade, 2026-09-27): a suite may say what it needs,
    // `# @needs-build: <crate>` or `# @needs-build: <package dir>`
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("# @needs-build:") else { continue };
        for want in rest.split(|c: char| c == ',' || c.is_whitespace()).filter(|w| !w.is_empty()) {
            if packages.iter().any(|p| p == want) {
                out.insert(BuildTarget::Package(want.to_string()));
            } else {
                out.insert(BuildTarget::Crate(want.trim_start_matches("platform/services/").to_string()));
            }
        }
    }
    out.into_iter().collect()
}

/// #4292 — a cucumber feature the bdd lane runs (the package's features dir).
pub fn is_feature_suite(path: &str) -> bool {
    path.starts_with("platform/tests/features/") && path.ends_with(".feature")
}

/// #4530 (Wren 10-15) — a file a card adds as a test, before the crawler has
/// registered it: a test file, or a cucumber feature the bdd lane runs. The
/// four new clearing-v2 features were not tests here, so the step file that
/// only they use was refused as "no registered test exercises it".
pub fn is_card_test(f: &str) -> bool {
    is_test_file(f) || is_feature_suite(f)
}

/// #4530 — the tests a card's selection searches: the registry, plus every
/// test the card adds that the registry does not hold yet. Pure.
pub fn card_candidates(changed: &[String], rows: &[TestRow]) -> Vec<TestRow> {
    let mut out: Vec<TestRow> = rows.to_vec();
    for f in changed.iter().filter(|f| is_card_test(f) && !rows.iter().any(|r| &r.file_path == *f)) {
        out.push(TestRow { file_path: f.clone(), covers: String::new(), pyramid_layer: String::new(), hermeticity: String::new(), test_concern: String::new(), needs: String::new() });
    }
    out
}

/// #4412 — a cucumber step-definition file of the bdd lane.
pub fn is_step_definition(path: &str) -> bool {
    path.starts_with("platform/tests/features/step_definitions/") && (path.ends_with(".ts") || path.ends_with(".js"))
}

/// #4412 — the literal start of each step a step-definition file registers
/// (`Given/When/Then('…'`), up to its first parameter, optional or alternative.
/// Prefixes under 8 characters are dropped: too short to name one step.
pub fn step_prefixes(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for kw in ["Given(", "When(", "Then("] {
        for (i, _) in text.match_indices(kw) {
            let rest = &text[i + kw.len()..];
            let Some(q) = rest.chars().next().filter(|c| matches!(c, '\'' | '"' | '`')) else { continue };
            let body = &rest[1..];
            let Some(end) = body.find(q) else { continue };
            let expr = &body[..end];
            let lit = expr.split(['{', '(', '/']).next().unwrap_or("").trim_end();
            if lit.len() >= 8 {
                out.push(lit.to_string());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// #4412 — a feature file has a step line starting with one of the prefixes.
pub fn feature_uses_step(feature: &str, prefixes: &[String]) -> bool {
    feature.lines().any(|l| {
        let l = l.trim_start();
        let body = ["Given ", "When ", "Then ", "And ", "But ", "* "].iter()
            .find_map(|k| l.strip_prefix(k));
        body.is_some_and(|b| prefixes.iter().any(|p| b.starts_with(p.as_str())))
    })
}

/// #4292 — a python unittest file (`test_*.py`).
pub fn is_unittest_suite(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.starts_with("test_") && name.ends_with(".py")
}

/// #4292 — node, reading cucumber's JSON report (argv[1]) and printing one
/// `CUKE|<pass|fail|skip>|<scenario name>` line per scenario run. A scenario
/// with any failed, undefined, ambiguous or pending step is a fail; one whose
/// steps were all skipped is a skip.
/// #4367 — a scenario tagged `@waiting-<card>` whose only non-passing steps are
/// pending (a step that card has not built) is still a fail, and its name gains
/// ` — waiting on #<card>` so every report says which card it waits for.
pub const CUKE_FLATTEN_JS: &str = r#"const WAIT=' — waiting on #';const r=JSON.parse(require('fs').readFileSync(process.argv[1],'utf8'));const only=process.argv[2];for(const f of r){if(only&&f.uri!==only)continue;for(const e of (f.elements||[])){if(e.type!=='scenario')continue;const st=(e.steps||[]).map(s=>s.result&&s.result.status);const v=st.some(x=>['failed','undefined','ambiguous','pending'].includes(x))?'fail':st.length&&st.every(x=>x==='skipped')?'skip':'pass';const w=(e.tags||[]).map(t=>t.name).find(t=>/^@waiting-\d+$/.test(t));const waits=w&&v==='fail'&&st.includes('pending')&&st.every(x=>['passed','pending','skipped'].includes(x));console.log('CUKE|'+v+'|'+e.name+(waits?WAIT+w.slice(9):''))}}"#;

/// #4292 — cucumber-js 10 MERGES a CLI feature path with the profile's
/// `paths`, so `cucumber-js one.feature` ran all five features (measured:
/// 35 scenarios for a 3-scenario file). The per-file run gets a config that
/// is the package's default profile with `paths` narrowed to the one file.
pub fn cuke_single_file_config(package_config: &str, rel: &str) -> String {
    format!(
        "const b=require({}).default;module.exports={{default:{{...b,paths:[{}]}}}};\n",
        js_str(package_config),
        js_str(rel)
    )
}

/// #4292 — `to` (absolute) as a path relative to `from` (absolute): enough
/// `..` to reach `/`, then `to` without its leading slash. cucumber-js
/// joins its cwd onto --config even when the path is absolute (measured:
/// it looked for <cwd>/private/tmp/... ).
pub fn relative_from(from: &str, to: &str) -> String {
    let depth = from.trim_end_matches('/').split('/').filter(|p| !p.is_empty()).count();
    format!("{}{}", "../".repeat(depth), to.trim_start_matches('/'))
}

fn js_str(s: &str) -> String {
    let mut o = String::from("'");
    for c in s.chars() {
        match c {
            '\'' => o.push_str("\\'"),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c => o.push(c),
        }
    }
    o.push('\'');
    o
}

/// #4367 — the name suffix CUKE_FLATTEN_JS gives a scenario that waits on a card.
pub const CUKE_WAITING: &str = " — waiting on #";

/// #4367 — a feature suite whose every red is a scenario waiting on a card.
/// Those reds stay in the report, by name and card, every run; they do not
/// block a card that touches the file (the scenario a card finishes is in the
/// same file as the ones still waiting). Any other red — a failed step, an
/// undefined step, a pending step in an untagged scenario — is not waiting.
/// No cases at all is never "only waiting".
pub fn feature_reds_all_waiting(cases: &[(String, String)]) -> bool {
    let reds: Vec<&(String, String)> = cases.iter().filter(|(_, v)| v == "fail").collect();
    !cases.is_empty() && !reds.is_empty() && reds.iter().all(|(n, _)| n.contains(CUKE_WAITING))
}

/// #4292 — the `CUKE|` lines as (scenario name, result).
pub fn parse_cuke_lines(out: &str) -> Vec<(String, String)> {
    out.lines()
        .filter_map(|l| {
            let rest = l.trim().strip_prefix("CUKE|")?;
            let (v, name) = rest.split_once('|')?;
            (!name.is_empty() && ["pass", "fail", "skip"].contains(&v))
                .then(|| (name.to_string(), v.to_string()))
        })
        .collect()
}

/// #4292 — `python3 -m unittest -v` output as (`Class.test_method`, result).
/// Python 3.11+ prints `test_a (mod.Class.test_a) ... ok`; older prints
/// `test_a (mod.Class) ... ok`; a docstring puts the verdict on the next line.
pub fn parse_unittest_cases(out: &str) -> Vec<(String, String)> {
    let mut cases = Vec::new();
    let mut pending: Option<String> = None;
    for line in out.lines() {
        let (head, verdict) = match line.split_once(" ... ") {
            Some((h, v)) => (Some(h), Some(v)),
            None => (Some(line), None),
        };
        let name = head.and_then(|h| {
            let (method, rest) = h.trim().split_once(" (")?;
            let dotted = rest.split(')').next()?;
            let parts: Vec<&str> = dotted.split('.').collect();
            let class = if parts.last() == Some(&method) && parts.len() >= 2 {
                parts[parts.len() - 2]
            } else {
                parts.last()?
            };
            method.starts_with("test").then(|| format!("{class}.{method}"))
        });
        let (name, verdict) = match (name, verdict) {
            (Some(n), Some(v)) => (n, v),
            (Some(n), None) => {
                pending = Some(n);
                continue;
            }
            (None, Some(v)) => match pending.take() {
                Some(n) => (n, v),
                None => continue,
            },
            (None, None) => continue,
        };
        let v = verdict.trim();
        let result = if v == "ok" || v.starts_with("expected failure") {
            "pass"
        } else if v.starts_with("skipped") {
            "skip"
        } else {
            "fail"
        };
        cases.push((name, result.to_string()));
    }
    cases
}

/// #4292 — a file suite's cases, parsed by what ran it.
pub fn parse_file_suite_cases(suite: &str, out: &str) -> Vec<(String, String)> {
    if is_feature_suite(suite) {
        parse_cuke_lines(out)
    } else if is_unittest_suite(suite) {
        parse_unittest_cases(out)
    } else {
        parse_bats_cases(out)
    }
}

// #4416 — each nightly unit's run time, measured inside the worker (after the
// load gate lets it start), keyed by the unit as the pool names it. The units
// run in parallel pools and print only when the pool is done, so the parent
// cannot time them from the gaps between lines.
pub fn unit_times() -> &'static std::sync::Mutex<std::collections::HashMap<String, u64>> {
    static TIMES: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, u64>>> = std::sync::OnceLock::new();
    TIMES.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// #4007 — the nightly sets this on its runner child: each unit then prints
/// when it starts and ends, so the run can name what is in flight.
pub const UNIT_MARKS_ENV: &str = "WERK_TEST_UNIT_MARKS";

/// #4007 — `nightly-unit-<start|end>|<item>|<epoch ms>`.
pub fn unit_mark_line(edge: &str, item: &str) -> String {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    format!("nightly-unit-{}|{}|{}", edge, item, ms)
}

pub fn time_unit<T>(item: &str, f: impl FnOnce() -> T) -> T {
    let marks = std::env::var(UNIT_MARKS_ENV).as_deref() == Ok("1");
    if marks {
        println!("{}", unit_mark_line("start", item));
    }
    let t0 = std::time::Instant::now();
    let r = f();
    if let Ok(mut m) = unit_times().lock() {
        m.insert(item.to_string(), t0.elapsed().as_millis() as u64);
    }
    if marks {
        println!("{}", unit_mark_line("end", item));
    }
    r
}

/// The `nightly-unit-time|kind|unit|millis` line, printed just before the unit's line.
pub fn print_unit_time(kind: &str, unit: &str, item: &str) {
    if let Some(l) = unit_time_line(kind, unit, item) {
        println!("{}", l);
    }
}

/// #4416 — the time line for a unit, if it was timed (print_unit_time's text).
pub fn unit_time_line(kind: &str, unit: &str, item: &str) -> Option<String> {
    unit_times().lock().ok().and_then(|m| m.get(item).copied()).map(|ms| format!("nightly-unit-time|{}|{}|{}", kind, unit, ms))
}

#[cfg(test)]
mod file_suites_4292 {
    use super::*;

    #[test]
    fn features_and_unittest_files_are_file_suites_not_the_cucumber_package() {
        assert_eq!(
            unit_of_path("platform/tests/features/seeds/seed-media.feature"),
            Some(TestUnit::BatsSuite("platform/tests/features/seeds/seed-media.feature".into()))
        );
        assert_eq!(
            unit_of_path("platform/tests/test_photo_pipeline_auth.py"),
            Some(TestUnit::BatsSuite("platform/tests/test_photo_pipeline_auth.py".into()))
        );
        // control: a step definition still belongs to the package
        assert_eq!(
            unit_of_path("platform/tests/features/step_definitions/x.ts"),
            Some(TestUnit::TsPackage("platform/tests".into()))
        );
        assert!(!is_feature_suite("designing/docs/chorus-search.feature"));
    }

    #[test]
    fn relative_from_climbs_to_root_then_descends() {
        assert_eq!(relative_from("/a/b/c", "/tmp/x/cfg.js"), "../../../tmp/x/cfg.js");
        assert_eq!(relative_from("/a/b/c/", "/tmp/cfg.js"), "../../../tmp/cfg.js");
    }

    #[test]
    fn a_single_feature_config_narrows_paths_and_keeps_the_profile() {
        let c = cuke_single_file_config("/x/platform/tests/cucumber.js", "features/seeds/it's.feature");
        assert_eq!(c, "const b=require('/x/platform/tests/cucumber.js').default;module.exports={default:{...b,paths:['features/seeds/it\\'s.feature']}};\n");
    }

    #[test]
    fn a_feature_whose_reds_all_wait_on_cards_does_not_block() {
        let c = |n: &str, v: &str| (n.to_string(), v.to_string());
        assert!(feature_reds_all_waiting(&[c("a", "pass"), c("b — waiting on #4368", "fail")]));
        // NEGATIVE PROOF: one real red among the waiting ones blocks
        assert!(!feature_reds_all_waiting(&[c("a", "fail"), c("b — waiting on #4368", "fail")]));
        // NEGATIVE PROOF: no reds is not this case (the suite passed on its own), no cases is never ok
        assert!(!feature_reds_all_waiting(&[c("a", "pass")]));
        assert!(!feature_reds_all_waiting(&[]));
    }

    #[test]
    fn the_flattener_names_only_pending_tagged_scenarios_as_waiting() {
        let dir = std::env::temp_dir().join(format!("cuke-wait-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rep = dir.join("r.json");
        let sc = |name: &str, tag: &str, st: &[&str]| format!(
            r#"{{"type":"scenario","name":"{}","tags":[{}],"steps":[{}]}}"#, name,
            if tag.is_empty() { String::new() } else { format!(r#"{{"name":"{}"}}"#, tag) },
            st.iter().map(|s| format!(r#"{{"result":{{"status":"{}"}}}}"#, s)).collect::<Vec<_>>().join(","));
        let json = format!("[{{\"uri\":\"f\",\"elements\":[{},{},{},{}]}}]",
            sc("waits", "@waiting-4368", &["passed", "pending", "skipped"]),
            sc("broke", "@waiting-4369", &["passed", "failed", "skipped"]),
            sc("untagged", "", &["passed", "pending"]),
            sc("fine", "@waiting-4370", &["passed", "passed"]));
        std::fs::write(&rep, json).unwrap();
        let out = std::process::Command::new("node").arg("-e").arg(CUKE_FLATTEN_JS).arg(&rep).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let cases = parse_cuke_lines(&text);
        assert!(cases.contains(&("waits — waiting on #4368".to_string(), "fail".to_string())), "{text}");
        // NEGATIVE PROOF: a FAILED step is a real red even under a waiting tag
        assert!(cases.contains(&("broke".to_string(), "fail".to_string())), "{text}");
        // NEGATIVE PROOF: pending without the tag is a real red
        assert!(cases.contains(&("untagged".to_string(), "fail".to_string())), "{text}");
        assert!(cases.contains(&("fine".to_string(), "pass".to_string())), "{text}");
        assert!(!feature_reds_all_waiting(&cases));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_suite_names_what_the_werk_must_build() {
        let pk = vec!["directing/clearing".to_string(), "platform/pulse".to_string()];
        let t = r#"SCRIPT="$ROOT/target/$(id -un)/release/chorus-principal"
SHIM="${CHORUS_ROOT}/target/chorus-kade/release/chorus-hook-shim"
[ -f "$ROOT/directing/clearing/dist/server.js" ] || skip"#;
        assert_eq!(suite_build_targets(t, &pk), vec![
            BuildTarget::Bin("chorus-hook-shim".into()),
            BuildTarget::Bin("chorus-principal".into()),
            BuildTarget::Package("directing/clearing".into()),
        ]);
        // NEGATIVE PROOF: a crate named without a build folder, a package named
        // without dist/, or a release/ path outside target/ is source, not a run
        let n = "platform/services/chorus-principal/src/lib.rs platform/pulse/src/store.ts docs/release/notes.md target/release/deps/x";
        assert!(suite_build_targets(n, &pk).is_empty(), "{:?}", suite_build_targets(n, &pk));
    }

    #[test]
    fn a_repo_root_file_is_exercised_by_a_test_that_names_it() {
        let rows = vec![
            TestRow { file_path: "platform/tests/ws.bats".into(), covers: String::new(), pyramid_layer: String::new(), hermeticity: String::new(), test_concern: String::new(), needs: String::new() },
            TestRow { file_path: "platform/tests/other.bats".into(), covers: String::new(), pyramid_layer: String::new(), hermeticity: String::new(), test_concern: String::new(), needs: String::new() },
        ];
        let text = |p: &str| Some(if p.ends_with("ws.bats") { "grep -q x \"$r/Cargo.lock\"".to_string() } else { "Cargo.lockfile Cargo".to_string() });
        assert_eq!(exercisers_of("Cargo.lock", &rows, &text, &|_| None, None), vec!["platform/tests/ws.bats".to_string()]);
        // NEGATIVE PROOF: a longer name or the bare stem is not the file
        assert!(exercisers_of("Cargo.toml", &rows, &text, &|_| None, None).is_empty());
    }

    #[test]
    fn a_binary_builds_in_the_workspace_its_own_crate_or_not_at_all() {
        let ws = vec!["werk-test".to_string(), "chorus-hook-shim".to_string()];
        assert_eq!(bin_build_plan("chorus-hook-shim", &ws, None), BinBuild::Workspace);
        assert_eq!(bin_build_plan("chorus-inject", &ws, Some("/w/platform/services/chorus-inject".into())),
            BinBuild::OwnCrate("/w/platform/services/chorus-inject".into()));
        // NEGATIVE PROOF: a stub name no crate builds is not a failed build (run 5: fake-bin
        // made a suite UNMEASURED), and a workspace bin never builds as its own crate
        assert_eq!(bin_build_plan("fake-bin", &ws, None), BinBuild::Nothing);
        assert_eq!(bin_build_plan("werk-test", &ws, Some("/w/x".into())), BinBuild::Workspace);
    }

    #[test]
    fn a_needs_build_tag_names_a_crate_or_a_package() {
        let pk = vec!["directing/clearing".to_string()];
        let t = "#!/usr/bin/env bats\n# @needs-build: chorus-hooks, directing/clearing\n";
        assert_eq!(suite_build_targets(t, &pk), vec![
            BuildTarget::Crate("chorus-hooks".into()),
            BuildTarget::Package("directing/clearing".into()),
        ]);
        // NEGATIVE PROOF: the words in a comment that is not the tag build nothing
        assert!(suite_build_targets("# needs build chorus-hooks\n", &pk).is_empty());
    }

    #[test]
    fn cuke_lines_carry_scenario_name_and_verdict() {
        let out = "3 scenarios (3 passed)\nCUKE|pass|a seed lands\nCUKE|fail|each kind <k>\nCUKE|skip|later\nCUKE|odd|x\nnoise\n";
        assert_eq!(
            parse_cuke_lines(out),
            vec![
                ("a seed lands".to_string(), "pass".to_string()),
                ("each kind <k>".to_string(), "fail".to_string()),
                ("later".to_string(), "skip".to_string()),
            ]
        );
        // NEGATIVE PROOF: no CUKE lines (the flattener never ran) is no cases, never a pass
        assert!(parse_cuke_lines("3 scenarios (3 passed)\n").is_empty());
    }

    #[test]
    fn unittest_verbose_output_is_class_dot_method() {
        let out = "test_a (test_x.PathTests.test_a) ... ok\n\
test_b (test_x.PathTests) ... FAIL\n\
test_c (test_x.Other.test_c)\nChecks the thing. ... ERROR\n\
test_d (test_x.Other.test_d) ... skipped 'no fuseki'\n\
----------------------------------------------------------------------\nRan 4 tests\n";
        assert_eq!(
            parse_unittest_cases(out),
            vec![
                ("PathTests.test_a".to_string(), "pass".to_string()),
                ("PathTests.test_b".to_string(), "fail".to_string()),
                ("Other.test_c".to_string(), "fail".to_string()),
                ("Other.test_d".to_string(), "skip".to_string()),
            ]
        );
    }
}

/// #4106 — is this path a shell test suite? Both naming conventions in the
/// tree: `test-<thing>.sh` (platform/scripts) and `<thing>.test.sh`
/// (platform/tests, proving, skills).
pub fn is_shell_suite(path: &str) -> bool {
    let Some(name) = path.rsplit('/').next() else { return false };
    name.ends_with(".sh") && (name.starts_with("test-") || name.ends_with(".test.sh"))
}

/// #3634 stage-2 (the query-from-model thesis the `affected_units` bridge note
/// anticipates): touched domains = the `covers` of tests living in the card's
/// legacy-derived units; every unit holding tests that cover a touched domain
/// joins the plan. Always a UNION with legacy — in v1 the model only ADDS
/// coverage (the superset AC holds by construction); shrinking to pure
/// blast-radius selection is the follow-on flip once a week of runs proves it.
pub fn model_units(rows: &[TestRow], legacy: &[TestUnit]) -> Vec<TestUnit> {
    let mut units: Vec<TestUnit> = legacy.to_vec();
    let touched: Vec<&str> = rows
        .iter()
        .filter(|r| unit_of_path(&r.file_path).is_some_and(|u| legacy.contains(&u)))
        .map(|r| r.covers.as_str())
        .collect();
    let mut additions: Vec<TestUnit> = rows
        .iter()
        .filter(|r| touched.contains(&r.covers.as_str()))
        .filter_map(|r| unit_of_path(&r.file_path))
        .filter(|u| !units.contains(u))
        .collect();
    additions.sort_by_key(|u| match u {
        TestUnit::RustCrate(n) => (0, n.clone()),
        TestUnit::TsPackage(p) => (1, p.clone()),
        TestUnit::BatsSuite(s) => (2, s.clone()),
    });
    additions.dedup();
    units.extend(additions);
    units
}

/// #3634 gather hardening (silas): minimal JSON string escaper — quotes,
/// backslashes, and control characters. The verb builds its payload by hand
/// (zero-dep blueprint), so every string field passes through here.
pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// #3634 gather hardening (wren): the plan-source label as a pure decision —
/// "model" only when the fetch succeeded AND returned rows; anything else is a
/// witnessed fallback to the legacy lanes.
pub fn plan_source_label(fetch_ok: bool, rows_len: usize) -> &'static str {
    if fetch_ok && rows_len > 0 { "model" } else { "fallback" }
}

// ---- #3592 — per-test result capture + reconcile ----

/// #4144 AC3 — one unit's results, handed from a pool worker to the poster.
pub struct PostJob<T> {
    pub unit: String,
    pub payload: T,
    /// how many results this job should store, for the lost-results count
    pub expected: usize,
}

/// #4144 AC3 — one poster thread, so a worker hands its unit's results off and
/// starts the next unit instead of waiting ~1 s on the post. Jobs post in the
/// order they were sent; joining the handle waits for every queued post and
/// answers how many results were stored in all, which the run compares with
/// what it expected (#4015), so a post that stored nothing is counted short.
pub fn spawn_poster<T: Send + 'static>(
    post: impl Fn(&PostJob<T>) -> usize + Send + 'static,
) -> (std::sync::mpsc::Sender<PostJob<T>>, std::thread::JoinHandle<usize>) {
    let (tx, rx) = std::sync::mpsc::channel::<PostJob<T>>();
    let handle = std::thread::spawn(move || rx.iter().map(|job| post(&job)).sum());
    (tx, handle)
}

/// One executed test case, keyed to the registered chorus:Test identity
/// (filePath + testName). `result` is the graph vocab: pass | fail | skip.
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct CaseResult {
    pub file_path: String,
    pub test_name: String,
    pub result: String,
}

/// #4135 — jq's `@tsv` escapes a backslash as `\\` (and tab/newline/CR as
/// `\t`/`\n`/`\r`). The registry holds the it-name as jest sees it, so a case
/// named "escapes newlines to literal \\n" was emitted with doubled
/// backslashes and never joined: NAME MISMATCH every night for a name that
/// matched. Undo exactly the four escapes @tsv applies.
pub fn tsv_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.peek() {
                Some('\\') => { chars.next(); out.push('\\'); }
                Some('t') => { chars.next(); out.push('\t'); }
                Some('n') => { chars.next(); out.push('\n'); }
                Some('r') => { chars.next(); out.push('\r'); }
                _ => out.push(c),
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// #4454 — each jest case's duration from the same TSV, 4th column (ms), by
/// the case name parse_case_tsv gives it. A row with no duration is absent.
pub fn case_tsv_times(tsv: &str) -> std::collections::HashMap<String, u64> {
    tsv.lines()
        .filter_map(|l| {
            let cols: Vec<&str> = l.trim_end().split('\t').collect();
            let ms = cols.get(3)?.trim().parse::<f64>().ok()?;
            Some((tsv_unescape(cols.get(1)?), ms.round() as u64))
        })
        .collect()
}

/// #4454 — the events a test child wrote to its CHORUS_TEST_EVENTS file that
/// may reach the spine: `test.*` only. A test cannot write the live spine
/// (#3615 membrane); this is the one door its own events take, and it opens
/// for test events and nothing else.
pub fn forwardable_test_events(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| {
            let mut f = l.split('\t');
            matches!((f.next(), f.next()), (Some(ev), Some(role)) if ev.starts_with("test.") && !role.is_empty())
        })
        .map(String::from)
        .collect()
}

/// #4925 — the browser flows' results, one per spec FILE, from the case events the
/// playwright reporter wrote (`test.case.<passed|failed|skipped>\ttests\tfile=…\tcase=…\treason=…`).
/// The registry holds one row per spec file (testName = the file's name), and the
/// nightly's ui stage stored nothing, so all 15 read "no result" every night. A file
/// with any failed case fails, carrying that case's reason; one with a pass and no
/// failure passes; one with only skips is a skip. Order: first appearance.
pub fn flow_file_results(events: &str) -> Vec<(CaseResult, String)> {
    let mut order: Vec<String> = Vec::new();
    let mut state: std::collections::HashMap<String, (bool, bool, String)> = std::collections::HashMap::new();
    for line in events.lines() {
        let mut f = line.split('\t');
        let ev = f.next().unwrap_or("");
        let status = match ev { "test.case.passed" => 0, "test.case.failed" => 1, "test.case.skipped" => 2, _ => continue };
        let kv: std::collections::HashMap<&str, &str> = f.filter_map(|p| p.split_once('=')).collect();
        let file = match kv.get("file") { Some(x) if !x.is_empty() => x.to_string(), _ => continue };
        if !state.contains_key(&file) { order.push(file.clone()); }
        let e = state.entry(file).or_insert((false, false, String::new()));
        match status {
            0 => e.0 = true,
            1 => {
                if !e.1 {
                    e.2 = format!("{}: {}", kv.get("case").unwrap_or(&""), kv.get("reason").unwrap_or(&""));
                }
                e.1 = true;
            }
            _ => {}
        }
    }
    order.into_iter().map(|file| {
        let (passed, failed, reason) = state.remove(&file).unwrap_or_default();
        let result = if failed { "fail" } else if passed { "pass" } else { "skip" };
        let name = file.rsplit('/').next().unwrap_or(&file).to_string();
        (CaseResult { file_path: file, test_name: name, result: result.into() }, if failed { reason } else { String::new() })
    }).collect()
}

pub fn parse_case_tsv(tsv: &str) -> Vec<CaseResult> {
    tsv.lines()
        .filter_map(|l| {
            let mut it = l.trim_end().split('\t');
            match (it.next(), it.next(), it.next()) {
                (Some(f), Some(n), Some(s)) if !f.is_empty() && !n.is_empty() => Some(CaseResult {
                    file_path: f.to_string(),
                    test_name: tsv_unescape(n),
                    result: match s {
                        "passed" => "pass",
                        "failed" => "fail",
                        _ => "skip",
                    }
                    .to_string(),
                }),
                _ => None,
            }
        })
        .collect()
}

/// Join a cargo case onto the registered inventory: the UNIQUE row whose
/// filePath sits inside the crate dir and whose registered testName equals the
/// bare fn name. Ambiguous (same fn name in two files of one crate) or missing
/// → None; the caller counts these loudly instead of guessing an identity.
pub fn match_cargo_case(
    bare: &str,
    crate_dir: &str,
    rows: &[TestRow],
    names: &[String],
) -> Option<String> {
    let hits: Vec<&TestRow> = rows
        .iter()
        .zip(names.iter())
        .filter(|(r, n)| r.file_path.starts_with(crate_dir) && n.as_str() == bare)
        .map(|(r, _)| r)
        .collect();
    match hits.as_slice() {
        [one] => Some(one.file_path.clone()),
        _ => None,
    }
}

/// #4685 — the file a cargo case ran from when no registered Test row names it.
/// An integration-test target `<crate>::<stem>` is `<crate_dir>/tests/<stem>.rs`
/// when that file exists. A lib or bin case (no `::`, or `::bin/…`), another
/// crate's target, or a file that is not there stays None: never invented.
pub fn unregistered_case_file(target: &str, crate_dir: &str, exists: impl Fn(&str) -> bool) -> Option<String> {
    let (krate, stem) = target.split_once("::")?;
    let crate_name = crate_dir.rsplit('/').next().unwrap_or(crate_dir);
    if krate != crate_name || stem.is_empty() || stem.contains('/') {
        return None;
    }
    let fp = format!("{crate_dir}/tests/{stem}.rs");
    exists(&fp).then_some(fp)
}

/// #4685 — the file a cargo case is stored under: the registered row that
/// names it, else its own test file when it is a new, not-yet-registered one
/// (a card's new tests are registered by the crawler only after the land, so
/// dropping them left borg-prove nothing to measure the card's ACs with).
pub fn resolve_cargo_case(
    path: &str,
    target: &str,
    crate_dir: &str,
    rows: &[TestRow],
    names: &[String],
    exists: impl Fn(&str) -> bool,
) -> Option<String> {
    match_cargo_case_path(path, crate_dir, rows, names).or_else(|| unregistered_case_file(target, crate_dir, exists))
}

/// #4063 — join a cargo case by its FULL nextest path. Unique bare name wins as
/// before; when the bare name lives in several files of the crate, the module
/// path decides: `hooks::log_first_gate::tests::x` names the file whose
/// crate-relative path, minus `src/` and `.rs`, reads `hooks/log_first_gate`.
/// Still ambiguous (or nothing registered) → None, counted loudly by the caller.
pub fn match_cargo_case_path(
    path: &str,
    crate_dir: &str,
    rows: &[TestRow],
    names: &[String],
) -> Option<String> {
    let bare = nextest_bare_name(path);
    if let Some(fp) = match_cargo_case(bare, crate_dir, rows, names) {
        return Some(fp);
    }
    let modules: Vec<&str> = path.split("::").collect();
    if modules.len() < 2 {
        return None;
    }
    let hits: Vec<&TestRow> = rows
        .iter()
        .zip(names.iter())
        .filter(|(r, n)| r.file_path.starts_with(crate_dir) && n.as_str() == bare)
        .filter(|(r, _)| {
            let rel = r.file_path.trim_start_matches(crate_dir).trim_start_matches('/');
            let rel = rel.strip_prefix("src/").unwrap_or(rel);
            let rel = rel.strip_suffix(".rs").unwrap_or(rel);
            let rel = rel.strip_suffix("/mod").unwrap_or(rel);
            let file_mods: Vec<&str> = rel.split('/').collect();
            // the file's module chain must appear, in order, at the head of the
            // case path (lib.rs / main.rs register as the crate root: empty chain)
            file_mods == [""] || file_mods == ["lib"] || file_mods == ["main"]
                || modules.starts_with(&file_mods)
        })
        .map(|(r, _)| r)
        .collect();
    match hits.as_slice() {
        [one] => Some(one.file_path.clone()),
        _ => None,
    }
}

/// Jest reports absolute paths; the registered identity is werk-relative.
pub fn rel_path(abs: &str, werk_root: &str) -> String {
    abs.strip_prefix(werk_root)
        .map(|s| s.trim_start_matches('/'))
        .unwrap_or(abs)
        .to_string()
}

/// #3880 — offset-ISO in America/New_York from epoch millis, no chrono dep.
/// #4885 — by the shared offset rule (shared/boston.rs), not a copy of it.
pub fn boston_offset_iso(ts_millis: u128) -> String {
    boston::offset_iso((ts_millis / 1000) as i64)
}

mod boston { include!("../../shared/boston.rs"); }

/// #4063 — the one stored verdict of a shell suite (`test-*.sh`): the registry
/// names the script's single test by its file name, so the row joins.
pub fn shell_suite_case(suite: &str, ok: bool) -> CaseResult {
    CaseResult {
        file_path: suite.to_string(),
        test_name: suite.rsplit('/').next().unwrap_or(suite).to_string(),
        result: if ok { "pass" } else { "fail" }.to_string(),
    }
}

/// #3592 — 5-col fetch: `filePath\tcovers\tpyramidLayer\ttestName\tname`.
/// Returns rows + the PARALLEL testName vec + the PARALLEL minted entity-name
/// vec (same filter → same length, always aligned). Shorter rows get empty
/// strings (legacy fetch back-compat). The entity name is what a TestResult's
/// required ofTest edge must reference.
pub fn parse_rows_and_names(tsv: &str) -> (Vec<TestRow>, Vec<String>, Vec<String>) {
    let mut rows = Vec::new();
    let mut names = Vec::new();
    let mut entities = Vec::new();
    for l in tsv.lines() {
        let mut it = l.trim_end().split('\t');
        if let (Some(f), Some(c)) = (it.next(), it.next()) {
            if !f.trim().is_empty() && !c.trim().is_empty() {
                rows.push(TestRow {
                    file_path: f.trim().to_string(),
                    covers: c.trim().to_string(),
                    pyramid_layer: it.next().map(|x| x.trim().to_string()).unwrap_or_default(),
                    hermeticity: String::new(),
                    test_concern: String::new(),
                    needs: String::new(),
                });
                // #4139 — the registry read goes through jq @tsv like the runner
                // read does (#4135); both sides of the join undo the same escapes.
                names.push(it.next().map(|x| tsv_unescape(x.trim())).unwrap_or_default());
                entities.push(it.next().map(|x| x.trim().to_string()).unwrap_or_default());
                if let Some(h) = it.next() {
                    if let Some(r) = rows.last_mut() {
                        r.hermeticity = h.trim().to_string();
                    }
                }
                if let Some(tc) = it.next() {
                    if let Some(r) = rows.last_mut() {
                        r.test_concern = tc.trim().to_string();
                    }
                }
                // #4539 — column 8 is the row's result (parse_prior_results), 9 its testNeeds
                if let Some(nd) = it.nth(1) {
                    if let Some(r) = rows.last_mut() {
                        r.needs = nd.trim().to_string();
                    }
                }
            }
        }
    }
    (rows, names, entities)
}

/// #4536 — the Test collection a row is PATCHed under: the registry URL
/// without its query (`http://h/tests?limit=10000` → `http://h/tests`).
pub fn test_collection_base(registry_url: &str) -> String {
    registry_url.split('?').next().unwrap_or(registry_url).trim_end_matches('/').to_string()
}

/// #4536 — the `result` column (8th) of each registry row, aligned with
/// `parse_rows_and_names` (same row filter), so a case's prior result is known.
pub fn parse_prior_results(tsv: &str) -> Vec<String> {
    let mut out = Vec::new();
    for l in tsv.lines() {
        let cols: Vec<&str> = l.trim_end_matches(['\n', '\r']).split('\t').collect();
        let keep = cols.len() >= 2 && !cols[0].trim().is_empty() && !cols[1].trim().is_empty();
        if keep {
            out.push(cols.get(7).map(|x| x.trim().to_string()).unwrap_or_default());
        }
    }
    out
}

/// #4536 — the Test row holds its latest result, updated in place. Returns
/// (Test entity name, merge-patch body) for each case whose result FLIPPED
/// against its row's prior result (or never ran). A non-fail removes the old
/// failureReason (null); a nightly carries no cardId (typed absence).
pub fn latest_patches(
    joined: &[(CaseResult, String, String)],
    entities: &[String],
    priors: &[String],
    card: &str,
    ts_millis: u128,
    reason_of: &dyn Fn(&CaseResult) -> String,
) -> Vec<(String, String)> {
    let prior: std::collections::HashMap<&str, &str> = entities.iter().zip(priors.iter())
        .filter(|(e, _)| !e.is_empty())
        .map(|(e, p)| (e.as_str(), p.as_str()))
        .collect();
    let run_ts = boston_offset_iso(ts_millis);
    let mut out = Vec::new();
    for (c, entity, _) in joined {
        if prior.get(entity.as_str()).copied() == Some(c.result.as_str()) {
            continue;
        }
        let card_field = if card.is_empty() || card == "0" {
            String::new()
        } else {
            format!(",\"cardId\":\"{}\"", json_escape(card))
        };
        let reason = reason_of(c);
        let reason_field = if c.result == "fail" && !reason.is_empty() {
            format!(",\"failureReason\":\"{}\"", json_escape(&reason))
        } else {
            ",\"failureReason\":null".to_string()
        };
        out.push((entity.clone(), format!(
            "{{\"result\":\"{}\",\"runTs\":\"{}\"{}{}}}",
            json_escape(&c.result), run_ts, card_field, reason_field)));
    }
    out
}

/// #4015 — did this run's evidence survive? The nightly executed 7,411 tests on
/// 2026-08-27, stored zero, and exited 0 with a verdict; the writeback's result
/// was computed and discarded at the call site. A run that cannot save what it
/// measured has not measured anything anyone can check.
///
/// Pure so the proof does not need a store: given what we tried to write and what
/// the writeback says it wrote, how many were lost.
pub fn results_lost(expected: usize, stored: usize) -> usize {
    expected.saturating_sub(stored)
}

pub fn join_cases(
    cases: &[CaseResult],
    rows: &[TestRow],
    test_names: &[String],
    entities: &[String],
) -> (Vec<(CaseResult, String, String)>, usize) {
    let mut index: std::collections::HashMap<(&str, &str), &str> = std::collections::HashMap::new();
    for ((r, n), e) in rows.iter().zip(test_names.iter()).zip(entities.iter()) {
        if !e.is_empty() {
            index.insert((r.file_path.as_str(), n.as_str()), e.as_str());
        }
    }
    let mut joined = Vec::new();
    let mut unjoined = 0usize;
    for c in cases {
        if let Some(e) = index.get(&(c.file_path.as_str(), c.test_name.as_str())) {
            // #4271 — the join key is the case's own name here, reported
            // explicitly. An empty third element would make the census join on
            // "" for every ordinary case and read all 8,749 as never-ran.
            joined.push((c.clone(), (*e).to_string(), c.test_name.clone()));
            continue;
        }
        // #4015 — the describe-prefix miss. The registry holds the bare it()
        // name ("getRecent default filters hidden"); jest reports fullName
        // ("MessageRouter — ingest basics getRecent default filters hidden").
        // The exact join missed EVERY jest case inside a describe block:
        // 5,617 of 7,624 registered tests had never stored a result, and each
        // nightly lane counted ~451 "unregistered" that were registered all
        // along. Fall back to a UNIQUE suffix match within the same file; an
        // ambiguous suffix stays unjoined — identities are never guessed.
        // #4111 — the LONGEST suffix, not the only one. One file held three
        // cases ending "returns 404 for unknown domain": the bare one, and
        // "actors …" and "completeness …". Every emitted fullName matched two
        // registered names at once, #4015's uniqueness rule called that
        // ambiguous, and all three sat in the census as never-ran. The longest
        // match is not a guess — it is the most specific registered name, and
        // two distinct names cannot both be the maximal suffix of one string.
        // Ties (only possible between identical names) still refuse.
        let mut hits: Vec<(&str, &str)> = index
            .iter()
            .filter(|((f, n), _)| {
                *f == c.file_path.as_str()
                    && c.test_name.len() > n.len()
                    && c.test_name.ends_with(n)
                    // the char before the suffix must be a separator, so the
                    // registered name "run" cannot claim the case "dry-run"
                    && c.test_name.as_bytes()[c.test_name.len() - n.len() - 1] == b' '
            })
            .map(|((_, n), e)| (*n, *e))
            .collect();
        // The maximal match is unique by construction: `index` is keyed by
        // (file, name), so one file cannot hold two registered names of the
        // same spelling, and two DIFFERENT names cannot both be the longest
        // suffix of one string. No tie branch is written here because no tie
        // is reachable — a guard whose state cannot occur is a hollow one.
        hits.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
        match hits.first() {
            None => unjoined += 1,
            Some((reg_name, entity)) => {
                // #4271 — the case KEEPS its emitted name. It used to be
                // rewritten to the registered one right here, which is how 42
                // cases generated by `describe.each` from ONE literal `it()`
                // became 42 rows with one name and one ofTest. The registered
                // row still rides in `entity` (ofTest), and the registered
                // NAME rides beside it as the join key: identity and join are
                // two facts on one record instead of one overwriting the other.
                joined.push((c.clone(), (*entity).to_string(), (*reg_name).to_string()));
            }
        }
    }
    (joined, unjoined)
}

/// #3787 — run the workspace ESLint ratchet (`lint-ratchet.js`) for the werk.
/// The ESLint mirror of `run_clippy_ratchet`: counts may only decrease; a rule
/// pushed over baseline REFUSES the land with rule+count+file:line in the
/// script's output. `LINT_RATCHET_ROOT` pins measurement to the werk (#3701:
/// the session env otherwise points ratchets at canonical, measuring main
/// instead of this card's diff). A fresh worktree has no root `node_modules`,
/// so eslint falls back to canonical's binary via `$CHORUS_HOME` unless the
/// caller already pinned `LINT_RATCHET_ESLINT_BIN` (hermetic tests do).
/// Missing script + missing baseline = a pre-#3787 tree — pass. Missing script
/// with the baseline PRESENT = the ratchet was deleted out of a post-#3787
/// tree — refuse loudly, never pass vacuously (#3734: a guard whose target is
/// deleted must fail, not evaporate).
pub fn run_lint_ratchet(werk: &str) -> bool {
    let script = format!("{}/platform/scripts/lint-ratchet.js", werk);
    if !std::path::Path::new(&script).is_file() {
        let baseline = format!("{}/.eslint-baseline.json", werk);
        if std::path::Path::new(&baseline).is_file() {
            // #4537 — a guard whose script is gone measured nothing: UNMEASURED
            // (it still blocks a go), never a red with no failing case
            eprintln!(
                "lint-ratchet: UNMEASURED — {} carries .eslint-baseline.json but platform/scripts/lint-ratchet.js is missing (guard target deleted, #3734)",
                werk
            );
            return lane_unmeasured("missing lint-ratchet.js");
        }
        return true;
    }
    let mut cmd = std::process::Command::new("node");
    cmd.arg(&script).current_dir(werk).env("LINT_RATCHET_ROOT", werk);
    let werk_eslint = format!("{}/node_modules/.bin/eslint", werk);
    if std::env::var("LINT_RATCHET_ESLINT_BIN").is_err()
        && !std::path::Path::new(&werk_eslint).is_file()
    {
        if let Ok(home) = std::env::var("CHORUS_HOME") {
            let canon = format!("{}/node_modules/.bin/eslint", home);
            if std::path::Path::new(&canon).is_file() {
                cmd.env("LINT_RATCHET_ESLINT_BIN", canon);
            }
        }
    }
    match cmd.status() {
        Ok(st) => st.success(),
        Err(e) => lane_unmeasured(did_not_start("node", &e)),
    }
}

// ---- TestResult batch wire-back: bounded chunks + one token re-mint ----

// #3821 — the ONE shared diff→units scoping core (also compiled by werk-build).
include!("../../shared/scope_units.rs");

// #4539 — the `@needs:` header reader, the same copy the tagger uses.
include!("../../shared/test_needs.rs");

/// #4539 — the tests a card run leaves to the nightly: each candidate file
/// whose own header (read from the werk, so a card that adds or removes the
/// header is judged by what it ships) or, failing a readable file, whose Test
/// row says needs: machine or nightly. Returns `(file, needs)`, sorted. Pure.
pub fn nightly_only_files(
    candidates: &[String],
    rows: &[TestRow],
    header: &dyn Fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for f in candidates {
        let needs = match header(f) {
            Some(text) => declared_needs(&text).map(|n| n.to_string()),
            None => rows.iter().find(|r| &r.file_path == f && !r.needs.is_empty()).map(|r| r.needs.clone()),
        };
        if let Some(n) = needs {
            out.push((f.clone(), n));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// #4539 — is every file of a selection one the card run left to the nightly?
/// Then the lane was never selected and is not "ran nothing". An empty
/// selection is not "left to the nightly". Pure.
pub fn left_to_nightly(selected: &[String], nightly_only: &[(String, String)]) -> bool {
    !selected.is_empty() && selected.iter().all(|f| nightly_only.iter().any(|(n, _)| n == f))
}

/// #4539 — the one line a card run prints for what it left to the nightly,
/// outside the verdict: never a failure, never UNMEASURED, never silence.
pub fn nightly_only_report(files: &[(String, String)]) -> String {
    if files.is_empty() {
        return "0 tests run nightly only".to_string();
    }
    let names: Vec<String> = files.iter().map(|(f, n)| format!("{f} (needs: {n})")).collect();
    format!("{} tests run nightly only: {}", files.len(), names.join(", "))
}
include!("../../shared/crate_dirs.rs");
include!("suite_header.rs");
include!("../../shared/target_seed.rs");
include!("../../shared/build_bundle.rs"); // #5060
include!("../../shared/pkg_json.rs"); // #5060 a TS unit's package name

/// #3821 — the diff-scoped TEST plan. Some(units) = scoped (possibly empty:
/// an asset-only diff runs nothing); None = FULL fallback (unmapped file,
/// empty diff, or forced) — the caller logs the reason and runs the legacy
/// widened plan. Same core as werk-build's scoping, so what a diff can affect
/// is one answer asked twice.
/// #4169 — the same scoping call, but the FULL reason is returned instead of
/// collapsed into None. `Ok(units)` = scoped; `Err(reason)` = FULL, where the
/// reason is "forced", "empty-diff", or "unmapped:<file>". The caller refuses
/// on the last of those: an unmapped path is a data defect, and widening a card
/// to the whole tree hides it (#4166 — 314 units, 61 minutes, none of the nine
/// failures belonged to that card).
pub fn scoped_test_reason(
    changed: &[String],
    units: &[ScopeUnit],
    edges: &[(String, String)],
) -> Result<Vec<ScopeUnit>, String> {
    let force_full = std::env::var("WERK_TEST_FULL").map(|v| v == "1").unwrap_or(false);
    match scope_unit_names(changed, units, edges, force_full) {
        ScopeVerdict::Scoped(names) => Ok(
            units.iter().filter(|u| names.contains(&u.name)).cloned().collect(),
        ),
        ScopeVerdict::Full(reason) => Err(reason),
    }
}

/// #4466 — true when `text` names `file` as a whole path: the next character
/// cannot continue a path segment, so naming `scripts/cost-metrics` is not
/// naming `scripts/cost-metrics.json`.
pub fn text_names_path(text: &str, file: &str) -> bool {
    text.match_indices(file).any(|(i, _)| {
        !text[i + file.len()..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    })
}

/// #4466 — a changed file is tested by the suites that name it. 14 cards in 26
/// days were refused for an unmapped path, and each was "fixed" by adding the
/// path to scope_irrelevant or moving the file into a skipped folder — so an
/// edited script, hook or config ran NO suite at all, whatever the comments
/// said about coverage pulling suites in. Here every changed non-suite file
/// brings in each suite (`suites` = (path, text)) that names it. A file that
/// belongs to no unit but is named by a suite is covered by those suites and
/// no longer refused; one that no suite names stays in the diff and is refused
/// as unmapped, exactly as before.
pub fn expand_by_naming_suites(
    changed: &[String],
    suites: &[(String, String)],
    units: &[ScopeUnit],
    edges: &[(String, String)],
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let push = |v: &mut Vec<String>, s: &str| {
        if !v.iter().any(|x| x == s) {
            v.push(s.to_string());
        }
    };
    for f in changed {
        if is_test_suite_path(f) {
            push(&mut out, f);
            continue;
        }
        let naming: Vec<&String> = suites
            .iter()
            .filter(|(p, text)| p != f && text_names_path(text, f))
            .map(|(p, _)| p)
            .collect();
        for s in &naming {
            push(&mut out, s);
        }
        let unmapped = matches!(
            scope_unit_names(std::slice::from_ref(f), units, edges, false),
            ScopeVerdict::Full(r) if r == format!("unmapped:{f}")
        );
        if !(unmapped && !naming.is_empty()) {
            push(&mut out, f);
        }
    }
    out
}

/// #3892 — the runner hands every spawned suite a self-contained world so a
/// lazy subprocess test resolving a prod surface lands in a tempdir instead
/// of a MEMBRANE REFUSED panic in the werk log. Three misdiagnoses in 48h
/// came from those panic lines outshouting the fatal step (Wren on #3863,
/// Kade twice on #3884) — and they appeared in GREEN runs too.
///
/// Deliberately NOT overridden (the membrane's teeth stay in):
/// - FUSEKI_URL — integration tests gate on RUN_LIVE_INTEGRATION explicitly
/// - CHORUS_HOME — redirecting it re-homes far more than test writes
/// - RoleState — has no override by design; touching it must stay loud
pub fn suite_world_env(tmp: &str) -> Vec<(String, String)> {
    vec![
        ("CHORUS_LOG_FILE".into(), format!("{tmp}/chorus.log")),
        ("CHORUS_SESSIONS_DIR".into(), format!("{tmp}/sessions")),
        ("CHORUS_DB_PATH".into(), format!("{tmp}/index.db")),
        ("CHORUS_LANCE_DIR".into(), format!("{tmp}/lance")),
        ("CHORUS_MESSAGES_DB".into(), format!("{tmp}/messages.db")),
        // #4152 — the werk lane's bats spawn set this seam (#4136) but the
        // nightly's bats spawn goes through here and did not, so a nightly
        // suite driving the real `cards` CLI wrote briefs into a LIVE role dir
        // (2026-09-12 09:56, roles/kade/briefs, Wren's drift audit red).
        ("CARDS_BRIEFS_ROOT".into(), format!("{tmp}/briefs")),
        // #3995 — the HTTP lane: the membrane guards stores via env seams, but a
        // suite POSTing to a live service walks around it (a werk-demo e2e paged
        // Jeff's live Clearing twice, 2026-08-23). Dead-port every outbound-HTTP
        // seam: 127.0.0.1:9 (discard) refuses instantly, so a leaky suite fails
        // loudly instead of speaking with the team's live voice. Genuinely-live
        // integration tests gate via RUN_LIVE_INTEGRATION and set their own URLs.
        // #4515 — every nudge goes through `chorus-hook-shim nudge-send` now
        // (werk-demo, ops-nudge, the tool): dead-port its pulse seam, so a suite
        // can never send a live nudge.
        ("CHORUS_PULSE_URL".into(), "http://127.0.0.1:9/api/nudge".into()),
        ("CHORUS_BRIDGE_URL".into(), "http://127.0.0.1:9/api/message".into()),
        // #4005 — PULSE_URL escaped #3995's cage: a spawned Clearing forwards
        // Jeff-input to it, defaulting to the LIVE pulse :3475, so a test marker
        // reached Jeff's session 12h after the cage landed. Same dead port.
        ("PULSE_URL".into(), "http://127.0.0.1:9".into()),
        // #4039 — ops-nudge was the last uncaged outbound (alert-delivery-test.sh
        // and chorus-health paged Jeff from inside every daily run). Since #4515
        // it sends through nudge-send, so CHORUS_PULSE_URL above cages it too.
    ]
}

#[cfg(test)]
mod scope_unclaimed_4198 {
    // #4198 — 54 paths were refused at a card's test step in 28 days (90
    // refusals, 37 cards). These are the classes that still ran nothing or
    // refused when checked on 2026-10-12 against the live tree.
    use super::{scoped_test_reason, ScopeUnit};

    fn units() -> Vec<ScopeUnit> {
        vec![
            ScopeUnit { name: "athena-gen".into(), dir: "designing/services/athena-gen".into() },
            ScopeUnit { name: "chorus-crawl".into(), dir: "platform/services/chorus-crawl".into() },
            ScopeUnit { name: "platform/api".into(), dir: "platform/api".into() },
            ScopeUnit { name: "ui-flows".into(), dir: "proving/flows".into() },
        ]
    }
    fn scope(f: &str) -> Result<Vec<String>, String> {
        scoped_test_reason(&[f.to_string()], &units(), &[]).map(|v| v.into_iter().map(|u| u.name).collect())
    }

    #[test]
    fn a_crates_lockfile_runs_that_crate_even_under_designing() {
        // ran nothing before: designing/ was an irrelevant directory
        assert_eq!(scope("designing/services/athena-gen/Cargo.lock"), Ok(vec!["athena-gen".to_string()]));
    }

    #[test]
    fn a_test_fixture_runs_the_crate_it_feeds() {
        // ran nothing before: .txt was an irrelevant extension
        assert_eq!(scope("platform/services/chorus-crawl/tests/fixtures/infra-4485/df-bedroom.txt"), Ok(vec!["chorus-crawl".to_string()]));
    }

    #[test]
    fn a_units_prose_still_runs_nothing() {
        // the fix must not widen: a README inside a unit is not a test input
        assert_eq!(scope("platform/api/README.md"), Ok(vec![]));
        assert_eq!(scope("platform/services/chorus-crawl/NOTES.txt"), Ok(vec![]));
    }

    #[test]
    fn the_playwright_config_runs_the_ui_flows() {
        assert_eq!(scope("playwright.config.cjs"), Ok(vec!["ui-flows".to_string()]));
    }

    #[test]
    fn negative_proof_a_path_in_no_class_still_refuses_by_name() {
        assert_eq!(scope("zz-nowhere/some.bin"), Err("unmapped:zz-nowhere/some.bin".to_string()));
    }
}

#[cfg(test)]
mod scope_vcs_metadata_4173 {
    use super::{expand_by_naming_suites, is_test_suite_path, scope_irrelevant, scoped_test_reason, text_names_path, ScopeUnit};

    #[test]
    fn git_metadata_never_widens_a_card_to_the_whole_tree() {
        assert!(scope_irrelevant(".gitignore"));
        assert!(scope_irrelevant("platform/.gitattributes"));
        assert!(scope_irrelevant(".metadata_never_index")); // #4285: a Spotlight marker, not a build input
        let units = vec![ScopeUnit { name: "werk-test".into(), dir: "platform/services/werk-test".into() }];
        let changed = vec![".gitignore".to_string(), "platform/services/werk-test/src/lib.rs".to_string()];
        assert_eq!(
            scoped_test_reason(&changed, &units, &[]),
            Ok(vec![ScopeUnit { name: "werk-test".into(), dir: "platform/services/werk-test".into() }])
        );
    }

    #[test]
    fn a_changed_suite_runs_itself_instead_of_nothing() {
        // Silas, 2026-09-14: "I overshot from not-a-build-input to
        // not-worth-running." A suite under platform/tests/ used to be
        // scope_irrelevant, so editing a test ran no test at all.
        assert!(!scope_irrelevant("platform/tests/4173-crawler-retirement.bats"));
        assert!(is_test_suite_path("platform/tests/4173-crawler-retirement.bats"));
        assert!(is_test_suite_path("proving/scripts/tests/test-enrichment-write-fileInDomain.sh"));
        let units = vec![ScopeUnit {
            name: "platform/tests/4173-crawler-retirement.bats".into(),
            dir: "platform/tests/4173-crawler-retirement.bats".into(),
        }];
        let got = scoped_test_reason(
            &["platform/tests/4173-crawler-retirement.bats".to_string()],
            &units,
            &[],
        )
        .expect("a changed suite is mapped");
        assert_eq!(got.len(), 1);
    }

    // NEGATIVE PROOF (Silas's ask): widening the suite rule must not turn a
    // real source change into a suite-only run. A changed crate still pulls its
    // declared dependents in, and a doc still runs nothing.
    #[test]
    fn negative_proof_a_changed_source_still_pulls_its_dependents_and_a_doc_still_runs_nothing() {
        let units = vec![
            ScopeUnit { name: "chorus-oidc".into(), dir: "platform/services/chorus-oidc".into() },
            ScopeUnit { name: "athena-make".into(), dir: "platform/services/athena-make".into() },
        ];
        let edges = vec![("chorus-oidc".to_string(), "athena-make".to_string())];
        let got = scoped_test_reason(
            &["platform/services/chorus-oidc/src/oidc.rs".to_string()],
            &units,
            &edges,
        )
        .unwrap();
        let mut names: Vec<&str> = got.iter().map(|u| u.name.as_str()).collect();
        names.sort();
        assert_eq!(names, vec!["athena-make", "chorus-oidc"]);
        // a suite path is not a licence for every .sh: a plain script is not a suite
        assert!(!is_test_suite_path("platform/scripts/chorus-werk"));
        assert!(!is_test_suite_path("designing/docs/x.md"));
        assert!(scope_irrelevant("designing/docs/x.md"));
    }

    #[test]
    fn a_source_included_shared_file_scopes_to_the_crates_that_include_it() {
        let units = vec![
            ScopeUnit { name: "werk-test".into(), dir: "platform/services/werk-test".into() },
            ScopeUnit { name: "werk-build".into(), dir: "platform/services/werk-build".into() },
            ScopeUnit { name: "werk-pull".into(), dir: "platform/services/werk-pull".into() },
        ];
        let edges = vec![
            ("platform/services/shared/scope_units.rs".to_string(), "werk-test".to_string()),
            ("platform/services/shared/scope_units.rs".to_string(), "werk-build".to_string()),
            ("platform/services/shared/failure_class.rs".to_string(), "werk-pull".to_string()),
        ];
        let got = scoped_test_reason(
            &["platform/services/shared/scope_units.rs".to_string()],
            &units,
            &edges,
        )
        .expect("a source-included file is mapped, not a data defect");
        let names: Vec<&str> = got.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, vec!["werk-test", "werk-build"]);
    }

    // NEGATIVE PROOF: the per-file provider must actually separate the shared
    // files. One provider name for the whole directory would drag werk-pull in
    // here too, and a shared file nothing includes must still refuse by name
    // rather than scope to nothing.
    #[test]
    fn negative_proof_shared_files_do_not_share_one_scope_and_an_unincluded_one_refuses() {
        let units = vec![
            ScopeUnit { name: "werk-test".into(), dir: "platform/services/werk-test".into() },
            ScopeUnit { name: "werk-pull".into(), dir: "platform/services/werk-pull".into() },
        ];
        let edges = vec![
            ("platform/services/shared/scope_units.rs".to_string(), "werk-test".to_string()),
            ("platform/services/shared/failure_class.rs".to_string(), "werk-pull".to_string()),
        ];
        let got = scoped_test_reason(
            &["platform/services/shared/scope_units.rs".to_string()],
            &units,
            &edges,
        )
        .unwrap();
        assert_eq!(got.iter().map(|u| u.name.as_str()).collect::<Vec<_>>(), vec!["werk-test"]);
        assert_eq!(
            scoped_test_reason(
                &["platform/services/shared/target_repo.rs".to_string()],
                &units,
                &edges
            ),
            Err("unmapped:platform/services/shared/target_repo.rs".to_string())
        );
    }

    /// #4333 — editing the contract inventory runs the suite that proves it,
    /// instead of refusing the run as unmapped.
    #[test]
    fn the_contract_inventory_runs_its_own_suite_not_an_unmapped_refusal() {
        let units = vec![ScopeUnit { name: "werk-test".into(), dir: "platform/services/werk-test".into() }];
        let changed = vec!["platform/config/werk-code-contract.tsv".to_string()];
        assert_eq!(scoped_test_reason(&changed, &units, &[]), Ok(vec![]));
        // NEGATIVE PROOF: another file in platform/config is still unmapped
        assert_eq!(
            scoped_test_reason(&["platform/config/no-suite-names-this.tsv".to_string()], &units, &[]),
            Err("unmapped:platform/config/no-suite-names-this.tsv".to_string())
        );
    }

    /// #4389 — a git hook change runs the suites that name it; it is not refused.
    #[test]
    fn a_hook_change_runs_its_suites_not_an_unmapped_refusal() {
        let units = vec![ScopeUnit { name: "werk-test".into(), dir: "platform/services/werk-test".into() }];
        let changed = vec!["platform/hooks/pre-commit".to_string()];
        assert_eq!(scoped_test_reason(&changed, &units, &[]), Ok(vec![]));
        // NEGATIVE PROOF: a path outside platform/hooks is still refused by name
        assert_eq!(
            scoped_test_reason(&["platform/hookshot/x.rs".to_string()], &units, &[]),
            Err("unmapped:platform/hookshot/x.rs".to_string())
        );
    }

    fn suites_4463() -> Vec<(String, String)> {
        vec![
            ("platform/tests/4463-cost-metrics.bats".into(),
             "SCRIPT=\"$ROOT/platform/scripts/cost-metrics\"\nCOST_CONFIG=\"$ROOT/platform/config/cost.json\"".into()),
            ("platform/tests/other.bats".into(), "run platform/scripts/cards view 1".into()),
        ]
    }

    /// #4466 — a config file no unit claims, named by a suite, runs that suite.
    #[test]
    fn an_unmapped_file_named_by_a_suite_runs_that_suite() {
        let units = vec![ScopeUnit { name: "werk-test".into(), dir: "platform/services/werk-test".into() }];
        let changed = vec!["platform/config/cost.json".to_string()];
        let expanded = expand_by_naming_suites(&changed, &suites_4463(), &units, &[]);
        assert_eq!(expanded, vec!["platform/tests/4463-cost-metrics.bats".to_string()]);
        assert!(scoped_test_reason(&expanded, &units, &[]).is_ok());
        // NEGATIVE PROOF: a config file no suite names is still refused by name
        let lone = vec!["platform/config/no-suite-names-this.tsv".to_string()];
        let expanded = expand_by_naming_suites(&lone, &suites_4463(), &units, &[]);
        assert_eq!(
            scoped_test_reason(&expanded, &units, &[]),
            Err("unmapped:platform/config/no-suite-names-this.tsv".to_string())
        );
    }

    /// #4466 — an edited script used to run nothing (platform/scripts/ is on the
    /// irrelevant list); now the suites that name it run.
    #[test]
    fn an_edited_script_runs_the_suites_that_name_it() {
        let units: Vec<ScopeUnit> = vec![];
        let changed = vec!["platform/scripts/cost-metrics".to_string()];
        let expanded = expand_by_naming_suites(&changed, &suites_4463(), &units, &[]);
        assert!(expanded.contains(&"platform/tests/4463-cost-metrics.bats".to_string()));
        // NEGATIVE PROOF: naming is whole-path — the suite naming cards does not
        // name cards-sync, and nothing names it, so it brings in no suite
        let other = vec!["platform/scripts/cards-sync".to_string()];
        assert_eq!(
            expand_by_naming_suites(&other, &suites_4463(), &units, &[]),
            vec!["platform/scripts/cards-sync".to_string()]
        );
    }

    #[test]
    fn naming_is_whole_path() {
        assert!(text_names_path("x $ROOT/platform/scripts/cost-metrics\" y", "platform/scripts/cost-metrics"));
        assert!(!text_names_path("platform/scripts/cost-metrics.json", "platform/scripts/cost-metrics"));
        assert!(!text_names_path("platform/scripts/cost-metrics-old", "platform/scripts/cost-metrics"));
    }

    // NEGATIVE PROOF: the addition must not blunt the unmapped refusal it sits
    // inside. A file that really can change build output still forces FULL and
    // still names itself — otherwise this entry would be a hole, not a mapping.
    #[test]
    fn negative_proof_a_real_source_file_outside_every_unit_still_refuses_by_name() {
        let units = vec![ScopeUnit { name: "werk-test".into(), dir: "platform/services/werk-test".into() }];
        assert_eq!(
            scoped_test_reason(&["Cargo.toml".to_string()], &units, &[]),
            Err("unmapped:Cargo.toml".to_string())
        );
        assert!(!scope_irrelevant("Cargo.toml"));
        // and a path merely CONTAINING the name is not git's metadata
        assert!(!scope_irrelevant("platform/services/gitignore-parser/src/lib.rs"));
    }
}

#[cfg(test)]
mod suite_world_tests {
    use super::suite_world_env;

    /// #3995 negative proof (#3734): under the suite world, an HTTP POST to the
    /// seam URL must REFUSE — the violation state (a suite reaching a live
    /// service) is shown unreachable, not assumed.
    /// #4005 — the cage must cover EVERY outbound seam a spawned suite can
    /// reach, not most of them: PULSE_URL was missing and a marker walked into
    /// Jeff's live session 12h after #3995. Negative proof: the seam value is
    /// a dead port AND a POST to it refuses.
    #[test]
    fn pulse_seam_is_caged_and_refuses() {
        let env = suite_world_env("/tmp/w");
        let pulse = env.iter().find(|(k, _)| k == "PULSE_URL")
            .expect("PULSE_URL must be in the suite world (#4005)").1.clone();
        assert!(pulse.starts_with("http://127.0.0.1:9"), "dead port, not live pulse: {pulse}");
        assert!(!pulse.contains("3475"), "the LIVE pulse must never be the suite-world default");
        let rc = std::process::Command::new("curl")
            .args(["-s", "-m", "2", "-X", "POST", &format!("{pulse}/api/jeff-input"), "-d", "{}"])
            .status()
            .expect("curl spawns");
        assert!(!rc.success(), "POST to the suite-world pulse seam must refuse — else a test can page Jeff");
    }

    #[test]
    fn http_seams_are_dead_ported_and_refuse() {
        let env = suite_world_env("/tmp/w");
        let nudge = env.iter().find(|(k, _)| k == "CHORUS_PULSE_URL").expect("nudge seam present").1.clone();
        assert!(nudge.starts_with("http://127.0.0.1:9/"), "dead port, not a live default: {nudge}");
        let rc = std::process::Command::new("curl")
            .args(["-s", "-m", "2", "-X", "POST", &nudge, "-d", "{}"])
            .status()
            .expect("curl spawns");
        assert!(!rc.success(), "POST to the suite-world nudge seam must refuse (got success — a suite could page Jeff)");

    }

    #[test]
    fn overridable_surfaces_point_into_the_tempdir() {
        let env = suite_world_env("/tmp/w");
        let keys: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        for k in ["CHORUS_LOG_FILE", "CHORUS_SESSIONS_DIR", "CHORUS_DB_PATH", "CHORUS_LANCE_DIR", "CHORUS_MESSAGES_DB"] {
            assert!(keys.contains(&k), "missing {k}");
        }
        // #3995 — path seams live in the tempdir; the HTTP seams are dead-ports,
        // not paths. Every value is one or the other, nothing may point at prod.
        assert!(
            env.iter().all(|(_, v)| v.starts_with("/tmp/w/") || v.starts_with("http://127.0.0.1:9")),
            "{env:?}"
        );
    }

    #[test]
    fn membrane_teeth_stay_negative_proof() {
        // #3734 — the surfaces whose refusal must SURVIVE this change are
        // provably absent from the override set.
        let env = suite_world_env("/tmp/w");
        for k in ["FUSEKI_URL", "CHORUS_HOME"] {
            assert!(!env.iter().any(|(key, _)| key == k), "{k} must not be overridden");
        }
    }
}

// ── #3912 phase 1 — jest selection from the registry ────────────────────────
// Jeff: "pipelines that pull registered tests." The jest leg stops running
// whole packages from TS_PACKAGES; it runs the REGISTERED unit-layer test
// files that cover the diff. Mechanical coverage comes from jest's own
// import graph (--findRelatedTests); the registry is the authority on what
// is a unit test at all. Selection = related ∩ registered(unit).
//
// Fallback contract (AC): registry unreachable → FULL package run, loudly
// labeled — never a silent narrow. Under-selection is the failure the
// negative fixture guards: a test registered as covering a changed file's
// domain must appear when jest names it related.

/// Structural TS-package resolution — NO hardcoded list (TS_PACKAGES is the
/// surface this phase retires): the package is the path prefix before the
/// first `tests/` or `src/` segment. `directing/clearing/tests/x.test.ts` →
/// `directing/clearing`. Registry rows always carry such paths.
pub fn ts_package_of(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split('/').collect();
    let cut = parts.iter().position(|s| *s == "tests" || *s == "src")?;
    if cut == 0 {
        return None;
    }
    Some(parts[..cut].join("/"))
}

/// One selected jest invocation: package dir + the test files to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JestSelection {
    pub package: String,
    pub test_files: Vec<String>,
}

/// Intersect jest-related test files with the registry's unit-layer rows.
/// `related` are repo-relative test file paths (from --findRelatedTests
/// --listTests, normalized). Returns per-package selections, deterministic
/// order. Files jest names related but the registry doesn't know stay OUT of
/// the selection — they surface via the undeclared-gap channel instead of
/// silently riding (registration is the contract, #3190 tagging rule).
pub fn jest_selection(rows: &[TestRow], related: &[String]) -> Vec<JestSelection> {
    let registered_unit: std::collections::BTreeSet<&str> = rows
        .iter()
        .filter(|r| r.pyramid_layer == "unit")
        .map(|r| r.file_path.as_str())
        .collect();
    let mut by_pkg: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for f in related {
        if !registered_unit.contains(f.as_str()) {
            continue;
        }
        if let Some(p) = ts_package_of(f) {
            by_pkg.entry(p).or_default().push(f.clone());
        }
    }
    by_pkg
        .into_iter()
        .map(|(package, mut test_files)| {
            test_files.sort();
            test_files.dedup();
            JestSelection { package, test_files }
        })
        .collect()
}

/// The fallback decision, typed so the label can't be forgotten: a selection
/// plan is either Selected (registry answered) or FullFallback with the
/// REASON the registry could not be honored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JestPlan {
    Selected(Vec<JestSelection>),
    FullFallback { reason: String },
}

/// Build the jest plan: registry rows present → selection (possibly empty —
/// an empty selection is a VALID answer meaning no registered unit test
/// covers the diff); rows absent/unfetchable → full fallback, reason carried.
pub fn jest_plan(rows_fetched: bool, rows: &[TestRow], related: &[String]) -> JestPlan {
    if !rows_fetched {
        return JestPlan::FullFallback {
            reason: "registry unreachable — running FULL jest per affected package (loud fallback, #3912)".to_string(),
        };
    }
    JestPlan::Selected(jest_selection(rows, related))
}

#[cfg(test)]
mod jest_selection_3912 {
    use super::*;

    fn row(f: &str, layer: &str) -> TestRow {
        TestRow { file_path: f.into(), covers: "messages".into(), pyramid_layer: layer.into(), hermeticity: String::new(), test_concern: String::new(), needs: String::new() }
    }

    #[test]
    fn selection_is_related_intersect_registered_unit() {
        let rows = vec![
            row("directing/clearing/tests/tiles.test.ts", "unit"),
            row("directing/clearing/tests/room.e2e.test.ts", "e2e"),
        ];
        let related = vec![
            "directing/clearing/tests/tiles.test.ts".to_string(),
            "directing/clearing/tests/room.e2e.test.ts".to_string(), // e2e: not unit-layer
            "directing/clearing/tests/unregistered.test.ts".to_string(), // unknown to registry
        ];
        let sel = jest_selection(&rows, &related);
        assert_eq!(sel.len(), 1);
        assert_eq!(sel[0].package, "directing/clearing");
        assert_eq!(sel[0].test_files, vec!["directing/clearing/tests/tiles.test.ts"]);
    }

    #[test]
    fn under_selection_negative_proof() {
        // #3734 — the guarded condition: a registered unit test jest names
        // related MUST be selected. If this assertion can pass with the file
        // absent, the selector is under-selecting and the gate is hollow.
        let rows = vec![row("directing/clearing/tests/spine-tail.test.ts", "unit")];
        let related = vec!["directing/clearing/tests/spine-tail.test.ts".to_string()];
        let sel = jest_selection(&rows, &related);
        assert!(
            sel.iter().any(|s| s.test_files.iter().any(|f| f.ends_with("spine-tail.test.ts"))),
            "known covering test was dropped: under-selection"
        );
    }

    #[test]
    fn registry_unreachable_is_loud_full_fallback() {
        let plan = jest_plan(false, &[], &[]);
        match plan {
            JestPlan::FullFallback { reason } => assert!(reason.contains("registry unreachable")),
            _ => panic!("must fall back FULL when registry is unreachable"),
        }
    }

    #[test]
    fn empty_selection_is_a_valid_answer_not_a_fallback() {
        let rows = vec![row("directing/clearing/tests/tiles.test.ts", "unit")];
        let plan = jest_plan(true, &rows, &[]);
        assert_eq!(plan, JestPlan::Selected(vec![]));
    }
}

#[cfg(test)]
mod ts_packages_retirement_3912 {
    /// #3912 retirement gate — the SELECTION path must stay free of the
    /// hardcoded TS_PACKAGES list (the five-drifting-lists disease). This
    /// reads the crate's own source: the jest-selection region (from
    /// `pub fn ts_package_of` to the end of `jest_plan`) may not reference
    /// TS_PACKAGES. If someone re-couples selection to the list, this goes
    /// RED — and if the region markers are renamed it fails LOUDLY on the
    /// missing marker rather than passing vacuously (#3734).
    #[test]
    fn jest_selection_region_never_consults_ts_packages() {
        let src = include_str!("lib.rs");
        let start = src.find("pub fn ts_package_of").expect("region start marker missing — retirement gate must fail loud, not vacuously");
        let end = src[start..].find("mod jest_selection_3912").map(|i| start + i).expect("region end marker missing — retirement gate must fail loud, not vacuously");
        let region = &src[start..end];
        assert!(
            !region.contains("TS_PACKAGES"),
            "jest selection re-coupled to TS_PACKAGES — the retired list is back"
        );
    }
}

// ---------------------------------------------------------------------------
// #3917 — the bats/script blind spot.
//
// Before this, `affected_units` recognised exactly two shapes: a Rust crate and
// a TS package. A card whose whole diff was `platform/tests/*.bats` and
// `platform/scripts/*.sh` therefore selected ZERO units and the blocking gate
// exited 0 — not because nothing needed running, but because nothing could be
// seen. #3915's own land proved it: five bats suites fixing nightly reds landed
// under a green `werk-test: no-affected-units`.
// ---------------------------------------------------------------------------

/// #4138 — a path on the diff that is no longer in the tree was DELETED. It is
/// not a unit to run: bats on a missing file prints "does not exist" and the
/// suite reads FAIL, so a retired test read as a red land (run 4138-…-23,
/// 2026-09-10: 14 units green, 2 deleted suites "failed"). Deleted paths are
/// reported by the caller, never selected. `exists` is injected so the rule is
/// provable without a filesystem.
pub fn split_deleted(changed: &[String], exists: impl Fn(&str) -> bool) -> (Vec<String>, Vec<String>) {
    changed.iter().cloned().partition(|f| exists(f))
}

#[cfg(test)]
mod deleted_paths_4138 {
    use super::*;

    #[test]
    fn present_paths_are_kept_and_deleted_paths_are_set_aside() {
        let changed: Vec<String> = ["platform/scripts/deep-health.sh", "platform/tests/deep-health.bats"]
            .iter().map(|s| s.to_string()).collect();
        let (present, deleted) = split_deleted(&changed, |f| f.ends_with(".sh"));
        assert_eq!(present, vec!["platform/scripts/deep-health.sh".to_string()]);
        assert_eq!(deleted, vec!["platform/tests/deep-health.bats".to_string()]);
    }

    /// NEGATIVE PROOF (#3734): the two states this exists to separate. Unfiltered,
    /// the deleted suite IS selected (the red we saw); filtered, it is not.
    #[test]
    fn a_deleted_bats_suite_is_selected_without_the_filter_and_not_with_it() {
        let changed: Vec<String> = vec!["platform/tests/deep-health.bats".to_string()];
        let none = std::collections::HashMap::new();
        let before = domain_selection(&changed, &none, &[]);
        assert!(before.tests.contains_key("platform/tests/deep-health.bats"),
            "control: without the filter the deleted suite is selected — otherwise this proof is hollow");
        let (present, deleted) = split_deleted(&changed, |_| false);
        assert_eq!(deleted.len(), 1);
        assert!(domain_selection(&present, &none, &[]).tests.is_empty(), "a deleted suite must never be selected");
    }

    #[test]
    fn nothing_deleted_changes_nothing() {
        let changed: Vec<String> = vec!["a".into(), "b".into()];
        let (present, deleted) = split_deleted(&changed, |_| true);
        assert_eq!(present, changed);
        assert!(deleted.is_empty());
    }
}

/// Is this changed path a bats suite?
pub fn is_bats_suite(path: &str) -> bool {
    path.starts_with("platform/tests/") && path.ends_with(".bats")
}

// ── #4419 — a card runs the tests that exercise what it changed ──────────────
//
// The import-graph lane above keeps unit-layer files only, so an integration
// test in a changed package never ran in the werk; the nightly found it hours
// after the land (#4353 → domain-page, #4417 → tunnel-auth). This lane runs
// every registered test, any layer, that exercises a changed file. Jeff,
// 2026-10-06, replayed on #4438 (33 exercising tests vs 834 in their domains):
// the card runs the exercising tests; the nightly runs everything.

/// A domain as a bare name: an IRI's fragment, or the name itself.
pub fn norm_domain(s: &str) -> String {
    s.trim().rsplit('#').next().unwrap_or("").trim().to_string()
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DomainSelection {
    /// the domains the selected tests cover (reported, not expanded)
    pub domains: std::collections::BTreeSet<String>,
    /// selected test file → why ("changed" or "exercises <file>")
    pub tests: std::collections::BTreeMap<String, String>,
    /// changed files no registered test exercises: named, and refused inside a unit
    pub untagged: Vec<String>,
    /// changed file → the tests that exercise it
    pub exercisers: std::collections::BTreeMap<String, Vec<String>>,
}

/// `exercisers`: changed non-test file → the registered tests that exercise it
/// (`exercisers_of`). A changed test runs itself.
pub fn domain_selection(
    changed: &[String],
    exercisers: &std::collections::HashMap<String, Vec<String>>,
    rows: &[TestRow],
) -> DomainSelection {
    let mut sel = DomainSelection::default();
    let covers = |t: &str| rows.iter().find(|r| r.file_path == t).map(|r| norm_domain(&r.covers)).filter(|d| !d.is_empty());
    for f in changed {
        // #4419 — a NEW test the registry has not crawled yet is still a test.
        if rows.iter().any(|r| &r.file_path == f) || is_card_test(f) {
            sel.tests.insert(f.clone(), "changed".to_string());
            // a test with no runner of its own runs through the suite that runs it
            for t in exercisers.get(f).map(|v| v.as_slice()).unwrap_or(&[]) {
                sel.tests.entry(t.clone()).or_insert_with(|| format!("runs {f}"));
            }
            continue;
        }
        let ex = exercisers.get(f).map(|v| v.as_slice()).unwrap_or(&[]);
        if ex.is_empty() {
            sel.untagged.push(f.clone());
        }
        for t in ex {
            sel.tests.entry(t.clone()).or_insert_with(|| format!("exercises {f}"));
        }
    }
    sel.domains = sel.tests.keys().filter_map(|t| covers(t)).collect();
    sel.exercisers = exercisers.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    sel
}

// ── #3931 — the selection is VISIBLE: what ran, and why each thing ran ───────
//
// The runner used to print a count ("3 registered unit test file(s) cover the
// diff") — nobody could see whether it selected the RIGHT three. This record
// names every selected file with its reason, and names a fallback's reason in
// the same shape, so an under-selection is inspectable from the record alone.

/// One line of selection evidence: test file + why it was chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionDetail {
    pub file: String,
    pub reason: String, // "related-file+registered" | "full-fallback: <why>"
}

/// Flatten a jest plan into its per-file evidence. Pure — the emit site just
/// serializes this. A Selected plan yields one row per file (the only path
/// into a selection today is jest --findRelatedTests ∩ registry, so the
/// reason is uniform); a FullFallback yields ONE row with the fallback reason
/// so the record never reads as "nothing happened".
pub fn selection_details(plan: &JestPlan) -> Vec<SelectionDetail> {
    match plan {
        JestPlan::Selected(sels) => sels
            .iter()
            .flat_map(|s| s.test_files.iter().map(|f| SelectionDetail {
                file: f.clone(),
                reason: "related-file+registered".to_string(),
            }))
            .collect(),
        JestPlan::FullFallback { reason } => vec![SelectionDetail {
            file: "*".to_string(),
            reason: format!("full-fallback: {}", reason),
        }],
    }
}

#[cfg(test)]
mod selection_visibility_tests {
    use super::*;

    #[test]
    fn selected_plan_names_every_file_with_its_reason() {
        let plan = JestPlan::Selected(vec![JestSelection {
            package: "platform/api".into(),
            test_files: vec!["platform/api/tests/a.test.ts".into(), "platform/api/tests/b.test.ts".into()],
        }]);
        let d = selection_details(&plan);
        assert_eq!(d.len(), 2);
        assert!(d.iter().all(|r| r.reason == "related-file+registered"));
        assert!(d.iter().any(|r| r.file.ends_with("a.test.ts")));
    }

    #[test]
    fn fallback_names_its_reason_never_empty() {
        // NEGATIVE PROOF (#3734): the failure mode this exists for is a record
        // that reads as empty when the runner actually ran EVERYTHING. A
        // fallback must produce a row carrying why.
        let plan = JestPlan::FullFallback { reason: "tests-domain-unreachable".into() };
        let d = selection_details(&plan);
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].file, "*");
        assert!(d[0].reason.contains("tests-domain-unreachable"));
    }

    #[test]
    fn empty_selection_is_a_valid_visible_answer() {
        // Zero files selected is an ANSWER (no registered unit test covers the
        // diff) — the record is empty-by-truth, distinct from fallback.
        let d = selection_details(&JestPlan::Selected(vec![]));
        assert!(d.is_empty());
    }
}

#[cfg(test)]
mod test_result_clock_tests {
    use super::*;

    #[test]
    fn boston_clock_handles_both_offsets() {
        // 2026-01-15 12:00 UTC → EST (-05:00) 07:00
        assert_eq!(boston_offset_iso(1768478400000), "2026-01-15T07:00:00-05:00");
        // 2026-07-15 12:00 UTC → EDT (-04:00) 08:00
        assert_eq!(boston_offset_iso(1784116800000), "2026-07-15T08:00:00-04:00");
    }
}

/// #3919 — the registered files whose tests DECLARE needs-stack hermeticity.
/// Deduped + sorted so lane exclusions are deterministic.
pub fn needs_stack_files(rows: &[TestRow]) -> std::collections::BTreeSet<String> {
    rows.iter()
        .filter(|r| r.hermeticity == "needs-stack")
        .map(|r| r.file_path.clone())
        .collect()
}

/// #4238 — the count across EVERY lane, not just jest.
///
/// `selected_needs_stack` reads one lane's file list, so a card whose units are
/// Rust crates or bats suites hands it an empty set and it falls back to the
/// whole unit. That is how Silas's #4229 was told "498 needs-stack tests ran"
/// when 75 did, and how he then told Jeff the six minutes were the integration
/// lane. The fix is per-lane, because the lanes differ in kind:
///
/// - a TS package the jest lane NARROWED runs exactly the files it named
/// - every other unit (cargo crate, bats suite) runs whole, so its needs-stack
///   rows are all selected
///
/// `narrowed` is the packages the jest lane narrowed; `chosen` is the files it
/// named inside them.
pub fn needs_stack_in_selection(
    rows: &[TestRow],
    narrowed: &[String],
    chosen: &std::collections::BTreeSet<String>,
    in_units: &dyn Fn(&str) -> bool,
) -> usize {
    rows.iter()
        .filter(|r| r.hermeticity == "needs-stack" && in_units(&r.file_path))
        .filter(|r| {
            match narrowed.iter().find(|p| r.file_path.starts_with(&format!("{p}/"))) {
                Some(_) => chosen.contains(&r.file_path),
                None => true,
            }
        })
        .count()
}

/// #4236 — the integration line when the run selected no needs-stack test at
/// all. Not a skip and not a failure to run: the diff simply covered none.
pub fn integration_report_none_selected(registered_in_unit: usize) -> String {
    format!(
        "integration: none selected — the diff covers no needs-stack test (the unit registers {registered_in_unit})"
    )
}

/// #3919 — the ONE line the summary prints for the integration tier. A skip is
/// a typed, counted state ("SKIPPED (stack-down: …)"), never silence and never
/// a pass; zero registered needs-stack tests is its own explicit state (#3443).
pub fn integration_report(count: usize, stack_down: Option<&str>) -> String {
    match (count, stack_down) {
        (0, _) => "integration: none registered needs-stack for this diff".to_string(),
        (n, Some(down)) => format!(
            "integration: SKIPPED (stack-down: {}) — {} registered needs-stack test(s) NOT run; typed skip, counted, not a verdict", down, n),
        (n, None) => format!("integration: {} needs-stack test(s) ran with the live stack", n),
    }
}

/// #4140 — what one probe saw. `Down` is a service saying no (refused, or a
/// non-2xx answer); `Unmeasurable` is a service that did not answer in time.
/// On 2026-09-11 08:20 one `curl --max-time 3` with no retry read a busy
/// athena-make (serving a 20s ledger page) as DOWN and 1,484 needs-stack
/// tests were skipped as if the stack were off. Busy and off are different
/// states and the run must say which it saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeState { Up, Down, Unmeasurable }

/// curl exit 28 = operation timed out. Exit 0 with a 2xx/3xx code = up. Anything
/// else (7 refused, 22 = `-f` on a 4xx/5xx, 52 empty reply, …) = down.
pub fn classify_probe(curl_exit: i32, http_code: &str) -> ProbeState {
    if curl_exit == 28 {
        return ProbeState::Unmeasurable;
    }
    let code: u16 = http_code.trim().parse().unwrap_or(0);
    if curl_exit == 0 && (200..400).contains(&code) { ProbeState::Up } else { ProbeState::Down }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StackState { Up, Down(String), Unmeasurable(String) }

/// The stack verdict from named probes with what each saw. A refused service
/// is the typed SKIP (#3919); a service that only timed out is UNMEASURABLE —
/// the tier is not run, and the run is not green for it. Down wins when both
/// are present: a refused service is a fact, a slow one is a question.
pub fn stack_state(probes: &[(&str, ProbeState, String)]) -> StackState {
    let down: Vec<String> = probes.iter()
        .filter(|(_, st, _)| *st == ProbeState::Down)
        .map(|(n, _, saw)| format!("{}: {}", n, saw)).collect();
    if !down.is_empty() {
        return StackState::Down(down.join(", "));
    }
    let slow: Vec<String> = probes.iter()
        .filter(|(_, st, _)| *st == ProbeState::Unmeasurable)
        .map(|(n, _, saw)| format!("{}: {}", n, saw)).collect();
    if !slow.is_empty() {
        return StackState::Unmeasurable(slow.join(", "));
    }
    StackState::Up
}

/// #4140 — the integration line when the stack could not be measured. Not the
/// typed skip: nothing said the stack was off, so this row is UNMEASURED on the
/// nightly page, never quiet.
pub fn integration_report_unmeasurable(count: usize, saw: &str) -> String {
    format!(
        "integration: UNMEASURABLE (stack probe timed out — {}) — {} registered needs-stack test(s) NOT run; the stack was not shown down, so this run is not green for them",
        saw, count
    )
}

/// #4139 — the post-run line. `integration_report` announces the plan (and the
/// typed SKIP when the stack is down); this one says what the run actually
/// produced. On 2026-09-10 the plan line read "1484 needs-stack test(s) ran"
/// while platform/api's 266 had not run since 09-07 (#4111 selected the
/// hermetic project unconditionally). Zero executed with a live stack is a
/// failure to run, named as such, never a quiet zero.
pub fn integration_measured_report(registered: usize, executed: usize) -> String {
    if executed == 0 && registered > 0 {
        format!(
            "integration: 0 ran of {} registered needs-stack test(s) — NOT run; the stack was up, so a lane dropped the tier",
            registered
        )
    } else {
        format!("integration: {} ran of {} registered needs-stack test(s) (live stack)", executed, registered)
    }
}

/// #4160 — the order the nightly runs test types in: Jeff's note of
/// 2026-09-12 (coverage, lint, security, unit, integration, ui, perf) with the
/// types it did not name slotted where they belong. `unclassified` runs last.
pub const STAGE_ORDER: [&str; 13] = [
    "coverage", "lint", "smoke", "security", "unit", "contract", "integration",
    "fitness", "bdd", "e2e", "ui", "perf", "unclassified",
];

/// #4540 — the type order as the model holds it (TestType rows, typeOrder),
/// handed to the lane in this env as `a,b,c`. Wren 10-16: "the queue order
/// still comes from the model (a swap in the model changes the run order)".
pub const TYPE_ORDER_ENV: &str = "WERK_TEST_TYPE_ORDER";

/// The model's order when it names every stage exactly once; `None` when it
/// names an unknown type, misses one, or names one twice, so the caller says
/// so out loud and runs the built-in order.
pub fn order_from_model(names: &[String]) -> Option<Vec<&'static str>> {
    let mut out: Vec<&'static str> = Vec::new();
    for n in names {
        let s = STAGE_ORDER.iter().copied().find(|s| s == n)?;
        if out.contains(&s) {
            return None;
        }
        out.push(s);
    }
    (out.len() == STAGE_ORDER.len()).then_some(out)
}

/// The type names in order from the store's `?label ?order` TSV (labels may
/// be typed literals); rows that do not parse are dropped, never guessed.
pub fn type_order_of_tsv(tsv: &str) -> Vec<String> {
    let mut rows: Vec<(u32, String)> = tsv.lines().skip(1).filter_map(|l| {
        let (a, b) = l.split_once('\t')?;
        let label = a.trim().trim_matches('"').split("\"^^").next()?.trim_matches('"').to_string();
        let order: u32 = b.trim().trim_matches('"').split("\"^^").next()?.trim_matches('"').parse().ok()?;
        Some((order, label))
    }).collect();
    rows.sort();
    rows.into_iter().map(|(_, l)| l).collect()
}

/// The order this run uses: the model's from the env, else the built-in.
pub fn stage_order() -> Vec<&'static str> {
    std::env::var(TYPE_ORDER_ENV).ok()
        .map(|v| v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect::<Vec<_>>())
        .and_then(|n| order_from_model(&n))
        .unwrap_or_else(|| STAGE_ORDER.to_vec())
}

#[cfg(test)]
mod type_order_4540 {
    use super::*;
    fn v(xs: &[&str]) -> Vec<String> { xs.iter().map(|x| x.to_string()).collect() }

    #[test]
    fn the_models_order_is_the_run_order() {
        let mut swapped: Vec<String> = v(&STAGE_ORDER);
        swapped.swap(4, 6); // unit <-> integration
        let got = order_from_model(&swapped).unwrap();
        assert_eq!(got[4], "integration");
        assert_eq!(got[6], "unit");
    }

    /// NEGATIVE PROOF: an unknown, missing or doubled type is not an order.
    #[test]
    fn negative_proof_a_partial_or_bad_model_order_is_refused() {
        let mut short = v(&STAGE_ORDER);
        short.pop();
        assert!(order_from_model(&short).is_none(), "a missing type");
        let mut bad = v(&STAGE_ORDER);
        bad[0] = "coverag".into();
        assert!(order_from_model(&bad).is_none(), "an unknown type");
        let mut twice = v(&STAGE_ORDER);
        twice[1] = "coverage".into();
        assert!(order_from_model(&twice).is_none(), "a doubled type");
    }
}

/// #4160 — stages the outer legs already cover (coverage, lint, eslint, smoke
/// run before the runner; daemons + duration are perf lines after it). An
/// empty runner stage for one of these is not "absent".
pub const LEG_COVERED_STAGES: [&str; 4] = ["coverage", "lint", "smoke", "perf"];

/// #4160 — a row's test type, from #4162's testType as the fetch split it
/// (concern ui/perf/security, else layer), `unclassified` when neither.
pub fn row_type(r: &TestRow) -> &str {
    if !r.test_concern.is_empty() {
        &r.test_concern
    } else if !r.pyramid_layer.is_empty() {
        &r.pyramid_layer
    } else {
        "unclassified"
    }
}

/// #4160 — the stage a file suite (bats/sh/feature/py) runs in: the type its
/// registered rows carry; a file with no typed row falls back on its kind
/// (.feature is bdd, a unittest file is unit), else `unclassified`.
pub fn file_suite_stage(suite: &str, rows: &[TestRow]) -> String {
    let typed = rows
        .iter()
        .filter(|r| r.file_path == suite)
        .map(row_type)
        .find(|t| *t != "unclassified");
    match typed {
        Some(t) => t.to_string(),
        None if is_feature_suite(suite) => "bdd".to_string(),
        None if is_unittest_suite(suite) => "unit".to_string(),
        None => "unclassified".to_string(),
    }
}

/// #4160 — a crate's integration-test binaries (`tests/<stem>.rs`) whose rows
/// are typed something other than unit, as (stem, type). They run in their
/// own type's stage; the crate's unit run excludes them.
pub fn crate_binary_types(krate: &str, rows: &[TestRow]) -> Vec<(String, String)> {
    let prefix = format!("{}/tests/", crate_home(krate));
    let mut out: Vec<(String, String)> = Vec::new();
    for r in rows {
        let Some(stem) = r.file_path.strip_prefix(&prefix).and_then(|x| x.strip_suffix(".rs")) else { continue };
        if stem.contains('/') {
            continue;
        }
        let t = row_type(r);
        if t == "unit" || t == "unclassified" {
            continue;
        }
        if !out.iter().any(|(s, _)| s == stem) {
            out.push((stem.to_string(), t.to_string()));
        }
    }
    out.sort();
    out
}

/// #4160 — one stage's work: cargo items are `crate` (its unit run) or
/// `crate#stem` (one typed test binary); npm items are `pkg` or
/// `pkg#integration` (a jest package's integration project run apart).
/// #4540 — which stages a queue run takes: `perf` (perf only) or `queue`
/// (every stage but perf). Unset: every stage.
pub const STAGES_ENV: &str = "WERK_TEST_STAGES";

pub fn stage_picked(pick: &str, stage: &str) -> bool {
    match pick {
        "perf" => stage == "perf",
        "queue" => stage != "perf",
        _ => true,
    }
}

#[cfg(test)]
mod stage_picked_4540 {
    use super::stage_picked;
    #[test]
    fn the_queue_takes_every_stage_but_perf_and_perf_takes_only_perf() {
        assert!(stage_picked("queue", "unit") && stage_picked("queue", "ui") && !stage_picked("queue", "perf"));
        assert!(stage_picked("perf", "perf") && !stage_picked("perf", "unit"));
        // NEGATIVE PROOF: an unknown pick drops nothing, never everything
        assert!(stage_picked("", "unit") && stage_picked("bogus", "perf"));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagePlan {
    pub stage: &'static str,
    pub cargo: Vec<String>,
    pub npm: Vec<String>,
    pub files: Vec<String>,
}

impl StagePlan {
    pub fn is_empty(&self) -> bool {
        self.cargo.is_empty() && self.npm.is_empty() && self.files.is_empty()
    }
}

/// #4160 — every unit placed in its type's stage, stages in STAGE_ORDER.
/// `split_pkgs` are jest packages with a hermetic/integration project pair;
/// their integration run is planned only when `integration_on` (the stack is
/// up). `security_pkgs` are packages whose rows are typed security.
pub fn plan_stages(
    crates: &[String],
    ts_pkgs: &[String],
    files: &[String],
    rows: &[TestRow],
    split_pkgs: &[String],
    security_pkgs: &std::collections::BTreeSet<String>,
    integration_on: bool,
) -> Vec<StagePlan> {
    // #4540 — the model's type order (TestType rows) when the run was handed one
    let mut plans: Vec<StagePlan> = stage_order()
        .iter()
        .map(|s| StagePlan { stage: s, cargo: Vec::new(), npm: Vec::new(), files: Vec::new() })
        .collect();
    let at = |plans: &mut Vec<StagePlan>, t: &str| -> usize {
        plans.iter().position(|p| p.stage == t).unwrap_or(plans.len() - 1)
    };
    for c in crates {
        let i = at(&mut plans, "unit");
        plans[i].cargo.push(c.clone());
        for (stem, t) in crate_binary_types(c, rows) {
            let i = at(&mut plans, &t);
            plans[i].cargo.push(format!("{}#{}", c, stem));
        }
    }
    for p in ts_pkgs {
        let t = if security_pkgs.contains(p) { "security" } else { "unit" };
        let i = at(&mut plans, t);
        plans[i].npm.push(p.clone());
        if split_pkgs.contains(p) && integration_on {
            let i = at(&mut plans, "integration");
            plans[i].npm.push(format!("{}#integration", p));
        }
    }
    for f in files {
        let t = file_suite_stage(f, rows);
        let i = at(&mut plans, &t);
        plans[i].files.push(f.clone());
    }
    plans
}

/// #4160 — a runner stage with nothing registered, said out loud: never a
/// green row, never silence (AC5).
pub fn nightly_stage_absent_line(stage: &str) -> String {
    // #4925 — `unclassified` is the one stage whose emptiness is the goal: no
    // registered test is missing its type. That is a measured zero, not an absence,
    // and as a skip it held every clean run at "1 skipped suite". Every other empty
    // stage still says ABSENT.
    if stage == "unclassified" {
        return "nightly-unit|unclassified|stage:unclassified|pass|0 pass, 0 fail (none unclassified — every registered test has a type)".to_string();
    }
    format!(
        "nightly-unit|{}|stage:{}|skip|0 pass, 0 fail (ABSENT — no registered {} tests this run)",
        stage, stage, stage
    )
}

/// #4160 — the ui lane's verdict from playwright's output (was all_scope's
/// leg_ui; the ui lane now runs inside the runner, in its type's stage).
/// No summary is UNMEASURED, never pass.
pub fn ui_lane_verdict(rc: i32, out: &str) -> (&'static str, String) {
    match parse_playwright_summary(out) {
        None => ("unmeasured", format!(
            "0 pass, 0 fail (UNMEASURED — playwright produced no summary, rc={}: {})", rc,
            out.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().chars().take(120).collect::<String>())),
        Some((passed, failed)) if failed > 0 || rc != 0 => {
            let first = playwright_failure_lines(out).into_iter().take(3).collect::<Vec<_>>().join("; ");
            ("fail", format!("{} pass, {} fail (rc={}) {}", passed, failed, rc, first))
        }
        Some((passed, _)) => ("pass", format!("{} pass, 0 fail ({} skipped)", passed, parse_playwright_skipped(out))),
    }
}

/// #4160 — nextest restricted to the named test binaries (`--test <stem>`),
/// plus the usual quarantine exclusions.
pub fn nextest_run_args_bins(quarantined: &[&str], bins: &[&str], threads: Option<usize>) -> Vec<String> {
    let mut v = nextest_run_args_threads(quarantined, &[], threads);
    for b in bins {
        v.push("--test".to_string());
        v.push(b.to_string());
    }
    v
}

#[cfg(test)]
mod stages_4160 {
    use super::*;

    fn row(fp: &str, layer: &str, concern: &str) -> TestRow {
        TestRow { file_path: fp.into(), covers: "tests".into(), pyramid_layer: layer.into(),
            hermeticity: String::new(), test_concern: concern.into(), needs: String::new() }
    }

    /// NEGATIVE PROOF (AC5): rows registered out of type order still plan in
    /// Jeff's order — perf and security first in the registry, security then
    /// unit then … then perf in the plan.
    #[test]
    fn out_of_order_rows_plan_in_spec_order() {
        let rows = vec![
            row("platform/tests/p.bats", "", "perf"),
            row("platform/tests/s.bats", "", "security"),
            row("platform/tests/u.bats", "unit", ""),
            row("platform/tests/i.bats", "integration", ""),
            row("platform/tests/features/seeds/x.feature", "bdd", ""),
        ];
        let files: Vec<String> = rows.iter().map(|r| r.file_path.clone()).collect();
        let plan = plan_stages(&[], &[], &files, &rows, &[], &Default::default(), true);
        let order: Vec<&str> = plan.iter().filter(|p| !p.is_empty()).map(|p| p.stage).collect();
        assert_eq!(order, vec!["security", "unit", "integration", "bdd", "perf"]);
        // every stage is present in the plan, empty or not, in STAGE_ORDER
        assert_eq!(plan.iter().map(|p| p.stage).collect::<Vec<_>>(), STAGE_ORDER.to_vec());
    }

    /// NEGATIVE PROOF (AC5): an empty stage is ABSENT, a skip line that says
    /// so — not a pass, not a missing row.
    #[test]
    fn an_empty_stage_says_absent_not_pass() {
        let l = nightly_stage_absent_line("security");
        assert!(l.starts_with("nightly-unit|security|stage:security|skip|"), "{l}");
        assert!(l.contains("ABSENT"), "{l}");
        assert!(!l.contains("|pass|"), "{l}");
    }

    /// AC1: a crate's typed test binaries run in their own stage; its unit run stays in unit.
    #[test]
    fn crate_binaries_run_in_their_own_type_stage() {
        let rows = vec![
            row("platform/services/athena-make/src/lib.rs", "unit", ""),
            row("platform/services/athena-make/tests/live_serve.rs", "integration", ""),
            row("platform/services/athena-make/tests/sec.rs", "", "security"),
            row("platform/services/athena-make/tests/units.rs", "unit", ""),
        ];
        let plan = plan_stages(&["athena-make".to_string()], &[], &[], &rows, &[], &Default::default(), true);
        let get = |s: &str| plan.iter().find(|p| p.stage == s).unwrap().cargo.clone();
        assert_eq!(get("unit"), vec!["athena-make"]);
        assert_eq!(get("integration"), vec!["athena-make#live_serve"]);
        assert_eq!(get("security"), vec!["athena-make#sec"]);
    }

    /// AC3: platform/api runs twice — hermetic in unit, its integration project
    /// in integration — and the integration run is not planned with the stack down.
    #[test]
    fn a_split_jest_package_runs_unit_and_integration_apart() {
        let pk = vec!["platform/api".to_string(), "platform/pulse".to_string()];
        let split = vec!["platform/api".to_string()];
        let plan = plan_stages(&[], &pk, &[], &[], &split, &Default::default(), true);
        let get = |s: &str| plan.iter().find(|p| p.stage == s).unwrap().npm.clone();
        assert_eq!(get("unit"), vec!["platform/api", "platform/pulse"]);
        assert_eq!(get("integration"), vec!["platform/api#integration"]);
        let down = plan_stages(&[], &pk, &[], &[], &split, &Default::default(), false);
        assert!(down.iter().find(|p| p.stage == "integration").unwrap().npm.is_empty());
    }

    #[test]
    fn file_suites_fall_back_by_kind_then_unclassified() {
        assert_eq!(file_suite_stage("platform/tests/features/a/b.feature", &[]), "bdd");
        assert_eq!(file_suite_stage("platform/tests/test_x.py", &[]), "unit");
        assert_eq!(file_suite_stage("platform/tests/y.bats", &[]), "unclassified");
    }

    /// (moved with the ui lane from all_scope's lanes_4278 test)
    #[test]
    fn ui_verdict_fails_on_a_failure_and_never_passes_on_silence() {
        let out = "  \u{2718}  1 [chromium] \u{203a} login-journey.spec.cjs:9:3 \u{203a} signs in\n  1 failed\n  94 passed (1.2m)\n";
        assert_eq!(ui_lane_verdict(1, out).0, "fail");
        // NEGATIVE PROOF: no summary at all is UNMEASURED, not pass
        assert_eq!(ui_lane_verdict(1, "Error: no tests found\n").0, "unmeasured");
        let (v, s) = ui_lane_verdict(0, "  95 passed (2.0m)\n");
        assert_eq!(v, "pass");
        assert!(s.starts_with("95 pass, 0 fail"), "{s}");
    }

    #[test]
    fn staged_items_print_under_their_stage() {
        assert_eq!(stage_item_label("integration", "cargo", "chorus-crawl#live_serve"),
            ("integration".to_string(), "platform/services/chorus-crawl/tests/live_serve.rs".to_string()));
        assert_eq!(stage_item_label("integration", "npm", "platform/api#integration"),
            ("integration".to_string(), "platform/api".to_string()));
        assert_eq!(stage_item_label("unit", "cargo", "chorus-crawl"), ("cargo".to_string(), "chorus-crawl".to_string()));
    }

    /// AC3 — platform/api's two projects run as two rows: the unit stage
    /// names hermetic, the integration stage names integration.
    #[test]
    fn a_staged_jest_run_names_its_project() {
        assert_eq!(jest_project_args_for(true, true, Some("hermetic")), vec!["--selectProjects", "hermetic"]);
        assert_eq!(jest_project_args_for(true, true, Some("integration")), vec!["--selectProjects", "integration"]);
        // NEGATIVE PROOF: unstaged keeps #4139's rule — flag on is both projects at once
        assert!(jest_project_args_for(true, true, None).is_empty());
        // a package with no projects never gets a --selectProjects it would ignore
        assert!(jest_project_args_for(false, true, Some("hermetic")).is_empty());
    }

    #[test]
    fn nextest_bins_selects_named_binaries() {
        let a = nextest_run_args_bins(&[], &["live_serve"], None);
        assert!(a.windows(2).any(|w| w[0] == "--test" && w[1] == "live_serve"), "{a:?}");
    }
}

/// #4139 — jest project selection. platform/api declares `hermetic` and
/// `integration` projects; bare jest runs both, and the integration project
/// without RUN_INTEGRATION fails 150 cases (#4111). #4111's answer was to
/// select hermetic always, which dropped the integration tier from the nightly
/// too. The flag decides: integration on → bare jest (both projects);
/// integration off → hermetic only. No projects → nothing to select.
pub fn jest_project_args(has_hermetic_project: bool, run_integration: bool) -> Vec<String> {
    if has_hermetic_project && !run_integration {
        vec!["--selectProjects".to_string(), "hermetic".to_string()]
    } else {
        Vec::new()
    }
}

/// #4160 — a staged run names its project: the unit stage runs `hermetic`,
/// the integration stage runs `integration`, each as its own row. A package
/// with no projects ignores the name (bare jest is its whole suite).
pub fn jest_project_args_for(has_hermetic_project: bool, run_integration: bool, project: Option<&str>) -> Vec<String> {
    match project {
        Some(p) if has_hermetic_project => vec!["--selectProjects".to_string(), p.to_string()],
        _ => jest_project_args(has_hermetic_project, run_integration),
    }
}

/// #4160 — the (kind, unit) a stage item prints under, on its plan line and
/// its unit line alike, so the never-ran fold joins the two. A typed crate
/// binary is named by its file and filed under its stage; a package's
/// integration run is the package under the `integration` kind.
pub fn stage_item_label(stage: &str, lane: &str, item: &str) -> (String, String) {
    match (lane, item.split_once('#')) {
        ("cargo", Some((c, stem))) => (stage.to_string(), format!("{}/tests/{}.rs", crate_home(c), stem)),
        (_, Some((p, _))) => (stage.to_string(), p.to_string()),
        (l, None) => (l.to_string(), item.to_string()),
    }
}

/// #3953 — the IN-RUN enforcement target (col3, only where declared). The
/// p95 column is the nightly drift ceiling; this is the gate werk-test holds
/// the phase to while running.
pub fn phase_target(tsv: &str, phase: &str) -> Option<f64> {
    tsv.lines()
        .filter_map(|l| {
            let mut it = l.split('\t');
            match (it.next(), it.next(), it.next()) {
                (Some(p), Some(_), Some(t)) if p.trim() == phase => {
                    t.split('#').next().unwrap_or("").trim().parse::<f64>().ok()
                }
                _ => None,
            }
        })
        .next()
}

/// #5098 AC4 — the budget table row a run is judged by: `test` for chorus, `test:<repo>` for a
/// product repo's run. A product with no row of its own is told so (None), never given chorus's.
pub fn test_budget(tsv: &str, repo: Option<&str>) -> Option<f64> {
    match repo {
        None => phase_target(tsv, "test"),
        Some(r) => phase_target(tsv, &format!("test:{r}")),
    }
}

/// #3953/#3955 — the budget verdict. Jeff's ruling (2026-08-21, after run 66
/// blocked a 1642-green suite at 701s): over-budget WARNS LOUDLY — spine event,
/// cost table, named number — but NEVER blocks a green run. "Let it run 10
/// minutes then fail" is the worst option of all; the fix for slow is faster
/// tests, not a wasted run. Some(text) = over-budget warning to shout; None = within.
pub fn budget_verdict(elapsed_s: f64, budget_s: f64) -> Option<String> {
    if elapsed_s <= budget_s {
        return None;
    }
    Some(format!(
        "!! budget-over: test phase took {:.1}s against the {:.0}s target — LOUD, not blocking          (Jeff 2026-08-21: a green run is never failed for being slow); the fix is faster selection",
        elapsed_s, budget_s))
}

/// #3953 — per-unit cost table, largest first: a red phase must point at the
/// unit that blew it, not shrug at the total.
pub fn unit_cost_report(costs: &[(String, f64)]) -> String {
    let mut sorted: Vec<&(String, f64)> = costs.iter().collect();
    sorted.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = String::from("per-unit cost (largest first):\n");
    for (name, secs) in sorted {
        out.push_str(&format!("   {:7.1}s  {}\n", secs, name));
    }
    out
}

/// #4454 — the playwright reporter that logs each spec case's start and end
/// to `$CHORUS_TEST_EVENTS`. Relative to the werk root, where playwright runs.
pub const PLAYWRIGHT_CASE_REPORTER: &str = "./proving/flows/lib/case-events-reporter.cjs";

/// #3920 — the registered browser-lane files (testConcern=ui), deduped+sorted.
pub fn ui_files(rows: &[TestRow]) -> std::collections::BTreeSet<String> {
    rows.iter()
        .filter(|r| r.test_concern == "ui")
        .map(|r| r.file_path.clone())
        .collect()
}

/// #5034 AC5 — the browser specs a card run plays: the registered ones, plus every
/// spec the card adds or changes under proving/flows that is still on disk. The
/// registry is the crawl of main, so before this a card's own new spec never ran
/// in its own test step: it was proven for the first time by the nightly after
/// the land. `exists` is relative to the werk root.
pub fn card_ui_files(rows: &[TestRow], changed: &[String], exists: &dyn Fn(&str) -> bool) -> std::collections::BTreeSet<String> {
    let mut out = ui_files(rows);
    out.extend(changed.iter()
        .filter(|f| f.starts_with("proving/flows/") && f.ends_with(".spec.cjs") && exists(f))
        .cloned());
    out
}

#[cfg(test)]
mod card_ui_files_5034 {
    use super::{card_ui_files, ui_lane_fires, TestRow};
    fn row(path: &str, concern: &str) -> TestRow {
        TestRow { file_path: path.into(), covers: String::new(), pyramid_layer: String::new(), hermeticity: String::new(), test_concern: concern.into(), needs: String::new() }
    }

    #[test]
    fn a_card_that_adds_a_spec_plays_it_in_its_own_test_step() {
        let rows = vec![row("proving/flows/tiles.spec.cjs", "ui"), row("platform/tests/x.bats", "")];
        let changed: Vec<String> = ["platform/api/public/athena/facets.js", "proving/flows/athena-domain-readable-5034.spec.cjs",
            "proving/flows/lib/athena-page-5034.cjs"].iter().map(|s| s.to_string()).collect();
        assert!(ui_lane_fires(&changed), "an athena page change fires the browser lane");
        let got = card_ui_files(&rows, &changed, &|_| true);
        assert!(got.contains("proving/flows/athena-domain-readable-5034.spec.cjs"), "{got:?}");
        assert!(got.contains("proving/flows/tiles.spec.cjs"), "registered specs still play");
        assert!(!got.contains("proving/flows/lib/athena-page-5034.cjs"), "a helper is not a spec");
        assert!(!got.contains("platform/tests/x.bats"), "only ui rows");
    }

    #[test]
    fn negative_proof_the_registry_alone_misses_the_cards_spec_and_a_deleted_spec_is_not_played() {
        let rows = vec![row("proving/flows/tiles.spec.cjs", "ui")];
        let changed = vec!["proving/flows/athena-domain-true-5034.spec.cjs".to_string(), "proving/flows/gone.spec.cjs".to_string()];
        // the old selection: registered rows only, so the card's own spec is absent
        assert!(!super::ui_files(&rows).contains("proving/flows/athena-domain-true-5034.spec.cjs"));
        let got = card_ui_files(&rows, &changed, &|f| !f.ends_with("gone.spec.cjs"));
        assert!(got.contains("proving/flows/athena-domain-true-5034.spec.cjs"));
        assert!(!got.contains("proving/flows/gone.spec.cjs"), "a deleted spec would make playwright find nothing");
    }
}

/// #3920 — surfaces whose diffs pay the browser lane: Clearing, the served
/// chorus pages, and the specs themselves. Anything else skips it — a browser
/// run on a Rust-only diff is pure cost.
pub fn ui_lane_fires(changed: &[String]) -> bool {
    const UI_SURFACES: [&str; 4] = [
        "directing/clearing/",
        "platform/api/public/",
        "platform/pages/",
        "proving/flows/",
    ];
    changed.iter().any(|f| UI_SURFACES.iter().any(|p| f.starts_with(p)))
}

/// #3920 — one workspace-level ui check, only when the lane fired AND ui tests
/// are registered. Zero registered = None (explicit absence, never vacuous).
pub fn ui_plan(fired: bool, registered: usize) -> Option<CheckKind> {
    if fired && registered > 0 { Some(CheckKind::UiFlows) } else { None }
}

/// #3920 — playwright's terminal summary: "N passed" / "M failed" lines.
/// None = no recognizable summary (crash before running — caller fails loud).
/// #4119 — what a playwright run that printed NO summary actually was.
///
/// Two very different things reach that branch and were reported as one word,
/// "crashed": a runner that fell over, and a run whose file filters matched no
/// spec at all, which playwright reports as `Error: No tests found.` and exits
/// non-zero. Silas's run 8 hit the second and read the verdict as the first, so
/// the ui-flows red sent a reader hunting a crash that never happened.
///
/// Both stay RED — a leg asked to run specs and running none is a real gap, and
/// a silent green here is what a filter typo would buy. What changes is that the
/// verdict NAMES which of the two states it is.
#[derive(Debug, PartialEq, Eq)]
pub enum PlaywrightNoSummary {
    /// the filters selected nothing — nothing ran, and nothing crashed
    SelectedNoSpec,
    /// the runner produced no summary for some other reason
    Crashed,
}

/// #4154 — the verdict for a playwright run that produced no summary.
/// `None` = UNMEASURED: the filters selected no spec, so nothing ran and nothing
/// crashed. That is not a failure — reporting it red made a run go red while the
/// product was untouched (Wren, 2026-09-12 20:14), which is the "a red must mean
/// the product broke" rule. A crash is still red: the runner fell over.
pub fn no_summary_verdict(kind: PlaywrightNoSummary) -> Option<bool> {
    match kind {
        PlaywrightNoSummary::SelectedNoSpec => None,
        PlaywrightNoSummary::Crashed => Some(false),
    }
}

pub fn classify_playwright_no_summary(out: &str) -> PlaywrightNoSummary {
    // playwright's own wording for an empty selection, matched case-insensitively
    // because the phrasing has moved between "No tests found" and "no tests found".
    let hay = out.to_lowercase();
    if hay.contains("no tests found") {
        PlaywrightNoSummary::SelectedNoSpec
    } else {
        PlaywrightNoSummary::Crashed
    }
}

pub fn parse_playwright_summary(out: &str) -> Option<(usize, usize)> {
    let mut passed: Option<usize> = None;
    let mut failed: usize = 0;
    for l in out.lines() {
        let t = l.trim();
        if let Some(rest) = t.split_whitespace().next() {
            if let Ok(n) = rest.parse::<usize>() {
                let words: Vec<&str> = t.split_whitespace().collect();
                if words.len() >= 2 {
                    if words[1].starts_with("passed") { passed = Some(n); }
                    if words[1].starts_with("failed") { failed = n; }
                }
            }
        }
    }
    passed.map(|p| (p, failed))
}

/// #4045 — the skipped count from a playwright summary ("4 skipped"). A skip is a
/// TYPED outcome the leg must count and print, not a pass: with no CLEARING_URL the
/// four clearing specs skip, and until a variant Clearing exists the leg covers
/// none of Clearing — the summary has to say so (Kade, 2026-09-02).
pub fn parse_playwright_skipped(out: &str) -> usize {
    out.lines()
        .filter_map(|l| {
            let w: Vec<&str> = l.trim().split_whitespace().collect();
            if w.len() >= 2 && w[1].starts_with("skipped") { w[0].parse::<usize>().ok() } else { None }
        })
        .max()
        .unwrap_or(0)
}

/// #3920 fold — the nightly's cargo lane plan: every Rust crate holding a
/// REGISTERED test. This IS the "full selection" — the registry is the one
/// selection engine; there is no glob fallback (a fallback would be the second
/// walker this fold retires).
pub fn nightly_cargo_crates(rows: &[TestRow]) -> Vec<String> {
    plan_units_from_rows(rows)
        .into_iter()
        .filter_map(|u| match u {
            TestUnit::RustCrate(c) => Some(c),
            _ => None,
        })
        .collect()
}

/// #3920 fold — one selection engine means the nightly REFUSES without the
/// model. Degrading to discovery globs would silently reintroduce the second
/// walker; a refused nightly is a red the morning read can see.
pub fn nightly_requires_model(plan_source: &str) -> bool {
    plan_source != "model"
}

/// #3974 — the generalized fold line: every lane (cargo/npm/bats) speaks the
/// same machine vocabulary to nightly-suites.sh. One verdict language, every
/// tier; the wrapper only translates, never judges.
pub fn nightly_lane_line(kind: &str, unit: &str, ok: bool, passed: usize, failed: usize, ns_skipped: usize) -> String {
    // #4063 — a line must never say pass while counting failures. On
    // 2026-09-02 03:00 directing/clearing folded as "pass|852 pass, 1 fail":
    // jest exited 0 (forceExit) while one case reported failed, and the
    // morning read had a red that named nothing. The verdict is the runner's
    // exit AND its own count — the two states stay separable (#3734).
    let verdict = if ok && failed == 0 { "pass" } else { "fail" };
    let skip = if ns_skipped > 0 {
        format!(", {} SKIPPED (stack-down, typed #3919)", ns_skipped)
    } else {
        String::new()
    };
    format!(
        "nightly-unit|{}|{}|{}|{} pass, {} fail{}",
        kind, unit, verdict, passed, failed, skip
    )
}

/// #4065 — a suite that exited 3 DECLINED to run here (#4004: a suite that
/// would boot out live agents refuses unattended). `run_bats_cases` records
/// that as one synthetic case marked "skip" and nothing else. Scoring that
/// case as a failure produced "pass | 0 pass, 1 fail" — the very contradiction
/// #3753 exists to flag — every night for test-product-membrane.sh.
pub fn is_self_refused(cases: &[(String, String)]) -> bool {
    !cases.is_empty() && cases.iter().all(|(n, r)| r == "skip" && n.starts_with("SELF-REFUSED rc=3"))
}

/// The lane line for a self-refused suite: verdict `skip`, counts 0/0, and a
/// parenthesised reason so nightly-suites.sh's UNMEASURED remap (#4009/#4013)
/// leaves it alone. Same vocabulary as `nightly_lane_line`; the wrapper counts
/// `skip` rows as skipped (#3557), never as red and never as green.
/// #4273 — a bats suite whose EVERY case said `# skip` ran and declined each
/// one (not built here, canonical store, no variant). It is not the rc=3
/// marker (`is_self_refused` stays exact — see its tests), but it is the same
/// state for the reader: nothing passed, nothing failed, and the suite said
/// why. Left alone it folded to a bare "0 pass, 0 fail" and the UNMEASURED
/// remap called it "suite produced no parseable output" — six suites a night
/// on 2026-09-22/23, each of which had printed a reason on every line.
pub fn is_all_skipped(cases: &[(String, String)]) -> bool {
    !cases.is_empty() && cases.iter().all(|(_, r)| r == "skip") && !is_self_refused(cases)
}

/// The first `# skip <reason>` a bats run printed, for the lane line.
pub fn first_skip_reason(tap: &str) -> Option<String> {
    tap.lines().find_map(|l| {
        let at = l.find(" # skip")?;
        let r = l[at + " # skip".len()..].trim();
        Some(if r.is_empty() { "no reason given".to_string() } else { r.to_string() })
    })
}

/// Lane line for an all-skipped suite: verdict `skip`, a parenthesised state
/// (so the UNMEASURED remap leaves it alone), the count and the suite's own
/// reason — a skipped row must say what it would have needed.
pub fn nightly_lane_line_all_skipped(kind: &str, unit: &str, skipped: usize, reason: &str) -> String {
    format!(
        "nightly-unit|{}|{}|skip|0 pass, 0 fail, {} skipped (ALL SKIPPED — {})",
        kind, unit, skipped, reason
    )
}

// ── #4537 — a lane that could not measure says so, with its reason ───────
//
// A missing tool, a build that cannot start, a script that is gone, a harness
// killed at its cap: none of these is the product breaking (no RED) and none
// is a pass (no silent green). The lane notes the reason here and answers
// "not red"; whoever ran the lane (the card loop, a nightly worker) takes the
// notes on the same thread and reports the unit UNMEASURED with them.

thread_local! {
    static LANE_UNMEASURED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// #4745 — tsc applies to a package that has a tsconfig.json. A package with a
/// test script but no TypeScript (platform/apps/sexuality-player: server.js, no
/// typescript dep) has nothing to typecheck, so its tsc lane is not "unmeasured".
pub fn tsc_applies(pkg_dir: &std::path::Path) -> bool {
    pkg_dir.join("tsconfig.json").is_file()
}

/// Note why this lane could not measure. Returns true (not red) so a lane can
/// `return werk_test::lane_unmeasured(…)`.
pub fn lane_unmeasured(reason: impl Into<String>) -> bool {
    LANE_UNMEASURED.with(|v| v.borrow_mut().push(reason.into()));
    true
}

/// Is a note waiting on this thread?
pub fn lane_unmeasured_pending() -> bool {
    LANE_UNMEASURED.with(|v| !v.borrow().is_empty())
}

/// Take this thread's notes (and clear them).
pub fn take_lane_unmeasured() -> Vec<String> {
    LANE_UNMEASURED.with(|v| std::mem::take(&mut *v.borrow_mut()))
}

/// #4537 — why a program could not run: "missing <tool>" when it is not
/// installed, else "<tool> did not start: <error>". Pure.
pub fn did_not_start(tool: &str, err: &std::io::Error) -> String {
    if err.kind() == std::io::ErrorKind::NotFound {
        format!("missing {}", tool)
    } else {
        format!("{} did not start: {}", tool, err)
    }
}

/// #4925 — a cargo build the BOX refused (it cannot write its target dir), as the
/// reason, from cargo's own output; None for anything else (a compile error stays red).
/// Measured 11-22 12:37: `werk-test lane --crate=pulse-api` from chorus-kade against
/// canonical read "fail, 0 pass, 0 fail" for `Permission denied (os error 13) at path
/// ".../target/chorus-kadeXXXX"`. Pure.
pub fn cargo_box_refusal(out: &str) -> Option<String> {
    out.lines().map(str::trim).find(|l| l.contains("Permission denied (os error 13)") || l.contains("Operation not permitted (os error 1)"))
        .map(|l| format!("build could not write its target: {}", l.chars().take(200).collect::<String>()))
}

/// #4537 — the failed bats cases whose failure is the membrane refusing a
/// production write (#3615), and how many failed for any other reason. A case
/// the membrane stopped measured nothing about the product: UNMEASURED, named.
/// Pure, over bats TAP output.
pub fn membrane_refused_cases(tap: &str) -> (Vec<String>, usize) {
    let mut refused = Vec::new();
    let mut other = 0usize;
    let mut current: Option<(String, bool)> = None;
    let mut close = |cur: &mut Option<(String, bool)>| {
        if let Some((name, hit)) = cur.take() {
            if hit { refused.push(name) } else { other += 1 }
        }
    };
    for l in tap.lines() {
        if let Some(rest) = l.strip_prefix("not ok ") {
            close(&mut current);
            let name = rest.split_once(' ').map(|(_, n)| n).unwrap_or("").trim();
            let name = name.split(" # ").next().unwrap_or(name);
            let name = name.rsplit_once(" in ").filter(|(_, t)| t.ends_with("ms")).map(|(n, _)| n).unwrap_or(name);
            current = Some((name.to_string(), false));
        } else if l.starts_with("ok ") || l.starts_with("1..") {
            close(&mut current);
        } else if l.contains("MEMBRANE REFUSED (#3615)") {
            if let Some((_, hit)) = current.as_mut() {
                *hit = true;
            }
        }
    }
    close(&mut current);
    (refused, other)
}

/// #4537 — one top-level string field of a JSON document ("target_directory"
/// in `cargo metadata`), without a JSON dependency. Pure.
pub fn json_str_field(json: &str, key: &str) -> Option<String> {
    let at = json.find(&format!("\"{}\":\"", key))? + key.len() + 4;
    let rest = &json[at..];
    let end = rest.find('"')?;
    Some(rest[..end].replace("\\/", "/").replace("\\\\", "\\"))
}

/// #4537 row 13 — set on the installed werk-test a stale slot copy hands the
/// run to, so the hand-off happens at most once.
pub const STALE_SLOT_ENV: &str = "WERK_TEST_STALE_SLOT_SKIPPED";

/// #4537 row 13 — a werk-test running from a role slot (`<role>-bin/`) that is
/// older than the installed one, on a card that does not build werk-test, is a
/// leftover (10-15: Abby's 15:40 slot copy kept refusing #4530 after #4536
/// landed). Returns the installed binary to hand the run to. Pure.
pub fn stale_slot_redirect(
    current: &std::path::Path,
    installed: &std::path::Path,
    already: bool,
    mtime: &dyn Fn(&std::path::Path) -> Option<std::time::SystemTime>,
) -> Option<std::path::PathBuf> {
    if already || current == installed {
        return None;
    }
    let in_slot = current.parent().and_then(|d| d.file_name()).and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with("-bin"));
    if !in_slot {
        return None;
    }
    match (mtime(current), mtime(installed)) {
        (Some(c), Some(i)) if c < i => Some(installed.to_path_buf()),
        _ => None,
    }
}

/// #4537 — a nightly unit that could not measure.
pub fn nightly_lane_line_unmeasured(kind: &str, unit: &str, reason: &str) -> String {
    format!("nightly-unit|{}|{}|unmeasured|0 pass, 0 fail (UNMEASURED — {})", kind, unit, reason)
}

pub fn nightly_lane_line_refused(kind: &str, unit: &str) -> String {
    format!(
        "nightly-unit|{}|{}|skip|0 pass, 0 fail (SELF-REFUSED rc=3 — suite declined to run here)",
        kind, unit
    )
}

/// #4063 — a red names its cases. "852 pass, 1 fail" sent Kade hunting a
/// suite that is green in a werk; the failing case was never printed because
/// it was unregistered and so never stored. Every failed case is named in
/// the lane output (the wrapper folds lines naming the unit into the
/// per-unit failure log and the SUITE reason), registered or not.
pub fn failed_case_lines(label: &str, cases: &[CaseResult]) -> Vec<String> {
    cases
        .iter()
        .filter(|c| c.result == "fail")
        .map(|c| format!("!! {} FAILED: {} :: {}", label, c.file_path, c.test_name))
        .collect()
}

/// #4063 — a NIGHTLY run from a werk root must not write the production test
/// ledger. On 2026-09-02 a proof run in kade-4063 posted 6,770 TestResult rows
/// to prod's tests domain in 20 minutes (#3722 isolated the log and the
/// nudges, never the writeback), so /test-run's "most recent stored run" became
/// a werk's. #4536 (Silas 07:55): a werk-root nightly is ALWAYS withheld — no
/// endpoint override. Prod answers on :3360, through the :3340 proxy and by
/// LAN name, so no list of prod URLs is complete; and nothing needs a werk
/// nightly to write. Card runs never write Test rows either (Loki only): a
/// branch's result is not the Test's latest. Only the canonical nightly writes.
pub fn nightly_writeback_withheld(root: &str) -> bool {
    root.contains("/chorus-werk/")
}

/// #4078 — count a lane's cases by what they ARE: pass / fail / skipped. For
/// days directing/clearing folded as "839 pass, 1 fail" with no failing test —
/// the 1 was a SKIPPED case, counted as failed because the count was
/// "everything that is not pass". A skip is not a red (#3734: the two states
/// must stay separable; a test.skip cannot make a night red).
pub fn case_counts<'a>(results: impl Iterator<Item = &'a str>) -> (usize, usize, usize) {
    let (mut passed, mut failed, mut skipped) = (0, 0, 0);
    for r in results {
        match r {
            "pass" => passed += 1,
            "fail" => failed += 1,
            _ => skipped += 1,
        }
    }
    (passed, failed, skipped)
}

/// #4078 — the fold line with case-level skips named: "N pass, M fail, K skipped".
/// The wrapper reads pass/fail by label, so the extra field is inert there and
/// visible to a reader; verdict stays exit-and-count (#4063).
pub fn nightly_lane_line_with_skips(kind: &str, unit: &str, ok: bool, passed: usize, failed: usize, skipped: usize, ns_skipped: usize) -> String {
    let line = nightly_lane_line(kind, unit, ok, passed, failed, ns_skipped);
    if skipped == 0 { return line; }
    // insert ", K skipped" right after "M fail"
    let needle = format!("{} fail", failed);
    match line.find(&needle) {
        Some(i) => format!("{}, {} skipped{}", &line[..i + needle.len()], skipped, &line[i + needle.len()..]),
        None => line,
    }
}

/// #4030 — the runner's PLAN, one line per unit, printed before any lane runs.
/// The wrapper (nightly-suites.sh `_never_ran_rows`) folds a planned unit that
/// never produced a `nightly-unit|` line into a red NEVER RAN row, so a lane
/// killed at its cap (2026-08-30 03:00: five npm packages and every bats suite
/// never ran, and the morning read said "3 red") can no longer read as clean.
/// Same kind vocabulary as `nightly_lane_line`, so the two lines join.
pub fn nightly_plan_line(kind: &str, unit: &str) -> String {
    format!("nightly-plan|{}|{}", kind, unit)
}

/// #4030 — how a capped child ended.
pub struct Finished {
    pub code: Option<i32>,
    pub success: bool,
    pub timed_out: bool,
    /// #4128 — what the unit left running in its process group after the
    /// leader exited, as "<command> (pid N, up <etime>)", reaped before return.
    pub strays: Vec<String>,
    /// #4128 — strays still alive after the reap (nothing the runner can do
    /// about them; named so they are found now, not with ps a week later).
    pub unreaped: Vec<String>,
}

/// #4030 — run a child to completion OR a wall-clock deadline, in its own
/// process group so the kill reaches every worker the child forked (jest's
/// workers, a suite's leaked server). The caller redirects output to FILES
/// first: the wait is on child exit, never on pipe-EOF (#4022 / TD-028).
/// On 2026-08-30 03:00 the `platform/api` jest sat two hours under
/// `cmd.output()` — no deadline at all — until the 7200s lane cap killed the
/// whole run, and five packages plus every bats suite never ran.
pub fn run_with_deadline(
    cmd: &mut std::process::Command,
    timeout: std::time::Duration,
) -> Result<Finished, String> {
    use std::os::unix::process::CommandExt;
    cmd.process_group(0);
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let pid = child.id();
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // #4128 — a leader that exits normally can leave its background
                // children in the group: 27 test-share-path-prefix runs from
                // 09-25 to 10-08 each left an http.server and a share guard
                // running for up to 17 days. Anything still in the group is a stray.
                let (strays, unreaped) = reap_group(pid);
                return Ok(Finished { code: status.code(), success: status.success(), timed_out: false, strays, unreaped });
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    kill_group(pid);
                    let _ = child.kill();
                    let _ = child.wait();
                    let unreaped = group_members(pid);
                    return Ok(Finished { code: None, success: false, timed_out: true, strays: Vec::new(), unreaped });
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// #4128 — the live members of process group `pgid`, as
/// "<command> (pid N, up <etime>)". Empty when the group is gone.
pub fn group_members(pgid: u32) -> Vec<String> {
    let out = std::process::Command::new("ps").args(["-axo", "pid=,pgid=,etime=,command="]).output();
    let Ok(out) = out else { return Vec::new() };
    let me = std::process::id();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (pid, g, etime) = (it.next()?, it.next()?, it.next()?);
            let cmd: Vec<&str> = it.collect();
            let pid: u32 = pid.parse().ok()?;
            (g.parse::<u32>().ok()? == pgid && pid != me).then(|| format!("{} (pid {}, up {})", cmd.join(" "), pid, etime))
        })
        .collect()
}

/// #4128 — kill whatever a finished unit left in its group; return
/// (what was there, what is still alive after the kill).
pub fn reap_group(pgid: u32) -> (Vec<String>, Vec<String>) {
    let strays = group_members(pgid);
    if strays.is_empty() {
        return (strays, Vec::new());
    }
    kill_group(pgid);
    std::thread::sleep(std::time::Duration::from_millis(200));
    (strays, group_members(pgid))
}

/// SIGKILL a whole process group (pgid == the leader's pid after
/// `process_group(0)`). `kill` runs as a subprocess: zero-dep (ADR-032 §1).
pub fn kill_group(pid: u32) {
    let _ = std::process::Command::new("kill")
        .args(["-9", &format!("-{}", pid)])
        .status();
}

/// #4030 — the per-unit wall cap for jest / npm-test units:
/// `WERK_TEST_UNIT_TIMEOUT` seconds, default 20 minutes. Jeff, 2026-08-29:
/// "20 min beats a reboot" — a unit that needs longer is a defect, not a wait.
pub fn unit_timeout() -> std::time::Duration {
    let secs: u64 = std::env::var("WERK_TEST_UNIT_TIMEOUT").ok()
        .and_then(|v| v.parse().ok()).unwrap_or(1200);
    std::time::Duration::from_secs(secs)
}

#[cfg(test)]
mod deadline_4030 {
    use super::*;

    /// Negative proof (#3734): the violating state — a unit that outlives its
    /// cap — is killed, along with the children it forked, inside the cap plus
    /// a small margin. Under `cmd.output()` this test would never return.
    #[test]
    fn a_unit_past_its_cap_is_killed_with_its_whole_process_group() {
        // #4030 reopen (Kade, 2026-10-12): a duration no other run uses. A plain
        // "sleep 600" matched another werk-test run's sleeps machine-wide, so two
        // overlapping runs read each other's live children as survivors.
        let nonce = format!("{}.{}", 600, std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos());
        let mut cmd = std::process::Command::new("bash");
        cmd.args(["-c", &format!("sleep {nonce} & sleep {nonce} & wait")])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let started = std::time::Instant::now();
        let fin = run_with_deadline(&mut cmd, std::time::Duration::from_secs(1)).expect("spawn");
        assert!(fin.timed_out, "the cap must fire");
        assert!(!fin.success);
        assert!(started.elapsed() < std::time::Duration::from_secs(10), "killed promptly, not at 600s");
        // the forked sleeps are gone too — a cap that only kills the leader
        // leaves jest workers pegging the box (the 2026-08-29 11:15 shape)
        std::thread::sleep(std::time::Duration::from_millis(300));
        let left = std::process::Command::new("pgrep").args(["-f", &format!("sleep {nonce}")]).output().expect("pgrep");
        assert!(
            String::from_utf8_lossy(&left.stdout).trim().is_empty(),
            "process group survivors: {}", String::from_utf8_lossy(&left.stdout)
        );
    }

    /// #4128 — a unit that EXITS NORMALLY but leaves a background child: the
    /// 27 test-share-path-prefix leftovers (09-25..10-08) were exactly this.
    /// The child is reaped and named. Negative proof: before the reap, the
    /// child is alive (the old code returned here and left it for days).
    #[test]
    fn a_unit_that_exits_leaving_a_child_has_the_child_reaped_and_named() {
        // a duration no other run uses, so pgrep sees only this test's child
        let nonce = format!("{}.{}", 700, std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos());
        let mut cmd = std::process::Command::new("bash");
        cmd.args(["-c", &format!("sleep {} & exit 0", nonce)])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let fin = run_with_deadline(&mut cmd, std::time::Duration::from_secs(10)).expect("spawn");
        assert!(fin.success && !fin.timed_out, "the unit itself passed");
        assert_eq!(fin.strays.len(), 1, "{:?}", fin.strays);
        assert!(fin.strays[0].contains(&format!("sleep {}", nonce)), "named: {:?}", fin.strays);
        assert!(fin.strays[0].contains("up "), "with its age: {:?}", fin.strays);
        assert!(fin.unreaped.is_empty(), "{:?}", fin.unreaped);
        let left = std::process::Command::new("pgrep").args(["-f", &format!("sleep {}", nonce)]).output().unwrap();
        assert!(String::from_utf8_lossy(&left.stdout).trim().is_empty(), "the child is gone");
    }

    #[test]
    fn group_members_sees_a_live_child_until_the_group_is_killed() {
        // the negative proof for reap_group: the state it exists to catch is reachable
        let nonce = format!("{}.{}", 701, std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos());
        use std::os::unix::process::CommandExt;
        let mut c = std::process::Command::new("bash");
        c.args(["-c", &format!("sleep {} & exit 0", nonce)]).process_group(0);
        let mut ch = c.spawn().unwrap();
        let pg = ch.id();
        ch.wait().unwrap();
        let before = group_members(pg);
        assert!(before.iter().any(|m| m.contains(&nonce)), "a leader's exit leaves the child alive: {:?}", before);
        let (strays, unreaped) = reap_group(pg);
        assert_eq!(strays.len(), 1);
        assert!(unreaped.is_empty());
        assert!(group_members(pg).is_empty());
    }

    /// A clean unit reports no strays.
    #[test]
    fn a_unit_with_no_children_reports_no_strays() {
        let mut ok = std::process::Command::new("true");
        let fin = run_with_deadline(&mut ok, std::time::Duration::from_secs(5)).expect("spawn");
        assert!(fin.strays.is_empty() && fin.unreaped.is_empty());
    }

    /// Control: a unit that finishes inside the cap reports its own exit.
    #[test]
    fn a_unit_inside_its_cap_reports_its_own_exit() {
        let mut ok = std::process::Command::new("true");
        let fin = run_with_deadline(&mut ok, std::time::Duration::from_secs(5)).expect("spawn");
        assert!(fin.success && !fin.timed_out && fin.code == Some(0));
        let mut bad = std::process::Command::new("bash");
        bad.args(["-c", "exit 3"]);
        let fin = run_with_deadline(&mut bad, std::time::Duration::from_secs(5)).expect("spawn");
        assert!(!fin.success && !fin.timed_out && fin.code == Some(3));
    }

    #[test]
    fn unit_timeout_defaults_to_twenty_minutes() {
        std::env::remove_var("WERK_TEST_UNIT_TIMEOUT");
        assert_eq!(unit_timeout(), std::time::Duration::from_secs(1200));
    }

}

/// #3974 — full-selection TS packages: every registered package holding tests.
pub fn nightly_ts_packages(rows: &[TestRow]) -> Vec<String> {
    plan_units_from_rows(rows)
        .into_iter()
        .filter_map(|u| match u {
            TestUnit::TsPackage(p) => Some(p),
            _ => None,
        })
        .collect()
}

/// #3974 — full-selection bats suites from the registry.
pub fn nightly_bats_suites(rows: &[TestRow]) -> Vec<String> {
    plan_units_from_rows(rows)
        .into_iter()
        .filter_map(|u| match u {
            TestUnit::BatsSuite(s) => Some(s),
            _ => None,
        })
        .collect()
}

/// #3974 — pass/fail counts from a shell suite's summary line
/// ("=== Results: N passed, M failed ===" — the consumer-parseable form every
/// test-*.sh emits). Shell scripts carry no per-case identities, so counts are
/// the honest grain; None = no parseable summary (caller fails loud on rc).
pub fn parse_shell_counts(out: &str) -> Option<(usize, usize)> {
    // #4131 — the harness's own summary shape wins over any other line that
    // happens to contain "Results:" (a scanner's stderr, a JSON key). On the
    // 2026-09-09 12:12 run test-security-scan.sh printed "=== Results: 2
    // passed, 0 failed ===" and the nightly still scored it 0/0 UNMEASURED.
    for l in out.lines().rev() {
        if let Some(rest) = l.trim().strip_prefix("=== Results:") {
            let nums: Vec<usize> = rest
                .split(|c: char| !c.is_ascii_digit())
                .filter(|t| !t.is_empty())
                .filter_map(|t| t.parse().ok())
                .collect();
            if nums.len() >= 2 {
                return Some((nums[0], nums[1]));
            }
        }
    }
    for l in out.lines().rev() {
        if let Some(i) = l.find("Results:") {
            let rest = &l[i + 8..];
            let nums: Vec<usize> = rest
                .split(|c: char| !c.is_ascii_digit())
                .filter(|t| !t.is_empty())
                .filter_map(|t| t.parse().ok())
                .collect();
            if nums.len() >= 2 {
                return Some((nums[0], nums[1]));
            }
        }
    }
    None
}

/// #3974 — per-case results from bats TAP output ("ok N desc" / "not ok N desc"),
/// so the bats lane stops being boolean-only and its cases post like cargo/jest.
/// #4111 — the bare case name out of a TAP line carrying a skip directive.
/// `ok 3 the name # skip reason` → `the name`. Returns None when there is no
/// directive, so a `#` that is part of a real test name (`handles # in a path`)
/// is left alone — the directive is ` # skip` with a space before the hash, at
/// the END of the line.
pub fn split_tap_skip(name: &str) -> Option<&str> {
    let at = name.find(" # skip")?;
    // must be the directive, not a name that merely contains the phrase: what
    // follows is either nothing or a space and the reason
    let after = &name[at + " # skip".len()..];
    if after.is_empty() || after.starts_with(' ') {
        Some(name[..at].trim_end())
    } else {
        None
    }
}

/// #4454 — `bats -T` puts ` in <N>ms` after the case name and before any
/// `# skip` directive. Split it off so the case keeps the name the registry
/// holds, and keep the time.
pub fn split_tap_timing(line: &str) -> (String, Option<u64>) {
    let (head, directive) = match line.find(" # skip") {
        Some(at) => (&line[..at], &line[at..]),
        None => (line, ""),
    };
    if let Some(at) = head.rfind(" in ") {
        if let Some(ms) = head[at + 4..].strip_suffix("ms") {
            if !ms.is_empty() && ms.chars().all(|c| c.is_ascii_digit()) {
                return (format!("{}{}", &head[..at], directive), ms.parse().ok());
            }
        }
    }
    (line.to_string(), None)
}

/// #4454 — each bats case's elapsed time, by the name parse_bats_cases gives it.
pub fn bats_case_times(out: &str) -> std::collections::HashMap<String, u64> {
    let mut times = std::collections::HashMap::new();
    for l in out.lines() {
        let (bare, ms) = split_tap_timing(l.trim());
        if let Some(ms) = ms {
            if let Some((name, _)) = parse_bats_cases(&bare).into_iter().next() {
                times.insert(name, ms);
            }
        }
    }
    times
}

/// #4454 — each nextest case's elapsed time, by its full path:
/// `PASS [   0.012s] crate::tests::name` → 12.
pub fn nextest_case_times(out: &str) -> std::collections::HashMap<String, u64> {
    let mut times = std::collections::HashMap::new();
    for l in out.lines() {
        let t = l.trim();
        if !(t.starts_with("PASS ") || t.starts_with("FAIL ")) {
            continue;
        }
        let secs = t.split_once('[').and_then(|(_, r)| r.split_once(']'))
            .and_then(|(s, _)| s.trim().strip_suffix('s')).and_then(|s| s.trim().parse::<f64>().ok());
        let path = t.split(']').nth(1).and_then(|a| a.split_whitespace().last());
        if let (Some(secs), Some(path)) = (secs, path) {
            times.insert(path.to_string(), (secs * 1000.0).round() as u64);
        }
    }
    times
}

/// #4454 reopen — the trace a run's events share: the caller's, else one
/// minted for this run. Never empty — an empty trace means no query can find
/// the run, which is how the 10-09 03:00 nightly logged 9,910 cases.
pub fn run_trace_id(given: Option<&str>, epoch_ms: u128, pid: u32) -> String {
    match given.map(str::trim) {
        Some(t) if !t.is_empty() => t.to_string(),
        _ => format!("nightly-{epoch_ms}-{pid}"),
    }
}

/// #4454 — one test case as a spine event: `test.case.passed|failed|skipped`
/// with its file, case, unit, elapsed time, and — when it failed — the kind
/// and the reason. Returns the chorus-log argv (event first).
#[allow(clippy::too_many_arguments)]
pub fn case_event_args(c: &CaseResult, elapsed_ms: Option<u64>, unit: &str, kind: &str, reason: &str,
                       role: &str, card: &str, trace: &str) -> Vec<String> {
    case_event_args_at(c, elapsed_ms, unit, kind, reason, role, card, trace, "", "")
}

/// #4454 reopen — `case_event_args` plus the build target and full path a
/// cargo case ran under; empty for runners that have neither (bats, jest).
#[allow(clippy::too_many_arguments)]
pub fn case_event_args_at(c: &CaseResult, elapsed_ms: Option<u64>, unit: &str, kind: &str, reason: &str,
                          role: &str, card: &str, trace: &str, target: &str, path: &str) -> Vec<String> {
    let event = match c.result.as_str() {
        "fail" => "test.case.failed",
        "skip" => "test.case.skipped",
        _ => "test.case.passed",
    };
    let ms = elapsed_ms.map(|m| m.to_string()).unwrap_or_default();
    let message = match c.result.as_str() {
        "fail" => format!("{} failed in {}: {}", c.test_name, c.file_path, reason),
        r => format!("{} {} in {}", c.test_name, if r == "skip" { "skipped" } else { "passed" }, c.file_path),
    };
    let mut extras: Vec<(&str, &str)> = vec![("file", &c.file_path), ("case", &c.test_name), ("unit", unit)];
    if !target.is_empty() {
        extras.push(("target", target));
    }
    if !path.is_empty() {
        extras.push(("path", path));
    }
    if !ms.is_empty() {
        extras.push(("elapsed_ms", &ms));
    }
    if c.result == "fail" {
        extras.push(("failure_kind", kind));
        extras.push(("reason", reason));
    }
    extras.push(("message", &message));
    spine_args(event, role, card, trace, &extras)
}

/// #4454 — one `chorus-log --batch` line: the argv joined by tabs. A tab or a
/// newline inside a value would split the event, so it becomes a space.
pub fn batch_line(args: &[String]) -> String {
    args.iter().map(|a| a.replace(['\t', '\n', '\r'], " ")).collect::<Vec<_>>().join("\t")
}

pub fn parse_bats_cases(out: &str) -> Vec<(String, String)> {
    let mut cases = Vec::new();
    for l in out.lines() {
        let l = split_tap_timing(l.trim()).0;
        let l = l.as_str();
        if let Some(rest) = l.strip_prefix("not ok ") {
            if let Some((_, name)) = rest.split_once(' ') {
                cases.push((tap_unescape(name.trim().trim_start_matches("- ").trim()), "fail".to_string()));
            }
        } else if let Some(rest) = l.strip_prefix("ok ") {
            if let Some((num, name)) = rest.split_once(' ') {
                if num.chars().all(|c| c.is_ascii_digit()) {
                    // bats: "ok 1 desc" · node:test TAP: "ok 1 - desc"
                    let name = name.trim().trim_start_matches("- ").trim();
                    // #4111 — the skip marker is a TRAILING TAP directive, not a
                    // prefix: bats writes `ok 3 <name> # skip <reason>`. The old
                    // `trim_start_matches("# skip")` could never fire, so the
                    // directive stayed glued to the name, the row failed to join
                    // the registry, and twelve cases that ran and honestly
                    // declined read as never-ran every night — nudge-health's
                    // three among them, while the suite reported 9 pass 0 fail.
                    // A skip is its own verdict: the case ran and said why.
                    let (name, verdict) = match split_tap_skip(name) {
                        Some(bare) => (bare, "skip"),
                        None => (name, "pass"),
                    };
                    cases.push((tap_unescape(name), verdict.to_string()));
                }
            }
        }
    }
    cases
}

/// #4063 — TAP escapes `#` as `\#` and `\` as `\\` in a test point's
/// description (node:test does; proven with `node --test --test-reporter=tap`
/// on 2026-09-03). The registry holds the source title, so a case named
/// "registry has it (#2996)" arrived as "registry has it (\#2996)", joined
/// nothing, and was "never run" every night: 36 of the old MCP server package's
/// cases, all passing. Undo the escape so the case carries its own name.
pub fn tap_unescape(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut chars = name.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.peek() {
                Some('#') => { out.push('#'); chars.next(); }
                Some('\\') => { out.push('\\'); chars.next(); }
                _ => out.push(c),
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod nightly_via_runner_3920 {
    use super::*;

    fn row(path: &str) -> TestRow {
        TestRow {
            file_path: path.to_string(),
            covers: String::new(),
            pyramid_layer: String::new(),
            hermeticity: String::new(),
            test_concern: String::new(),
            needs: String::new(),
        }
    }

    #[test]
    fn full_selection_is_every_registered_crate_deduped() {
        let rows = vec![
            row("platform/services/werk-test/src/lib.rs"),
            row("platform/services/chorus-hooks/tests/guard.rs"),
            row("platform/services/werk-test/tests/cli.rs"),
            row("platform/api/tests/x.test.ts"), // TS — not the cargo lane
        ];
        assert_eq!(nightly_cargo_crates(&rows), vec!["chorus-hooks", "werk-test"]);
    }

    #[test]
    fn nightly_refuses_without_the_model_no_glob_fallback() {
        assert!(nightly_requires_model("fallback"));
        assert!(!nightly_requires_model("model"));
    }

    /// #4065 — a self-refused suite is its own verdict: skip, 0/0, reason in
    /// parentheses. Positive control on the exact line the wrapper folds.
    #[test]
    fn self_refused_suite_is_a_skip_row_not_a_fail_row() {
        let cases = vec![(
            "SELF-REFUSED rc=3 — platform/scripts/test-product-membrane.sh declined to run here".to_string(),
            "skip".to_string(),
        )];
        assert!(is_self_refused(&cases));
        let line = nightly_lane_line_refused("shell", "platform/scripts/test-product-membrane.sh");
        assert_eq!(
            line,
            "nightly-unit|shell|platform/scripts/test-product-membrane.sh|skip|0 pass, 0 fail (SELF-REFUSED rc=3 — suite declined to run here)"
        );
        assert!(!line.contains("|fail|") && !line.contains("|pass|"), "{line}");
    }

    /// NEGATIVE PROOF (#3734): a suite that RAN and failed a case, or that
    /// skipped one case among real ones, must NOT read as self-refused — that
    /// would turn a real red into a skip.
    #[test]
    fn a_real_failure_or_a_partial_skip_is_never_self_refused() {
        let ran_and_failed = vec![("ok case".to_string(), "pass".to_string()), ("bad case".to_string(), "fail".to_string())];
        assert!(!is_self_refused(&ran_and_failed));
        let partial = vec![
            ("SELF-REFUSED rc=3 — x declined to run here".to_string(), "skip".to_string()),
            ("real case".to_string(), "fail".to_string()),
        ];
        assert!(!is_self_refused(&partial));
        let plain_skip = vec![("some skipped case".to_string(), "skip".to_string())];
        assert!(!is_self_refused(&plain_skip), "a skip that is not the rc=3 marker is not a refusal");
        assert!(!is_self_refused(&[]), "no cases is UNMEASURED, not refused");
    }

    #[test]
    fn a_lane_line_never_says_pass_while_counting_fails() {
        // NEGATIVE PROOF (#3734/#4063): the exact 2026-09-02 row — runner exit ok,
        // one case failed — must fold as fail, never "pass|852 pass, 1 fail".
        let lied = nightly_lane_line("npm", "directing/clearing", true, 852, 1, 0);
        assert_eq!(lied, "nightly-unit|npm|directing/clearing|fail|852 pass, 1 fail");
        // and a clean run with exit ok stays pass — the fix must not widen into all-red
        let clean = nightly_lane_line("npm", "directing/clearing", true, 853, 0, 0);
        assert!(clean.contains("|pass|"), "{clean}");
    }

    #[test]
    fn failed_cases_are_named_in_the_lane_output() {
        let cases = vec![
            CaseResult { file_path: "directing/clearing/tests/a.test.ts".into(), test_name: "pins to bottom".into(), result: "fail".into() },
            CaseResult { file_path: "directing/clearing/tests/b.test.ts".into(), test_name: "green one".into(), result: "pass".into() },
            CaseResult { file_path: "directing/clearing/tests/c.test.ts".into(), test_name: "held".into(), result: "skip".into() },
        ];
        let lines = failed_case_lines("jest:directing/clearing", &cases);
        assert_eq!(lines, vec!["!! jest:directing/clearing FAILED: directing/clearing/tests/a.test.ts :: pins to bottom"]);
        // NEGATIVE PROOF: a green set names nothing — no invented red
        assert!(failed_case_lines("jest:x", &cases[1..]).is_empty());
    }

    #[test]
    fn a_werk_nightly_always_withholds_the_prod_ledger() {
        // NEGATIVE PROOF (#3734, #4536): a werk root is withheld whatever the
        // endpoint says — no argument exists that could let it through.
        assert!(nightly_writeback_withheld("/Users/j/CascadeProjects/chorus-werk/kade-4063"));
        assert!(!nightly_writeback_withheld("/Users/j/CascadeProjects/chorus"));
    }

    #[test]
    fn a_skipped_case_is_not_a_failure() {
        // NEGATIVE PROOF (#3734/#4078): the exact clearing fold — 839 pass, 1 skip,
        // runner exit ok — must fold green with the skip named, never "1 fail".
        let results: Vec<&str> = std::iter::repeat("pass").take(839).chain(std::iter::once("skip")).collect();
        let (p, f, s) = case_counts(results.into_iter());
        assert_eq!((p, f, s), (839, 0, 1));
        let line = nightly_lane_line_with_skips("npm", "directing/clearing", true, p, f, s, 0);
        assert_eq!(line, "nightly-unit|npm|directing/clearing|pass|839 pass, 0 fail, 1 skipped");
        // and a real failure still folds red — the fix must not widen into never-red
        let (p2, f2, s2) = case_counts(["pass", "fail", "skip"].into_iter());
        assert_eq!((p2, f2, s2), (1, 1, 1));
        assert!(nightly_lane_line_with_skips("npm", "x", true, p2, f2, s2, 0).contains("|fail|"));
    }

    #[test]
    fn an_all_skipped_bats_suite_is_a_skip_with_its_reason_4273() {
        let c = |r: &str| ("x".to_string(), r.to_string());
        let all = vec![c("skip"), c("skip"), c("skip")];
        assert!(is_all_skipped(&all));
        let line = nightly_lane_line_all_skipped("bats", "platform/tests/4225-demo-fitness.bats", 3, "demo-fitness not built");
        assert_eq!(line, "nightly-unit|bats|platform/tests/4225-demo-fitness.bats|skip|0 pass, 0 fail, 3 skipped (ALL SKIPPED — demo-fitness not built)");
        // the parenthesised state is what keeps the UNMEASURED remap off it
        assert!(line.contains('(') && line.contains(')'));
        assert_eq!(first_skip_reason("1..2\nok 1 a # skip demo-fitness not built at /x\nok 2 b # skip demo-fitness not built at /x\n").as_deref(), Some("demo-fitness not built at /x"));
    }

    #[test]
    fn all_skipped_negative_proofs_4273() {
        // NEGATIVE PROOF (#3734): the check must separate the states it exists for.
        let c = |r: &str| ("x".to_string(), r.to_string());
        assert!(!is_all_skipped(&[]), "no cases is UNMEASURED, not all-skipped");
        assert!(!is_all_skipped(&[c("skip"), c("pass")]), "one pass means the suite measured something");
        assert!(!is_all_skipped(&[c("skip"), c("fail")]), "one fail is a red, never a skip");
        let refused = vec![("SELF-REFUSED rc=3 — x declined to run here".to_string(), "skip".to_string())];
        assert!(!is_all_skipped(&refused), "the rc=3 marker keeps its own lane");
        assert!(first_skip_reason("ok 1 handles # in a path\n").is_none(), "a # inside a name is not a directive");
    }

}

#[cfg(test)]
mod all_scope_lanes_3974 {
    use super::*;

    fn row(path: &str) -> TestRow {
        TestRow { file_path: path.to_string(), covers: String::new(),
            pyramid_layer: String::new(), hermeticity: String::new(), test_concern: String::new(), needs: String::new() }
    }

    #[test]
    fn ts_and_bats_full_selection_from_the_registry() {
        let rows = vec![
            row("platform/api/tests/a.test.ts"),
            row("platform/agent-adapters/tests/b.test.cjs"),
            row("platform/tests/guard.bats"),
            row("platform/services/werk-test/tests/c.rs"),
        ];
        assert_eq!(nightly_ts_packages(&rows), vec!["platform/agent-adapters", "platform/api"]);
        let clearing = vec![row("directing/clearing/tests/ui.test.ts")];
        assert_eq!(nightly_ts_packages(&clearing), vec!["directing/clearing"]);
        assert_eq!(nightly_bats_suites(&rows), vec!["platform/tests/guard.bats"]);
    }

    #[test]
    fn every_lane_speaks_one_fold_vocabulary() {
        // NEGATIVE PROOF (#3734): red and green are distinguishable by the
        // |fail| token in EVERY lane — no per-tier verdict dialects.
        for kind in ["cargo", "npm", "bats"] {
            let red = nightly_lane_line(kind, "u", false, 1, 2, 0);
            let green = nightly_lane_line(kind, "u", true, 3, 0, 0);
            assert!(red.contains(&format!("nightly-unit|{}|u|fail|", kind)), "{red}");
            assert!(!green.contains("|fail|"), "{green}");
        }
    }

    #[test]
    fn bats_tap_becomes_per_case_results() {
        let tap = "1..3\nok 1 guard fires on violation\nnot ok 2 guard passes clean repo\nok 3 fixture assembled\nrandom noise\n";
        let cases = parse_bats_cases(tap);
        assert_eq!(cases.len(), 3);
        assert_eq!(cases[1], ("guard passes clean repo".to_string(), "fail".to_string()));
        assert_eq!(cases[0].1, "pass");
    }
}

#[cfg(test)]
mod shell_fold_3974 {
    use super::*;
    #[test]
    fn shell_suites_are_units_and_summaries_parse() {
        assert_eq!(unit_of_path("platform/scripts/test-alert-checks.sh"),
            Some(TestUnit::BatsSuite("platform/scripts/test-alert-checks.sh".to_string())));
        assert_eq!(unit_of_path("platform/scripts/not-a-test.sh"), None);
        assert_eq!(parse_shell_counts("noise\n=== Results: 21 passed, 0 failed ===\n"), Some((21, 0)));
        assert_eq!(parse_shell_counts("=== Results: 5 passed, 2 failed ==="), Some((5, 2)));
        // NEGATIVE PROOF (#3734): no summary = None, never invented counts.
        assert_eq!(parse_shell_counts("script exploded"), None);
    }
}

/// #3922 — the security lane's selection: rows declared testConcern=security,
/// mapped to their units. Runs on its OWN cadence (not the land path); an
/// empty selection is an explicit absence line, never a vacuous green.
/// #4136 — perf-declared rows (`@test-type: perf`): a speed measurement, not a
/// correctness check. Their units fold under a `perf` kind so the nightly can
/// show "slow" beside the red count instead of inside it.
pub fn perf_units(rows: &[TestRow]) -> std::collections::BTreeSet<String> {
    rows.iter()
        .filter(|r| r.test_concern == "perf")
        .filter_map(|r| unit_of_path(&r.file_path))
        .map(|u| match u {
            TestUnit::RustCrate(c) => c,
            TestUnit::TsPackage(p) => p,
            TestUnit::BatsSuite(s) => s,
        })
        .collect()
}

pub fn security_rows(rows: &[TestRow]) -> Vec<TestRow> {
    rows.iter().filter(|r| r.test_concern == "security").cloned().collect()
}

/// #3922 — the UNITS whose registered tests are security-declared. A unit in
/// this set folds under the `security` lane label so the nightly report and
/// the owner routing see one security lane, not reds scattered across tiers.
pub fn security_units(rows: &[TestRow]) -> std::collections::BTreeSet<String> {
    security_rows(rows)
        .iter()
        .filter_map(|r| unit_of_path(&r.file_path))
        .map(|u| match u {
            TestUnit::RustCrate(c) => c,
            TestUnit::TsPackage(p) => p,
            TestUnit::BatsSuite(s) => s,
        })
        .collect()
}

#[cfg(test)]
mod security_lane_3922 {
    use super::*;
    fn row(path: &str, concern: &str) -> TestRow {
        TestRow { file_path: path.to_string(), covers: String::new(),
            pyramid_layer: String::new(), hermeticity: String::new(),
            test_concern: concern.to_string(), needs: String::new() }
    }
    #[test]
    fn selects_only_declared_security_rows() {
        let rows = vec![
            row("platform/scripts/test-security-fixture.sh", "security"),
            row("platform/api/tests/a.test.ts", "ui"),
            row("platform/tests/x.bats", ""),
        ];
        let sel = security_rows(&rows);
        assert_eq!(sel.len(), 1);
        assert!(sel[0].file_path.contains("security-fixture"));
        // NEGATIVE PROOF (#3734): an undeclared corpus selects NOTHING —
        // the lane can tell "no security tests declared" from "all green".
        assert!(security_rows(&[row("a.rs", ""), row("b.rs", "perf")]).is_empty());
    }

    #[test]
    fn security_units_relabel_whole_suites() {
        let rows = vec![
            row("platform/scripts/test-security-fixture.sh", "security"),
            row("platform/tests/authz-3977.bats", "security"),
            row("platform/tests/other.bats", ""),
        ];
        let u = security_units(&rows);
        assert!(u.contains("platform/scripts/test-security-fixture.sh"));
        assert!(u.contains("platform/tests/authz-3977.bats"));
        assert!(!u.contains("platform/tests/other.bats"));
    }
}

/// #4004 — does this test case's FILE live inside this package? The nightly's
/// per-package row used to count whatever the runner produced while running in
/// that package's directory, and jest's rootDir can reach past the package dir.
/// Kade read "cards 7 fail / clearing 1 fail" and found the failing cases were
/// platform/api/tests/*.integration.test.ts — another package's results wearing
/// this package's name. Pure so the attribution rule is testable without jest.
pub fn package_owns_case(pkg: &str, file_path: &str) -> bool {
    file_path.starts_with(&format!("{}/", pkg))
}

#[cfg(test)]
mod package_attribution_tests {
    use super::package_owns_case;

    #[test]
    fn a_package_owns_the_cases_under_its_own_path() {
        assert!(package_owns_case("platform/api", "platform/api/tests/streams.test.ts"));
        assert!(package_owns_case("platform/pulse", "platform/pulse/src/store.test.ts"));
    }

    /// NEGATIVE PROOF (#3734): the exact misattribution Kade found must be
    /// refused — an api integration case must never count as a cards case.
    #[test]
    fn a_foreign_case_is_not_owned_no_matter_who_ran_it() {
        assert!(!package_owns_case(
            "directing/products/cards",
            "platform/api/tests/releases.integration.test.ts"
        ));
        assert!(!package_owns_case("directing/clearing", "platform/api/tests/x.test.ts"));
    }

    /// A prefix that is not a path boundary is not ownership — otherwise
    /// platform/api would swallow platform/api-extras and the row would be
    /// wrong in the other direction.
    #[test]
    fn ownership_respects_path_boundaries() {
        assert!(!package_owns_case("platform/api", "platform/api-extras/tests/x.test.ts"));
        assert!(!package_owns_case("platform/api", "platform/api"));
    }
}

/// #4004 — the lines worth surfacing when a playwright run reports failures.
/// The runner used to print the summary alone, so a red flow never named itself
/// and the same "60 passed, 1 failed" survived two rounds unidentifiable.
pub fn playwright_failure_lines(out: &str) -> Vec<&str> {
    out.lines()
        .filter(|l| {
            l.contains('\u{2718}')
                || l.trim_start().starts_with("1)")
                || l.contains("Error:")
                || l.contains("expect(")
        })
        .take(20)
        .collect()
}

#[cfg(test)]
mod playwright_failure_naming_4004 {
    use super::playwright_failure_lines;

    const OUT: &str = "Running 61 tests\n  \u{2713} clearing-ui.spec.cjs:12 \u{203a} room renders\n  \u{2718} chorus-hub-4001.spec.cjs:31 \u{203a} hub tiles render\n    Error: expect(received).toBe(expected)\n  60 passed\n  1 failed";

    /// NEGATIVE PROOF — a run WITH a failure must yield the failing flow's name.
    #[test]
    fn a_failing_run_names_the_flow() {
        let lines = playwright_failure_lines(OUT);
        assert!(lines.iter().any(|l| l.contains("chorus-hub-4001.spec.cjs")),
            "the red must name its file: {lines:?}");
        assert!(lines.iter().any(|l| l.contains("Error:")), "and its reason: {lines:?}");
    }

    /// NEGATIVE PROOF — and a GREEN run must stay quiet, or the surfacing becomes
    /// noise printed on every pass and gets ignored like everything else.
    #[test]
    fn a_green_run_prints_nothing() {
        let green = "Running 68 tests\n  \u{2713} a.spec.cjs:1 \u{203a} ok\n  68 passed (1.3m)";
        assert!(playwright_failure_lines(green).is_empty());
    }
}

#[cfg(test)]
mod results_survival_4015 {
    use super::*;

    // #4536 — a lost result is reported out loud on its own line and never
    // changes the verdict. 2026-08-27 (7,411 run, 0 stored, exit 0) was a
    // silence; the fix is the line, not a red.
    #[test]
    fn a_run_that_stored_nothing_says_so() {
        assert_eq!(results_lost(7411, 0), 7411);
        assert_eq!(storage_line(7411, 0).as_deref(), Some("results not stored: 7411 of 7411"));
    }

    #[test]
    fn a_partial_write_is_a_loss_too_not_a_rounding_error() {
        assert_eq!(results_lost(7320, 1535), 5785);
        assert!(storage_line(7320, 1535).is_some());
    }

    #[test]
    fn storing_more_than_expected_is_not_negative_loss() {
        assert_eq!(results_lost(5, 9), 0);
        assert_eq!(storage_line(5, 9), None);
    }
}

#[cfg(test)]
mod describe_prefix_join_4015 {
    use super::*;

    fn row(fp: &str) -> TestRow {
        TestRow { file_path: fp.into(), covers: "chorus".into(), pyramid_layer: "unit".into(),
                  hermeticity: String::new(), test_concern: String::new(), needs: String::new() }
    }
    fn world() -> (Vec<TestRow>, Vec<String>, Vec<String>) {
        (vec![row("a.test.ts"), row("a.test.ts")],
         vec!["getRecent default filters hidden".into(), "run".into()],
         vec!["test-a-1".into(), "test-a-2".into()])
    }

    #[test]
    fn negative_proof_a_describe_prefixed_case_joins_its_registered_identity() {
        // The 5,617-test hole: registry holds the bare it() name, jest reports
        // fullName. Before this, every such case counted "unregistered".
        let (rows, names, ents) = world();
        let cases = vec![CaseResult { file_path: "a.test.ts".into(),
            test_name: "MessageRouter — ingest basics getRecent default filters hidden".into(),
            result: "pass".into() }];
        let (joined, unjoined) = join_cases(&cases, &rows, &names, &ents);
        assert_eq!(unjoined, 0);
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].1, "test-a-1");
        // #4271 — the join key is the REGISTERED name, so run-to-run keys stay
        // stable; the case KEEPS the name it ran under, so a dynamic case is
        // distinguishable from its siblings.
        assert_eq!(joined[0].2, "getRecent default filters hidden");
        assert_eq!(joined[0].0.test_name, "MessageRouter — ingest basics getRecent default filters hidden");
    }

    #[test]
    fn control_an_exact_match_still_wins_untouched() {
        let (rows, names, ents) = world();
        let cases = vec![CaseResult { file_path: "a.test.ts".into(),
            test_name: "getRecent default filters hidden".into(), result: "pass".into() }];
        let (joined, unjoined) = join_cases(&cases, &rows, &names, &ents);
        assert_eq!((joined.len(), unjoined), (1, 0));
    }

    #[test]
    fn a_substring_without_a_separator_does_not_claim_the_case() {
        // registered "run" must not claim the case "…dry-run" — the byte before
        // the suffix must be a space. Identities are never guessed.
        let (rows, names, ents) = world();
        let cases = vec![CaseResult { file_path: "a.test.ts".into(),
            test_name: "suite dry-run".into(), result: "pass".into() }];
        let (_, unjoined) = join_cases(&cases, &rows, &names, &ents);
        assert_eq!(unjoined, 1);
    }

    // #4111 — this case used to assert that TWO suffix candidates meant refuse.
    // That rule was measured wrong on 2026-09-06: athena.integration.test.ts
    // holds "returns 404 for unknown domain", "actors returns 404 for
    // unknown domain" and "completeness returns 404 for unknown domain".
    // All three exist in the file, all three run, and every emitted fullName
    // matched two registered names at once, so all three sat in the census as
    // never-ran. jest's fullName is "<describe> <it-name>", so the it-name is
    // the MAXIMAL registered suffix — picking it is the rule, not a guess.
    #[test]
    fn the_longest_suffix_wins_because_it_is_the_it_name() {
        let rows = vec![row("b.test.ts"), row("b.test.ts")];
        let names = vec!["saves the file".into(), "also saves the file".into()];
        let ents = vec!["e1".into(), "e2".into()];
        let cases = vec![CaseResult { file_path: "b.test.ts".into(),
            test_name: "suite also saves the file".into(), result: "pass".into() }];
        let (joined, unjoined) = join_cases(&cases, &rows, &names, &ents);
        assert_eq!(unjoined, 0, "the longer registered name is the it() name");
        assert_eq!(joined[0].1, "e2", "joined to the specific test, not the shorter one");
        assert_eq!(joined[0].2, "also saves the file",
            "the join key is the REGISTERED identity");
        assert_eq!(joined[0].0.test_name, "suite also saves the file",
            "#4271 — and the case keeps the name it actually ran under");
    }

    /// Why no tie branch exists: two registered rows with the SAME name in the
    /// same file collapse to one index entry, so a tie is unreachable and a
    /// guard for it would be a state that can never occur. Written down as a
    /// test rather than a comment, so the day the index key changes, this goes
    /// red instead of the tie silently becoming possible again.
    #[test]
    fn duplicate_registered_names_collapse_so_no_tie_is_reachable() {
        let rows = vec![row("c.test.ts"), row("c.test.ts")];
        let names = vec!["saves the file".into(), "saves the file".into()];
        let ents = vec!["e1".into(), "e2".into()];
        let cases = vec![CaseResult { file_path: "c.test.ts".into(),
            test_name: "suite saves the file".into(), result: "pass".into() }];
        let (joined, unjoined) = join_cases(&cases, &rows, &names, &ents);
        assert_eq!(unjoined, 0);
        assert_eq!(joined.len(), 1, "one identity, because one index entry survives");
        assert_eq!(joined[0].2, "saves the file");
        assert_eq!(joined[0].0.test_name, "suite saves the file");
    }

    /// And the shorter candidate must never win — the failure this whole change
    /// exists to prevent is a result posted under the wrong test's identity.
    #[test]
    fn negative_proof_the_shorter_candidate_never_claims_the_case() {
        let rows = vec![row("d.test.ts"), row("d.test.ts")];
        let names = vec!["returns 404 for unknown domain".into(),
                         "actors returns 404 for unknown domain".into()];
        let ents = vec!["bare".into(), "actors".into()];
        let cases = vec![CaseResult { file_path: "d.test.ts".into(),
            test_name: "athena actors returns 404 for unknown domain".into(),
            result: "pass".into() }];
        let (joined, unjoined) = join_cases(&cases, &rows, &names, &ents);
        assert_eq!(unjoined, 0);
        assert_ne!(joined[0].1, "bare", "the bare name must not swallow the actors case");
        assert_eq!(joined[0].1, "actors");
    }

    #[test]
    fn a_case_from_another_file_never_borrows_this_files_identity() {
        let (rows, names, ents) = world();
        let cases = vec![CaseResult { file_path: "other.test.ts".into(),
            test_name: "x getRecent default filters hidden".into(), result: "pass".into() }];
        let (_, unjoined) = join_cases(&cases, &rows, &names, &ents);
        assert_eq!(unjoined, 1);
    }
}

// ── #4022 — the parallel nightly plan ──────────────────────────────────────────
//
// Jeff's bar (2026-08-27): "the nightly tests run is no more than 10-15m of
// elapsed time." The serial reality that set it: 33-37m full runs, and today's
// live rerun showed the long poles are independent suites executed one after
// another. The plan is data, computed here, so the split is testable without
// running anything: a unit whose registered files include a needs-stack case,
// or that appears in the explicit isolation list, runs SERIALIZED after the
// parallel pool drains; everything else fans out.

pub struct NightlyPlan {
    pub parallel: Vec<String>,
    pub serialized: Vec<String>,
}

/// `units` in execution order; `isolated` answers "must this unit run alone".
/// Order within each half is preserved (stable), duplicates dropped — a unit
/// scheduled twice would double-post its results.
pub fn plan_parallel_units(units: &[String], isolated: &dyn Fn(&str) -> bool) -> NightlyPlan {
    let mut seen = std::collections::HashSet::new();
    let mut parallel = Vec::new();
    let mut serialized = Vec::new();
    for u in units {
        if !seen.insert(u.clone()) { continue; }
        if isolated(u) { serialized.push(u.clone()); } else { parallel.push(u.clone()); }
    }
    NightlyPlan { parallel, serialized }
}

/// A unit is isolation-declared when any of its registered files carries
/// hermeticity "needs-stack" (they share the one live stack) or it is named in
/// `explicit` (the conf line a suite writes to declare "I must run alone").
pub fn unit_is_isolated(unit: &str, rows: &[TestRow], explicit: &[String]) -> bool {
    if explicit.iter().any(|e| e == unit) { return true; }
    rows.iter().any(|r| r.hermeticity == "needs-stack"
        && (r.file_path == *unit || r.file_path.starts_with(&format!("{}/", unit))))
}

/// #4022 AC3/AC4 — the bar is a number the run reports against, not a wish.
/// Some(reason) = breach, rendered loudly by the caller; None = within bar.
pub fn elapsed_breach(elapsed_secs: u64, bar_secs: u64) -> Option<String> {
    if elapsed_secs > bar_secs {
        Some(format!(
            "NIGHTLY OVER BAR — {}m{}s elapsed against the {}m bar",
            elapsed_secs / 60, elapsed_secs % 60, bar_secs / 60))
    } else {
        None
    }
}

#[cfg(test)]
mod parallel_plan_tests {
    use super::*;

    fn row(fp: &str, herm: &str) -> TestRow {
        TestRow { file_path: fp.into(), covers: String::new(),
            pyramid_layer: String::new(), hermeticity: herm.into(),
            test_concern: String::new(), needs: String::new() }
    }

    #[test]
    fn hermetic_units_fan_out_and_order_is_preserved() {
        let units: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        let plan = plan_parallel_units(&units, &|_| false);
        assert_eq!(plan.parallel, units);
        assert!(plan.serialized.is_empty());
    }

    #[test]
    fn negative_proof_an_isolated_unit_never_reaches_the_parallel_pool() {
        // #3734 — the state this split exists to prevent: a suite that mutates
        // the shared stack running concurrently with anything.
        let units: Vec<String> = ["a", "iso", "b"].iter().map(|s| s.to_string()).collect();
        let plan = plan_parallel_units(&units, &|u| u == "iso");
        assert!(!plan.parallel.contains(&"iso".to_string()));
        assert_eq!(plan.serialized, vec!["iso".to_string()]);
    }

    #[test]
    fn a_unit_scheduled_twice_runs_once() {
        let units: Vec<String> = ["a", "a"].iter().map(|s| s.to_string()).collect();
        let plan = plan_parallel_units(&units, &|_| false);
        assert_eq!(plan.parallel.len(), 1);
    }

    #[test]
    fn needs_stack_file_marks_its_unit_isolated() {
        let rows = vec![row("platform/api/tests/live.integration.test.ts", "needs-stack")];
        assert!(unit_is_isolated("platform/api", &rows, &[]));
        assert!(!unit_is_isolated("directing/products/cards", &rows, &[]));
    }

    #[test]
    fn explicit_isolation_list_wins_even_for_hermetic_units() {
        assert!(unit_is_isolated("platform/tests/product-membrane.bats", &[], &["platform/tests/product-membrane.bats".to_string()]));
    }

    #[test]
    fn negative_proof_a_slow_run_breaches_the_bar_loudly() {
        // #4022 AC4 — an artificially slow run must be reported, not absorbed.
        let breach = elapsed_breach(16 * 60, 15 * 60);
        assert!(breach.is_some());
        assert!(breach.unwrap().contains("OVER BAR"));
    }

    #[test]
    fn control_a_run_within_the_bar_is_silent() {
        assert!(elapsed_breach(14 * 60, 15 * 60).is_none());
    }
}

// ── #4022 — load-aware dispatch ──────────────────────────────────────────
// Three daytime runs (08-28 15:40, 08-28 17:24, 08-29 09:31) took an 8-core box
// from load 7 to 300+ within nine minutes and the runner then died of its own
// wedge guard with 38 of 302 suites done and nothing saved. The pools were
// bounded by WORKERS but not by what each worker spawned (nextest: a thread
// per core; jest: a worker per core), so 3 cargo + 2 npm workers alone asked
// for ~40 cores. Two fixes: every spawned runner gets its share of the CPU
// budget, and no pool takes a new unit while the 1-minute load is above the
// cap. The gate WAITS (bounded), it never skips a unit — a skipped suite would
// be a vacuous green (#3734).

/// `sysctl -n vm.loadavg` prints `{ 7.16 8.68 8.28 }`; `uptime` prints three
/// comma- or space-separated numbers. Take the first.
pub fn parse_loadavg(text: &str) -> Option<f64> {
    text.split(|c: char| c == '{' || c == '}' || c == ',' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .find_map(|t| t.parse::<f64>().ok())
}

/// The CPU budget the whole nightly may ask for at once: the box's cores.
pub fn cpu_budget() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).max(1)
}

/// Per-lane widths that sum to roughly one budget. Returned as
/// (cargo_workers, nextest_threads_each, npm_workers, jest_workers_each, bats_workers).
pub fn lane_widths(budget: usize) -> (usize, usize, usize, usize, usize) {
    // Jeff, 2026-08-29: "maybe u need less in parallel". Nominal threads now
    // sum to ONE core count, not two: on 8 cores cargo 2×2 + npm 1×2 + bats 2.
    let b = budget.max(2);
    let cargo_workers = (b / 4).max(1);
    let nextest_threads = (b / (cargo_workers * 2)).max(1);
    let npm_workers = 1usize;
    let jest_workers = (b / 4).max(1);
    let bats_workers = (b / 4).max(1);
    (cargo_workers, nextest_threads, npm_workers, jest_workers, bats_workers)
}

/// The load above which a pool stops taking new units: the core count. At
/// load = cores every core has a runnable thread; past it the box queues, the
/// probes time out, and the runner's own quiet-cap starts killing lanes.
pub fn load_cap(budget: usize) -> f64 {
    budget as f64
}

/// #4022 reopen 2026-10-14 — one queue for the whole nightly. Each stage used
/// to run its cargo, npm and file pools one after another and wait for the
/// last to drain: on 10-14 one suite or none was running for 3,134s of
/// 6,961s. A job names its lane; a lane never runs more than its limit at
/// once (the limits are the lane widths, which sum to one CPU budget). An
/// `alone` job starts only when nothing else runs, and nothing starts beside
/// it. Jobs start in queue order wherever a lane has room, so a stage's long
/// tail overlaps the next stage's work. Results come back in INPUT order with
/// the gate's hold count, the same contract as `run_pool_gated`.
#[derive(Clone, Debug)]
pub struct QueueJob {
    pub key: String,
    pub lane: String,
    pub alone: bool,
}

pub fn run_queue_gated<T, F, L>(jobs: &[QueueJob], limits: &[(&str, usize)], cap: f64, load: L,
    max_wait: std::time::Duration, tick: std::time::Duration, f: F) -> (Vec<(String, T)>, usize)
where
    T: Send + 'static,
    F: Fn(&QueueJob) -> T + Send + Sync,
    L: Fn() -> Option<f64> + Send + Sync,
{
    use std::collections::HashMap;
    use std::sync::{Condvar, Mutex};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    if jobs.is_empty() { return (Vec::new(), 0); }
    let limit = |lane: &str| limits.iter().find(|(l, _)| *l == lane).map(|(_, n)| (*n).max(1)).unwrap_or(1);
    struct State { pending: Vec<usize>, lanes: HashMap<String, usize>, running: usize, alone: bool }
    let state = Mutex::new(State { pending: (0..jobs.len()).collect(), lanes: HashMap::new(), running: 0, alone: false });
    let cv = Condvar::new();
    let waits = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let finished = AtomicBool::new(false);
    let slots: Mutex<Vec<Option<(String, T)>>> = Mutex::new((0..jobs.len()).map(|_| None).collect());
    let workers = limits.iter().map(|(_, n)| (*n).max(1)).sum::<usize>().max(1).min(jobs.len());
    std::thread::scope(|s| {
        s.spawn(|| {
            let mut ticks = 0u32;
            while !finished.load(Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_secs(1));
                ticks += 1;
                if ticks % 60 == 0 {
                    let st = state.lock().unwrap();
                    println!("-- pool heartbeat: {}/{} done, {} in flight, {} gate hold(s) --",
                        done.load(Ordering::SeqCst), jobs.len(), st.running, waits.load(Ordering::SeqCst));
                }
            }
        });
        for _ in 0..workers {
            s.spawn(|| loop {
                // take the first job that may start now, in queue order
                let i = {
                    let mut st = state.lock().unwrap();
                    loop {
                        if st.pending.is_empty() { break None; }
                        let pick = if st.alone { None } else {
                            st.pending.iter().position(|&j| {
                                let job = &jobs[j];
                                if job.alone { st.running == 0 }
                                else { st.lanes.get(&job.lane).copied().unwrap_or(0) < limit(&job.lane) }
                            })
                        };
                        match pick {
                            Some(p) => {
                                let j = st.pending.remove(p);
                                st.running += 1;
                                *st.lanes.entry(jobs[j].lane.clone()).or_insert(0) += 1;
                                if jobs[j].alone { st.alone = true; }
                                break Some(j);
                            }
                            None => { st = cv.wait(st).unwrap(); }
                        }
                    }
                };
                let Some(i) = i else { cv.notify_all(); break; };
                let job = &jobs[i];
                if !job.alone {
                    let started = std::time::Instant::now();
                    while let Some(l) = load() {
                        if l <= cap || started.elapsed() >= max_wait { break; }
                        waits.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(tick);
                    }
                }
                let out = f(job);
                slots.lock().unwrap()[i] = Some((job.key.clone(), out));
                {
                    let mut st = state.lock().unwrap();
                    st.running -= 1;
                    if let Some(n) = st.lanes.get_mut(&job.lane) { *n -= 1; }
                    if job.alone { st.alone = false; }
                }
                if done.fetch_add(1, Ordering::SeqCst) + 1 == jobs.len() {
                    finished.store(true, Ordering::SeqCst);
                }
                cv.notify_all();
            });
        }
    });
    finished.store(true, Ordering::SeqCst);
    let out = slots.into_inner().unwrap().into_iter().flatten().collect();
    (out, waits.load(Ordering::SeqCst))
}

#[cfg(test)]
mod one_queue_4022 {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

    fn job(key: &str, lane: &str, alone: bool) -> QueueJob {
        QueueJob { key: key.into(), lane: lane.into(), alone }
    }

    /// Runs the queue with each job sleeping `ms`, recording (key, start, end) in ms.
    fn trace(jobs: &[QueueJob], limits: &[(&str, usize)], ms: &(dyn Fn(&str) -> u64 + Sync)) -> Vec<(String, u128, u128)> {
        let t0 = std::time::Instant::now();
        let log = Mutex::new(Vec::new());
        let (out, _) = run_queue_gated(jobs, limits, 100.0, || Some(0.0), Duration::ZERO, Duration::ZERO, |j: &QueueJob| {
            let a = t0.elapsed().as_millis();
            std::thread::sleep(Duration::from_millis(ms(&j.key)));
            log.lock().unwrap().push((j.key.clone(), a, t0.elapsed().as_millis()));
        });
        assert_eq!(out.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>(),
            jobs.iter().map(|j| j.key.clone()).collect::<Vec<_>>(), "results come back in input order");
        log.into_inner().unwrap()
    }

    fn overlap(a: &(String, u128, u128), b: &(String, u128, u128)) -> bool { a.1 < b.2 && b.1 < a.2 }

    #[test]
    fn a_long_tail_overlaps_the_next_stages_work() {
        // stage 1: one long security suite; stage 2: two short file suites
        let jobs = [job("s1-long", "files", false), job("s2-a", "files", false), job("s2-b", "files", false)];
        let t = trace(&jobs, &[("files", 2)], &|k| if k == "s1-long" { 300 } else { 50 });
        let long = t.iter().find(|x| x.0 == "s1-long").unwrap();
        assert!(t.iter().filter(|x| x.0.starts_with("s2")).any(|x| overlap(x, long)),
            "the next stage waited for the long tail: {:?}", t);
    }

    #[test]
    fn a_lane_never_runs_more_than_its_limit() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let jobs: Vec<QueueJob> = (0..6).map(|i| job(&format!("c{}", i), "cargo", false))
            .chain((0..6).map(|i| job(&format!("f{}", i), "files", false))).collect();
        let (now_c, max_c, now_f, max_f) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
        run_queue_gated(&jobs, &[("cargo", 2), ("files", 3)], 100.0, || Some(0.0), Duration::ZERO, Duration::ZERO, |j: &QueueJob| {
            let (now, max) = if j.lane == "cargo" { (&now_c, &max_c) } else { (&now_f, &max_f) };
            let n = now.fetch_add(1, Ordering::SeqCst) + 1;
            max.fetch_max(n, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(40));
            now.fetch_sub(1, Ordering::SeqCst);
        });
        assert_eq!(max_c.load(Ordering::SeqCst), 2, "cargo ran past its limit, or never filled it");
        assert_eq!(max_f.load(Ordering::SeqCst), 3, "files ran past its limit, or never filled it");
    }

    #[test]
    fn an_alone_job_runs_with_nothing_beside_it() {
        let jobs = [job("a", "files", false), job("m", "files", true), job("b", "cargo", false), job("c", "files", false)];
        let t = trace(&jobs, &[("files", 3), ("cargo", 2)], &|_| 60);
        let m = t.iter().find(|x| x.0 == "m").unwrap();
        assert!(t.iter().all(|x| x.0 == "m" || !overlap(x, m)), "a job ran beside the alone job: {:?}", t);
    }

}

#[cfg(test)]
mod load_aware_4022 {
    use super::*;


    #[test]
    fn parses_sysctl_and_uptime_shapes() {
        assert_eq!(parse_loadavg("{ 7.16 8.68 8.28 }"), Some(7.16));
        assert_eq!(parse_loadavg("328.63 402.49 369.23"), Some(328.63));
        assert_eq!(parse_loadavg("load averages: 3.61, 3.45, 4.02").map(|v| v as u32), Some(3));
        assert_eq!(parse_loadavg(""), None);
    }

    #[test]
    fn lane_widths_fit_one_budget() {
        // 8 cores (Library): cargo 2×2 + npm 1×2 + bats 2 = 8 nominal threads,
        // versus the old 3×8 + 2×7 + 6 = 44.
        let (cw, nt, nw, jw, bw) = lane_widths(8);
        assert_eq!((cw, nt, nw, jw, bw), (2, 2, 1, 2, 2));
        assert!(cw * nt + nw * jw + bw <= 8, "lanes must not ask for more than the cores");
        assert_eq!(load_cap(8), 8.0);
        let (cw, nt, nw, jw, bw) = lane_widths(2);
        assert!(cw >= 1 && nt >= 1 && nw >= 1 && jw >= 1 && bw >= 1);
    }

}

/// #4022 — the serialized tail split. needs-stack marks a suite as TOUCHING the
/// live stack, but most such suites only READ it (probes, health checks) and can
/// safely overlap each other at low width. Only the isolation-conf list names
/// MUTATORS (stop agents, rebind ports) — those run strictly alone. Readers
/// pool at width 2 after the hermetic pool drains; mutators run last, serial.
pub fn split_serialized(serialized: &[String], mutators: &[String]) -> (Vec<String>, Vec<String>) {
    let mut readers = Vec::new();
    let mut alone = Vec::new();
    for s in serialized {
        if mutators.iter().any(|m| m == s) { alone.push(s.clone()); } else { readers.push(s.clone()); }
    }
    (readers, alone)
}

#[cfg(test)]
mod serialized_split_tests {
    use super::*;

    #[test]
    fn readers_pool_and_mutators_stay_alone() {
        let ser: Vec<String> = ["probe.bats", "membrane.sh", "health.bats"].iter().map(|s| s.to_string()).collect();
        let (readers, alone) = split_serialized(&ser, &["membrane.sh".to_string()]);
        assert_eq!(readers, vec!["probe.bats".to_string(), "health.bats".to_string()]);
        assert_eq!(alone, vec!["membrane.sh".to_string()]);
    }

    #[test]
    fn negative_proof_a_conf_listed_mutator_never_lands_in_the_reader_pool() {
        let ser: Vec<String> = vec!["membrane.sh".to_string()];
        let (readers, alone) = split_serialized(&ser, &["membrane.sh".to_string()]);
        assert!(readers.is_empty());
        assert_eq!(alone.len(), 1);
    }

    // #4045 — the ui-flows leg must skip a quarantined spec (negative proof:
    // with nothing quarantined the flag is ABSENT, and a live title from a
    // spec that is not quarantined does not match the pattern).
    #[test]
    fn playwright_grep_invert_excludes_only_quarantined_files() {
        let q = vec![
            super::Quarantined { case: "clearing-ui.spec.cjs".into(), reason: "known red".into(), until: "2026-09-09".into(), ..Default::default() },
            super::Quarantined { case: "chorus-loom-4036.spec.cjs".into(), reason: "count defect".into(), until: "2026-09-09".into(), ..Default::default() },
        ];
        let pat = super::playwright_grep_invert(&q).expect("two quarantined → a pattern");
        let re = regex_lite(&pat);
        assert!(re("[chromium] › proving/flows/clearing-ui.spec.cjs:75:3 › pinned to bottom"), "quarantined file matches");
        assert!(re("[chromium] › proving/flows/chorus-loom-4036.spec.cjs:135:3 › Team Pulse"), "quarantined file matches");
        assert!(!re("[chromium] › proving/flows/tiles.spec.cjs:10:1 › tiles render"), "a spec NOT quarantined must not match");
        assert!(!re("[chromium] › proving/flows/clearing-ui-spec-cjs-lookalike.spec.cjs"), "the dot is literal, not any-char");
        assert_eq!(super::playwright_grep_invert(&[]), None, "nothing quarantined → no flag at all");
    }

    // A tiny matcher: the pattern is an alternation of escaped literals, so
    // "matches" means one of the un-escaped literals is a substring.
    fn regex_lite(pat: &str) -> impl Fn(&str) -> bool + '_ {
        move |title: &str| pat.split('|').any(|t| title.contains(&t.replace('\\', "")))
    }

    #[test]
    fn playwright_skipped_is_counted_and_zero_when_absent() {
        let out = "  -  3 [chromium] › proving/flows/clearing-room-key-3865.spec.cjs:51:3 › x\n\n  4 skipped\n  90 passed (1.2m)\n";
        assert_eq!(super::parse_playwright_skipped(out), 4);
        assert_eq!(super::parse_playwright_summary(out), Some((90, 0)));
        assert_eq!(super::parse_playwright_skipped("  94 passed (2.0m)\n"), 0, "no skipped line → 0, never invented");
    }
}

#[cfg(test)]
mod never_ran_causes_4063 {
    use super::*;

    fn row(path: &str) -> TestRow {
        TestRow {
            file_path: path.to_string(),
            covers: String::new(),
            pyramid_layer: String::new(),
            hermeticity: String::new(),
            test_concern: String::new(),
            needs: String::new(),
        }
    }

    // --- TAP escaping (node:test): the case must carry its source title ---

    #[test]
    fn tap_hash_and_backslash_are_unescaped() {
        let tap = "ok 1 - registry has it (\\#2996) -> typed refusal\nok 2 - escapes newlines to literal \\\\n\nnot ok 3 - plain\n";
        let cases = parse_bats_cases(tap);
        assert_eq!(cases[0].0, "registry has it (#2996) -> typed refusal");
        assert_eq!(cases[1].0, "escapes newlines to literal \\n");
        assert_eq!(cases[2], ("plain".to_string(), "fail".to_string()));
    }

    /// NEGATIVE PROOF: the escaped form joins nothing — this is the state the
    /// fix exists to end, and the join must still refuse it (no guessing).
    #[test]
    fn escaped_name_does_not_join_the_registered_title() {
        let rows = vec![row("platform/agent-adapters/tests/card-add-jeff.test.cjs")];
        let names = vec!["registry has it (#2996)".to_string()];
        let ents = vec!["test-card-add-jeff-registry".to_string()];
        let escaped = CaseResult {
            file_path: "platform/agent-adapters/tests/card-add-jeff.test.cjs".into(),
            test_name: "registry has it (\\#2996)".into(),
            result: "pass".into(),
        };
        let (joined, unjoined) = join_cases(&[escaped], &rows, &names, &ents);
        assert!(joined.is_empty() && unjoined == 1, "escaped title must NOT join");
        let fixed = CaseResult {
            file_path: "platform/agent-adapters/tests/card-add-jeff.test.cjs".into(),
            test_name: tap_unescape("registry has it (\\#2996)"),
            result: "pass".into(),
        };
        let (joined, unjoined) = join_cases(&[fixed], &rows, &names, &ents);
        assert_eq!((joined.len(), unjoined), (1, 0));
    }

    // --- cargo: same fn name in several modules of one crate ---

    fn hook_rows() -> (Vec<TestRow>, Vec<String>) {
        (
            vec![
                row("platform/services/chorus-hooks/src/hooks/log_first_gate.rs"),
                row("platform/services/chorus-hooks/src/hooks/memory_gate.rs"),
                row("platform/services/chorus-hooks/src/hooks/pair_gate.rs"),
                row("platform/services/chorus-hooks/src/lib.rs"),
            ],
            vec![
                "allows_non_code_files".into(),
                "allows_non_code_files".into(),
                "allows_non_code_files".into(),
                "only_here".into(),
            ],
        )
    }

    #[test]
    fn module_path_resolves_a_bare_name_shared_by_three_files() {
        let (rows, names) = hook_rows();
        let crate_dir = "platform/services/chorus-hooks";
        // the bare join is (correctly) ambiguous …
        assert_eq!(match_cargo_case("allows_non_code_files", crate_dir, &rows, &names), None);
        // … the module path is not
        assert_eq!(
            match_cargo_case_path("hooks::memory_gate::tests::allows_non_code_files", crate_dir, &rows, &names).as_deref(),
            Some("platform/services/chorus-hooks/src/hooks/memory_gate.rs")
        );
        assert_eq!(
            match_cargo_case_path("hooks::pair_gate::tests::allows_non_code_files", crate_dir, &rows, &names).as_deref(),
            Some("platform/services/chorus-hooks/src/hooks/pair_gate.rs")
        );
        // a crate-root test (lib.rs) still resolves through the unique bare name
        assert_eq!(
            match_cargo_case_path("tests::only_here", crate_dir, &rows, &names).as_deref(),
            Some("platform/services/chorus-hooks/src/lib.rs")
        );
    }

    /// NEGATIVE PROOF: a module path that names none of the candidate files
    /// stays unjoined — the resolver never picks "the first one".
    #[test]
    fn module_path_naming_no_registered_file_stays_unjoined() {
        let (rows, names) = hook_rows();
        let crate_dir = "platform/services/chorus-hooks";
        assert_eq!(match_cargo_case_path("hooks::sparql_guard::tests::allows_non_code_files", crate_dir, &rows, &names), None);
        assert_eq!(match_cargo_case_path("allows_non_code_files", crate_dir, &rows, &names), None);
        assert_eq!(match_cargo_case_path("hooks::memory_gate::tests::allows_non_code_files", "platform/services/other", &rows, &names), None);
    }

    #[test]
    fn nextest_paths_keep_the_module_chain() {
        let out = "PASS [   0.012s] chorus-hooks hooks::log_first_gate::tests::allows_non_code_files\nFAIL [   0.100s] chorus-hooks::pulse_roles_4077 counts_roles\n";
        let cases = parse_nextest_case_paths(out);
        assert_eq!(cases[0], ("hooks::log_first_gate::tests::allows_non_code_files".to_string(), "pass".to_string()));
        assert_eq!(nextest_bare_name(&cases[0].0), "allows_non_code_files");
        assert_eq!(cases[1], ("counts_roles".to_string(), "fail".to_string()));
    }

    // --- shell suites store their one verdict ---

    #[test]
    fn shell_suite_stores_one_case_named_by_file() {
        let c = shell_suite_case("platform/scripts/test-agent-state.sh", true);
        assert_eq!((c.file_path.as_str(), c.test_name.as_str(), c.result.as_str()),
            ("platform/scripts/test-agent-state.sh", "test-agent-state.sh", "pass"));
        assert_eq!(shell_suite_case("platform/tests/x.test.sh", false).result, "fail");
    }

    // --- the report lists every case and splits by kind ---

    // ---- #4106 — every never-run registration in exactly one state ----

}

// ── #4111 — a skip is a verdict, not a missing result ──────────────────────────
#[cfg(test)]
mod tap_skip_directive_4111 {
    use super::{parse_bats_cases, split_tap_skip};

    // Verbatim from `bats --tap platform/tests/nudge-health.bats`, 2026-09-06.
    const REAL: &str = "\
1..9
ok 1 health check script exists and is executable
ok 2 health check succeeds when role sessions are running # skip UNMEASURABLE: role sessions or tmux panes not visible from this test context
ok 3 health check reports all roles reachable # skip UNMEASURABLE: role sessions or tmux panes not visible from this test context
ok 4 health check detects missing role window
ok 5 AC8: a vscode session is healthy via --vscode, never no-window (the 84x false alarm) # skip no live vscode session registered in this env
not ok 6 something genuinely broke
";

    #[test]
    fn a_skipped_case_carries_its_registered_name_and_a_skip_verdict() {
        let cases = parse_bats_cases(REAL);
        let skipped: Vec<&(String, String)> = cases.iter().filter(|(_, v)| v == "skip").collect();
        assert_eq!(skipped.len(), 3, "{:?}", cases);
        assert_eq!(skipped[0].0, "health check succeeds when role sessions are running");
        assert_eq!(skipped[1].0, "health check reports all roles reachable");
        assert_eq!(
            skipped[2].0,
            "AC8: a vscode session is healthy via --vscode, never no-window (the 84x false alarm)"
        );
    }

    /// The negative proof, and the whole reason this exists: the old parser
    /// stripped `# skip` as a PREFIX, which never matched, so the directive
    /// stayed glued to the name. Those rows could not join the registry, and
    /// the three nudge-health cases read as never-ran on every nightly while
    /// the suite itself reported 9 pass, 0 fail.
    #[test]
    fn negative_proof_the_directive_is_never_left_glued_to_the_name() {
        for (name, _) in parse_bats_cases(REAL) {
            assert!(!name.contains("# skip"), "directive left in the name: {}", name);
            assert!(!name.contains("UNMEASURABLE"), "reason left in the name: {}", name);
        }
    }

    /// A skip must not be laundered into a pass either — that is how a suite
    /// reports green while three of its cases never ran.
    #[test]
    fn negative_proof_a_skip_is_not_counted_as_a_pass() {
        let cases = parse_bats_cases(REAL);
        let passes: Vec<&(String, String)> = cases.iter().filter(|(_, v)| v == "pass").collect();
        assert_eq!(passes.len(), 2, "only the two genuinely-ok cases: {:?}", cases);
        assert_eq!(cases.iter().filter(|(_, v)| v == "fail").count(), 1);
    }

    /// A `#` inside a real test name is not a directive. Without this the fix
    /// would truncate honest names, which is the same defect pointed the other
    /// way.
    #[test]
    fn control_a_hash_inside_a_name_is_left_alone() {
        assert_eq!(split_tap_skip("handles # in a path"), None);
        assert_eq!(split_tap_skip("emits a # skipped-looking token"), None);
        let cases = parse_bats_cases("ok 1 handles # in a path\n");
        assert_eq!(cases[0].0, "handles # in a path");
        assert_eq!(cases[0].1, "pass");
    }

    #[test]
    fn control_a_bare_directive_with_no_reason_still_splits() {
        assert_eq!(split_tap_skip("the name # skip"), Some("the name"));
    }
}

#[cfg(test)]
mod shell_counts_4131 {
    use super::parse_shell_counts;

    #[test]
    fn harness_summary_wins_over_a_later_stray_results_line() {
        // NEGATIVE PROOF for the old parser: the last "Results:" line won, so a
        // scanner's trailing "Results: 0 ok 0" read the suite as 0/0.
        let out = "SAST clean\n=== Results: 2 passed, 0 failed ===\ntrivy: Results: 0 of 0\n";
        assert_eq!(parse_shell_counts(out), Some((2, 0)));
    }

    #[test]
    fn loose_form_still_parses_when_no_harness_summary() {
        assert_eq!(parse_shell_counts("Results: 3 passed, 1 failed"), Some((3, 1)));
    }

    #[test]
    fn no_summary_is_none_not_zero_zero() {
        assert_eq!(parse_shell_counts("SAST clean\nSCA clean\n"), None);
    }
}

#[cfg(test)]
mod tsv_unescape_4135 {
    use super::{parse_case_tsv, tsv_unescape};

    #[test]
    fn undoes_jq_tsv_backslash_escape() {
        assert_eq!(tsv_unescape(r"escapes newlines to literal \\n"), r"escapes newlines to literal \n");
    }

    #[test]
    fn negative_proof_raw_tsv_name_does_not_equal_the_registry_name() {
        // the state this exists to separate: without the unescape the join misses
        let raw = r"escapes newlines to literal \\n";
        assert_ne!(raw, r"escapes newlines to literal \n");
    }

    #[test]
    fn parse_case_tsv_applies_it() {
        let rows = parse_case_tsv("a.test.ts\tescapes newlines to literal \\\\n\tpassed\n");
        assert_eq!(rows[0].test_name, r"escapes newlines to literal \n");
    }
}

#[cfg(test)]
mod athena_join_4136 {
    use super::{join_cases, CaseResult, TestRow};

    fn row(f: &str) -> TestRow {
        TestRow { file_path: f.into(), covers: String::new(), pyramid_layer: String::new(), hermeticity: String::new(), test_concern: String::new(), needs: String::new() }
    }

    /// #4271 — a dynamic case keeps its OWN identity. `describe.each` /
    /// `test.each` generate N cases from ONE literal `it()` in source, so the
    /// registry can only ever hold the bare it-name. The join used to rewrite
    /// every emitted fullName to that bare name, so on the 2026-09-22 03:00
    /// run cards-api-permutation.test.ts produced 42 TestResult rows with
    /// distinct testName = 1 and distinct ofTest = 1: 42 real cases wearing
    /// one name, and a tally that read "ran 9417" for 8,710 distinct tests.
    ///
    /// The identity and the join key are different facts. Both survive.
    #[test]
    fn a_dynamic_case_keeps_its_own_name_and_still_joins_its_registered_row() {
        let f = "directing/products/cards/tests/cards-api-permutation.test.ts";
        let rows = vec![row(f)];
        let names: Vec<String> = vec!["runs without throwing".into()];
        let ents: Vec<String> = vec!["test-cards-api-permutation".into()];
        let cases = vec![
            CaseResult { file_path: f.into(), test_name: "cards CLI — permutation matrix (#2245) add P1 runs without throwing".into(), result: "pass".into() },
            CaseResult { file_path: f.into(), test_name: "cards CLI — permutation matrix (#2245) add P2 runs without throwing".into(), result: "pass".into() },
            CaseResult { file_path: f.into(), test_name: "cards CLI — permutation matrix (#2245) move WIP runs without throwing".into(), result: "pass".into() },
        ];
        let (joined, unjoined) = join_cases(&cases, &rows, &names, &ents);
        assert_eq!(unjoined, 0);
        assert_eq!(joined.len(), 3);
        let identities: std::collections::HashSet<&str> = joined.iter().map(|(c, _, _)| c.test_name.as_str()).collect();
        assert_eq!(identities.len(), 3, "three cases ran, three names survive: {:?}", identities);
        for (c, ent, reg) in &joined {
            assert_eq!(ent, "test-cards-api-permutation", "all three answer for the one registered row");
            assert_eq!(reg, "runs without throwing", "and report WHICH row they answer for");
            assert!(c.test_name.ends_with(reg.as_str()), "the join key is a suffix of the identity");
        }
    }

    /// NEGATIVE PROOF (#3734): an EXACT match must report the registered name
    /// too, not an empty string. Otherwise the census joins on "" for every
    /// ordinary case and reads all 8,749 registered tests as never-ran — the
    /// silent phantom census Kade flagged before this was written.
    #[test]
    fn negative_proof_an_exact_match_still_reports_its_registered_name() {
        let f = "platform/tests/a.bats";
        let rows = vec![row(f)];
        let names: Vec<String> = vec!["one".into()];
        let ents: Vec<String> = vec!["e1".into()];
        let cases = vec![CaseResult { file_path: f.into(), test_name: "one".into(), result: "pass".into() }];
        let (joined, _) = join_cases(&cases, &rows, &names, &ents);
        assert_eq!(joined[0].2, "one", "an exact match reports its own name as the join key, never empty");
        assert_eq!(joined[0].0.test_name, "one");
    }

    /// #4136 — the two athena names that read never-ran on 2026-09-10. jest's
    /// fullName is "<describe> <it-name>" and the describe here ends in the
    /// same word the it-name starts with ("…/actors actors returns 404 …").
    #[test]
    fn describe_ending_in_the_it_names_first_word_still_joins_the_longest_suffix() {
        let f = "platform/api/tests/athena.integration.test.ts";
        let rows = vec![row(f), row(f), row(f)];
        let names: Vec<String> = vec![
            "returns 404 for unknown domain".into(),
            "actors returns 404 for unknown domain".into(),
            "completeness returns 404 for unknown domain".into(),
        ];
        let ents: Vec<String> = vec!["bare".into(), "actors".into(), "completeness".into()];
        let cases = vec![
            CaseResult { file_path: f.into(), test_name: "GET /api/athena/domains/:id/prior-art returns 404 for unknown domain".into(), result: "pass".into() },
            CaseResult { file_path: f.into(), test_name: "GET /api/athena/domains/:id/actors actors returns 404 for unknown domain".into(), result: "pass".into() },
            CaseResult { file_path: f.into(), test_name: "GET /api/athena/domains/:id/completeness completeness returns 404 for unknown domain".into(), result: "pass".into() },
        ];
        let (joined, unjoined) = join_cases(&cases, &rows, &names, &ents);
        let mut ents_hit: Vec<&str> = joined.iter().map(|(_, e, _)| e.as_str()).collect();
        ents_hit.sort();
        assert_eq!(unjoined, 0, "every emitted case must join");
        assert_eq!(ents_hit, vec!["actors", "bare", "completeness"], "each fullName joins ITS registered name, not the bare one twice");
    }
}

#[cfg(test)]
mod integration_tier_4139 {
    use super::{
        integration_measured_report, jest_project_args, join_cases,
        parse_case_tsv, parse_rows_and_names,
    };

    // #4111 passed `--selectProjects hermetic` unconditionally; platform/api's
    // 266 integration tests stopped running 2026-09-08 while the lane read green.
    #[test]
    fn hermetic_project_selected_only_when_integration_is_off() {
        assert_eq!(jest_project_args(true, false), vec!["--selectProjects", "hermetic"]);
        assert!(jest_project_args(false, false).is_empty(), "no projects → bare jest");
        assert!(jest_project_args(false, true).is_empty());
    }

    #[test]
    fn negative_proof_integration_on_runs_both_projects() {
        // the state #4111 could not separate: stack up, RUN_INTEGRATION=true,
        // and jest still told to run hermetic only
        let args = jest_project_args(true, true);
        assert!(!args.iter().any(|a| a == "--selectProjects"), "got {:?}", args);
    }

    // #4135 unescaped jq's @tsv doubling on the runner side only. The registry
    // read goes through @tsv too, so the two sides of the join disagreed.
    #[test]
    fn registry_name_is_unescaped_like_the_runner_name() {
        let (_, names, _) = parse_rows_and_names(
            "platform/api/tests/sparql-helpers.test.ts\tservices\tunit\tescapes newlines to literal \\\\n\tent-1\thermetic\t\n",
        );
        assert_eq!(names[0], r"escapes newlines to literal \n");
    }

    #[test]
    fn negative_proof_backslash_case_joins_its_registered_row() {
        let (rows, names, ents) = parse_rows_and_names(
            "platform/api/tests/sparql-helpers.test.ts\tservices\tunit\tescapes newlines to literal \\\\n\tent-1\thermetic\t\n",
        );
        let cases = parse_case_tsv(
            "platform/api/tests/sparql-helpers.test.ts\tescSparql escapes newlines to literal \\\\n\tpassed\n",
        );
        let (joined, unjoined) = join_cases(&cases, &rows, &names, &ents);
        assert_eq!(unjoined, 0, "the newline case must join (it was dropped 2026-09-10 17:47)");
        assert_eq!(joined[0].1, "ent-1");
        assert_eq!(joined[0].2, r"escapes newlines to literal \n");
        assert_eq!(joined[0].0.test_name, r"escSparql escapes newlines to literal \n");
    }

    // "integration: 1484 needs-stack test(s) ran with the live stack" was the
    // registry count, printed before anything ran.
    #[test]
    fn integration_line_reports_what_ran_not_what_was_registered() {
        let line = integration_measured_report(1484, 266);
        assert!(line.contains("266 ran of 1484"), "got {}", line);
        assert!(!line.contains("1484 needs-stack test(s) ran"), "got {}", line);
    }

    #[test]
    fn negative_proof_zero_executed_prints_zero() {
        let line = integration_measured_report(1484, 0);
        assert!(line.starts_with("integration: 0 ran of 1484"), "got {}", line);
        assert!(line.contains("NOT"), "zero must read as a failure to run, got {}", line);
    }
}

#[cfg(test)]
mod stack_probe_4140 {
    use super::{classify_probe, integration_report_unmeasurable, stack_state, ProbeState, StackState};

    // 2026-09-11 08:20: one `curl --max-time 3`, no retry, called athena-make DOWN
    // while it was serving a 20s ledger page. 1,484 needs-stack tests were skipped.
    #[test]
    fn a_timeout_is_unmeasurable_not_down() {
        assert_eq!(classify_probe(28, "000"), ProbeState::Unmeasurable);
    }

    #[test]
    fn refused_is_down_and_a_200_is_up() {
        assert_eq!(classify_probe(7, "000"), ProbeState::Down);
        assert_eq!(classify_probe(0, "200"), ProbeState::Up);
        assert_eq!(classify_probe(22, "503"), ProbeState::Down, "a non-2xx answer is a service saying no");
    }

    #[test]
    fn negative_proof_the_old_bool_collapsed_busy_into_down() {
        // the state the old probe could not separate
        let old_bool = |exit: i32| exit == 0;
        assert_eq!(old_bool(28), old_bool(7), "old probe: timeout and refused read the same");
        assert_ne!(classify_probe(28, "000"), classify_probe(7, "000"));
    }

    #[test]
    fn stack_state_names_the_slow_service_separately_from_the_down_one() {
        let probes = vec![
            ("chorus-api", ProbeState::Up, "200 in 12ms".to_string()),
            ("athena-make", ProbeState::Unmeasurable, "000 in 10004ms x2".to_string()),
        ];
        match stack_state(&probes) {
            StackState::Unmeasurable(why) => assert!(why.contains("athena-make") && why.contains("10004ms"), "{why}"),
            other => panic!("expected Unmeasurable, got {:?}", other),
        }
        let probes = vec![("athena-make", ProbeState::Down, "refused".to_string())];
        assert!(matches!(stack_state(&probes), StackState::Down(_)));
        let probes = vec![("athena-make", ProbeState::Up, "200 in 5ms".to_string())];
        assert!(matches!(stack_state(&probes), StackState::Up));
    }

    #[test]
    fn down_wins_over_unmeasurable_when_both_present() {
        let probes = vec![
            ("chorus-api", ProbeState::Down, "refused".to_string()),
            ("athena-make", ProbeState::Unmeasurable, "000 in 10004ms x2".to_string()),
        ];
        assert!(matches!(stack_state(&probes), StackState::Down(_)));
    }

    #[test]
    fn unmeasurable_line_is_not_green_and_carries_the_latency() {
        let line = integration_report_unmeasurable(1484, "athena-make: 000 in 10004ms x2");
        assert!(line.starts_with("integration: UNMEASURABLE"), "{line}");
        assert!(line.contains("1484") && line.contains("10004ms"), "{line}");
        assert!(line.contains("NOT run") && !line.contains("typed skip"), "busy is not the typed skip: {line}");
    }
}

/// #4152 — run a child under a wall-clock cap and return (rc, stdout+stderr).
/// Both pipes are drained on threads WHILE the child runs. The old form read
/// them only after exit, so any child writing more than the 64 KB pipe buffer
/// (cargo llvm-cov's stderr) blocked on write, never exited, and was killed at
/// the cap: the chorus-hooks coverage red of 2026-09-11/12. Negative proof in
/// tests/nightly-to-zero-4152.rs.
pub fn run_capped(mut cmd: std::process::Command, cap: std::time::Duration) -> (i32, String) {
    use std::io::Read;
    use std::process::Stdio;
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (127, format!("spawn failed: {}", e)),
    };
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut p) = pipe { let _ = p.read_to_end(&mut buf); }
            buf
        })
    };
    let out_t = drain(child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let err_t = drain(child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>));
    let t0 = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                let so = out_t.join().unwrap_or_default();
                let se = err_t.join().unwrap_or_default();
                return (st.code().unwrap_or(1), format!("{}{}", String::from_utf8_lossy(&so), String::from_utf8_lossy(&se)));
            }
            Ok(None) => {
                if t0.elapsed() > cap {
                    let _ = child.kill();
                    let _ = child.wait();
                    // the pipes close with the child; join so the threads never leak
                    let _ = out_t.join();
                    let _ = err_t.join();
                    return (124, format!("SUITE TIMEOUT rc=124 after {}s", cap.as_secs()));
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            Err(e) => return (1, format!("wait failed: {}", e)),
        }
    }
}

#[cfg(test)]
mod ui_flows_verdict_4154 {
    use super::*;

    #[test]
    fn selecting_no_spec_is_unmeasured_not_red() {
        assert_eq!(no_summary_verdict(PlaywrightNoSummary::SelectedNoSpec), None);
    }

    #[test]
    fn negative_proof_a_crash_is_still_red() {
        // The guard must separate the two states it exists for: if a crash also
        // read as unmeasured, a runner that fell over would pass silently.
        assert_eq!(no_summary_verdict(PlaywrightNoSummary::Crashed), Some(false));
    }

    #[test]
    fn the_classifier_still_names_the_two_states_from_real_output() {
        let empty = "Error: No tests found.\nmake sure the filters match";
        let crashed = "TypeError: cannot read properties of undefined";
        assert_eq!(no_summary_verdict(classify_playwright_no_summary(empty)), None);
        assert_eq!(no_summary_verdict(classify_playwright_no_summary(crashed)), Some(false));
    }
}

/// #4435 — how to run a node:test package one file at a time, read from its
/// package.json `test` script: the `npm run <x>` steps that must run first
/// (agent-adapters' tests load `../dist`, so `npm run build && node --test …`)
/// and the runner with its glob dropped, so one file can be appended.
#[derive(Debug, PartialEq, Eq)]
pub struct NodeTestPlan {
    pub before: Vec<Vec<String>>,
    pub prog: String,
    pub args: Vec<String>,
    /// #4440 — `VAR=value` words ahead of the runner, set on its environment
    pub env: Vec<(String, String)>,
}

/// The `test` value inside package.json's `scripts`, wherever it sits on the
/// line. The old reader split the first `:` of the line holding `"test":`,
/// which on a one-line `"scripts": { "build": …, "test": … }` returned the
/// whole object and ran a program named `{`.
pub fn package_test_script(package_json: &str) -> Option<String> {
    let scripts = &package_json[package_json.find("\"scripts\"")?..];
    let at = scripts.find("\"test\"")? + "\"test\"".len();
    let rest = scripts[at..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => out.push(chars.next()?),
            c => out.push(c),
        }
    }
    None
}

/// The plan for a node:test `test` script, or None when it is not this lane's
/// (no `--test`) or has a step before the runner other than `npm run <x>`.
pub fn node_test_plan(script: &str) -> Option<NodeTestPlan> {
    let steps: Vec<&str> = script.split("&&").map(str::trim).filter(|s| !s.is_empty()).collect();
    let (runner, before) = steps.split_last()?;
    let mut toks = runner.split_whitespace().peekable();
    // #4440 — `CHORUS_SYNTHETIC=1 tsx --test …` (the old MCP server since #4186,
    // 2026-10-04): the env words were read as the program, it could not be
    // spawned, and the nightly scored it UNMEASURED from 10-05 on (retired #4515).
    let mut env = Vec::new();
    while let Some((k, v)) = toks.peek().and_then(|t| t.split_once('=')).filter(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')) {
        env.push((k.to_string(), v.to_string()));
        toks.next();
    }
    let prog = toks.next()?.to_string();
    // keep flags, drop the glob (anything that is not a flag)
    let args: Vec<String> = toks.filter(|t| t.starts_with('-')).map(str::to_string).collect();
    if !args.iter().any(|a| a == "--test") {
        return None;
    }
    let mut pre = Vec::new();
    for step in before {
        let words: Vec<String> = step.split_whitespace().map(str::to_string).collect();
        if words.len() != 3 || words[0] != "npm" || words[1] != "run" {
            return None;
        }
        pre.push(words);
    }
    let (prog, args) = if prog == "tsx" {
        let mut v = vec!["--no-install".to_string(), "tsx".to_string()];
        v.extend(args);
        ("npx".to_string(), v)
    } else {
        (prog, args)
    };
    Some(NodeTestPlan { before: pre, prog, args, env })
}

/// node:test files a package's script globs: `.test.ts/.js` and, #4435, the
/// CommonJS / ESM forms `.test.cjs/.mjs` (agent-adapters).
pub fn is_node_test_file(name: &str) -> bool {
    [".test.ts", ".test.js", ".test.cjs", ".test.mjs"].iter().any(|s| name.ends_with(s))
}

#[cfg(test)]
mod node_test_plan_4435 {
    use super::*;

    const AGENT_ADAPTERS: &str = r#"{
  "name": "@chorus/agent-adapters", "version": "0.1.0", "private": true,
  "scripts": { "build": "tsc", "test": "npm run build && node --test tests/*.test.cjs" },
  "devDependencies": { "@types/node": "25.6.0" }
}"#;

    #[test]
    fn env_words_before_the_runner_are_env_not_the_program() {
        let p = node_test_plan("CHORUS_SYNTHETIC=1 tsx --test tests/*.test.ts").unwrap();
        assert_eq!(p.env, vec![("CHORUS_SYNTHETIC".to_string(), "1".to_string())]);
        assert_eq!(p.prog, "npx");
        assert_eq!(p.args, vec!["--no-install", "tsx", "--test"]);
        // NEGATIVE PROOF: no env words, no env; a flag with `=` is not env
        let q = node_test_plan("node --test --test-reporter=tap tests/").unwrap();
        assert!(q.env.is_empty());
        assert_eq!(q.prog, "node");
    }

    #[test]
    fn a_one_line_scripts_object_yields_the_test_script() {
        assert_eq!(package_test_script(AGENT_ADAPTERS).as_deref(), Some("npm run build && node --test tests/*.test.cjs"));
    }

    #[test]
    fn a_build_step_runs_first_then_node_test_per_file() {
        let plan = node_test_plan("npm run build && node --test tests/*.test.cjs").unwrap();
        assert_eq!(plan.before, vec![vec!["npm".to_string(), "run".into(), "build".into()]]);
        assert_eq!((plan.prog.as_str(), plan.args.clone()), ("node", vec!["--test".to_string()]));
    }

    #[test]
    fn tsx_and_plain_node_scripts_keep_their_shape() {
        let tsx = node_test_plan("tsx --test tests/*.test.ts").unwrap();
        assert_eq!(tsx.prog, "npx");
        assert_eq!(tsx.args, vec!["--no-install", "tsx", "--test"]);
        assert!(tsx.before.is_empty());
    }

    // NEGATIVE PROOF — the shape that ran a program named `{`, and steps this
    // lane will not run blind, are refused rather than guessed.
    #[test]
    fn not_node_test_or_an_unknown_pre_step_is_refused() {
        assert_eq!(node_test_plan("cucumber-js --tags @gate"), None);
        assert_eq!(node_test_plan("rm -rf x && node --test t.cjs"), None);
        assert_ne!(node_test_plan(&package_test_script(AGENT_ADAPTERS).unwrap()).unwrap().prog, "{");
    }

    #[test]
    fn cjs_and_mjs_are_test_files() {
        assert!(is_node_test_file("runtime.test.cjs") && is_node_test_file("x.test.mjs"));
        assert!(!is_node_test_file("gemini-fixture.cjs"));
    }
}

/// #4236 — the integration count comes from the selection, both halves.
#[cfg(test)]
mod selected_needs_stack_4236 {
    use super::integration_report_none_selected;

    /// The none-selected line names the unit's count so the reader can tell
    /// "the diff covers none" from "the unit has none".
    #[test]
    fn the_none_selected_line_names_the_units_count() {
        let line = integration_report_none_selected(134);
        assert!(line.contains("none selected"), "{line}");
        assert!(line.contains("134"), "{line}");
        assert!(!line.contains("NOT run"), "{line}");
    }
}

/// #4238 — the needs-stack count reads every lane, not just jest.
#[cfg(test)]
mod needs_stack_in_selection_4238 {
    use super::{needs_stack_in_selection, TestRow};

    fn ns(file: &str) -> TestRow {
        TestRow {
            file_path: file.to_string(),
            covers: "x".to_string(),
            pyramid_layer: "integration".to_string(),
            hermeticity: "needs-stack".to_string(),
            test_concern: String::new(),
            needs: String::new(),
        }
    }

    fn everywhere(_f: &str) -> bool {
        true
    }

    fn set(items: &[&str]) -> std::collections::BTreeSet<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// NEGATIVE PROOF — Silas's #4229. His units were Rust crates and bats
    /// suites, so the jest lane narrowed nothing and the old count fell back to
    /// the whole unit: the plan line said 498 while 75 ran, and he took that
    /// number to Jeff as the cause of the six minutes.
    #[test]
    fn a_card_with_no_jest_selection_counts_its_units_rows() {
        let rows = vec![
            ns("platform/services/athena-deploy/tests/a.rs"),
            ns("platform/tests/4125-source-delete-refused.bats"),
        ];
        let narrowed: Vec<String> = Vec::new();
        assert_eq!(
            needs_stack_in_selection(&rows, &narrowed, &set(&[]), &everywhere),
            2
        );
    }

    /// A package the jest lane narrowed counts only the files it named — the
    /// #4234 case, where one hermetic file was selected out of 134 rows.
    #[test]
    fn a_narrowed_package_counts_only_its_chosen_files() {
        let rows = vec![
            ns("directing/clearing/tests/a.test.ts"),
            ns("directing/clearing/tests/b.test.ts"),
        ];
        let narrowed = vec!["directing/clearing".to_string()];
        assert_eq!(
            needs_stack_in_selection(&rows, &narrowed, &set(&[]), &everywhere),
            0
        );
        assert_eq!(
            needs_stack_in_selection(
                &rows,
                &narrowed,
                &set(&["directing/clearing/tests/a.test.ts"]),
                &everywhere
            ),
            1
        );
    }

    /// The mixed card: one narrowed package plus a whole crate. The crate's row
    /// counts, the package's unchosen row does not.
    #[test]
    fn a_mixed_card_counts_each_lane_by_its_own_rule() {
        let rows = vec![
            ns("directing/clearing/tests/a.test.ts"),
            ns("platform/services/werk-test/tests/z.rs"),
        ];
        let narrowed = vec!["directing/clearing".to_string()];
        assert_eq!(
            needs_stack_in_selection(&rows, &narrowed, &set(&[]), &everywhere),
            1
        );
    }
}

/// #4251 — no plan line when the stack is up.
#[cfg(test)]
mod no_plan_line_4251 {
    use super::{integration_measured_report, integration_report};

    /// NEGATIVE PROOF — the three wrong plan lines, in order. Each claimed a
    /// count before any lane had decided what to run:
    ///   #4234  "134 needs-stack test(s) ran"  — one file was selected
    ///   #4229  "498 … ran"                    — 75 ran
    ///   #4251  "532 … ran"                    — 109 ran
    /// The word "ran" in a line printed BEFORE the run is the defect; a count
    /// there cannot be right except by luck.
    #[test]
    fn the_plan_line_claimed_ran_before_anything_ran() {
        let line = integration_report(532, None);
        assert!(line.contains("ran"), "{line}");
        assert!(line.contains("532"), "{line}");
        // the measured line, after the run, says what actually happened
        assert_eq!(
            integration_measured_report(532, 109),
            "integration: 109 ran of 532 registered needs-stack test(s) (live stack)"
        );
    }

    /// The states the run DOES know before it starts still print: a down stack
    /// is a fact, not a prediction.
    #[test]
    fn a_down_stack_is_still_announced_up_front() {
        let line = integration_report(12, Some("fuseki"));
        assert!(line.contains("SKIPPED"), "{line}");
        assert!(line.contains("fuseki"), "{line}");
        assert!(line.contains("12"), "{line}");
    }

    /// Zero registered is its own explicit state, never silence (#3443).
    #[test]
    fn zero_registered_is_still_said_out_loud() {
        assert_eq!(
            integration_report(0, None),
            "integration: none registered needs-stack for this diff"
        );
    }
}

/// #4436 — a unit's wall time as the log shows it: `0.4s`, `12.4s`, `6m31s`.
pub fn fmt_secs(secs: f64) -> String {
    if secs < 60.0 {
        format!("{:.1}s", secs)
    } else {
        let s = secs.round() as u64;
        format!("{}m{:02}s", s / 60, s % 60)
    }
}

/// #4436 — the `n` slowest units, slowest first, and the test step's total.
pub fn slowest_units_report(costs: &[(String, f64)], n: usize, total_secs: f64) -> String {
    let mut sorted: Vec<&(String, f64)> = costs.iter().collect();
    sorted.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    let mut out = format!("   test step {} over {} unit(s); slowest:\n", fmt_secs(total_secs), costs.len());
    for (name, secs) in sorted.into_iter().take(n) {
        out.push_str(&format!("   {:>8}  {}\n", fmt_secs(*secs), name));
    }
    out
}

#[cfg(test)]
mod unit_timing_4436 {
    use super::*;

    #[test]
    fn times_read_the_way_a_person_reads_them() {
        assert_eq!(fmt_secs(0.42), "0.4s");
        assert_eq!(fmt_secs(12.44), "12.4s");
        assert_eq!(fmt_secs(391.0), "6m31s");
    }

    #[test]
    fn the_report_lists_the_slowest_first_and_the_total() {
        let costs = vec![("bats:a".to_string(), 2.0), ("jest:b".to_string(), 391.0), ("cargo-test:c".to_string(), 0.0)];
        let r = slowest_units_report(&costs, 2, 400.0);
        let lines: Vec<&str> = r.lines().collect();
        assert_eq!(lines[0], "   test step 6m40s over 3 unit(s); slowest:");
        assert!(lines[1].ends_with("jest:b") && lines[1].contains("6m31s"), "{}", lines[1]);
        assert!(lines[2].ends_with("bats:a"));
        assert_eq!(lines.len(), 3, "n caps the list");
    }

    // NEGATIVE PROOF — a 0s unit is never reported as the slowest.
    #[test]
    fn a_zero_second_unit_is_not_the_slowest() {
        let costs = vec![("cargo-test:c".to_string(), 0.0), ("bats:a".to_string(), 2.0)];
        assert!(slowest_units_report(&costs, 1, 2.0).lines().nth(1).unwrap().ends_with("bats:a"));
    }
}

// ── #4419 reopened — a changed file's domains come from the TESTS that
// exercise it, never from what the file's own text mentions ──────────────────
//
// Jeff, 2026-10-06: "tagging the file is the wrong spot … we are tagging the
// suites or cases". Text guessing gave server.ts 22 domains, pre-commit 6 (one
// per binary it calls), service-instances.ttl `tests`. Now: changed file →
// the registered tests that exercise it → those tests' own `covers` → every
// test in those domains.

/// A file exercised by more tests than this is a hub (server.ts: every api test
/// imports the app); it is narrowed to the tests that call its changed routes.
pub const HUB_EXERCISERS: usize = 25;

/// How a test names the file it exercises: `<parent dir>/<stem>` — the shape of
/// an import (`../src/server`), a script path (`hooks/pre-commit`) and a data
/// path (`data/service-instances.ttl`) alike. None for a Rust source file: its
/// crate's tests exercise it.
/// A path the runner executes as a test: a new one runs itself before the
/// crawler has registered it.
pub fn is_test_file(f: &str) -> bool {
    let name = f.rsplit('/').next().unwrap_or(f);
    f.ends_with(".bats")
        || [".test.", ".spec."].iter().any(|m| name.contains(m))
        || (f.ends_with(".rs") && f.contains("/tests/"))
        || is_test_suite_path(f)
}

/// #4419 reopen — a file tests read rather than run or import: not code and
/// not a test (a .tsv fixture, a golden .yaml, a .ttl, Cargo.toml, a config).
pub fn is_data_file(f: &str) -> bool {
    !is_code(f) && !is_test_file(f) && f.rsplit('/').next().is_some_and(|n| n.contains('.'))
}

/// #4419 reopen — the names a test uses for a data file: the file name, its
/// stem, and its own folder when that folder is specific (`ac-1007`, not
/// `fixtures`). A stem shorter than 4 characters is too common to count.
pub fn data_file_keys(f: &str) -> Vec<String> {
    const GENERIC: [&str; 12] = ["fixtures", "tests", "test", "data", "testdata", "golden", "src", "config",
                                 "Cargo", "package", "index", "README"];
    let p = std::path::Path::new(f);
    let mut keys = Vec::new();
    // a generic name (Cargo.toml, config.toml) is named by every test; its
    // crate's tests cover it instead (exercisers_of falls back to them)
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if !GENERIC.contains(&stem) {
        if let Some(n) = p.file_name().and_then(|n| n.to_str()) {
            keys.push(n.to_string());
        }
        if stem.len() >= 4 {
            keys.push(stem.to_string());
        }
    }
    if let Some(d) = p.parent().and_then(|d| d.file_name()).and_then(|d| d.to_str()) {
        if !GENERIC.contains(&d) && !d.starts_with('.') && p.parent().map(|x| x.components().count() > 2).unwrap_or(false) {
            keys.push(d.to_string());
        }
    }
    // #4889 run 5/8 — a generic file at the repo root (package.json) has no crate to fall
    // back to, so no test could ever claim it and every change to it was UNMEASURED. A
    // test claims it by its root path as a test spells it, `$ROOT/package.json`; the bare
    // name stays unclaimed (every test names some package.json).
    if GENERIC.contains(&stem) && !f.contains('/') {
        keys.push(format!("ROOT/{f}"));
    }
    keys.dedup();
    keys
}

#[cfg(test)]
mod root_data_file_4889 {
    use super::*;
    #[test]
    fn a_root_generic_file_is_claimed_by_its_root_path_only() {
        assert_eq!(data_file_keys("package.json"), vec!["ROOT/package.json".to_string()]);
        assert!(mentions(r#"[ "$(pinned "$ROOT/package.json")" = "17.4.3" ]"#, "ROOT/package.json"));
        // negative proofs: the bare name, another package's file, a nested generic file
        assert!(!mentions("reads its package.json", "ROOT/package.json"));
        assert!(!mentions("$ROOT/platform/api/package.json", "ROOT/package.json"));
        assert!(data_file_keys("platform/api/package.json").is_empty());
    }
}

pub fn mention_key(path: &str) -> Option<String> {
    if path.ends_with(".rs") {
        return None;
    }
    let p = std::path::Path::new(path);
    let stem = p.file_stem()?.to_str()?;
    let parent = p.parent()?.file_name()?.to_str()?;
    Some(format!("{parent}/{stem}"))
}

/// `text` names `key` as a whole path piece: the character after it is not
/// part of a longer name (`src/server` is not `src/server-helpers`).
pub fn mentions(text: &str, key: &str) -> bool {
    let part = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    text.match_indices(key).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + key.len()..].chars().next();
        !before.is_some_and(part) && !after.is_some_and(part)
    })
}

/// #4499 — a path with its file's last extension dropped. Only the file name
/// counts: `roles/silas/.sensitive-paths` stays whole (it was cut to
/// `roles/silas/`, so every test naming that folder exercised the file).
pub fn without_extension(f: &str) -> String {
    let (dir, name) = f.rsplit_once('/').map(|(d, n)| (Some(d), n)).unwrap_or((None, f));
    let name = match name.rsplit_once('.') {
        Some((a, _)) if !a.is_empty() => a,
        _ => name,
    };
    dir.map(|d| format!("{d}/{name}")).unwrap_or_else(|| name.to_string())
}

/// How a test at `test` imports `f` relatively, extension dropped:
/// `platform/pulse/src/a.test.ts` → `platform/pulse/src/peers.ts` is `./peers`.
pub fn relative_import(test: &str, f: &str) -> Option<String> {
    let tdir: Vec<&str> = test.rsplit_once('/')?.0.split('/').collect();
    let (fdir, fname) = f.rsplit_once('/')?;
    // #4499 — the last extension only: `com.chorus.x.plist` imports as
    // `com.chorus.x`, never `com` (which named every plist in the folder),
    // and a dotfile has no import name
    let stem = fname.rsplit_once('.').map(|(a, _)| a).unwrap_or(fname);
    let stem = Some(stem).filter(|s| !s.is_empty() && !fname.starts_with('.'))?;
    let fdir: Vec<&str> = fdir.split('/').collect();
    let common = tdir.iter().zip(&fdir).take_while(|(a, b)| a == b).count();
    let ups = tdir.len() - common;
    let mut parts: Vec<String> = if ups == 0 { vec![".".into()] } else { vec!["..".into(); ups] };
    parts.extend(fdir[common..].iter().map(|s| s.to_string()));
    parts.push(stem.to_string());
    Some(parts.join("/"))
}

/// The literal a test writes for a route: everything before its first `:param`.
pub fn route_literal(route: &str) -> &str {
    route.find("/:").map(|i| &route[..i]).unwrap_or(route).trim_end_matches('/')
}

/// The registered tests that exercise one changed file. `text_of` reads a test
/// file; `crate_of` names the Rust crate a path sits in; `changed_routes` is
/// Some(routes) when every changed line of the file sits in a route handler.
/// #4440 — the package source files that import `f`, directly or through
/// other files, by relative import (what jest's --findRelatedTests followed).
/// Expansion stops at a hub — a file more than HUB_EXERCISERS tests already
/// exercise (server.ts) — so one helper does not select a whole package;
/// the hubs it stopped at are returned so the run can name them.
pub fn importers_of(
    f: &str,
    sources: &[String],
    text_of: &dyn Fn(&str) -> Option<String>,
    is_hub: &dyn Fn(&str) -> bool,
) -> (Vec<String>, Vec<String>) {
    let mut seen: std::collections::BTreeSet<String> = Default::default();
    let mut hubs: std::collections::BTreeSet<String> = Default::default();
    let mut frontier = vec![f.to_string()];
    while let Some(cur) = frontier.pop() {
        for src in sources {
            if src == f || seen.contains(src) || hubs.contains(src) {
                continue;
            }
            let imports = text_of(src).is_some_and(|t| relative_import(src, &cur).is_some_and(|r| mentions(&t, &r)));
            if !imports {
                continue;
            }
            if is_hub(src) {
                hubs.insert(src.clone());
                continue;
            }
            seen.insert(src.clone());
            frontier.push(src.clone());
        }
    }
    (seen.into_iter().collect(), hubs.into_iter().collect())
}

pub fn exercisers_of(
    f: &str,
    rows: &[TestRow],
    text_of: &dyn Fn(&str) -> Option<String>,
    crate_of: &dyn Fn(&str) -> Option<String>,
    changed_routes: Option<&[String]>,
) -> Vec<String> {
    // #4555 — a repo-root file (Cargo.toml, Cargo.lock: the workspace) has no folder
    // to key on, so a test exercises it by naming the file itself, e.g. `$ROOT/Cargo.lock`
    let at_root = !f.contains('/');
    let mut out: Vec<String> = match (mention_key(f), crate_of(f)) {
        _ if at_root => rows.iter().map(|r| &r.file_path)
            .filter(|p| text_of(p).is_some_and(|t| mentions(&t, f)))
            .cloned().collect(),
        (None, Some(c)) => rows.iter().map(|r| &r.file_path)
            .filter(|p| p.starts_with(&format!("{c}/"))).cloned().collect(),
        // inside a TS package `src/server` names a different file in every
        // package, so only the exact relative import or the full path counts
        // (#4432 replay: clearing's server.ts matched 79 platform/api tests)
        (Some(key), _) => {
            let full = without_extension(f);
            let in_pkg = ts_package_of(f).is_some();
            rows.iter().map(|r| &r.file_path)
                .filter(|p| text_of(p).is_some_and(|t| {
                    mentions(&t, &full)
                        || relative_import(p, f).is_some_and(|r| mentions(&t, &r))
                        || (!in_pkg && mentions(&t, &key))
                }))
                .cloned().collect()
        }
        (None, None) => Vec::new(),
    };
    // #4419 reopen — a data file (fixture, golden, manifest, config) is read by
    // tests, never imported: a test that names its file, its stem or its own
    // folder exercises it, and a crate's data falls to the crate's tests. 8 card
    // runs on 8 cards were refused on 2026-10-09/10 for files their own tests
    // read (fixtures/ac-1007/*.tsv, card-ac-4456.ttl, .cargo/config.toml).
    if out.is_empty() && is_data_file(f) {
        let keys = data_file_keys(f);
        out = rows.iter().map(|r| &r.file_path)
            .filter(|p| text_of(p).is_some_and(|t| keys.iter().any(|k| mentions(&t, k))))
            .cloned().collect();
        if out.is_empty() {
            if let Some(c) = crate_of(f) {
                out = rows.iter().map(|r| &r.file_path).filter(|p| p.starts_with(&format!("{c}/"))).cloned().collect();
            }
        }
    }
    // #4412 — a cucumber step definition is exercised by the feature files
    // that use its steps; nothing imports it, so it was refused as untagged
    if out.is_empty() && is_step_definition(f) {
        let prefixes = text_of(f).map(|t| step_prefixes(&t)).unwrap_or_default();
        out = rows.iter().map(|r| &r.file_path)
            .filter(|p| is_feature_suite(p) && text_of(p).is_some_and(|t| feature_uses_step(&t, &prefixes)))
            .cloned().collect();
    }
    if out.len() > HUB_EXERCISERS {
        if let Some(routes) = changed_routes {
            // every test that calls a changed route, whether it imports the
            // app or reaches it over HTTP from another package (Silas, #4440)
            let lits: Vec<&str> = routes.iter().map(|r| route_literal(r)).filter(|l| !l.is_empty()).collect();
            out = rows.iter().map(|r| &r.file_path)
                .filter(|p| text_of(p).is_some_and(|t| lits.iter().any(|l| mentions(&t, l))))
                .cloned().collect();
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Express-style route registrations in a source file, with each handler's
/// extent: (first line, last line, route paths), 1-based. A registration is a
/// line starting `app.|router.` + get/post/put/patch/delete/all, its path(s) the
/// quoted string(s) before the handler; its extent runs to the first line that
/// closes at column 0 (`})` / `});`).
pub fn route_extents(src: &str) -> Vec<(usize, usize, Vec<String>)> {
    let lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim_start();
        let Some(rest) = ["app.", "router."].iter().find_map(|p| t.strip_prefix(p)) else { continue };
        let Some(args) = ["get(", "post(", "put(", "patch(", "delete(", "all("].iter().find_map(|m| rest.strip_prefix(m)) else { continue };
        // the path argument: a quoted string, or an array of them, before the first `,` that follows it
        let head = args.split("=>").next().unwrap_or(args);
        let mut paths = Vec::new();
        let mut cur = String::new();
        let mut quote: Option<char> = None;
        for c in head.chars() {
            match (quote, c) {
                (None, '\'' | '"' | '`') => quote = Some(c),
                (Some(q), c) if c == q => { paths.push(std::mem::take(&mut cur)); quote = None; }
                (Some(_), c) => cur.push(c),
                (None, ',') if !paths.is_empty() && !head.trim_start().starts_with('[') => break,
                (None, ']') => break,
                _ => {}
            }
        }
        paths.retain(|p| p.starts_with('/'));
        if paths.is_empty() {
            continue;
        }
        let end = lines[i..].iter().position(|l| l.starts_with("})")).map(|k| i + k).unwrap_or(i);
        out.push((i + 1, end + 1, paths));
    }
    out
}

/// The route paths whose handlers hold every changed line, or None when any
/// changed line sits outside every route (a helper, an import, a middleware) —
/// then a hub keeps every test that exercises it.
pub fn routes_of_changed_lines(
    extents: &[(usize, usize, Vec<String>)],
    changed: &[usize],
) -> Option<std::collections::BTreeSet<String>> {
    let mut out = std::collections::BTreeSet::new();
    for &l in changed {
        let (_, _, paths) = extents.iter().find(|(a, b, _)| *a <= l && l <= *b)?;
        out.extend(paths.iter().cloned());
    }
    if out.is_empty() { None } else { Some(out) }
}

/// A changed line that cannot change behaviour by itself: a named import
/// (`import { a, b } from './x';`) only brings a symbol in, and the line that
/// USES it sits in a route. A side-effect import (`import './x'`) still counts.
pub fn is_named_import(line: &str) -> bool {
    let t = line.trim();
    t.starts_with("import ") && t.contains(" from ")
}

/// New-side line numbers from `git diff -U0` output (`@@ -a,b +c,d @@`). A pure
/// deletion (`+c,0`) counts the line it sits after, so it still names a place.
pub fn changed_lines_from_unified_diff(diff: &str) -> Vec<usize> {
    let mut out = Vec::new();
    for l in diff.lines().filter(|l| l.starts_with("@@")) {
        let Some(plus) = l.split_whitespace().find(|w| w.starts_with('+')) else { continue };
        let mut it = plus[1..].split(',');
        let start: usize = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        let count: usize = it.next().and_then(|s| s.parse().ok()).unwrap_or(1);
        if count == 0 {
            out.push(start.max(1));
        } else {
            out.extend(start..start + count);
        }
    }
    out
}

#[cfg(test)]
mod hub_routes_4436 {
    use super::*;

    const SERVER: &str = "import x from 'y';\n\
app.use(express.json());\n\
app.get('/api/chorus/search', async (req, res) => {\n\
  const r = 1;\n\
  res.json(r);\n\
});\n\
\n\
function helper() { return 2; }\n\
\n\
app.get(['/borg/quality', '/borg/quality/'], (_req, res) =>\n\
  res.send('ok'));\n\
app.post(\"/api/cards/:id\", handler);\n";

    #[test]
    fn routes_and_their_handler_lines_are_found() {
        let e = route_extents(SERVER);
        assert_eq!(e[0], (3, 6, vec!["/api/chorus/search".to_string()]));
        assert_eq!(e[1].2, vec!["/borg/quality".to_string(), "/borg/quality/".to_string()]);
        assert_eq!(e[2].2, vec!["/api/cards/:id".to_string()]);
    }

    #[test]
    fn a_change_inside_one_route_names_that_route_only() {
        let e = route_extents(SERVER);
        let r = routes_of_changed_lines(&e, &[4, 5]).unwrap();
        assert_eq!(r.into_iter().collect::<Vec<_>>(), vec!["/api/chorus/search".to_string()]);
    }

    // NEGATIVE PROOF — a change outside every route (the helper, the imports)
    // is not narrowed: the caller keeps every domain of the file.
    #[test]
    fn a_change_outside_every_route_is_not_narrowed() {
        let e = route_extents(SERVER);
        assert_eq!(routes_of_changed_lines(&e, &[4, 8]), None);
        assert_eq!(routes_of_changed_lines(&e, &[1]), None);
    }

    #[test]
    fn a_named_import_is_not_behaviour_but_a_side_effect_import_is() {
        assert!(is_named_import("import { fetchContextPriorities, statusesFromBucketRows } from './handlers/context-priorities';"));
        assert!(!is_named_import("import './register-hooks';"));
        assert!(!is_named_import("  const r = 1;"));
    }

    #[test]
    fn diff_hunks_give_new_side_lines() {
        let d = "diff --git a/x b/x\n@@ -10,2 +10,3 @@ fn\n+a\n@@ -40 +41 @@\n@@ -50,2 +52,0 @@\n";
        assert_eq!(changed_lines_from_unified_diff(d), vec![10, 11, 12, 41, 52]);
    }
}

/// #4539 AC4 — the changed files no test claims and no unit refuses: each is
/// UNMEASURED "no test covers <path>". Prose and role state (scope_irrelevant)
/// are no build or test input and are left out. Pure.
pub fn uncovered_changes(untagged: &[String], refused: &[(String, String)]) -> Vec<String> {
    untagged
        .iter()
        .filter(|f| !refused.iter().any(|(r, _)| r == *f))
        .filter(|f| !scope_irrelevant(f))
        .cloned()
        .collect()
}

/// #4419 — the untagged changed files that sit in a package or crate: each one
/// used to run its whole unit. Returned (file, unit) so the run can refuse and
/// name them. A file in no unit has nothing to run and is not refused.
/// #4419 reopened (Jeff 2026-10-06 "wtf") — a test file werk-test has a
/// runner for: a bats suite, a jest/spec test inside a TS package, or a cargo
/// integration test. A bare `test-*.sh` is none of these: it never runs.
pub fn runnable_test(f: &str, in_ts_package: bool) -> bool {
    let name = f.rsplit('/').next().unwrap_or(f);
    f.ends_with(".bats")
        || (in_ts_package && [".test.", ".spec."].iter().any(|m| name.contains(m)))
        // #4412 — the UI lane runs proving/flows/ (ui_lane_fires, playwright
        // testDir); a changed flow spec was refused as having no runner
        || (f.starts_with("proving/flows/") && name.contains(".spec."))
        || (f.ends_with(".rs") && f.contains("/tests/"))
        // #4474 — a shell suite runs on the card lane by its shebang since
        // #4440 reopened (unit_for_test); refusing a changed one as unrunnable
        // contradicted the lane, which had run the same file one run earlier
        || is_shell_suite(f)
        // #4530 — a cucumber feature runs alone in the bdd lane (#4292); its
        // step file's exercisers were dropped here as "not runnable"
        || is_feature_suite(f)
}

/// #4505 (Kade 2026-11-01) — the jest/node:test files a run may hand its runner:
/// only those still on disk. A test file the card deletes is on the diff and was
/// passed to `jest --runTestsByPath`, which fails the whole unit with ENOENT
/// ("Test suite failed to run") while every test that exists passed (#4505 run 1:
/// 657 passed, 0 failed, unit FAIL). Returns (keep, dropped); the caller names
/// what it dropped. `exists` is injected so the rule is unit-tested.
pub fn existing_test_files(files: &[String], exists: &dyn Fn(&str) -> bool) -> (Vec<String>, Vec<String>) {
    files.iter().cloned().partition(|f| exists(f))
}

/// #4505 — what a jest unit runs. `Nothing` is its own answer, never an empty
/// path list: `jest --runTestsByPath` with no paths runs the whole package.
#[derive(Debug, PartialEq)]
pub enum JestPaths {
    Run(Vec<String>),
    Nothing(String),
}

pub fn jest_paths(files: &[String], exists: &dyn Fn(&str) -> bool) -> (JestPaths, Vec<String>) {
    let (kept, dropped) = existing_test_files(files, exists);
    if kept.is_empty() {
        (JestPaths::Nothing("every selected test file is deleted on this card".into()), dropped)
    } else {
        (JestPaths::Run(kept), dropped)
    }
}

/// #4505 R1-PIPE-2 — whether a package a selected suite lives in is built.
/// The entry is package.json's `main` (what its integration tests spawn).
#[derive(Debug, PartialEq)]
pub enum BuildNeed {
    Ready,
    Build,
    NotBuildable(String),
}

/// A package with a build script is always built when a suite in it runs: an entry
/// already on disk may be a stale build of older source (Kade, 69b0857e4 review).
pub fn build_need(main: Option<&str>, has_build_script: bool, exists: &dyn Fn(&str) -> bool) -> BuildNeed {
    if has_build_script {
        return BuildNeed::Build;
    }
    match main {
        None => BuildNeed::Ready,
        Some(entry) if exists(entry) => BuildNeed::Ready,
        Some(entry) => BuildNeed::NotBuildable(format!("not built: {entry} is missing and the package has no build script")),
    }
}

/// #4505 R1-PIPE-2 — package.json's top-level `main`, whitespace-tolerant, no JSON dependency.
/// Only a top-level key counts: the first `"main"` before any nested object opens.
pub fn package_main(json: &str) -> Option<String> {
    let mut depth = 0i32;
    let b = json.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    while i < b.len() {
        let c = b[i];
        if in_str {
            if c == b'\\' { i += 2; continue; }
            if c == b'"' { in_str = false; }
        } else if c == b'"' {
            if depth == 1 && json[i..].starts_with("\"main\"") {
                // a "main" that is a value, not the key, does not end the scan
                let value = json[i + 6..].trim_start().strip_prefix(':')
                    .and_then(|r| r.trim_start().strip_prefix('"'))
                    .and_then(|r| r.find('"').map(|e| r[..e].to_string()));
                if value.is_some() { return value; }
            }
            in_str = true;
        } else if c == b'{' { depth += 1; } else if c == b'}' { depth -= 1; }
        i += 1;
    }
    None
}

/// #4505 R1-PIPE-2 — the package's scripts declare a `build`.
pub fn package_has_build_script(json: &str) -> bool {
    let Some(at) = json.find("\"scripts\"") else { return false };
    let rest = &json[at..];
    let end = rest.find('}').unwrap_or(rest.len());
    rest[..end].contains("\"build\"")
}

#[cfg(test)]
mod jest_paths_build_need_4505 {
    use super::*;

    #[test]
    fn all_deleted_is_nothing_with_its_reason() {
        let files = vec!["p/tests/gone.test.ts".to_string()];
        let (paths, dropped) = jest_paths(&files, &|_| false);
        assert_eq!(paths, JestPaths::Nothing("every selected test file is deleted on this card".into()));
        assert_eq!(dropped, files);
    }

    #[test]
    fn one_kept_runs_only_that_one() {
        let files = vec!["p/tests/a.test.ts".to_string(), "p/tests/gone.test.ts".to_string()];
        let (paths, _) = jest_paths(&files, &|f| f.ends_with("a.test.ts"));
        assert_eq!(paths, JestPaths::Run(vec!["p/tests/a.test.ts".to_string()]));
    }

    // NEGATIVE PROOF (#3734): Nothing is never returned while an existing file is selected.
    #[test]
    fn negative_proof_nothing_never_hides_an_existing_file() {
        for n in 1..4 {
            let files: Vec<String> = (0..n).map(|i| format!("p/tests/t{i}.test.ts")).collect();
            for keep in 0..n {
                let k = format!("p/tests/t{keep}.test.ts");
                let (paths, _) = jest_paths(&files, &|f| f == k);
                assert!(matches!(paths, JestPaths::Run(ref v) if v == &vec![k.clone()]), "{paths:?}");
            }
        }
    }

    #[test]
    fn a_missing_entry_with_a_build_script_is_built() {
        assert_eq!(build_need(Some("dist/server.js"), true, &|_| false), BuildNeed::Build);
        assert_eq!(build_need(None, false, &|_| false), BuildNeed::Ready);
        assert_eq!(build_need(Some("dist/server.js"), false, &|_| true), BuildNeed::Ready);
    }

    // NEGATIVE PROOF (Kade): an entry already on disk is never trusted while the package
    // can build — a stale dist of older source must not pass as built.
    #[test]
    fn negative_proof_a_present_entry_is_rebuilt_not_trusted() {
        assert_eq!(build_need(Some("dist/server.js"), true, &|_| true), BuildNeed::Build);
    }

    #[test]
    fn package_main_and_build_script_are_read_from_package_json() {
        let j = "{\n  \"name\": \"x\",\n  \"main\": \"dist/server.js\",\n  \"scripts\": { \"build\": \"tsc\", \"test\": \"jest\" }\n}";
        assert_eq!(package_main(j).as_deref(), Some("dist/server.js"));
        assert!(package_has_build_script(j));
        // a nested "main" is not the package's entry, and a test-only scripts block has no build
        let k = "{ \"config\": { \"main\": \"no\" }, \"scripts\": { \"test\": \"jest\" } }";
        assert_eq!(package_main(k), None);
        // a "main" that is a VALUE before the key does not stop the scan (Kade)
        assert_eq!(package_main(r#"{"name":"main","main":"dist/x.js"}"#).as_deref(), Some("dist/x.js"));
        assert!(!package_has_build_script(k));
    }

    // NEGATIVE PROOF: no build script and no entry is "not built", never a pass.
    #[test]
    fn negative_proof_unbuildable_is_named_not_built() {
        match build_need(Some("dist/server.js"), false, &|_| false) {
            BuildNeed::NotBuildable(r) => assert!(r.starts_with("not built: dist/server.js"), "{r}"),
            other => panic!("expected NotBuildable, got {other:?}"),
        }
    }
}

#[cfg(test)]
mod existing_test_files_4505 {
    use super::existing_test_files;

    #[test]
    fn a_deleted_test_file_is_dropped_and_named_the_rest_still_run() {
        let files = vec!["directing/products/cards/tests/a.test.ts".to_string(),
                         "directing/products/cards/tests/gone.test.ts".to_string()];
        let (keep, dropped) = existing_test_files(&files, &|f| !f.ends_with("gone.test.ts"));
        assert_eq!(keep, vec!["directing/products/cards/tests/a.test.ts".to_string()]);
        assert_eq!(dropped, vec!["directing/products/cards/tests/gone.test.ts".to_string()]);
    }

    // NEGATIVE PROOF (#3734): a file that exists is never dropped, so the
    // filter cannot hide a real test by calling it missing.
    #[test]
    fn negative_proof_an_existing_test_file_is_never_dropped() {
        let files = vec!["x/tests/a.test.ts".to_string(), "x/tests/b.test.ts".to_string()];
        let (keep, dropped) = existing_test_files(&files, &|_| true);
        assert_eq!(keep, files);
        assert!(dropped.is_empty());
    }
}

/// Source a card can break: code by extension, or an extension-less script.
pub fn is_code(f: &str) -> bool {
    let name = f.rsplit('/').next().unwrap_or(f);
    match name.rsplit_once('.') {
        Some((_, ext)) => matches!(ext, "ts" | "tsx" | "js" | "cjs" | "mjs" | "rs" | "py" | "sh" | "bash"),
        None => f.starts_with("platform/scripts/") || f.starts_with("platform/hooks/"),
    }
}

/// The changed files a run must not pass over: a changed test the pipeline
/// cannot run, and changed code no runnable test exercises. #4420 run 8:
/// chorus-werk-status changed, its only test was test-cws-3782.sh, 0 ran, pass.
/// A test werk-test cannot run is fine when a runnable one runs it
/// (cws-3782.bats runs test-cws-3782.sh): `sel.exercisers` says which.
pub fn unrun_changes(
    changed: &[String],
    sel: &DomainSelection,
    runnable: &dyn Fn(&str) -> bool,
) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    for f in changed {
        if is_test_file(f) {
            if !runnable(f) && sel.exercisers.get(f).is_none_or(|e| e.is_empty()) {
                out.push((f.clone(), "a test the pipeline has no runner for"));
            }
        } else if is_code(f) && sel.untagged.contains(f) {
            out.push((f.clone(), "no test the pipeline can run exercises it"));
        }
    }
    out
}

pub fn untagged_in_a_unit(untagged: &[String], unit_of: &dyn Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    untagged.iter().filter_map(|f| unit_of(f).map(|u| (f.clone(), u))).collect()
}

#[cfg(test)]
mod untagged_refused_4419 {
    use super::*;

    fn unit(f: &str) -> Option<String> {
        f.strip_prefix("platform/api/").map(|_| "platform/api".to_string())
    }

    #[test]
    fn an_untagged_file_in_a_package_is_named_for_refusal() {
        let got = untagged_in_a_unit(&["platform/api/src/x.ts".into(), "README.md".into()], &unit);
        assert_eq!(got, vec![("platform/api/src/x.ts".to_string(), "platform/api".to_string())]);
    }

    // NEGATIVE PROOF — a file in no unit is not refused (nothing would have run).
    #[test]
    fn a_file_in_no_unit_is_not_refused() {
        assert!(untagged_in_a_unit(&["README.md".into()], &unit).is_empty());
    }
}

#[cfg(test)]
mod card_coverage_3983 {
    use super::card_coverage;

    #[test]
    fn a_card_whose_covering_tests_ran_is_covered_with_the_count() {
        assert_eq!(card_coverage("model", 2, 14), ("covered", 14));
    }

    /// NEGATIVE PROOF: units touched and none of their registered tests ran is
    /// its own state, never covered and never quiet
    #[test]
    fn a_card_whose_covering_tests_did_not_run_is_zero_coverage() {
        assert_eq!(card_coverage("model", 2, 0), ("zero-coverage", 0));
        assert_ne!(card_coverage("model", 2, 0).0, card_coverage("model", 2, 1).0);
    }

    #[test]
    fn no_units_and_an_unread_registry_are_their_own_states() {
        assert_eq!(card_coverage("model", 0, 0), ("no-code", 0));
        assert_eq!(card_coverage("fallback", 3, 9).0, "registry-unreadable");
        assert_eq!(card_coverage("fallback", 0, 0).0, "registry-unreadable");
    }
}

#[cfg(test)]
mod own_build_4442 {
    use super::own_build_to_run;
    use std::path::Path;

    const WERK: &str = "/w/kade-1";
    fn own() -> std::path::PathBuf { std::path::PathBuf::from(crate::built_binary(WERK, &crate::current_account(), "werk-test")) }
    fn ch(v: &[&str]) -> Vec<String> { v.iter().map(|s| s.to_string()).collect() }
    const INSTALLED: &str = "/home/chorus-werk/kade-bin/werk-test";

    #[test]
    fn a_card_that_changes_werk_test_is_run_by_its_own_build() {
        let got = own_build_to_run(WERK, &ch(&["platform/services/werk-test/src/lib.rs"]), Path::new(INSTALLED), false, &|_| true);
        assert_eq!(got, Ok(Some(own())));
    }

    /// NEGATIVE PROOF: other cards stay on the installed werk-test, and the
    /// handed-to build never hands over again (no exec loop)
    #[test]
    fn other_cards_and_the_own_build_itself_do_not_hand_over() {
        assert_eq!(own_build_to_run(WERK, &ch(&["platform/api/src/x.ts"]), Path::new(INSTALLED), false, &|_| true), Ok(None));
        let wt = ch(&["platform/services/werk-test/src/lib.rs"]);
        assert_eq!(own_build_to_run(WERK, &wt, Path::new(INSTALLED), true, &|_| true), Ok(None));
        assert_eq!(own_build_to_run(WERK, &wt, &own(), false, &|_| true), Ok(None));
        // #4555 — a build of this werk anywhere inside it is the card's own build
        let in_werk = Path::new(WERK).join("an/old/build/folder/werk-test");
        assert_eq!(own_build_to_run(WERK, &wt, &in_werk, false, &|_| false), Ok(None));
    }

    /// A card that changes werk-test with no build of its own blocks; it is
    /// never quietly judged by the installed one
    #[test]
    fn a_missing_own_build_blocks() {
        let got = own_build_to_run(WERK, &ch(&["platform/services/werk-test/src/main.rs"]), Path::new(INSTALLED), false, &|_| false);
        assert!(got.unwrap_err().contains("its own build is missing"));
    }
}

// #4499 reopen 3 — found by writing the rule into the graph: a test that named
// one plist exercised all 16 in its folder (`com.chorus.x.plist` imported as
// `com`), and a test naming `roles/silas/` exercised `.sensitive-paths` there.
#[cfg(test)]
mod extension_4499 {
    use super::*;
    fn row(p: &str) -> TestRow {
        TestRow { file_path: p.into(), covers: String::new(), pyramid_layer: String::new(), hermeticity: String::new(), test_concern: String::new(), needs: String::new() }
    }

    #[test]
    fn a_dotted_name_imports_by_its_whole_stem() {
        assert_eq!(relative_import("platform/scripts/t.sh", "config/launchagents/com.chorus.share-guard.plist").as_deref(), Some("../../config/launchagents/com.chorus.share-guard"));
        assert_eq!(without_extension("roles/silas/.sensitive-paths"), "roles/silas/.sensitive-paths");
        assert_eq!(without_extension("platform/api/src/server.ts"), "platform/api/src/server");
    }

    #[test]
    fn negative_proof_naming_one_plist_does_not_exercise_its_neighbours() {
        let text = |_: &str| Some("REPO_PLIST=\"$SCRIPT_DIR/../../config/launchagents/com.chorus.share-guard.plist\"".to_string());
        let rows = [row("platform/scripts/t.sh")];
        let none = |_: &str| None;
        assert_eq!(exercisers_of("config/launchagents/com.chorus.share-guard.plist", &rows, &text, &none, None), vec!["platform/scripts/t.sh"]);
        assert!(exercisers_of("config/launchagents/com.chorus.athena-make.plist", &rows, &text, &none, None).is_empty());
    }

    #[test]
    fn negative_proof_naming_a_folder_does_not_exercise_its_dotfile() {
        let text = |_: &str| Some("ls roles/silas/ | wc -l".to_string());
        let none = |_: &str| None;
        assert!(exercisers_of("roles/silas/.sensitive-paths", &[row("platform/tests/x.bats")], &text, &none, None).is_empty());
    }
}

/// #4531 — the env var every spawned suite reads to learn its lane, and its
/// value: `nightly` or `card`. Timing checks run only when it says nightly.
pub const LANE_ENV: &str = "WERK_TEST_LANE";
pub fn lane_name(nightly: bool) -> &'static str {
    if nightly { "nightly" } else { "card" }
}

#[cfg(test)]
mod nightly_only_4539 {
    use super::*;

    fn row(f: &str, needs: &str) -> TestRow {
        TestRow { file_path: f.into(), covers: "tests".into(), pyramid_layer: String::new(), hermeticity: String::new(), test_concern: String::new(), needs: needs.into() }
    }

    /// The werk's own header decides; a header-less file falls to its row.
    #[test]
    fn a_needs_header_leaves_the_test_to_the_nightly() {
        let files = vec!["platform/tests/4446-wiring.bats".to_string(), "platform/tests/plain.bats".to_string()];
        let text = |f: &str| -> Option<String> {
            Some(if f.contains("4446") { "#!/usr/bin/env bats\n# @test-type: integration\n# @needs: machine\n".into() } else { "# @test-type: unit\n".into() })
        };
        let got = nightly_only_files(&files, &[], &text);
        assert_eq!(got, vec![("platform/tests/4446-wiring.bats".to_string(), "machine".to_string())]);
        assert_eq!(nightly_only_report(&got), "1 tests run nightly only: platform/tests/4446-wiring.bats (needs: machine)");
        // an unreadable file (deleted in the werk) answers from its row
        let gone = |_: &str| -> Option<String> { None };
        assert_eq!(nightly_only_files(&files[..1], &[row(&files[0], "nightly")], &gone),
            vec![(files[0].clone(), "nightly".to_string())]);
    }

    #[test]
    fn a_selection_all_left_to_the_nightly_is_not_ran_nothing() {
        let n = vec![("a.test.ts".to_string(), "nightly".to_string())];
        assert!(left_to_nightly(&["a.test.ts".to_string()], &n));
        // NEGATIVE PROOF: one file the card run should have run, or an empty
        // selection, is still a lane that ran nothing
        assert!(!left_to_nightly(&["a.test.ts".to_string(), "b.test.ts".to_string()], &n));
        assert!(!left_to_nightly(&[], &n));
    }

    /// NEGATIVE PROOF (#4539 AC5): remove the header and the card run selects
    /// the test again — even while its row still says machine, because the card
    /// ships the file without the header.
    #[test]
    fn negative_proof_removing_the_header_puts_the_test_back_in_the_card_run() {
        let f = vec!["platform/tests/4446-wiring.bats".to_string()];
        let stale_row = [row(&f[0], "machine")];
        let without = |_: &str| -> Option<String> { Some("# @test-type: integration\n".into()) };
        assert!(nightly_only_files(&f, &stale_row, &without).is_empty());
        assert_eq!(nightly_only_report(&[]), "0 tests run nightly only");
    }
}

#[cfg(test)]
mod uncovered_4539 {
    use super::*;

    #[test]
    fn a_changed_path_no_test_claims_is_named() {
        let untagged = vec!["platform/config/x.yaml".to_string(), "README.md".to_string(), "platform/api/src/a.ts".to_string()];
        let refused = vec![("platform/api/src/a.ts".to_string(), "platform/api".to_string())];
        // the refused one is named by the refusal; prose is no test input
        assert_eq!(uncovered_changes(&untagged, &refused), vec!["platform/config/x.yaml".to_string()]);
    }

    /// NEGATIVE PROOF: a path some test claims is never in the untagged list,
    /// so it is never reported; an empty list reports nothing.
    #[test]
    fn negative_proof_a_claimed_path_is_not_uncovered() {
        let ex: std::collections::HashMap<String, Vec<String>> =
            [("platform/config/x.yaml".to_string(), vec!["platform/tests/x.bats".to_string()])].into_iter().collect();
        let sel = domain_selection(&["platform/config/x.yaml".to_string()], &ex, &[]);
        assert!(uncovered_changes(&sel.untagged, &[]).is_empty());
        let none: std::collections::HashMap<String, Vec<String>> = Default::default();
        let sel = domain_selection(&["platform/config/x.yaml".to_string()], &none, &[]);
        assert_eq!(uncovered_changes(&sel.untagged, &[]), vec!["platform/config/x.yaml".to_string()]);
    }
}

/// #4915 round 2 (Jeff's go 11-07 08:47) — the domain a test file declares in its
/// `@domain:` header: the first such comment line (`#`, `//`, `*`) or a JSON
/// `"@domain":` key in the first 2,000 chars. The same rule chorus-crawl's
/// validate reads (#4334, domain.rs `declared_domain`), so the two can never
/// disagree about what a file declares.
pub fn declared_domain(content: &str) -> Option<String> {
    let head: String = content.chars().take(2000).collect();
    for line in head.lines() {
        let t = line.trim_start();
        let json = t.strip_prefix("\"@domain\"").map(|r| format!("@domain:{}", r.trim_start().trim_start_matches(':').trim_start().trim_start_matches('"')));
        let Some(t) = json.as_deref().or_else(|| t.strip_prefix("//").or_else(|| t.strip_prefix('#')).or_else(|| t.strip_prefix('*'))) else { continue };
        let t = t.trim_start();
        const TAG: &str = "@domain:";
        if t.len() < TAG.len() || !t.is_char_boundary(TAG.len()) || !t[..TAG.len()].eq_ignore_ascii_case(TAG) {
            continue;
        }
        let word: String = t[TAG.len()..].trim_start().chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect::<String>().to_ascii_lowercase();
        if !word.is_empty() {
            return Some(word);
        }
    }
    None
}

/// #4915 round 2 — the changed test files whose `@domain:` names a domain the
/// store does not list, as (path, domain). On 11-07, 19 such files landed
/// (`proving`, `chorus`, `autonomy`, then `werk`) and the crawler alerted for
/// hours; werk-test refuses them before the land instead. A file with no header
/// is not judged here (the crawler places it by its rules).
pub fn unlisted_test_domains(changed: &[(String, String)], listed: &[String]) -> Vec<(String, String)> {
    changed.iter()
        .filter(|(f, _)| is_test_file(f) && !f.contains("/fixtures/"))
        .filter_map(|(f, c)| declared_domain(c).map(|d| (f.clone(), d)))
        .filter(|(_, d)| !listed.iter().any(|l| l == d))
        .collect()
}

/// #4965 AC6 (from #4935) — the changed test files that declare no `@domain:` at
/// all. The crawler reported them as test-declared-domain-missing after they
/// landed; werk-test refuses them before anything runs, naming each file.
/// Fixtures are not tests of their own and are not judged.
pub fn untagged_test_files(changed: &[(String, String)]) -> Vec<String> {
    changed.iter()
        .filter(|(f, _)| is_test_file(f) && !f.contains("/fixtures/"))
        .filter(|(_, c)| declared_domain(c).is_none())
        .map(|(f, _)| f.clone())
        .collect()
}
