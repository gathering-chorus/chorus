// @domain: builds — placed by chorus-crawl's domain rules (#4538)
//! Real end-to-end: actual `git` on temp repos + PATH-shimmed `build-signed.sh`
//! and `gh`. Proves build() against ADR-032: builds the WERK's crate (not
//! canonical), emits the cdhash, refuses with no werk / wrong branch / no crate,
//! and is invariant (same source -> same cdhash). One env-mutating test fn so
//! PATH can't race other tests. The REAL cargo-level invariance is the #[ignore]
//! wrap of test-build-invariance.sh at the bottom (slow, needs signing).

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use werk_build::build;

fn nanos() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()
}

fn tmp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("wb-{}-{}-{}", tag, std::process::id(), nanos()));
    fs::create_dir_all(&p).unwrap();
    p
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {:?} failed in {}", args, dir.display());
}

fn write_exec(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    let mut perm = fs::metadata(path).unwrap().permissions();
    perm.set_mode(0o755);
    fs::set_permissions(path, perm).unwrap();
}

/// Add + commit a file in the werk so it shows in `git diff origin/main`.
fn commit_file(werk: &Path, rel: &str, body: &str) {
    let p = werk.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(&p, body).unwrap();
    git(werk, &["add", "."]);
    git(werk, &["commit", "-q", "-m", "change"]);
}

