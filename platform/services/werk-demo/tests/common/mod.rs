// @test-type: unit — shared test-helper module (no tests of its own; used by sibling test files)
// @domain: cicd
// @card: #5129
// @owner: kade
// #5129 — shared integration-test helpers. A `tests/common/` submodule is NOT itself compiled as a
// test binary (Rust convention), so this is the one home for a helper used by more than one test
// file — it replaces the identical `fn files` copied into ledger_4889.rs and review_policy_5129.rs
// (arch review, run 10). Add a helper here, once.
#![allow(dead_code)] // each test binary uses a subset; the module is shared source, not per-file.

/// a Vec<String> of file paths from string literals (apply_ledger's `delta` argument).
pub fn files(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}
