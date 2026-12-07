// @domain: tests
// @test-type: unit — the crawler's pure product-domain gate and its reading of a /products body
// @card: #5098
// @owner: silas
//! #5098 AC5 (Jeff 2026-12-07 14:32, option A on #5088) — on a product crawl the 30% covers-share
//! gate (#3996) gives way to the product rule: every domain the product models has a test. A heavy
//! domain is accepted; an empty one is refused by name.
//! NEGATIVE PROOFS: a modeled domain at zero tests is refused by name; a product that models no
//! domain is refused (an empty rule would pass anything); Wine Diary at access 35% is accepted
//! here while the share cap still refuses that same corpus; an unreadable /products refuses.
use chorus_crawl::cases::{check_product_domains, check_shares, product_domains, product_verdict};

fn wd() -> Vec<String> {
    ["wine-diary-access", "wine-diary-bottles", "wine-diary-purchases", "wine-diary-tastings", "wine-diary-wines"]
        .iter().map(|s| s.to_string()).collect()
}

fn counts(pairs: &[(&str, usize)]) -> Vec<(String, usize)> {
    pairs.iter().map(|(d, n)| (d.to_string(), *n)).collect()
}

// the corpus after #5088 landed: access 15 of 43
const AFTER_5088: &[(&str, usize)] = &[("wine-diary-access", 15), ("wine-diary-bottles", 9), ("wine-diary-purchases", 5), ("wine-diary-tastings", 6), ("wine-diary-wines", 8)];

#[test]
fn wine_diary_with_access_at_35_percent_is_accepted_5098() {
    assert!(check_product_domains(&counts(AFTER_5088), &wd()).is_ok());
    // the same corpus under the share cap is what used to refuse it
    assert!(check_shares(&counts(AFTER_5088), 0.30, 20).is_err(), "the share cap must still refuse it: the swap is what changed");
}

#[test]
fn negative_proof_a_modeled_domain_with_no_test_is_refused_by_name_5098() {
    let e = check_product_domains(&counts(&[("wine-diary-access", 15), ("wine-diary-bottles", 9), ("wine-diary-tastings", 6), ("wine-diary-wines", 8)]), &wd()).unwrap_err();
    assert!(e.contains("wine-diary-purchases") && !e.contains("wine-diary-access"), "{e}");
}

#[test]
fn negative_proof_a_product_that_models_no_domain_is_refused_5098() {
    assert!(check_product_domains(&counts(AFTER_5088), &[]).is_err());
}

#[test]
fn the_modeled_domains_are_read_from_the_product_rows_of_that_repo_5098() {
    let body = r#"{"data":[{"name":"pulse","hasDomain":["pulse-a"],"inRepository":"https://jeffbridwell.com/chorus#repository-chorus"},{"name":"wine-diary","hasDomain":["wine-diary-wines","wine-diary-access","chorus:wine-diary-bottles"],"inRepository":"https://jeffbridwell.com/chorus#repository-wine-diary","label":"Wine diary"}]}"#;
    assert_eq!(product_domains(body, "wine-diary"), ["wine-diary-access", "wine-diary-bottles", "wine-diary-wines"]);
    assert_eq!(product_domains(body, "chorus"), ["pulse-a"]);
    assert!(product_domains(body, "atlas").is_empty(), "no product lives in that repo");
}


#[test]
fn negative_proof_an_unreadable_products_list_refuses_never_falls_back_to_the_cap_5098() {
    let e = product_verdict(Err("curl: (7) connection refused".into()), &counts(AFTER_5088), "wine-diary").unwrap_err();
    assert!(e.contains("product-domain gate RED") && e.contains("connection refused"), "{e}");
    // a Product row with no hasDomain reads as no modeled domain: refused, not passed
    let none = r#"{"data":[{"name":"wine-diary","inRepository":"https://jeffbridwell.com/chorus#repository-wine-diary"}]}"#;
    assert!(product_verdict(Ok(none.into()), &counts(AFTER_5088), "wine-diary").is_err());
    let five = r#"{"data":[{"name":"wine-diary","hasDomain":["wine-diary-access","wine-diary-bottles","wine-diary-purchases","wine-diary-tastings","wine-diary-wines"],"inRepository":"https://jeffbridwell.com/chorus#repository-wine-diary"}]}"#;
    assert!(product_verdict(Ok(five.into()), &counts(AFTER_5088), "wine-diary").is_ok());
}
