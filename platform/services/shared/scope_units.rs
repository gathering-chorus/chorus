// @domain: tests — picked by its owner, Kade, from the crawler's candidates (#4538)
// scope_units.rs — the ONE diff→units scoping core (#3783 build, #3821 tests).
// Source-included by werk-build AND werk-test (same pattern as failure_class.rs:
// not a crate, not a verb — one file both compile) so the two legs can never
// drift: what a diff can affect is a single answer, asked twice.
//
// Pure over its inputs: the caller supplies its unit set (build units and test
// units differ — a lib-only crate has tests but no binary), the DECLARED edges
// (TS `file:` deps + cargo path deps), and the diff. FULL is the loud escape,
// never the silent default.

/// A scopable unit: its stable name + werk-relative dir (no trailing slash).
#[derive(Debug, PartialEq, Eq, Clone)]
pub struct ScopeUnit {
    pub name: String,
    pub dir: String,
}

/// The scoping verdict: unit NAMES in (possibly empty) scope, or FULL with the
/// reason the caller must log.
#[derive(Debug, PartialEq, Eq)]
pub enum ScopeVerdict {
    Scoped(Vec<String>),
    Full(String),
}

/// Files that can never change build/test OUTPUT: prose, rendered assets,
/// role state, dashboards, static public/ trees.
pub fn scope_irrelevant(f: &str) -> bool {
    let ext = [".md", ".html", ".png", ".jpg", ".jpeg", ".gif", ".svg", ".txt", ".pdf"]
        .iter()
        .any(|e| f.ends_with(e));
    // #4169 — platform/launchd/ joins the list for the same reason platform/scripts/
    // and platform/tests/ are on it: a plist is a SCHEDULE, not an input to any
    // build or test output. It was the one unmapped path in #4166's five-file diff,
    // and it cost that card 314 units and 61 minutes.
    // #4173 — platform/tests/ came OFF this list (Silas, 2026-09-14: "I overshot
    // from not-a-build-input to not-worth-running"). A suite is not a build
    // input, but editing one must still RUN it; is_test_suite_path below scopes
    // a changed suite to itself instead of to nothing.
    // #4173 — .github/workflows/ is the pipeline's own definition. Changing it
    // changes how a run is ORCHESTRATED, not what any unit builds or tests, and
    // there is no unit it could scope to; the workflow is proven by the run it
    // drives plus the bats that read it.
    // #4197 — proving/domains/ holds the alert RULES (yml + their sibling
    // scripts) the alert-runner reads at tick time. A rule is not an input to
    // any build or test output; it is proven by the shell suites under
    // proving/scripts/tests/, which scope to themselves (is_test_suite_path).
    // Without this, re-pointing crawler-error.yml refused the run as unmapped.
    // #4389 — platform/hooks/ (git hooks) is the same kind of file as
    // .github/workflows/: it orchestrates, it is no build input, and the bats
    // suites that name a hook are pulled in by coverage (is_governed_surface).
    // Editing pre-commit refused #4333's run as unmapped.
    // #4446 — config/launchagents/ and proving/config/launchagents/ hold plists,
    // the same kind of file as platform/launchd/: what launchd runs, no build
    // input. Wrapping 13 of them in service-run refused the run as unmapped.
    let dir = ["designing/", "roles/", "docs/", "knowledge/", "dashboards/", "messages/",
               "platform/scripts/", "platform/launchd/", "skills/", ".claude/",
               ".github/", "proving/domains/", "platform/hooks/",
               "config/launchagents/", "proving/config/launchagents/"]
        .iter()
        .any(|d| f.starts_with(d));
    // #4173 — git's own metadata is on the list for the same reason a plist is:
    // .gitignore decides what git TRACKS, never what a build or test produces.
    // It was the second unmapped path in this card's diff (the first, a runtime
    // watermark, belonged in .gitignore — which is how the two met).
    // #4285 — .metadata_never_index is the same kind of file: it tells
    // Spotlight what NOT to index (a fresh werk's npm install set off a
    // mdworker storm at load 41 on 2026-09-24 because worktrees lacked it).
    // It decides nothing about any build or test output.
    let vcs = matches!(
        f.rsplit('/').next().unwrap_or(f),
        ".gitignore" | ".gitattributes" | ".gitmodules" | ".metadata_never_index"
    );
    // #4333 — the werk-code contract inventory is read only by
    // platform/scripts/werk-code-contract.sh; the suite that runs that script
    // (platform/tests/werk-code-contract.bats) is pulled in by coverage, the
    // same way an edited script pulls in the suites that name it.
    let contract = f == "platform/config/werk-code-contract.tsv"
        // #4850 — the #3424 bounded-surface list, read at run time by the
        // chorus-hooks guard; the_real_platform_config_canonical_surfaces_json_parses
        // _with_both_axes_4850 (bounded_surfaces_test.rs) parses the real file.
        || f == "platform/config/canonical-surfaces.json"
        // #5098 AC4 — the phase-budget table, read at run time by werk-test's report step;
        // werk-test product_budget_5098.rs (the_live_table_gives_wine_diary_its_120s_budget)
        // and platform/tests/werk-phase-budgets.test.sh parse the real file.
        || f == "platform/config/werk-phase-budgets.tsv";
    // #4446 — the two launchd job scripts that live outside platform/scripts/
    // are the same kind of file as platform/scripts/: a schedule's body, not a
    // build input. Named exactly: any other proving/ or convergence/ path stays
    // on the loud FULL escape (#4000's negative proof, werk-test units.rs).
    // #4885 — the fitness job (com.chorus.fitness-security runs run-fitness.sh,
    // which calls write-snapshot.sh) is the same kind: named exactly, like these.
    let job_script = matches!(f, "proving/scripts/alert-runner.sh"
                                 | "building/products/convergence/fuseki-maintenance.sh"
                                 | "proving/fitness/run-fitness.sh"
                                 | "proving/fitness/write-snapshot.sh");
    ext || dir || vcs || contract || job_script || f.contains("/public/")
}

