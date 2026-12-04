//! #5065 AC1 — the land's last word on what it installed. Before deploy-prod says
//! `deploy.completed`, every binary the land installed is read back from the bin dir and
//! compared with the commit's bundle (the build main's tests ran and the demo proved).
//! #5060 and #4522 landed "Proven" with chorus-make and chorus-crawl still stale in
//! ~/.chorus/bin: the install-time check passed, and the Deployment row then stamped
//! whatever sat on disk, so the prover compared stale with stale (Borg Queen 16:58).
//! A mismatch, or a binary that cannot be read, stops the land before the row is written.

/// (binary, the bundle's cdhash for it) — what the land must leave installed.
pub type Expected = Vec<(String, String)>;

/// The bundle's cdhash for each binary, read from the bundle's own file. A binary the
/// bundle lacks, or whose file has no readable cdhash, is an error: nothing is expected
/// from somewhere else.
pub fn expected_from_bundle(bins: &[String], bundle_file: &dyn Fn(&str) -> Option<String>,
    cdhash: &dyn Fn(&str) -> Option<String>) -> Result<Expected, String> {
    bins.iter().map(|b| {
        let f = bundle_file(b).ok_or_else(|| format!("{b} is not in this commit's bundle"))?;
        let h = cdhash(&f).ok_or_else(|| format!("{b}: the bundle's file {f} has no readable cdhash"))?;
        Ok((b.clone(), h))
    }).collect()
}

/// The verdict: Ok(n verified) only when every expected binary reads the bundle's cdhash.
/// NEGATIVE PROOF shape: nothing expected for a land that installed crates is not a pass.
pub fn installed_verdict(expected: &[(String, String)], installed: &dyn Fn(&str) -> Option<String>) -> Result<usize, String> {
    if expected.is_empty() {
        return Err("the land installed crates but names no binary to check: nothing verified".to_string());
    }
    let bad: Vec<String> = expected.iter().filter_map(|(b, want)| match installed(b) {
        Some(got) if &got == want => None,
        Some(got) => Some(format!("{b}: installed cdhash {got}, the bundle's is {want}")),
        None => Some(format!("{b}: no installed binary with a readable cdhash")),
    }).collect();
    if bad.is_empty() { Ok(expected.len()) } else {
        Err(format!("installed binaries are not the landed build ({}); the land stops before deploy.completed and its Deployment rows", bad.join("; ")))
    }
}
