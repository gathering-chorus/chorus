// @domain: tests
// @test-type: unit — werk-test's product-card scope decision (src/repo_suites.rs target_scope)
// @card: #5098
// @owner: silas
//! #5098 AC8 — a product CARD run plans only the registered suites that EXERCISE its diff, via the
//! one rule the chorus path already uses (domain_select's selection). `target_scope` is the whole
//! step_scope decision, pure, so this check tests the WIRING (which rows reach the selector, the
//! empty-diff path, the registry-unavailable path, the empty-plan path) and not only the helper in
//! isolation — the #4895 gap, where a unit test of the helper could not see a bug in the caller.
//! NEGATIVE PROOFS: the registry-unavailable path REFUSES, not fall back to every suite; a diff that
//! changed a real file but plans NO suite REFUSES (the vacuous-green #3734/#4169, not a silent pass);
//! an unexercised code change is refused by name even under a docs-only allowlist.
#[path = "../src/repo_suites.rs"]
#[allow(dead_code)]
mod repo_suites;
use repo_suites::target_scope;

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
    // domain_select (rows_available) says the two base suites exercise the diff; invite + signin do not.
    let changed = v(&["api/src/main.rs", "api/src/bytes.rs", "web/src/main.ts"]);
    let exercised = v(&["designing/tests/test-base-aws-resources.sh", "designing/tests/test-base-path.sh"]);
    let plan = target_scope(&suites(), &changed, true, &exercised, &[], &none_irrelevant).unwrap();
    assert_eq!(plan, ["designing/tests/test-base-aws-resources.sh", "designing/tests/test-base-path.sh"],
        "only the suites that exercise the diff");
    assert!(!plan.contains(&"designing/tests/test-invite.sh".to_string()), "{plan:?}");
    assert!(plan.len() < suites().len(), "scoped, not every suite");
}

#[test]
fn a_changed_suite_plans_itself_5098() {
    // domain_select puts a changed test into its own selection ("changed")
    let changed = v(&["designing/tests/test-invite.sh"]);
    let plan = target_scope(&suites(), &changed, true, &changed, &[], &none_irrelevant).unwrap();
    assert_eq!(plan, ["designing/tests/test-invite.sh"]);
}

#[test]
fn no_diff_runs_every_registered_suite_5098() {
    // the empty-diff path (not the nightly — that is all_scope): every suite, nothing narrowed.
    let plan = target_scope(&suites(), &[], false, &[], &[], &none_irrelevant).unwrap();
    let mut all = suites(); all.sort();
    assert_eq!(plan, all, "no diff → every registered suite");
}

#[test]
fn negative_proof_registry_unavailable_refuses_it_does_not_widen_to_every_suite_5098() {
    // domain_select returned None (a failed or empty product-rows read) on a real diff. The wiring
    // used to fall through to plan_target with every suite — the widen AC8 forbids. It must REFUSE.
    let changed = v(&["api/src/main.rs"]);
    let e = target_scope(&suites(), &changed, false, &[], &[], &none_irrelevant).unwrap_err();
    assert!(e.starts_with("scope-unavailable"), "{e}");
    for s in SUITES {
        assert!(!e.contains(s), "the refusal must not hand back a suite to run: {e}");
    }
}

#[test]
fn negative_proof_a_real_change_that_plans_zero_suites_refuses_never_passes_running_nothing_5098() {
    // #3734/#4169 (wren) — the vacuous-green bug: a card changed a real code file, but it maps only
    // to a non-suite (here an ontology .ttl the registry carries as a non-suite row), so the plan is
    // empty. That must REFUSE, naming the change — not pass having run nothing. A fixture that routes
    // the card around this path would hide the bug, so the refusal is proven here in the decision.
    let changed = v(&["api/src/model.rs"]);
    let exercised = v(&["designing/ontology/model.ttl"]); // a non-suite the change maps to
    let e = target_scope(&suites(), &changed, true, &exercised, &[], &none_irrelevant).unwrap_err();
    assert!(e.starts_with("scope-empty") && e.contains("api/src/model.rs"), "{e}");
    for s in SUITES {
        assert!(!e.contains(s), "names the unmapped change, never hands back a suite: {e}");
    }
}

#[test]
fn negative_proof_an_unexercised_code_change_is_refused_by_name_never_widened_5098() {
    // a changed api file no suite exercises → refuse, naming it; never a plan of all four suites
    let changed = v(&["api/src/orphan.rs"]);
    let e = target_scope(&suites(), &changed, true, &[], &changed, &none_irrelevant).unwrap_err();
    assert!((e.starts_with("scope-unmapped") || e.starts_with("scope-empty")) && e.contains("api/src/orphan.rs"), "{e}");
    assert!(!e.contains("test-invite.sh"), "names only the unexercised path, never widens to suites: {e}");
}

#[test]
fn negative_proof_a_code_file_is_refused_even_under_a_docs_allowlist_never_ignored_5098() {
    // #3734 (kade) — the vacuous-green trap: a docs-only allowlist must not swallow a code change
    // into an empty passing plan. An uncovered .rs is still named.
    let changed = v(&["api/src/orphan.rs"]);
    let e = target_scope(&suites(), &changed, true, &[], &changed, &docs_irrelevant).unwrap_err();
    assert!((e.starts_with("scope-unmapped") || e.starts_with("scope-empty")) && e.contains("api/src/orphan.rs"),
        "a code file is refused, never ignored into an empty plan: {e}");
}

#[test]
fn a_scope_irrelevant_change_exercises_nothing_and_is_not_refused_5098() {
    // a docs-only diff: README exercises no suite, but it is scope-irrelevant → ignored, plan empty,
    // and NOT refused (nothing testable changed — distinct from a real change that maps to nothing).
    let changed = v(&["README.md"]);
    let plan = target_scope(&suites(), &changed, true, &[], &changed, &docs_irrelevant).unwrap();
    assert!(plan.is_empty(), "a docs-only change plans nothing and is not refused: {plan:?}");
}