/// A path that IS a test suite: the runner executes the file itself, so a change
/// to it scopes to itself and nothing else. `.bats` anywhere, and shell suites
/// under a tests directory — the same two shapes `test_unit_for_path` resolves.
pub fn is_test_suite_path(f: &str) -> bool {
    if f.ends_with(".bats") {
        return true;
    }
    let name = f.rsplit('/').next().unwrap_or(f);
    // #4538 — the crawler's rule (chorus-crawl is_test_path): a `test-*.sh` or
    // `*.test.sh` is a test wherever it sits. Requiring a tests/ directory left
    // proving/fitness/test-run-fitness-ceiling.sh and designing/docs suites
    // "claimed by no unit", so a header edit to them refused the whole card run.
    f.ends_with(".sh") && (name.starts_with("test-") || name.contains(".test."))
}

/// Diff → unit names + transitive DECLARED dependents. Any build/test-relevant
/// file outside every unit escapes to FULL with the file named — under-scoping
/// is unrepresentable by construction (#3092/#3126 defense). A provider that is
/// not itself a unit (lib-only crate) scopes through to its dependents.
pub fn scope_unit_names(
    changed: &[String],
    units: &[ScopeUnit],
    edges: &[(String, String)],
    force_full: bool,
) -> ScopeVerdict {
    use std::collections::BTreeSet;
    if force_full {
        return ScopeVerdict::Full("forced".to_string());
    }
    if changed.is_empty() {
        return ScopeVerdict::Full("empty-diff".to_string());
    }
    let mut names: BTreeSet<String> = BTreeSet::new();
    for f in changed {
        // #4198 — a file inside a unit belongs to that unit before any
        // irrelevant rule: a crate's Cargo.lock, a test fixture (.txt) or a
        // crate living under designing/ (#4491) ran NOTHING, because the
        // extension or directory rule fired first.
        // A unit's prose (README.md, a diagram) still runs nothing; its test
        // data (tests/fixtures/*.txt) is an input.
        let prose = [".md", ".html", ".png", ".jpg", ".jpeg", ".gif", ".svg", ".pdf"].iter().any(|e| f.ends_with(e))
            || (f.ends_with(".txt") && !f.contains("/tests/"));
        if !prose {
            if let Some(u) = units.iter().find(|u| f.starts_with(&format!("{}/", u.dir))) {
                names.insert(u.name.clone());
                continue;
            }
        }
        if scope_irrelevant(f) {
            continue;
        }
        // #4173 — platform/services/shared/ is not a crate: its files are
        // source-INCLUDED (`include!`) by the crates that use them, an edge the
        // cargo/TS scanners cannot see. Without it, editing this very file
        // refused the run as unmapped while the thing it changes is compiled
        // into two verbs. The provider name is the file's own path, so a change
        // to failure_class.rs does not drag in scope_units.rs's dependents.
        // A changed suite runs itself. Its "unit" is its own path; a caller
        // whose unit set has no suites simply filters it out, which is right —
        // a test-only diff builds nothing.
        if is_test_suite_path(f) {
            names.insert(f.clone());
            continue;
        }
        // #4744 — a file a crate compiles in from outside itself by `#[path]` (an
        // Operation handler, its fixtures) scopes to that crate, like a shared file
        if !f.starts_with("platform/services/shared/") && edges.iter().any(|(p, _)| p == f) {
            names.insert(f.clone());
            continue;
        }
        if f.starts_with("platform/services/shared/") {
            if edges.iter().any(|(p, _)| p == f) {
                names.insert(f.clone());
                continue;
            }
            return ScopeVerdict::Full(format!("unmapped:{}", f));
        }
        if let Some(rest) = f.strip_prefix("platform/services/") {
            if let Some(crate_name) = rest.split('/').next() {
                if edges.iter().any(|(p, _)| p == crate_name) {
                    names.insert(crate_name.to_string());
                    continue;
                }
            }
        }
        // #4270 — coverage-floors.yml is a repo-root DATA file that werk-test
        // reads at nightly time (all_scope.rs WERK_TEST_COVERAGE_FLOORS) to
        // decide the coverage and denominator rows. It is not prose and not a
        // schedule: change it and a test verdict changes, so it must RUN
        // something rather than be waved through as irrelevant. It scopes to
        // the crate that reads it. Editing it refused #4270's run outright,
        // which is the gate working — the file simply had no owner.
        if f == "coverage-floors.yml" {
            names.insert("werk-test".to_string());
            continue;
        }
        // #4405 — .repository is the repo-root file where a repository declares
        // what it depends on and what it is part of; the code herald
        // (chorus-crawl) reads it, so it scopes to that crate.
        if f == ".repository" {
            names.insert("chorus-crawl".to_string());
            continue;
        }
        // #4000 — proving/flows is LANE-handled, not unit-built: the #3920 ui
        // lane already fires on these paths (ui_lane_fires), so a specs-only
        // diff scopes to the well-known "ui-flows" name instead of forcing
        // FULL. Deliberately NOT scope_irrelevant — these are real tests and
        // irrelevant would silently skip them. Other proving/ paths stay on
        // the loud FULL escape (the unmapped defense is untouched).
        // #4198 — the playwright config decides how every ui flow runs: it
        // scopes to the flows lane like the specs do (refused #4358 as unmapped).
        if f.starts_with("proving/flows/") || f.starts_with("playwright.config.") {
            names.insert("ui-flows".to_string());
            continue;
        }
        return ScopeVerdict::Full(format!("unmapped:{}", f));
    }
    loop {
        let add: Vec<String> = edges
            .iter()
            .filter(|(p, d)| names.contains(p) && !names.contains(d))
            .map(|(_, d)| d.clone())
            .collect();
        if add.is_empty() {
            break;
        }
        names.extend(add);
    }
    let scoped: Vec<String> = units
        .iter()
        .filter(|u| names.contains(&u.name))
        .map(|u| u.name.clone())
        .collect();
    ScopeVerdict::Scoped(scoped)
}

