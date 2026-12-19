// @domain: tests
// @test-type: unit — werk-test's product-card scope core (src/repo_suites.rs plan_from_dsel)
// @card: #5098
// @owner: silas
//! #5098 AC8 — a product CARD run plans only the registered suites that EXERCISE its diff, by the
//! one rule the chorus path already uses (domain_select's selection), not every suite. A changed
//! file no registered test exercises (and that is not scope-irrelevant) is refused by name; the
//! nightly keeps all (all_scope, never this path).
//! NEGATIVE PROOFS: a diff exercising two of four suites does not plan the other two; an unexercised
//! code change is refused by name, not widened to all — even under a docs-only allowlist.
#[path = "../src/repo_suites.rs"]
#[allow(dead_code)]
mod repo_suites;
use repo_suites::plan_from_dsel;

fn v(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| s.to_string()).collect()
}

// the registered .sh suites a product repo holds
const SUITES: &[&str] = &[
    "designing/tests/test-base-path.sh",
    "designing/tests/test-base-aws-resources.sh",
    "designing/tests/test-signin-timeout.sh",
    "designing/tests/test-invite.sh",
];
fn suites() -> Vec<String> { v(SUITES) }

fn none_irrelevant(_: &str) -> bool { false }
fn docs_irrelevant(f: &str) -> bool { f.ends_with(".md") }

#[test]
fn a_diff_plans_only_the_suites_that_exercise_it_not_every_suite_5098() {
    // domain_select says the two base suites exercise the diff; invite + signin do not.
    let exercised = v(&["designing/tests/test-base-aws-resources.sh", "designing/tests/test-base-path.sh"]);
    let plan = plan_from_dsel(&suites(), &exercised, &[], &none_irrelevant).unwrap();
    assert_eq!(plan, ["designing/tests/test-base-aws-resources.sh", "designing/tests/test-base-path.sh"],
        "only the suites that exercise the diff");
    assert!(!plan.contains(&"designing/tests/test-invite.sh".to_string()), "{plan:?}");
    assert!(plan.len() < suites().len(), "scoped, not every suite");
}

#[test]
fn a_changed_suite_plans_itself_5098() {
    // domain_select puts a changed test into its own selection ("changed")
    let plan = plan_from_dsel(&suites(), &v(&["designing/tests/test-invite.sh"]), &[], &none_irrelevant).unwrap();
    assert_eq!(plan, ["designing/tests/test-invite.sh"]);
}

#[test]
fn negative_proof_an_unexercised_code_change_is_refused_by_name_never_widened_5098() {
    // a changed api file no suite exercises → refuse, naming it; never a plan of all four suites
    let e = plan_from_dsel(&suites(), &[], &v(&["api/src/orphan.rs"]), &none_irrelevant).unwrap_err();
    assert!(e.starts_with("scope-unmapped") && e.contains("api/src/orphan.rs"), "{e}");
    assert!(!e.contains("test-invite.sh"), "names only the unexercised path, never widens to suites: {e}");
}

#[test]
fn negative_proof_a_code_file_is_refused_even_under_a_docs_allowlist_never_ignored_5098() {
    // #3734 (kade) — the vacuous-green trap: a docs-only allowlist must not swallow a code change
    // into an empty passing plan. An uncovered .rs is still named.
    let e = plan_from_dsel(&suites(), &[], &v(&["api/src/orphan.rs"]), &docs_irrelevant).unwrap_err();
    assert!(e.starts_with("scope-unmapped") && e.contains("api/src/orphan.rs"),
        "a code file is refused, never ignored into an empty plan: {e}");
}

#[test]
fn a_scope_irrelevant_change_exercises_nothing_and_is_not_refused_5098() {
    // a docs-only diff: README exercises no suite, but it is scope-irrelevant → ignored, plan empty
    let plan = plan_from_dsel(&suites(), &[], &v(&["README.md"]), &docs_irrelevant).unwrap();
    assert!(plan.is_empty(), "a docs-only change plans nothing and is not refused: {plan:?}");
}
