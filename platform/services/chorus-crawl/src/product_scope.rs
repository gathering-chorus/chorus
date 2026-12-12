// @domain: code — placed by chorus-crawl's domain rules (#4538)
//! #5117 (Wren 12-11 20:42) — a product's file takes only its product's domains, never
//! Chorus's. Measured 12-11 20:41: the files crawl tagged wine-diary's web/index.html
//! `search` and main.ts `builds`, `identity`, `search`: Chorus domains, matched by the
//! content rules, which then misfill Chorus's own folds. On a product crawl the domain list
//! the rules may choose from is the product's own (its Product rows' hasDomain, by repo), so
//! no rule can place a product file in a Chorus domain.

/// The domains a file in `repo` may be tagged with: on Chorus's own crawl every Domain row;
/// on a product's crawl only the domains its Product rows model, out of those that exist.
/// A product whose Product rows cannot be read is an Err: never the whole list, which is
/// the mis-tagging this exists to end.
pub fn crawl_domains(all: &[String], foreign: bool, product: Result<Vec<String>, String>) -> Result<Vec<String>, String> {
    if !foreign {
        return Ok(all.to_vec());
    }
    let own = product?;
    if own.is_empty() {
        return Err("the product's Product rows model no domain, so none of its files can be tagged — refusing rather than tag them with Chorus's".into());
    }
    Ok(all.iter().filter(|d| own.iter().any(|o| o == *d)).cloned().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(xs: &[&str]) -> Vec<String> {
        xs.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn chorus_keeps_every_domain() {
        let all = v(&["search", "builds", "wine-diary-access"]);
        assert_eq!(crawl_domains(&all, false, Err("unused".into())).unwrap(), all);
    }

    #[test]
    fn negative_proof_a_product_file_can_never_land_in_search() {
        let all = v(&["search", "builds", "identity", "wine-diary-access", "wine-diary-bottles"]);
        let got = crawl_domains(&all, true, Ok(v(&["wine-diary-access", "wine-diary-bottles"]))).unwrap();
        assert_eq!(got, v(&["wine-diary-access", "wine-diary-bottles"]));
        assert!(!got.iter().any(|d| d == "search"), "{got:?}");
        // and the proof can go red: Chorus's crawl may still choose search
        assert!(crawl_domains(&all, false, Ok(vec![])).unwrap().iter().any(|d| d == "search"));
    }

    #[test]
    fn a_product_domain_with_no_row_is_not_invented() {
        let got = crawl_domains(&v(&["wine-diary-access"]), true, Ok(v(&["wine-diary-access", "wine-diary-ghost"]))).unwrap();
        assert_eq!(got, v(&["wine-diary-access"]));
    }

    #[test]
    fn negative_proof_a_product_test_naming_chorus_search_is_unknown() {
        // the reconcile's check (#4538), run on a product crawl's list: red for `search`
        let all = v(&["search", "wine-diary-access"]);
        let scoped = crawl_domains(&all, true, Ok(v(&["wine-diary-access"]))).unwrap();
        let files = v(&["designing/tests/a.sh", "designing/tests/b.sh"]);
        let read = |p: &str| -> Option<String> {
            Some(if p.ends_with("a.sh") { "# @domain: search\n" } else { "# @domain: wine-diary-access\n" }.to_string())
        };
        let (n, missing, unknown) = chorus_crawl::domain::undeclared_tests(&files, &read, &scoped);
        assert_eq!((n, missing.len()), (2, 0));
        assert_eq!(unknown, v(&["designing/tests/a.sh (search)"]), "{unknown:?}");
        // and the proof can go red: against Chorus's whole list, `search` passes
        let (_, _, unknown_all) = chorus_crawl::domain::undeclared_tests(&files, &read, &all);
        assert!(unknown_all.is_empty(), "{unknown_all:?}");
    }

    #[test]
    fn negative_proof_unreadable_or_empty_product_refuses() {
        let all = v(&["search"]);
        assert!(crawl_domains(&all, true, Err("door down".into())).is_err());
        assert!(crawl_domains(&all, true, Ok(vec![])).is_err());
    }
}