/// DECLARED dependency edges from the tree, provider→dependent: every TS
/// `file:` dep, every cargo path dep, and every shared file a crate compiles in.
/// #4499 — read from the one code-unit generator the crawler writes to the
/// graph (code_units.rs), from the build files git tracks: no folder walk, and
/// crates in every home (#4491), not only platform/services. Names: a crate or
/// package by its stated name (dir name when it states none), a shared file
/// by its repo path.
pub fn scope_declared_edges(root: &std::path::Path) -> Vec<(String, String)> {
    let Some(units) = code_units::units_in(root) else {
        eprintln!("scope: UNMEASURED — git cannot list the build files under {}; no declared edges read", root.display());
        return Vec::new();
    };
    let name_of = |path: &str| -> String {
        units.iter().find(|u| u.path == path)
            .map(|u| if u.name.is_empty() { path.rsplit('/').next().unwrap_or(path).to_string() } else { u.name.clone() })
            .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path).to_string())
    };
    let mut edges: Vec<(String, String)> = Vec::new();
    for u in &units {
        if u.kind != "crate" && u.kind != "package" {
            continue;
        }
        let dependent = name_of(&u.path);
        for d in &u.deps {
            let kind = units.iter().find(|x| &x.path == d).map(|x| x.kind).unwrap_or("");
            // the shared dir is one unit in the graph; here each file it holds
            // is its own provider, so only the includers of a changed file rebuild
            if kind == "crate" || kind == "package" {
                edges.push((name_of(d), dependent.clone()));
            }
        }
        for inc in &u.includes {
            edges.push((inc.clone(), dependent.clone()));
        }
    }
    edges.sort();
    edges.dedup();
    edges
}