#[test]
fn e2e_build_in_werk() {
    // --- shims on PATH: build-signed.sh (deterministic cdhash) + gh ---
    let bin = tmp("bin");
    // assert build-signed.sh is called with the WERK crate dir (3-arg form), build-only.
    write_exec(
        &bin.join("build-signed.sh"),
        "#!/bin/sh\n\
         echo \"$1\" >> \"$BS_LOG\"\n\
         [ \"$BUILD_SKIP_INSTALL\" = \"1\" ] || { echo 'build-signed: NOT build-only!' >&2; exit 9; }\n\
         echo \"build-signed: cargo build --release in $1\"\n\
         echo \"build-signed: cdhash=${BS_CDHASH:-DEADBEEF}\"\n\
         exit 0\n",
    );
    write_exec(&bin.join("gh"), "#!/bin/sh\nexit 0\n");
    std::env::set_var("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()));
    let bs_log = tmp("bslog").join("calls");
    std::env::set_var("BS_LOG", bs_log.to_str().unwrap());
    std::env::remove_var("CHORUS_TRACE_ID");

    // --- real git: origin + home clone + werk base ---
    let origin = tmp("origin");
    git(&origin, &["init", "-q", "-b", "main", "."]);
    fs::write(origin.join("README"), "x").unwrap();
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-q", "-m", "init"]);
    // build_crate resolves build-signed.sh by ABSOLUTE path inside the build root
    // ({root}/platform/scripts/build-signed.sh, #3168 — the build env's PATH excludes
    // platform/scripts), so the shim must live in the repo, not just on PATH. Commit it
    // to origin/main → every worktree AND the canonical clone inherit it at that path.
    // #5060 — the shim leaves a real signed binary where cargo would (a copy of
    // /usr/bin/true, which is signed) and reports its real cdhash, so the build's
    // bundle can be checked the way a real one is.
    write_exec(
        &{ let p = origin.join("platform/scripts/build-signed.sh"); fs::create_dir_all(p.parent().unwrap()).unwrap(); p },
        "#!/bin/sh\n\
         echo \"$1\" >> \"$BS_LOG\"\n\
         [ \"$BUILD_SKIP_INSTALL\" = \"1\" ] || { echo 'build-signed: NOT build-only!' >&2; exit 9; }\n\
         echo \"build-signed: cargo build --release in $1\"\n\
         mkdir -p \"$CARGO_TARGET_DIR/release\" && cp /usr/bin/true \"$CARGO_TARGET_DIR/release/$3\"\n\
         echo \"build-signed: cdhash=$(codesign -dvvv \"$CARGO_TARGET_DIR/release/$3\" 2>&1 | sed -n 's/^CDHash=//p')\"\n\
         exit 0\n",
    );
    // Real canonical gitignores runtime dirs (ops/ witness jsonl, target/, node_modules);
    // mirror that so the canonical ff-check's dirty guard doesn't trip on runtime output
    // the way it never does in prod. (chorus-deploy #3181 counts untracked too.)
    fs::write(origin.join(".gitignore"), "ops/\ntarget/\nnode_modules/\n").unwrap();
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-q", "-m", "build-signed shim + gitignore"]);
    let home = tmp("home");
    assert!(Command::new("git")
        .args(["clone", "-q", origin.to_str().unwrap(), home.to_str().unwrap()])
        .status()
        .unwrap()
        .success());
    let werk_base = tmp("werk");

    // --- no werk yet -> refuse (never builds canonical) ---
    assert!(build(8001, "silas", &home, &werk_base, "werk", &[]).is_err(), "no werk => refuse");

    // --- create the card's werk on silas/8001 with a changed Rust crate ---
    // #3132: a crate is structurally a platform/services/<name>/ dir WITH a Cargo.toml
    // (a real crate always has one). Build is now GLOBAL — it enumerates the werk's
    // crates rather than diffing — so the fixture writes a proper crate manifest.
    let werk = werk_base.join("silas-8001");
    git(&home, &["worktree", "add", "-q", "-b", "silas/8001", werk.to_str().unwrap(), "origin/main"]);
    fs::create_dir_all(werk.join("platform/services/widget/src")).unwrap();
    fs::write(werk.join("platform/services/widget/Cargo.toml"), "[package]\nname=\"widget\"\n").unwrap();
    // src/main.rs — a BINARY crate, like every real standalone unit (#3431:
    // lib-only crates are excluded from discovery; they build via dependents).
    commit_file(&werk, "platform/services/widget/src/main.rs", "fn main(){}\n");

    // --- happy path: builds the werk crate, emits cdhash ---
    let summary = build(8001, "silas", &home, &werk_base, "werk", &[]).expect("happy build");
    let true_cdhash = werk_build::signed_cdhash("/usr/bin/true").expect("cdhash of /usr/bin/true");
    assert_eq!(summary, format!("widget={}", true_cdhash), "summary carries crate=cdhash");
    // #5060 AC1 — the build wrote one bundle keyed by the werk's commit, and it checks.
    let head = String::from_utf8(Command::new("git").args(["-C", werk.to_str().unwrap(), "rev-parse", "HEAD"])
        .output().unwrap().stdout).unwrap().trim().to_string();
    let bdir = werk_build::bundle_dir(werk.to_str().unwrap(), &head);
    let units = werk_build::verify_bundle(&bdir, &head).expect("the build's bundle verifies");
    assert_eq!(units.len(), 1, "one shipped unit: {:?}", units);
    assert_eq!((units[0].kind.as_str(), units[0].name.as_str(), units[0].hash.as_str()), ("rust", "widget", true_cdhash.as_str()));
    let bs_calls = fs::read_to_string(&bs_log).unwrap_or_default();
    assert!(
        bs_calls.contains(werk.join("platform/services/widget").to_str().unwrap()),
        "build-signed.sh got the WERK crate dir (not canonical): {}",
        bs_calls
    );

    // --- invariance: same source -> same cdhash twice ---
    let again = build(8001, "silas", &home, &werk_base, "werk", &[]).expect("rebuild");
    assert_eq!(summary, again, "same source commit => same cdhash (invariance)");

    // --- #3107: no Rust crate / TS service changed -> no-op success, not refuse.
    // Docs-only / config-only / graph-only cards have no build cycle; build returns
    // Ok("") and werk-deploy handles whatever artifacts there are. The verb's job
    // is "compile what needs compiling, then get out of the way."
    let werk2 = werk_base.join("silas-8002");
    git(&home, &["worktree", "add", "-q", "-b", "silas/8002", werk2.to_str().unwrap(), "origin/main"]);
    commit_file(&werk2, "roles/silas/notes.md", "just docs\n");
    let no_cycle = build(8002, "silas", &home, &werk_base, "werk", &[]).expect("docs-only => no-op success");
    assert_eq!(no_cycle, "", "no-build-cycle returns empty summary");
    let head2 = String::from_utf8(Command::new("git").args(["-C", werk2.to_str().unwrap(), "rev-parse", "HEAD"])
        .output().unwrap().stdout).unwrap().trim().to_string();
    let empty = werk_build::verify_bundle(&werk_build::bundle_dir(werk2.to_str().unwrap(), &head2), &head2)
        .expect("a docs-only commit still has its bundle");
    assert!(empty.is_empty(), "nothing to ship: {:?}", empty);

    // --- #5060 (demo-gate-code, run 2) — an --only build of a werk is part of the commit:
    // it writes no bundle. NEGATIVE PROOF: before, an --only that matched nothing pinned an
    // empty bundle for the commit, the whole build then kept it (one commit, one bundle),
    // and the demo would ship nothing for a commit that changed a crate.
    let werk4 = werk_base.join("silas-8004");
    git(&home, &["worktree", "add", "-q", "-b", "silas/8004", werk4.to_str().unwrap(), "origin/main"]);
    fs::create_dir_all(werk4.join("platform/services/widget/src")).unwrap();
    fs::write(werk4.join("platform/services/widget/Cargo.toml"), "[package]\nname=\"widget\"\n").unwrap();
    commit_file(&werk4, "platform/services/widget/src/main.rs", "fn main(){}\n");
    let head4 = String::from_utf8(Command::new("git").args(["-C", werk4.to_str().unwrap(), "rev-parse", "HEAD"])
        .output().unwrap().stdout).unwrap().trim().to_string();
    let bdir4 = werk_build::bundle_dir(werk4.to_str().unwrap(), &head4);
    assert_eq!(build(8004, "silas", &home, &werk_base, "werk", &["nomatch".to_string()]).expect("filtered no-op"), "");
    assert!(!Path::new(&bdir4).exists(), "an --only build that matched nothing wrote a bundle");
    build(8004, "silas", &home, &werk_base, "werk", &["widget".to_string()]).expect("filtered build");
    assert!(!Path::new(&bdir4).exists(), "an --only build wrote a bundle");
    build(8004, "silas", &home, &werk_base, "werk", &[]).expect("whole build");
    let units4 = werk_build::verify_bundle(&bdir4, &head4).expect("the whole build's bundle");
    assert_eq!(units4.len(), 1, "the whole build's bundle holds the crate: {:?}", units4);
    assert!(werk_build::writes_bundle("werk", &[]) && !werk_build::writes_bundle("canonical", &[])
        && !werk_build::writes_bundle("werk", &["widget".to_string()]));

    // --- wrong branch -> refuse ---
    let werk3 = werk_base.join("silas-8003");
    git(&home, &["worktree", "add", "-q", "-b", "wrong/branch", werk3.to_str().unwrap(), "origin/main"]);
    assert!(build(8003, "silas", &home, &werk_base, "werk", &[]).is_err(), "branch mismatch => refuse");

    // --- #3222: target=canonical builds CANONICAL ff-synced to origin/main, NOT a werk ---
    // Put a crate on origin/main only, so `home` (cloned earlier) is now BEHIND origin/main.
    // A canonical build must ff home to origin/main FIRST, then build the crate that exists
    // only on main — proving the build-source is canonical@origin/main (the merged≠live fix),
    // never the werk. This is Jeff's "one head": the same werk-build, a different root.
    fs::create_dir_all(origin.join("platform/services/prodgadget/src")).unwrap();
    fs::write(origin.join("platform/services/prodgadget/Cargo.toml"), "[package]\nname=\"prodgadget\"\n").unwrap();
    fs::write(origin.join("platform/services/prodgadget/src/main.rs"), "fn main(){}\n").unwrap();
    // A SECOND crate on main the card did NOT touch — proves the crate-scope filter builds
    // ONLY the card's crate, not the whole tree (no full-repo build / cross-crate coupling).
    fs::create_dir_all(origin.join("platform/services/otherlib/src")).unwrap();
    fs::write(origin.join("platform/services/otherlib/Cargo.toml"), "[package]\nname=\"otherlib\"\n").unwrap();
    fs::write(origin.join("platform/services/otherlib/src/main.rs"), "fn main(){}\n").unwrap();
    git(&origin, &["add", "."]);
    git(&origin, &["commit", "-q", "-m", "prod crate on main"]);

    fs::write(&bs_log, "").unwrap(); // reset the build-signed call log
    // Crate-scoped: --only prodgadget → builds JUST that crate from canonical, not otherlib.
    let canon_summary = build(8009, "silas", &home, &werk_base, "canonical", &["prodgadget".to_string()])
        .expect("canonical build from main");
    assert_eq!(canon_summary, format!("prodgadget={}", true_cdhash), "canonical summary = ONLY the scoped crate");

    // home was fast-forwarded to origin/main before building (never builds stale canonical).
    let head_of = |dir: &Path, refspec: &str| -> String {
        String::from_utf8(
            Command::new("git").args(["-C", dir.to_str().unwrap(), "rev-parse", refspec])
                .output().unwrap().stdout,
        ).unwrap().trim().to_string()
    };
    assert_eq!(head_of(&home, "HEAD"), head_of(&origin, "main"),
        "canonical build ff-synced home to origin/main");

    // build-signed.sh got the CANONICAL crate dir (home/...), never a werk dir.
    let canon_calls = fs::read_to_string(&bs_log).unwrap_or_default();
    assert!(canon_calls.contains(home.join("platform/services/prodgadget").to_str().unwrap()),
        "build-signed got the CANONICAL crate dir (not a werk): {}", canon_calls);
    assert!(!canon_calls.contains(werk_base.to_str().unwrap()),
        "canonical build must NOT touch any werk dir: {}", canon_calls);
    // crate-scope: the unrelated otherlib crate was NOT built (no full-repo build at acp).
    assert!(!canon_calls.contains("otherlib"),
        "crate-scoped canonical build must NOT build unrelated crates: {}", canon_calls);
}

/// AC3 real cargo-level build-invariance — wraps test-build-invariance.sh
/// (cargo clean + build twice, assert same artifact hash). Slow + needs the
/// signing identity, so #[ignore] by default; run on demand / nightly:
///   cargo test --test e2e -- --ignored real_build_invariance
#[test]
#[ignore]
fn real_build_invariance() {
    let home = std::env::var("CHORUS_HOME")
        .unwrap_or_else(|_| "/Users/jeffbridwell/CascadeProjects/chorus".to_string());
    let script = format!("{}/platform/scripts/test-build-invariance.sh", home);
    let status = Command::new("bash").arg(&script).status().expect("run test-build-invariance.sh");
    assert!(status.success(), "build-invariance violated (test-build-invariance.sh failed)");
}
