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

/// #5098 AC8 — the whole product-CARD scope decision, PER CHANGED FILE, pure so the AC8 check tests
/// the step_scope wiring itself (which rows reach the selector, the empty-diff path, the
/// registry-unavailable path, the per-file mapping) — not a helper in isolation (the #4895 gap).
/// The nightly does not use this (it runs every suite via all_scope); this is a card-only decision:
/// - no diff → every registered suite (nothing selects a subset);
/// - the product's registry rows unavailable (`rows_available` false: a failed or empty read,
///   `domain_select` returning None) → REFUSE, never widen — a card that cannot scope does not run
///   the whole repo (#4169);
/// - otherwise each non-scope-irrelevant changed file must map to at least one registered suite that
///   will RUN, else the card refuses by name (#4169 / #3734 — never pass having run nothing, never
///   widen, and — unlike a whole-plan check — never let one unmapped file ride on another's suite).
///   A file maps to: ITSELF, if it is a registered .sh suite in the diff (a changed suite runs); the
///   registered suites that EXERCISE it (`exercisers` ∩ suites — a served route a suite calls); or
///   the suites that run cargo (`cargo_suites`), if it is a Rust file (.rs) with no other mapping — a
///   product's Rust #[test], changed, runs through the .sh suite that runs `cargo test`.
pub fn target_scope(
    suites: &[String],
    changed: &[String],
    exercisers: &std::collections::BTreeMap<String, Vec<String>>,
    cargo_suites: &[String],
    irrelevant: &dyn Fn(&str) -> bool,
) -> Result<Vec<String>, String> {
    if changed.is_empty() {
        let mut s = suites.to_vec();
        s.sort();
        s.dedup();
        return Ok(s);
    }
    // No registry-unavailable branch: the caller runs target_suites (the same registry read) first
    // and refuses if the registry is unreadable, so a reached target_scope always has rows. A rare
    // transient (rows fetched empty here but not there) degrades safely below — each changed file
    // with no exerciser is an orphan and refuses; it never widens to the whole repo.
    let suite_set: std::collections::HashSet<&str> = suites.iter().map(String::as_str).collect();
    let mut plan: Vec<String> = Vec::new();
    let mut orphans: Vec<&str> = Vec::new();
    for f in changed {
        let mut mapped: Vec<String> = Vec::new();
        if is_suite(f) && suite_set.contains(f.as_str()) {
            mapped.push(f.clone());
        } else {
            if let Some(ts) = exercisers.get(f.as_str()) {
                mapped.extend(ts.iter().filter(|t| suite_set.contains(t.as_str())).cloned());
            }
            if mapped.is_empty() && f.ends_with(".rs") {
                mapped.extend(cargo_suites.iter().filter(|s| suite_set.contains(s.as_str())).cloned());
            }
        }
        // scope-irrelevant is checked AFTER mapping: a suite that exercises the file still runs it
        // (a SHACL suite covers an ontology .ttl even though a .ttl alone is "irrelevant"). Only a
        // file that maps to NOTHING is either skipped (irrelevant: nothing to run) or an orphan
        // (relevant but unmapped → refuse). Checking irrelevant first dropped exercised data files.
        if !mapped.is_empty() {
            plan.extend(mapped);
        } else if !irrelevant(f) {
            orphans.push(f.as_str());
        }
    }
    orphans.sort();
    orphans.dedup();
    if !orphans.is_empty() {
        return Err(format!(
            "scope-empty: the diff changed {} but it maps to no suite to run — a card never passes having run nothing (#4169); register a suite that covers it (chorus-crawl --target) and re-run",
            orphans.join(", ")
        ));
    }
    plan.sort();
    plan.dedup();
    Ok(plan)
}