#[allow(dead_code)] // each includer uses the part it needs
pub mod code_units { include!("code_units.rs"); }

/// #4169 — Jeff, 2026-09-13: "we must never fall back to the whole tree that is
/// always wrong for a card we fail immediately and fix the data".
///
/// FULL has two kinds of reason and they must not share a fate. `forced` and
/// `empty-diff` are deliberate: someone asked for everything, or there is
/// nothing to scope from. `unmapped:<file>` is a DATA DEFECT — a path the model
/// does not know about — and widening hides it behind an hour of other people's
/// reds. Refuse instead, and name the file so it can be mapped.
pub fn full_reason_is_data_defect(reason: &str) -> bool {
    reason.starts_with("unmapped:")
}

/// The file named by an `unmapped:<file>` reason. The verdict has always known
/// it; before #4169 the caller logged the literal "unmapped-or-forced" and threw
/// it away, so a builder could not tell WHICH path widened their run.
pub fn unmapped_path(reason: &str) -> Option<&str> {
    reason.strip_prefix("unmapped:")
}

#[cfg(test)]
mod scope_refusal_4169 {
    use super::*;

    fn u(name: &str, dir: &str) -> ScopeUnit {
        ScopeUnit { name: name.to_string(), dir: dir.to_string() }
    }

    // #4538 — a shell suite outside any tests/ directory scopes to itself, by
    // the same rule the crawler uses. NEGATIVE PROOF: a plain script beside it
    // (not test-named) still refuses as unmapped.
    #[test]
    fn a_file_a_crate_compiles_in_by_path_scopes_to_that_crate_4744() {
        let units = vec![u("pulse-api", "directing/products/pulse/api")];
        let f = "directing/domains/awareness/operations/tree.rs".to_string();
        let edges = vec![(f.clone(), "pulse-api".to_string())];
        assert_eq!(scope_unit_names(&[f], &units, &edges, false), ScopeVerdict::Scoped(vec!["pulse-api".to_string()]));
    }

    /// NEGATIVE PROOF (Kade): a file under operations/ that no crate's `#[path]` names stays unclaimed.
    #[test]
    fn negative_proof_an_operations_file_no_crate_names_is_refused_4744() {
        let units = vec![u("pulse-api", "directing/products/pulse/api")];
        let f = "directing/domains/awareness/operations/orphan.rs".to_string();
        let edges = vec![("directing/domains/awareness/operations/tree.rs".to_string(), "pulse-api".to_string())];
        assert_eq!(scope_unit_names(&[f.clone()], &units, &edges, false), ScopeVerdict::Full(format!("unmapped:{f}")));
    }

    #[test]
    fn a_crate_records_its_outside_path_files_and_their_fixtures_4744() {
        let src = vec!["#[path = \"../../../../domains/awareness/operations/tree.rs\"]\npub mod tree;\n#[path = \"inner.rs\"] mod inner;".to_string()];
        let read = |p: &str| (p == "directing/domains/awareness/operations/tree.rs")
            .then(|| "const P: &str = include_str!(\"fixtures/tree-parity-4638.json\");".to_string());
        assert_eq!(code_units::outside_path_includes("directing/products/pulse/api", &src, &read), vec![
            "directing/domains/awareness/operations/fixtures/tree-parity-4638.json".to_string(),
            "directing/domains/awareness/operations/tree.rs".to_string(),
        ]);
        assert_eq!(code_units::join_repo("a/b", "../../../c"), None);
        // a path that only contains "shared/" is still an outside file; a real shared file is not
        let src2 = vec!["#[path = \"../../../../domains/x/operations/shared/y.rs\"] mod y;\n#[path = \"../../../../../platform/services/shared/z.rs\"] mod z;".to_string()];
        let none = |_: &str| None;
        assert_eq!(code_units::outside_path_includes("directing/products/pulse/api", &src2, &none),
                   vec!["directing/domains/x/operations/shared/y.rs".to_string()]);
    }

