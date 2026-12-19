// @domain: tests
//! #4522 AC11, reshaped by #5098 (Jeff 12-06 17:47: "we need to normalize how we build here") —
//! a target repo's own suites. A card labelled `repo:<name>` gets its werk in that repo (#3842;
//! which werk is a target is shared/target_werk.rs's one answer).
//! Its suites now come from the test registry, the way Chorus's do: the Test rows whose file
//! lives in that repository (#5090 AC4's inFile → File.inRepository rule). The repo's own list,
//! `werk-test.suites`, is retired: if a repo still carries one it is reported, never read.
//!
//! The plan never falls back (#3734): a test file the repo holds that the registry does not know
//! (and this card did not add) is refused by name, never skipped; a product with no registered
//! suite is refused; a chorus werk plans as before.

/// The retired manifest's name. A repo that still has one is told so; it is not read.
pub const MANIFEST: &str = "werk-test.suites";

/// Is `path` a shell test suite by name (`test-*.sh`, the names product repos use)?
pub fn is_suite(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.starts_with("test-") && name.ends_with(".sh")
}

/// #5098 AC1 — a target repo's suites: every suite the repo holds that the registry knows, plus
/// any this card's diff adds (the crawl that registers them runs after the land), in path order.
/// Refuses by name a suite the repo holds that is neither registered nor in this diff, and
/// refuses a repo with no suite to run.
pub fn registry_suites(registered: &[String], tracked: &[String], changed: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    let mut unknown: Vec<&str> = Vec::new();
    for f in tracked.iter().filter(|f| is_suite(f)) {
        if registered.contains(f) || changed.contains(f) {
            out.push(f.clone());
        } else {
            unknown.push(f);
        }
    }
    if !unknown.is_empty() {
        return Err(format!(
            "suite-not-registered: the registry has no Test rows for {} — crawl the repo (chorus-crawl --target) or tag the file; it is never skipped silently",
            unknown.join(", ")
        ));
    }
    if out.is_empty() {
        return Err("target-repo-no-suites: the registry names no suite this repo holds; nothing is planned, never chorus's suites".into());
    }
    out.sort();
    out.dedup();
    Ok(out)
}


/// #5098 (Wren 17:21) — registry rows of this repo's files that are not suites (a Rust #[test]
/// file, a .mjs test): they run inside the product's suites, not as units of their own. Named in
/// the plan, `not a suite: <name>`, so none is dropped silently. Only files the repo still holds.
pub fn not_suites(registered: &[String], tracked: &[String]) -> Vec<String> {
    let mut out: Vec<String> = registered.iter()
        .filter(|f| !is_suite(f) && tracked.contains(f))
        .cloned()
        .collect();
    out.sort();
    out.dedup();
    out
}

/// #5098 AC8 — a product CARD run's plan: of the registered suites the repo holds, only those that
/// EXERCISE the diff, by the one rule the chorus path already uses — `domain_select`'s selection.
/// `exercised` is that selection (its `tests` keys): the suites a changed file reaches, by import,
/// route or crate. `untagged` is the changed files no registered test exercises. A changed file in
/// `untagged` that is not scope-irrelevant is REFUSED by name — a card never widens to the whole
/// repo (#4169). The nightly does not call this (it runs every suite via all_scope), so its
/// coverage is unchanged. Pure, so the AC8 check tests it directly, with its negative proofs.
pub fn plan_from_dsel(
    suites: &[String],
    exercised: &[String],
    untagged: &[String],
    irrelevant: &dyn Fn(&str) -> bool,
) -> Result<Vec<String>, String> {
    let mut unexercised: Vec<&str> = untagged
        .iter()
        .map(String::as_str)
        .filter(|f| !irrelevant(f))
        .collect();
    unexercised.sort();
    unexercised.dedup();
    if !unexercised.is_empty() {
        return Err(format!(
            "scope-unmapped: no registered suite exercises {} — add or register a test that does (chorus-crawl --target) and re-run; a card never runs the whole repo (#4169)",
            unexercised.join(", ")
        ));
    }
    let mut out: Vec<String> = suites
        .iter()
        .filter(|s| exercised.iter().any(|e| e == *s))
        .cloned()
        .collect();
    out.sort();
    out.dedup();
    Ok(out)
}

/// #5098 AC8 — the whole product-CARD scope decision, pure so the AC8 check tests the step_scope
/// wiring itself (which rows reach the selector, the empty-diff path, the registry-unavailable
/// path), not only `plan_from_dsel` in isolation (the #4895 gap: a unit test of the helper cannot
/// see a bug in the calling code). The nightly does not use this — it runs every suite via
/// all_scope — so this is a card-only decision:
/// - no diff (`changed_empty`) → every registered suite (nothing selects a subset);
/// - the product's registry rows unavailable (`rows_available` false: a failed or empty read, which
///   is `domain_select` returning None) → REFUSE, never widen to every suite — a card that cannot
///   scope does not run the whole repo (#4169; AC8's negative proof forbids the fall-back);
/// - otherwise → the suites that exercise the diff (`plan_from_dsel`), refusing an unexercised change.
pub fn target_scope(
    suites: &[String],
    changed: &[String],
    rows_available: bool,
    exercised: &[String],
    untagged: &[String],
    irrelevant: &dyn Fn(&str) -> bool,
) -> Result<Vec<String>, String> {
    if changed.is_empty() {
        let mut s = suites.to_vec();
        s.sort();
        s.dedup();
        return Ok(s);
    }
    if !rows_available {
        return Err(format!(
            "scope-unavailable: the test registry's rows for this product could not be read, so the diff cannot be scoped — a card never runs the whole repo (#4169); re-run, or fix the registry ({} suite(s) held back)",
            suites.len()
        ));
    }
    let plan = plan_from_dsel(suites, exercised, untagged, irrelevant)?;
    // #5098 AC8 — a card that changed real (non-scope-irrelevant) files but plans NO suite ran
    // nothing: the vacuous green #3734 / #4169 forbid (a changed file that maps only to a non-suite,
    // or to nothing runnable, must not pass silently). Refuse, naming the unmapped change. A diff of
    // only scope-irrelevant files (docs, config) legitimately plans nothing and is not refused.
    if plan.is_empty() {
        let mut orphans: Vec<&str> = changed.iter().map(String::as_str).filter(|f| !irrelevant(f)).collect();
        orphans.sort();
        orphans.dedup();
        if !orphans.is_empty() {
            return Err(format!(
                "scope-empty: the diff changed {} but maps to no suite to run — a card never passes having run nothing (#4169); map it to a suite (chorus-crawl --target) and re-run",
                orphans.join(", ")
            ));
        }
    }
    Ok(plan)
}