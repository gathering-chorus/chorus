// @domain: tests
// @test-type: unit — werk-test's target-repo plan (src/repo_suites.rs, compiled here as written)
// @card: #5098
// @owner: silas
//! #5098 AC1 — a product repo's suites come from the test registry, the way Chorus's do: every
//! suite the repo holds that has Test rows, plus any this card adds (registered by the crawl after
//! its land). Nothing is read from the repo's own werk-test.suites.
//! NEGATIVE PROOFS: a suite the repo holds that the registry does not know, and this card did not
//! add, is refused by name (never skipped silently); a repo with no registered suite is refused.
#[path = "../src/repo_suites.rs"]
#[allow(dead_code)]
mod repo_suites;
use repo_suites::{is_suite, not_suites, registry_suites};

fn v(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| s.to_string()).collect()
}

const TRACKED: &[&str] = &["README.md", "designing/tests/lib-api.sh", "designing/tests/test-shapes.sh",
    "designing/tests/test-page.sh", "api/src/rules.rs", "werk-test.suites"];

#[test]
fn the_registered_suites_the_repo_holds_are_planned_in_path_order_5098() {
    let registered = v(&["designing/tests/test-shapes.sh", "designing/tests/test-page.sh", "api/src/rules.rs",
        "designing/tests/test-gone.sh"]);
    let plan = registry_suites(&registered, &v(TRACKED), &[]).unwrap();
    assert_eq!(plan, ["designing/tests/test-page.sh", "designing/tests/test-shapes.sh"],
        "registered suites only: no lib, no Rust file, no suite the repo no longer holds");
}

#[test]
fn a_suite_this_card_adds_runs_before_the_crawl_registers_it_5098() {
    let tracked = [TRACKED, &["designing/tests/test-new.sh"]].concat();
    let plan = registry_suites(&v(&["designing/tests/test-shapes.sh", "designing/tests/test-page.sh"]),
        &v(&tracked), &v(&["designing/tests/test-new.sh"])).unwrap();
    assert!(plan.contains(&"designing/tests/test-new.sh".to_string()), "{plan:?}");
}

#[test]
fn negative_proof_an_unregistered_suite_is_refused_by_name_never_skipped_5098() {
    let e = registry_suites(&v(&["designing/tests/test-shapes.sh"]), &v(TRACKED), &[]).unwrap_err();
    assert!(e.starts_with("suite-not-registered") && e.contains("designing/tests/test-page.sh"), "{e}");
    assert!(!e.contains("test-shapes.sh"), "only the unknown one is named: {e}");
}

#[test]
fn negative_proof_a_repo_with_no_registered_suite_is_refused_5098() {
    let e = registry_suites(&v(&["api/src/rules.rs"]), &v(&["README.md", "api/src/rules.rs"]), &[]).unwrap_err();
    assert!(e.starts_with("target-repo-no-suites"), "{e}");
}

#[test]
fn a_suite_is_a_test_dash_shell_file_5098() {
    assert!(is_suite("designing/tests/test-shapes.sh"));
    assert!(!is_suite("designing/tests/lib-api.sh") && !is_suite("werk-test.suites") && !is_suite("designing/tests/test-x.bats"));
}

#[test]
fn a_registered_test_that_is_not_a_suite_is_named_never_dropped_5098() {
    let registered = v(&["designing/tests/test-shapes.sh", "api/src/rules.rs", "api/src/gone.rs"]);
    assert_eq!(not_suites(&registered, &v(TRACKED)), ["api/src/rules.rs"], "named; a file the repo no longer holds is not");
    // NEGATIVE PROOF: with every registered file a suite, nothing is named
    assert!(not_suites(&v(&["designing/tests/test-shapes.sh"]), &v(TRACKED)).is_empty());
}