    #[test]
    fn a_shell_suite_outside_tests_scopes_to_itself_4538() {
        let suite = "proving/fitness/test-run-fitness-ceiling.sh";
        assert!(is_test_suite_path(suite));
        assert!(is_test_suite_path("designing/docs/chorus-reference-model.test.sh"));
        assert!(!is_test_suite_path("proving/fitness/run-ceiling.sh"), "a plain script is not a suite");
        let units = [u(suite, suite)];
        let ScopeVerdict::Scoped(names) = scope_unit_names(&[suite.to_string()], &units, &[], false) else {
            panic!("a shell suite must scope to itself")
        };
        assert_eq!(names, vec![suite.to_string()]);
    }

    // #4850 — the bounded-surface list (#3424) is read at run time by the
    // chorus-hooks guard; a test in bounded_surfaces_test.rs parses the real file. Named exactly. NEGATIVE PROOF: any other platform/config/ file
    // still refuses as unmapped, so this cannot hide a real build input.
    #[test]
    fn the_canonical_surfaces_list_is_not_a_build_input_4850() {
        assert!(scope_irrelevant("platform/config/canonical-surfaces.json"));
        assert!(scope_irrelevant("platform/config/werk-phase-budgets.tsv"), "#5098: named exactly");
        assert!(!scope_irrelevant("platform/config/canonical-surfaces.json.bak"));
        assert!(!scope_irrelevant("platform/config/agent-onboarding-steps.tsv"));
        assert!(!scope_irrelevant("platform/config/dagu.yaml"));
    }

    #[test]
    fn a_plist_is_not_a_build_or_test_input() {
        assert!(scope_irrelevant("platform/launchd/com.chorus.athena-validate.plist"));
    }

    // #4197 — an alert rule is not a build or test input; the suite that reads
    // it scopes to itself. NEGATIVE PROOF: that suite is NOT irrelevant, or a
    // rule change would run nothing.
    #[test]
    fn an_alert_rule_does_not_widen_a_card_and_its_suite_still_runs() {
        assert!(scope_irrelevant("proving/domains/alerts/crawler-error.yml"));
        assert!(scope_irrelevant("proving/domains/alerts/crawler-stale-check.py"));
        let suite = "proving/scripts/tests/test-crawler-alerts-live.sh";
        assert!(!scope_irrelevant(suite));
        assert!(is_test_suite_path(suite), "{} scopes to itself", suite);
        let units = [u(suite, suite)];
        let changed = ["proving/domains/alerts/crawler-error.yml".to_string(), suite.to_string()];
        let ScopeVerdict::Scoped(names) = scope_unit_names(&changed, &units, &[], false) else {
            panic!("an alert rule + its suite must not go FULL")
        };
        assert_eq!(names, vec![suite.to_string()]);
    }

    // #4446 — the two job scripts outside platform/ scope to nothing, by name.
    // NEGATIVE PROOF: any other script beside them, a suite under
    // proving/scripts/tests/, and a file under convergence/domains/ still refuse.
    // #4446 — plists outside platform/launchd/ scope to nothing. NEGATIVE PROOF:
    // a non-plist file beside them under config/ still refuses.
    #[test]
    fn a_launchagent_plist_outside_platform_is_not_a_build_input_4446() {
        assert!(scope_irrelevant("config/launchagents/com.chorus.index-artifacts.plist"));
        assert!(scope_irrelevant("proving/config/launchagents/com.chorus.session-watcher.plist"));
        let f = "config/other/settings.json";
        assert!(!scope_irrelevant(f), "{f} must not be waved through");
        assert_eq!(scope_unit_names(&[f.to_string()], &[], &[], false),
                   ScopeVerdict::Full(format!("unmapped:{f}")));
    }

