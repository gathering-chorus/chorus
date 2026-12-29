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

// #5189 AC1 (Jeff 12-29: "Wine diary is not a part of chorus... I don't want the wine diary
// nightly to run inside a chorus") — the Chorus nightly plans no product repo's suites. The one
// way they got in was a Chorus suite that asks werk-test which suites a product holds
// (`werk-test registry-suites <repo>`) and runs them as its own cases (#5090 AC2, reshaped by
// #5098). A product's own nightly may ask that; a Chorus suite may not.
fn chorus_suites_that_run_product_suites(tests_dir: &std::path::Path) -> Vec<String> {
    // every suite under the tests tree, nested folders too (helpers and fixtures included)
    let mut found = Vec::new();
    let mut dirs = vec![tests_dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        let entries = std::fs::read_dir(&d).unwrap_or_else(|e| panic!("cannot read {}: {e}", d.display()));
        for e in entries.flatten() {
            let p = e.path();
            // file_type does not follow symlinks, so a linked folder is never walked twice
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false) { dirs.push(p); continue; }
            let name = p.strip_prefix(tests_dir).map(|r| r.to_string_lossy().into_owned()).unwrap_or_default();
            let is_suite = name.ends_with(".bats") || name.ends_with(".sh") || name.ends_with(".bash");
            if is_suite && std::fs::read_to_string(&p).unwrap_or_default().contains("registry-suites") {
                found.push(name);
            }
        }
    }
    found.sort();
    found
}

#[test]
fn the_chorus_nightly_plans_no_product_repo_suites() {
    // NEGATIVE PROOF: a Chorus suite that runs a product's suites is caught by name
    let fx = tmp("5189-product-pass");
    std::fs::create_dir_all(&fx).unwrap();
    std::fs::write(fx.join("x-product-suites.bats"),
        "suites=\"$(werk-test registry-suites wine-diary \"$root\")\"\nbash \"$suite\"\n").unwrap();
    std::fs::write(fx.join("x-chorus-only.bats"), "@test \"chorus\" { true; }\n").unwrap();
    std::fs::create_dir_all(fx.join("lib")).unwrap();
    std::fs::write(fx.join("lib/helpers.bash"), "werk-test registry-suites \"$1\" \"$2\"\n").unwrap();
    assert_eq!(chorus_suites_that_run_product_suites(&fx), vec!["lib/helpers.bash".to_string(), "x-product-suites.bats".to_string()]);
    // the live Chorus suites: none runs a product repo's suites
    // run-time, not env!(): the werk-test 4030 guard
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let live = std::path::Path::new(&dir).join("../../../platform/tests");
    let found = chorus_suites_that_run_product_suites(&live);
    assert!(found.is_empty(), "Chorus suites that run a product repo's suites inside the Chorus nightly: {found:?}");
}
