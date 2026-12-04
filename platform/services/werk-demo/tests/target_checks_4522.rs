// @test-type: integration — real git repos in temp dirs and a fake policy-validate; no model, no network
// @domain: builds
// @card: #4522
//! #4522 (Kade 10:18/10:28) — the checks built for the chorus tree do not run on a target
//! repo's werk: dependency-cruiser over chorus TS packages and policy-validate against chorus
//! baselines measured nothing there, or errored. A target werk's review says it did not run
//! them (its own checks are its werk-test.suites); a chorus werk still runs them, and a werk
//! that is neither is an error. Exercises werk-demo src/lib.rs chorus_only_check, policy_review.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use werk_demo::{chorus_only_check, deterministic_gates, policy_review, werk_kind, WerkKind};

fn tmp(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("wd-4522-{tag}-{}-{n}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    d
}

fn git_repo(dir: &Path) {
    let ok = Command::new("git").arg("-C").arg(dir)
        .args(["-c", "user.email=t@t", "-c", "user.name=t", "-c", "commit.gpgsign=false"])
        .args(["init", "-q"]).status().unwrap().success();
    assert!(ok);
}

/// a chorus home whose canonical policy-validate always FAILS: if it ran, the review is red
fn chorus_home(t: &Path) -> PathBuf {
    let home = t.join("chorus");
    let pv = home.join("platform/scripts/policy-validate");
    fs::create_dir_all(pv.parent().unwrap()).unwrap();
    fs::write(&pv, "#!/bin/sh\necho 'FAIL ran-on-this-tree 1 > 0'\nexit 1\n").unwrap();
    fs::set_permissions(&pv, fs::Permissions::from_mode(0o755)).unwrap();
    git_repo(&home);
    home
}

fn target_werk(t: &Path) -> PathBuf {
    let w = t.join("wine-diary");
    fs::create_dir_all(&w).unwrap();
    fs::write(w.join("werk-test.suites"), "designing/check-shapes.sh\n").unwrap();
    git_repo(&w);
    w
}

#[test]
fn a_target_werk_skips_the_chorus_policies_and_says_so_4522() {
    let t = tmp("target");
    let home = chorus_home(&t);
    let werk = target_werk(&t);
    assert_eq!(werk_kind(&werk, &home), WerkKind::Target("wine-diary".into()));
    for gate in ["arch", "code", "quality"] {
        let (r, f) = policy_review(&home, Some(&werk), gate);
        assert_eq!(r, "pass", "{f}");
        assert!(f.starts_with("policies: not run — wine-diary is a target repo"), "{f}");
        assert_eq!(werk_demo::without_policies(&f), "", "a skip never carries into the ledger: {f}");
    }
    // the validate step's data and product gates take the same path
    let gates = deterministic_gates(&home, Some(&werk)).expect("a target werk is not refused by chorus baselines");
    assert!(gates.contains("data: policies: not run") && gates.contains("product: policies: not run"), "{gates}");
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF: the same home on its own chorus werk runs the failing checker and is red,
/// so the skip above is the Target branch, not a checker that never runs.
#[test]
fn negative_proof_a_chorus_werk_still_runs_the_policies_4522() {
    let t = tmp("chorus");
    let home = chorus_home(&t);
    assert_eq!(werk_kind(&home, &home), WerkKind::Chorus);
    let (r, f) = policy_review(&home, Some(&home), "arch");
    assert_eq!(r, "fail", "{f}");
    assert!(f.contains("ran-on-this-tree"), "{f}");
    assert!(deterministic_gates(&home, Some(&home)).is_err());
    let _ = fs::remove_dir_all(&t);
}

/// NEGATIVE PROOF (Kade 10:32): another repo with no manifest is neither skipped nor checked
/// against chorus baselines (which could pass): it is an error, before the checker runs.
#[test]
fn negative_proof_another_repo_without_a_manifest_is_refused_4522() {
    let t = tmp("nomanifest");
    let home = chorus_home(&t);
    let other = t.join("other");
    fs::create_dir_all(&other).unwrap();
    git_repo(&other);
    assert!(matches!(werk_kind(&other, &home), WerkKind::Refused(_)));
    let (r, f) = policy_review(&home, Some(&other), "arch");
    assert_eq!(r, "error", "{f}");
    assert!(f.contains("target-repo-no-manifest") && !f.contains("ran-on-this-tree"), "{f}");
    assert!(deterministic_gates(&home, Some(&other)).is_err());
    let _ = fs::remove_dir_all(&t);
}

#[test]
fn the_arch_review_skips_dependency_cruiser_only_on_a_target_4522() {
    let (r, f) = chorus_only_check(&WerkKind::Target("wine-diary".into()), "note:").unwrap();
    assert_eq!(r, "pass");
    assert!(f.starts_with("note: not run — wine-diary"), "{f}");
    // NEGATIVE PROOF: a chorus werk gets no skip (dependency-cruiser runs, and a werk whose
    // packages are missing still errors there); a refused werk is an error, never a pass
    assert_eq!(chorus_only_check(&WerkKind::Chorus, "note:"), None);
    let (r, f) = chorus_only_check(&WerkKind::Refused("target-repo-no-manifest: x".into()), "note:").unwrap();
    assert_eq!(r, "error", "{f}");
}