    #[test]
    fn a_job_script_outside_platform_is_not_a_build_input_4446() {
        assert!(scope_irrelevant("proving/scripts/alert-runner.sh"));
        assert!(scope_irrelevant("building/products/convergence/fuseki-maintenance.sh"));
        let suite = "proving/scripts/tests/test-alert-runner.sh";
        assert!(!scope_irrelevant(suite));
        assert!(is_test_suite_path(suite));
        for f in ["proving/scripts/new-harness.sh",
                  "building/products/convergence/other-job.sh",
                  "building/products/convergence/domains/x.sh",
                  "building/products/convergence/domains/x",
                  "building/products/convergence/notes.py"] {
            assert!(!scope_irrelevant(f), "{f} must not be waved through");
            assert_eq!(scope_unit_names(&[f.to_string()], &[], &[], false),
                       ScopeVerdict::Full(format!("unmapped:{f}")));
        }
    }

    #[test]
    fn the_four_1660_diff_files_all_scope_now() {
        // #4166's exact diff. Before this card it went FULL on the plist.
        for f in [
            "platform/api/public/borg/graph-validate.html",
            "platform/api/public/borg/graph-validate.txt",
            "platform/launchd/com.chorus.athena-validate.plist",
            // #4167 — platform/scripts/athena-validate.sh was the fourth entry and
            // is now deleted. It is NOT replaced here by the crate: a Rust unit is
            // real code and SHOULD widen a card, which is the opposite of what
            // this list asserts. Listing it would have made the assertion false
            // and the test hollow in the same line.
        ] {
            assert!(scope_irrelevant(f), "{} should not widen a card", f);
        }
        // #4173 — the .bats file moved from "irrelevant" to "a suite that runs
        // itself" (Silas, 2026-09-14: the irrelevant list overshot to
        // not-worth-running). The claim this test makes is that none of the
        // five WIDEN the card, and that still holds: the suite scopes to
        // itself, which is a scoped run, not a FULL one.
        let bats = "platform/tests/4166-athena-validate-scheduled.bats";
        assert!(!scope_irrelevant(bats));
        assert!(is_test_suite_path(bats), "{} should scope to itself", bats);
        let units = [u(bats, bats)];
        let verdict = scope_unit_names(&[bats.to_string()], &units, &[], false);
        let ScopeVerdict::Scoped(names) = verdict else { panic!("a suite must not go FULL") };
        assert_eq!(names, vec![bats.to_string()]);
    }

