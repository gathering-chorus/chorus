// @test-type: unit — stub chorus-go binaries in a temp dir; a temp git repo for the patch; no network
// @domain: security
// @card: #4710 #5129
// @owner: silas
//! #4710 — src/lib.rs `go_check`: werk-merge lands only what chorus-go says
//! Jeff's passkey signed. A refusal, and a missing checker, both stop the merge.
//! #5129 S3 — and the patch werk-merge is merging reaches chorus-go, so the reviews must be of it.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;
use werk_merge::{git_patch_id, go_check};

fn stub(tag: &str, body: &str) -> String {
    let d = std::env::temp_dir().join(format!("wmerge-go-{tag}-{}", std::process::id()));
    fs::create_dir_all(&d).unwrap();
    let p = d.join("chorus-go");
    fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    p.to_str().unwrap().to_string()
}

/// A werk: origin/main at one commit, HEAD one commit ahead writing `content` to a.txt.
fn werk(tag: &str, content: &str) -> String {
    let d = std::env::temp_dir().join(format!("wmerge-patch-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    let git = |args: &[&str]| assert!(Command::new("git").arg("-C").arg(&d).args(args)
        .env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t")
        .output().unwrap().status.success(), "git {args:?}");
    git(&["init", "-q", "."]);
    fs::write(d.join("base.txt"), "base").unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "base"]);
    git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    fs::write(d.join("a.txt"), content).unwrap();
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "card"]);
    d.to_str().unwrap().to_string()
}

// one test: CHORUS_GO_BIN is process-wide
#[test]
fn the_merge_follows_chorus_gos_answer_and_refuses_without_it() {
    std::env::set_var("CHORUS_GO_BIN", stub("ok", "echo \"chorus-go: #$2 round $3 patch $4 — go signed by Jeff's passkey\""));
    let ok = go_check(4717, "da13a20c", "pp1").unwrap();
    assert!(ok.contains("#4717 round da13a20c patch pp1"), "the card, round and patch reach chorus-go: {ok}");

    // NEGATIVE PROOF: a go nobody's phone signed
    std::env::set_var("CHORUS_GO_BIN", stub("no", "echo 'chorus-go: refused: no go signed by Jeff passkey for #4717' >&2; exit 1"));
    let e = go_check(4717, "da13a20c", "pp1").unwrap_err();
    assert!(e.starts_with("go-unsigned: chorus-go: refused"), "{e}");

    // NEGATIVE PROOF: the checker is gone — refuse, never pass
    std::env::set_var("CHORUS_GO_BIN", "/nonexistent/chorus-go");
    let e = go_check(4717, "da13a20c", "pp1").unwrap_err();
    assert!(e.contains("cannot run /nonexistent/chorus-go"), "{e}");

    // #5129 NEGATIVE PROOF (Silas 16:03): reviewed and signed at P, content changed to P' before the
    // merge. chorus-go (stubbed to the real rule: verdicts are at P) refuses the patch werk-merge sends.
    let p = git_patch_id(&werk("p", "reviewed"));
    let p2 = git_patch_id(&werk("p2", "changed after review"));
    assert!(!p.is_empty() && !p2.is_empty() && p != p2, "two contents, two patches: {p} {p2}");
    std::env::set_var("CHORUS_GO_BIN", stub("patch", &format!(
        "[ \"$4\" = \"{p}\" ] && echo ok || {{ echo \"chorus-go: refused: verdicts are at {p}, not $4\" >&2; exit 1; }}")));
    assert!(go_check(4717, "da13a20c", &p).is_ok());
    let e = go_check(4717, "da13a20c", &p2).unwrap_err();
    assert!(e.contains("not ") && e.contains(&p2), "{e}");
    std::env::remove_var("CHORUS_GO_BIN");
}
