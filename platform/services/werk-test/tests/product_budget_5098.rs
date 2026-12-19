// @test-type: integration — the built werk-test on a temp target repo whose suite outruns its product budget; no live service
// @domain: tests
// @card: #5098
//! #5098 AC4 — each product has its own test budget (werk-phase-budgets.tsv `test:<repo>`;
//! wine-diary 120s). Over budget, werk-test warns and never fails (Jeff 08-21).
//! NEGATIVE PROOF: a planted slow suite over a 1s product budget produces the warning, and the
//! run still passes; a product with no row is told it is unbudgeted, never given chorus's.
mod common;
use common::*;

#[test]
fn the_product_s_own_row_is_its_budget_5098() {
    let t = "test\t1650\t600\ntest:wine-diary\t1650\t120\n";
    assert_eq!(werk_test::test_budget(t, None), Some(600.0));
    assert_eq!(werk_test::test_budget(t, Some("wine-diary")), Some(120.0));
    assert_eq!(werk_test::test_budget(t, Some("atlas")), None, "never chorus's 600 for a product without a row");
}

#[test]
fn negative_proof_a_slow_suite_over_its_product_budget_warns_and_the_run_passes_5098() {
    let slow = "#!/usr/bin/env bash\nsleep 2\necho 'ok   slow but right'\nexit 0\n";
    let budgets = "test\t1650\t600\ntest:wine-diary\t1650\t1\n";
    let (code, out, _) = run_werk_test_with("budget-slow", "94527", slow, true, &["designing/tests/test-shapes.sh"], false, Some(budgets), "designing/ontology/tastings.ttl");
    assert!(out.contains("budget-over") && out.contains("1s target"), "{out}");
    assert_eq!(code, 0, "slow warns, never fails: {out}");
    // the same suite inside a generous budget gives no warning: the warning is the budget's
    let roomy = "test\t1650\t600\ntest:wine-diary\t1650\t120\n";
    let (code, out, _) = run_werk_test_with("budget-roomy", "94528", slow, true, &["designing/tests/test-shapes.sh"], false, Some(roomy), "designing/ontology/tastings.ttl");
    assert!(!out.contains("budget-over"), "{out}");
    assert_eq!(code, 0, "{out}");
}

#[test]
fn a_product_without_a_row_is_told_it_is_unbudgeted_5098() {
    let (code, out, _) = run_werk_test_with("budget-none", "94529", OK_SUITE, true, &["designing/tests/test-shapes.sh"], false, Some("test\t1650\t600\n"), "designing/ontology/tastings.ttl");
    assert!(out.contains("has no test:wine-diary row"), "{out}");
    assert_eq!(code, 0, "{out}");
}

#[test]
fn the_live_table_gives_wine_diary_its_120s_budget_5098() {
    // the table every run reads: platform/config/werk-phase-budgets.tsv
    // run-time, not env!(): the werk-test 4030 guard
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let t = std::fs::read_to_string(format!("{dir}/../../../platform/config/werk-phase-budgets.tsv")).unwrap();
    assert_eq!(werk_test::test_budget(&t, Some("wine-diary")), Some(120.0));
    assert_eq!(werk_test::test_budget(&t, None), Some(600.0), "chorus keeps its own target");
}