    #[test]
    fn a_path_attribute_include_maps_the_shared_file_like_include_bang_4186() {
        let tmp = std::env::temp_dir().join(format!("scope-4186-{}", std::process::id()));
        let services = tmp.join("platform/services");
        std::fs::create_dir_all(services.join("shared")).unwrap();
        std::fs::create_dir_all(services.join("crate-a/src")).unwrap();
        std::fs::create_dir_all(services.join("crate-b/src")).unwrap();
        std::fs::write(services.join("shared/thing.rs"), "// shared").unwrap();
        std::fs::write(services.join("shared/table.json"), "{}").unwrap();
        std::fs::write(services.join("crate-a/src/lib.rs"), "#[path = \"../../shared/thing.rs\"]\nmod thing;\n").unwrap();
        std::fs::write(services.join("crate-b/src/lib.rs"), "mod t { include!(\"../../shared/thing.rs\"); }\n").unwrap();
        // #4444 — a data file compiled in with include_str! is an edge too
        std::fs::write(services.join("crate-b/src/table.rs"), "const T: &str = include_str!(\"../../shared/table.json\");\n").unwrap();
        // NEGATIVE: a #[path] to a file that is NOT under shared/ must add no edge
        std::fs::write(services.join("crate-a/src/other.rs"), "#[path = \"local/helper.rs\"]\nmod h;\n").unwrap();
        // #4499 — edges come from the build files git tracks: a crate states
        // itself with a Cargo.toml, and the tree is a repo
        std::fs::write(services.join("crate-a/Cargo.toml"), "[package]\nname = \"crate-a\"\n").unwrap();
        std::fs::write(services.join("crate-b/Cargo.toml"), "[package]\nname = \"crate-b\"\n").unwrap();
        let git = |a: &[&str]| std::process::Command::new("git").arg("-C").arg(&tmp).args(a).output().unwrap();
        git(&["init", "-q"]);
        git(&["add", "."]);
        let edges = scope_declared_edges(&tmp);
        let shared: Vec<_> = edges.iter().filter(|(p, _)| p == "platform/services/shared/thing.rs").map(|(_, c)| c.clone()).collect();
        assert!(shared.contains(&"crate-a".to_string()), "#[path] include maps: {:?}", edges);
        assert!(shared.contains(&"crate-b".to_string()), "include! still maps: {:?}", edges);
        assert!(edges.iter().any(|(p, c)| p == "platform/services/shared/table.json" && c == "crate-b"), "include_str! maps: {:?}", edges);
        assert!(!edges.iter().any(|(p, _)| p.contains("helper.rs")), "a non-shared #[path] adds nothing: {:?}", edges);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn negative_proof_an_unmapped_path_is_a_data_defect_and_names_itself() {
        let units = [u("werk-test", "platform/services/werk-test")];
        let verdict = scope_unit_names(
            &["some/unknown/place/thing.rs".to_string()], &units, &[], false);
        let ScopeVerdict::Full(reason) = verdict else { panic!("expected FULL") };
        assert!(full_reason_is_data_defect(&reason), "reason was {}", reason);
        assert_eq!(unmapped_path(&reason), Some("some/unknown/place/thing.rs"));
    }

    #[test]
    fn negative_proof_a_deliberate_full_is_NOT_a_data_defect() {
        // The check must separate the two states it exists to tell apart:
        // asked-for-everything must never be refused as a defect.
        let units = [u("werk-test", "platform/services/werk-test")];
        let forced = scope_unit_names(&["x.rs".to_string()], &units, &[], true);
        let ScopeVerdict::Full(r) = forced else { panic!("expected FULL") };
        assert_eq!(r, "forced");
        assert!(!full_reason_is_data_defect(&r));
        assert_eq!(unmapped_path(&r), None);

        let empty = scope_unit_names(&[], &units, &[], false);
        let ScopeVerdict::Full(r) = empty else { panic!("expected FULL") };
        assert_eq!(r, "empty-diff");
        assert!(!full_reason_is_data_defect(&r));
    }
}

#[cfg(test)]
mod coverage_floors_scope_4270 {
    use super::*;

    fn u(name: &str, dir: &str) -> ScopeUnit {
        ScopeUnit { name: name.to_string(), dir: dir.to_string() }
    }

    /// Editing the floors file changes a test VERDICT, so it must run the crate
    /// that reads it — not be waved through, and not refuse the whole card.
    #[test]
    fn the_floors_file_scopes_to_the_crate_that_reads_it() {
        let units = vec![u("werk-test", "platform/services/werk-test")];
        let v = scope_unit_names(&["coverage-floors.yml".to_string()], &units, &[], false);
        assert!(v == ScopeVerdict::Scoped(vec!["werk-test".to_string()]), "got {:?}", v);
    }

    /// NEGATIVE PROOF: the mapping is for THIS file, not for root yml in
    /// general. Another unowned root data file must still refuse by name, or
    /// this rule would have quietly turned every unmapped path into a pass.
    #[test]
    fn another_unowned_root_file_still_refuses_by_name() {
        let units = vec![u("werk-test", "platform/services/werk-test")];
        let v = scope_unit_names(&["something-else.yml".to_string()], &units, &[], false);
        assert!(v == ScopeVerdict::Full("unmapped:something-else.yml".to_string()), "got {:?}", v);
    }

    /// #4405 — the repository declaration runs the crate that reads it.
    #[test]
    fn the_repository_declaration_scopes_to_the_code_herald() {
        let units = vec![u("chorus-crawl", "platform/services/chorus-crawl")];
        let v = scope_unit_names(&[".repository".to_string()], &units, &[], false);
        assert!(v == ScopeVerdict::Scoped(vec!["chorus-crawl".to_string()]), "got {:?}", v);
        // negative proof: a look-alike root dotfile still refuses by name
        let v = scope_unit_names(&[".repositories".to_string()], &units, &[], false);
        assert!(v == ScopeVerdict::Full("unmapped:.repositories".to_string()), "got {:?}", v);
    }

    /// And it is NOT irrelevant — a floors change that ran nothing would be the
    /// same silence the #4173 comment warns about for test suites.
    #[test]
    fn the_floors_file_is_not_waved_through_as_irrelevant() {
        assert!(!scope_irrelevant("coverage-floors.yml"));
    }
}
