// Covers #5160 — werk-test reads quarantined rows via ?quarantined=true, not the 10000-row page.
//
// The tests domain holds >10000 rows (15,393 on 2026-12-24); the quarantine reader
// pulled the first `?limit=10000` page and filtered client-side, so any quarantined
// row past the 10000th was dropped and its test ran anyway. Proven live that day:
// `?limit=10000` → 10000 rows / 0 quarantined, while the four principles 5034 specs
// sat past the cap. The reader now asks the door to FILTER server-side.

use werk_test::run_dir::quarantine_tests_endpoint;

/// #3734 negative proof — the two states this guard separates. The default endpoint
/// must carry the server-side filter and must NOT be the capped `?limit=10000` page.
/// If the reader reverted to the capped page (the live bug), the second assert goes RED.
/// One test, so the process-global OWL_API_TESTS is never read across a thread boundary.
#[test]
fn the_quarantine_reader_asks_for_the_filter_not_the_capped_page() {
    // default (no override): the server-side filter.
    std::env::remove_var("OWL_API_TESTS");
    let ep = quarantine_tests_endpoint();
    assert!(ep.contains("quarantined=true"), "must filter server-side: {ep}");
    // the bug this card fixes — the capped page must never be the reader's endpoint.
    assert!(
        !ep.contains("limit=10000"),
        "must NOT pull the capped 10000-row page (rows past the cap are dropped): {ep}"
    );
    // the OWL_API_TESTS override still wins (an alternate door, or a test fixture).
    std::env::set_var("OWL_API_TESTS", "http://fixture.example/tests?quarantined=true");
    assert_eq!(quarantine_tests_endpoint(), "http://fixture.example/tests?quarantined=true");
    std::env::remove_var("OWL_API_TESTS");
}
