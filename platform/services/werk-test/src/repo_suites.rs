// @domain: tests
//! #4522 AC11 — a target repo's own suites. A card labelled `repo:<name>` gets its
//! werk in that repo (#3842), but werk-test planned only chorus's: the test registry,
//! chorus's units, chorus's doc ratchet. A target repo names its suites in one file at
//! its root, `werk-test.suites`, one repo-relative shell suite per line (`#` comments).
//!
//! The plan is decided once, here, and never falls back (#3734): a werk that is not the
//! chorus repo and has no manifest is refused, so a wine-diary card can never be judged
//! by chorus's suites; a manifest inside the chorus repo is refused too, so chorus never
//! skips its registry plan or its doc ratchet by carrying one.

use std::path::{Path, PathBuf};

/// The manifest's name, at the target repo's root.
pub const MANIFEST: &str = "werk-test.suites";

/// What a werk plans from.
#[derive(Debug, PartialEq, Eq)]
pub enum Plan {
    /// The chorus repo (or a werk whose home cannot be told): the registry plan, as before.
    Home,
    /// A target repo: exactly these suites, repo-relative, in manifest order.
    Manifest(Vec<String>),
}

/// The manifest's suites, in order. Refuses an empty manifest, a path that leaves the
/// repo, a suite that is not a shell script, and a suite named twice.
pub fn parse(text: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let at = n + 1;
        if line.starts_with('/') || line.split('/').any(|seg| seg == "..") {
            return Err(format!("{MANIFEST}:{at}: {line:?} leaves the repo; name a repo-relative path"));
        }
        if !line.ends_with(".sh") {
            return Err(format!("{MANIFEST}:{at}: {line:?} is not a shell suite (.sh)"));
        }
        if out.iter().any(|s| s == line) {
            return Err(format!("{MANIFEST}:{at}: {line:?} is named twice"));
        }
        out.push(line.to_string());
    }
    if out.is_empty() {
        return Err(format!("{MANIFEST} names no suite"));
    }
    Ok(out)
}

/// The git common dir of a tree, absolute and canonical: two worktrees of one repo share it.
fn common_dir(tree: &Path) -> Option<PathBuf> {
    let out = std::process::Command::new("git")
        .args(["-C"]).arg(tree)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output().ok()?;
    if !out.status.success() {
        return None;
    }
    let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    p.canonicalize().ok()
}

/// Is `werk` a worktree of the repo at `home`? None when either is not a git tree.
pub fn same_repo(werk: &Path, home: &Path) -> Option<bool> {
    Some(common_dir(werk)? == common_dir(home)?)
}

/// The plan for `werk`. `home` is the chorus repo (CHORUS_HOME); None when unknown, and
/// then a werk without a manifest plans as before.
pub fn plan_for(werk: &Path, home: Option<&Path>) -> Result<Plan, String> {
    let manifest = werk.join(MANIFEST);
    let is_home = home.and_then(|h| same_repo(werk, h));
    if !manifest.is_file() {
        return match is_home {
            Some(false) => Err(format!(
                "target-repo-no-manifest: {} is not the chorus repo and has no {MANIFEST}; nothing is planned, never chorus's suites",
                werk.display()
            )),
            _ => Ok(Plan::Home),
        };
    }
    if is_home == Some(true) {
        return Err(format!(
            "manifest-in-home: the chorus repo plans from its test registry; remove {MANIFEST} from {}",
            werk.display()
        ));
    }
    let text = std::fs::read_to_string(&manifest).map_err(|e| format!("{MANIFEST}: {e}"))?;
    let suites = parse(&text)?;
    let missing: Vec<&str> = suites.iter().map(String::as_str).filter(|s| !werk.join(s).is_file()).collect();
    if !missing.is_empty() {
        return Err(format!("{MANIFEST} names suites the repo does not have: {}", missing.join(", ")));
    }
    Ok(Plan::Manifest(suites))
}

