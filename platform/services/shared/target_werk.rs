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
