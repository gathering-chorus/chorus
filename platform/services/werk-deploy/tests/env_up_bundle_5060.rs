// @test-type: integration — real git, a real dist tree and the real bundle check in a temp werk; no cargo, no npm, no launchd
// @domain: builds
// @card: #5060 · owner: silas
// #5060 AC2 — env-up compiles nothing the commit's bundle holds: a bundled service is used
// as built when its dist is still the bundled one. NEGATIVE PROOF: a dist changed since the
// bundle is refused (never rebuilt), and in a cicd run a missing bundle is refused.
use std::process::Command;
use werk_deploy::demo_env::{bundled_service, env_services, ProgramArgsTemplate};
use werk_deploy::{bundle_dir, manifest_text, tree_sha, BundleEntry};

fn git(dir: &str, args: &[&str]) -> String {
    let o = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(o.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

/// A werk at one commit holding a node service's built dist, and that service.
fn werk(tag: &str) -> (String, werk_deploy::demo_env::EnvService) {
    let svc = env_services().into_iter().find(|s| matches!(s.program_args_template, ProgramArgsTemplate::Node { .. }))
        .expect("env_up starts a node service");
    let w = std::env::temp_dir().join(format!("env-up-5060-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&w);
    let w = w.to_string_lossy().to_string();
    std::fs::create_dir_all(format!("{}/{}/dist", w, svc.source_dir_rel)).unwrap();
    std::fs::write(format!("{}/{}/dist/index.js", w, svc.source_dir_rel), "export const v = 1;\n").unwrap();
    std::fs::write(format!("{}/.gitignore", w), "dist/\ntarget/\n").unwrap();
    git(&w, &["init", "-q", "-b", "main"]);
    git(&w, &["add", "."]);
    git(&w, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "init"]);
    (w, svc)
}

/// Write the HEAD bundle holding the service's dist as it is now.
fn bundle(w: &str, svc: &werk_deploy::demo_env::EnvService) {
    let head = git(w, &["rev-parse", "HEAD"]);
    let dir = bundle_dir(w, &head);
    let rel = format!("ts/{}/dist", svc.name);
    std::fs::create_dir_all(format!("{}/{}", dir, rel)).unwrap();
    let src = format!("{}/{}/dist/index.js", w, svc.source_dir_rel);
    std::fs::copy(&src, format!("{}/{}/index.js", dir, rel)).unwrap();
    let hash = tree_sha(&format!("{}/{}/dist", w, svc.source_dir_rel)).unwrap();
    let e = BundleEntry { kind: "ts".into(), name: svc.name.clone(), hash, rel };
    std::fs::write(format!("{}/manifest.tsv", dir), manifest_text(&head, &[e])).unwrap();
}

#[test]
fn a_bundled_service_is_used_as_built() {
    let (w, svc) = werk("used");
    bundle(&w, &svc);
    assert_eq!(bundled_service(&svc, &w, "acct", true), Some(Ok(())));
}

#[test]
fn negative_a_dist_changed_since_the_bundle_is_refused_not_rebuilt() {
    let (w, svc) = werk("changed");
    bundle(&w, &svc);
    std::fs::write(format!("{}/{}/dist/index.js", w, svc.source_dir_rel), "export const v = 2;\n").unwrap();
    let r = bundled_service(&svc, &w, "acct", true).expect("a bundled service is decided, never left to build");
    assert!(r.as_ref().is_err_and(|e| e.contains("not this commit's bundled build")), "{r:?}");
}

#[test]
fn negative_no_bundle_in_a_cicd_run_is_refused() {
    let (w, svc) = werk("none");
    let r = bundled_service(&svc, &w, "acct", true).expect("a run with no bundle is decided");
    assert!(r.as_ref().is_err_and(|e| e.contains("no bundle for commit")), "{r:?}");
    assert_eq!(bundled_service(&svc, &w, "acct", false), None, "a role's local env-up with no bundle builds as before");
}