/// Does this werk plan from a manifest? The doc ratchet is chorus's, so it does not run
/// there. `plan_for` has already refused a manifest in the chorus repo itself.
pub fn is_manifest_werk(werk: &Path) -> bool {
    werk.join(MANIFEST).is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git").arg("-C").arg(dir)
            .args(["-c", "user.email=t@t", "-c", "user.name=t", "-c", "commit.gpgsign=false"])
            .args(args).status().unwrap().success();
        assert!(ok, "git {args:?} in {}", dir.display());
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wt-4522-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A git repo with these files, committed once as base and once as the card's change.
    fn repo(dir: &Path, base: &[(&str, &str)], card: &[(&str, &str)]) {
        std::fs::create_dir_all(dir).unwrap();
        git(dir, &["init", "-q", "-b", "main"]);
        for (p, body) in base {
            let f = dir.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, body).unwrap();
        }
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-qm", "base", "--allow-empty"]);
        for (p, body) in card {
            let f = dir.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, body).unwrap();
        }
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-qm", "card", "--allow-empty"]);
    }

    const OK_SUITE: &str = "#!/usr/bin/env bash\necho 'ok   good.ttl conforms'\necho 'ok   refused: wine-diary:rating-z1'\nexit 0\n";

    // ── the manifest, pure ──────────────────────────────────────────────────────

    #[test]
    fn the_manifest_names_suites_in_order_skipping_comments() {
        let s = parse("# the diary's suites\n\ndesigning/tests/check-shapes.sh\n  tests/invite-only.sh  \n").unwrap();
        assert_eq!(s, vec!["designing/tests/check-shapes.sh", "tests/invite-only.sh"]);
    }

    #[test]
    fn negative_proof_a_manifest_that_leaves_the_repo_or_names_nothing_is_refused() {
        assert!(parse("").is_err(), "an empty manifest names nothing");
        assert!(parse("# only a comment\n").is_err());
        assert!(parse("/etc/passwd.sh\n").is_err(), "absolute");
        assert!(parse("../chorus/platform/tests/x.sh\n").is_err(), "leaves the repo");
        assert!(parse("designing/tests/good.ttl\n").is_err(), "not a shell suite");
        assert!(parse("a.sh\na.sh\n").is_err(), "named twice");
    }

    // ── which plan a werk takes ─────────────────────────────────────────────────

    #[test]
    fn a_target_repo_with_a_manifest_plans_exactly_its_suites() {
        let t = tmp("plan-target");
        let (home, werk) = (t.join("chorus"), t.join("wine-diary"));
        repo(&home, &[("README", "home")], &[]);
        repo(&werk, &[("designing/tests/check-shapes.sh", OK_SUITE)],
            &[(MANIFEST, "designing/tests/check-shapes.sh\n")]);
        assert_eq!(plan_for(&werk, Some(&home)).unwrap(), Plan::Manifest(vec!["designing/tests/check-shapes.sh".into()]));
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn a_chorus_werk_plans_as_before() {
        let t = tmp("plan-home");
        let home = t.join("chorus");
        repo(&home, &[("README", "home")], &[]);
        let werk = t.join("werk");
        git(&home, &["worktree", "add", "-q", werk.to_str().unwrap(), "-b", "silas/1"]);
        assert_eq!(plan_for(&werk, Some(&home)).unwrap(), Plan::Home, "a worktree of chorus is chorus");
        assert_eq!(plan_for(&werk, None).unwrap(), Plan::Home, "home unknown: as before");
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn negative_proof_a_target_repo_without_a_manifest_is_refused_never_chorus_suites() {
        let t = tmp("plan-nomanifest");
        let (home, werk) = (t.join("chorus"), t.join("wine-diary"));
        repo(&home, &[("README", "home")], &[]);
        repo(&werk, &[("designing/tests/check-shapes.sh", OK_SUITE)], &[]);
        let e = plan_for(&werk, Some(&home)).unwrap_err();
        assert!(e.starts_with("target-repo-no-manifest"), "{e}");
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn negative_proof_a_manifest_naming_a_missing_suite_is_refused() {
        let t = tmp("plan-missing");
        let (home, werk) = (t.join("chorus"), t.join("wine-diary"));
        repo(&home, &[("README", "home")], &[]);
        repo(&werk, &[], &[(MANIFEST, "designing/tests/check-shapes.sh\n")]);
        let e = plan_for(&werk, Some(&home)).unwrap_err();
        assert!(e.contains("designing/tests/check-shapes.sh"), "{e}");
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn negative_proof_a_manifest_in_the_chorus_repo_is_refused() {
        let t = tmp("plan-inhome");
        let home = t.join("chorus");
        repo(&home, &[("platform/tests/x.test.sh", OK_SUITE)], &[(MANIFEST, "platform/tests/x.test.sh\n")]);
        let e = plan_for(&home, Some(&home)).unwrap_err();
        assert!(e.starts_with("manifest-in-home"), "{e}");
        let _ = std::fs::remove_dir_all(&t);
    }
}
