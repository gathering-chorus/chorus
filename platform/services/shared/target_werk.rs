// #4522 — which repo is this werk, and may a verb act on it? The ONE answer every verb
// asks, source-included (like target_repo.rs). A target repo's werk (#3842 `repo:<name>`)
// carries the werk-test.suites manifest (AC11) and is a worktree of some repo other than
// chorus (CHORUS_HOME); two worktrees of one repo share a git common dir. Three answers,
// never a bool (Kade 10:07): a werk that is neither plainly chorus nor plainly a target
// is Refused, so no verb reads "not a target" as "chorus" and goes green on the wrong repo.

/// The manifest a target repo carries at its root: its own test suites, one per line.
pub const TARGET_MANIFEST: &str = "werk-test.suites";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WerkKind {
    /// A worktree of the chorus repo, with no manifest.
    Chorus,
    /// Another repo's worktree carrying the manifest: the repo's bare name.
    Target(String),
    /// Neither: git cannot read it, another repo with no manifest, or a manifest in chorus.
    Refused(String),
}

/// The git common dir of a tree, absolute and canonical. None when it is not a git tree.
pub fn git_common_dir(tree: &std::path::Path) -> Option<std::path::PathBuf> {
    let out = std::process::Command::new("git")
        .arg("-C").arg(tree)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output().ok()?;
    if !out.status.success() {
        return None;
    }
    std::path::PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()).canonicalize().ok()
}

/// #4522 (Kade 10:45) — the ONE generator a target repo's product is built and landed
/// with: `ATHENA_GEN` when set, else the installed binary `$CHORUS_BIN/athena-gen-bin`
/// (`~/.chorus/bin` without CHORUS_BIN). The `athena-gen` beside it is a wrapper that
/// routes to a role's slot, so its bytes say nothing about which generator ran: the real
/// binary is pinned and hashed. Returns (absolute path, sha256); Err when either is
/// unreadable — a build or land that cannot say what generated the binary is red.
pub fn pinned_generator() -> Result<(String, String), String> {
    // ATHENA_GEN is the tests' seam only: no pipeline env sets it (cicd.yaml and
    // cicd-land.yaml carry CHORUS_BIN, never it), so a build and its land read one pin.
    // Kade 10:26 — no fallback: an unset or relative CHORUS_BIN is red, never a guess.
    let path = match std::env::var("ATHENA_GEN").ok().filter(|s| !s.trim().is_empty()) {
        Some(p) => p,
        None => {
            let bin = std::env::var("CHORUS_BIN").ok().filter(|s| !s.trim().is_empty())
                .ok_or_else(|| "generator: CHORUS_BIN is not set, so no generator is pinned".to_string())?;
            format!("{}/athena-gen-bin", bin.trim_end_matches('/'))
        }
    };
    if !path.starts_with('/') {
        return Err(format!("generator: {path} is not an absolute path, so it is not a pin"));
    }
    let abs = std::fs::canonicalize(&path).map_err(|e| format!("generator {path}: {e}"))?;
    let abs = abs.to_string_lossy().into_owned();
    let out = std::process::Command::new("shasum").args(["-a", "256", &abs]).output()
        .map_err(|e| format!("cannot hash generator {abs}: {e}"))?;
    let sha = String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap_or("").to_string();
    if !out.status.success() || sha.len() != 64 {
        return Err(format!("cannot hash generator {abs}"));
    }
    Ok((abs, sha))
}

/// Which werk this is, against the chorus repo at `home`.
pub fn werk_kind(werk: &std::path::Path, home: &std::path::Path) -> WerkKind {
    let manifest = werk.join(TARGET_MANIFEST).is_file();
    let (Some(w), Some(h)) = (git_common_dir(werk), git_common_dir(home)) else {
        return WerkKind::Refused(format!("git cannot read {} or {} as a repo", werk.display(), home.display()));
    };
    match (w == h, manifest) {
        (true, false) => WerkKind::Chorus,
        (true, true) => WerkKind::Refused(format!(
            "manifest-in-home: {} is the chorus repo and carries {TARGET_MANIFEST}; chorus is never a target repo", werk.display())),
        (false, false) => WerkKind::Refused(format!(
            "target-repo-no-manifest: {} is not the chorus repo and has no {TARGET_MANIFEST}", werk.display())),
        (false, true) => match w.parent().and_then(|p| p.file_name()) {
            Some(n) => WerkKind::Target(n.to_string_lossy().into_owned()),
            None => WerkKind::Refused(format!("cannot name the repo of {}", werk.display())),
        },
    }
}
