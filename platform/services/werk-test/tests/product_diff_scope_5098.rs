// @domain: tests
// @test-type: unit — werk-test's product-card scope decision (src/repo_suites.rs target_scope)
// @card: #5098
// @owner: silas
//! #5098 AC8 — a product CARD run plans, PER CHANGED FILE, only the registered suites that will run
//! for that file: a changed .sh suite runs itself; a changed source file runs the suites that
//! exercise it (domain_select's exercisers); a changed Rust file runs the suite that runs cargo.
//! `target_scope` is the whole step_scope decision, pure, so this check tests the per-file mapping.
//! NEGATIVE PROOFS: a changed file that maps to NO suite REFUSES by name even when ANOTHER changed
//! file does map (per-file, not whole-plan — the vacuous-green #3734/#4169); a Rust file with no
//! cargo suite refuses; empty exercisers (a transient read) still refuses a real change, never
//! widens to every suite.
#[path = "../src/repo_suites.rs"]
#[allow(dead_code)]
mod repo_suites;
use repo_suites::target_scope;
use std::collections::BTreeMap;

fn v(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| s.to_string()).collect()
}

// the registered .sh suites a product repo holds (test-api-tests.sh is the one that runs cargo)
const SUITES: &[&str] = &[
    "designing/tests/test-base-path.sh",
    "designing/tests/test-base-aws-resources.sh",
    "designing/tests/test-signin-timeout.sh",
    "designing/tests/test-invite.sh",
    "designing/tests/test-api-tests.sh",
];
fn suites() -> Vec<String> { v(SUITES) }
const CARGO: &[&str] = &["designing/tests/test-api-tests.sh"];
fn cargo() -> Vec<String> { v(CARGO) }

fn exr(pairs: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
    pairs.iter().map(|(f, ts)| (f.to_string(), v(ts))).collect()
}

fn none_irrelevant(_: &str) -> bool { false }
fn docs_irrelevant(f: &str) -> bool { f.ends_with(".md") }

#[test]
fn a_diff_maps_each_file_to_its_exercising_suites_not_every_suite_5098() {
    let changed = v(&["api/src/main.rs", "web/src/main.ts"]);
    let exercisers = exr(&[
        ("api/src/main.rs", &["designing/tests/test-base-aws-resources.sh", "designing/tests/test-base-path.sh"]),
        ("web/src/main.ts", &["designing/tests/test-signin-timeout.sh"]),
    ]);
    let plan = target_scope(&suites(), &changed, &exercisers, &cargo(), &none_irrelevant).unwrap();
    assert_eq!(plan, ["designing/tests/test-base-aws-resources.sh", "designing/tests/test-base-path.sh", "designing/tests/test-signin-timeout.sh"],
        "the suites that exercise the diff; not invite, not the cargo suite");
    assert!(plan.len() < suites().len(), "scoped, not every suite");
}

#[test]
fn a_changed_suite_plans_itself_5098() {
    let changed = v(&["designing/tests/test-invite.sh"]);
    let plan = target_scope(&suites(), &changed, &BTreeMap::new(), &cargo(), &none_irrelevant).unwrap();
    assert_eq!(plan, ["designing/tests/test-invite.sh"]);
}

#[test]
fn a_changed_rust_test_maps_to_the_cargo_suite_5098() {
    // wren's build: a product's Rust #[test] file (registered as a non-suite, so no exercisers)
    // runs through the suite that runs cargo — not refused, not every suite.
    let changed = v(&["api/src/bytes.rs"]);
    let plan = target_scope(&suites(), &changed, &BTreeMap::new(), &cargo(), &none_irrelevant).unwrap();
    assert_eq!(plan, ["designing/tests/test-api-tests.sh"], "a changed Rust file runs the cargo suite");
}

#[test]
fn no_diff_runs_every_registered_suite_5098() {
    let plan = target_scope(&suites(), &[], &BTreeMap::new(), &cargo(), &none_irrelevant).unwrap();
    let mut all = suites(); all.sort();
    assert_eq!(plan, all, "no diff → every registered suite");
}

#[test]
fn negative_proof_a_file_that_maps_to_nothing_refuses_even_when_another_file_maps_5098() {
    // #3734/#4169 (gate-code) — per-file, not whole-plan: main.rs maps to a suite, but a changed
    // config file maps to nothing. The card must REFUSE naming the config — not pass because main.rs
    // happened to select a suite (the whole-plan check let that ride; this per-file check does not).
    let changed = v(&["api/src/main.rs", "designing/config/thing.conf"]);
    let exercisers = exr(&[("api/src/main.rs", &["designing/tests/test-base-path.sh"])]);
    let e = target_scope(&suites(), &changed, &exercisers, &cargo(), &none_irrelevant).unwrap_err();
    assert!(e.starts_with("scope-empty") && e.contains("designing/config/thing.conf"), "{e}");
    assert!(!e.contains("test-base-path.sh"), "names the unmapped file, never the suite that did map: {e}");
}

#[test]
fn negative_proof_a_rust_file_with_no_cargo_suite_refuses_5098() {
    // a Rust change in a repo whose registry names no cargo-running suite maps to nothing → refuse.
    let changed = v(&["api/src/orphan.rs"]);
    let e = target_scope(&suites(), &changed, &BTreeMap::new(), &[], &none_irrelevant).unwrap_err();
    assert!(e.starts_with("scope-empty") && e.contains("api/src/orphan.rs"), "{e}");
}

#[test]
fn negative_proof_empty_exercisers_still_refuse_a_real_change_never_widen_5098() {
    // a transient where the row read came back empty (no exercisers): a real, non-irrelevant,
    // non-Rust change maps to nothing and REFUSES by name — it never falls back to every suite.
    let changed = v(&["designing/config/thing.conf"]);
    let e = target_scope(&suites(), &changed, &BTreeMap::new(), &cargo(), &none_irrelevant).unwrap_err();
    assert!(e.starts_with("scope-empty") && e.contains("designing/config/thing.conf"), "{e}");
    for s in SUITES {
        assert!(!e.contains(s), "the refusal never hands back a suite to run: {e}");
    }
}

#[test]
fn a_scope_irrelevant_change_maps_to_nothing_and_is_not_refused_5098() {
    // a docs-only diff: README is scope-irrelevant → skipped, plan empty, NOT refused.
    let changed = v(&["README.md"]);
    let plan = target_scope(&suites(), &changed, &BTreeMap::new(), &cargo(), &docs_irrelevant).unwrap();
    assert!(plan.is_empty(), "a docs-only change plans nothing and is not refused: {plan:?}");
}

#[test]
fn an_irrelevant_file_that_a_suite_exercises_still_runs_that_suite_5098() {
    // regression: a scope-irrelevant data file (an ontology .ttl) that a suite EXERCISES (a SHACL
    // suite covers it) must still run that suite — irrelevance only skips a file nothing maps to,
    // not an exercised one. Before the reorder the .ttl was skipped before mapping, planning zero.
    fn ttl_irrelevant(f: &str) -> bool { f.ends_with(".ttl") }
    let changed = v(&["designing/ontology/tastings.ttl"]);
    let exercisers = exr(&[("designing/ontology/tastings.ttl", &["designing/tests/test-base-path.sh"])]);
    let plan = target_scope(&suites(), &changed, &exercisers, &cargo(), &ttl_irrelevant).unwrap();
    assert_eq!(plan, ["designing/tests/test-base-path.sh"], "the exercising suite runs despite the file being scope-irrelevant");
}
