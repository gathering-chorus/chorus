// @test-type: integration — drives the built werk-test against temp git repos (a chorus-like home and a target repo); no live service
// @domain: tests
//! #4522 AC11 — werk-test runs a target repo's own suites. A card whose werk is a
//! worktree of another repo (#3842's `repo:<name>`) plans the suites that repo's
//! `werk-test.suites` names, runs them, and judges the card by them; with no manifest
//! it is refused, never planned as chorus's suites; a chorus card plans as before.

use std::path::{Path, PathBuf};
use std::process::Command;
const MANIFEST: &str = "werk-test.suites";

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
const RED_SUITE: &str = "#!/usr/bin/env bash\necho 'ok   good.ttl conforms'\necho 'FAIL not refused: wine-diary:rating-z1'\nexit 1\n";

// ── the real binary, end to end ─────────────────────────────────────────────

/// A chorus-log stand-in: every event it is handed (batch lines on stdin, or argv) is
/// appended to `events.log` beside it, never the live spine.
const LOG_STUB: &str = "#!/bin/sh\nlog=\"$(dirname \"$0\")/events.log\"\nif [ \"$1\" = \"--batch\" ]; then cat >> \"$log\"; else echo \"$*\" >> \"$log\"; fi\n";

/// `werk-test <card> silas` with the werk at CHORUS_WERK_BASE/silas-<card>, a target
/// repo; CHORUS_HOME is a separate (chorus-like) repo whose chorus-log is a stub, so the
/// run's events are read back here. The registry points at a closed port: a manifest
/// plan never reads it. Returns (exit, output, events).
fn run_werk_test(tag: &str, card: &str, suite: &str, manifest: Option<&str>) -> (i32, String, String) {
    let t = tmp(tag);
    let home = t.join("chorus");
    repo(&home, &[("platform/scripts/chorus-log", LOG_STUB)], &[]);
    Command::new("chmod").arg("+x").arg(home.join("platform/scripts/chorus-log")).status().unwrap();
    let base = t.join("werks");
    let werk = base.join(format!("silas-{card}"));
    let mut card_files = vec![("designing/ontology/tastings.ttl", "# changed\n")];
    if let Some(m) = manifest {
        card_files.push((MANIFEST, m));
    }
    repo(&werk, &[("designing/tests/check-shapes.sh", suite), ("designing/ontology/tastings.ttl", "")], &card_files);
    // a stub werk-demo first on PATH: the run records its verdict for the demo badge, and
    // a fixture card must never reach the live one (as fixture_4536 does)
    let stub = t.join("stub-bin");
    std::fs::create_dir_all(&stub).unwrap();
    std::fs::write(stub.join("werk-demo"), "#!/bin/sh\nexit 0\n").unwrap();
    Command::new("chmod").arg("+x").arg(stub.join("werk-demo")).status().unwrap();
    let path = format!("{}:{}", stub.display(), std::env::var("PATH").unwrap_or_default());
    let out = Command::new(env!("CARGO_BIN_EXE_werk-test"))
        .args([card, "silas"])
        .env("PATH", path)
        .env("CHORUS_WERK_BASE", &base)
        .env("CHORUS_HOME", &home)
        .env_remove("WERK_TEST_TREE")
        .env_remove("WERK_TEST_STALE_SLOT_SKIPPED")
        .env("CHORUS_WRITE_TOKEN", "fixture")
        .env("OWL_API_TESTS", "http://127.0.0.1:9/tests")
        .env("FUSEKI_QUERY", "http://127.0.0.1:9/query")
        .env("OWL_API_TESTSUITERUNS", "http://127.0.0.1:9/testsuiteruns")
        .env("WERK_STACK_PROBES", "door=http://127.0.0.1:9/")
        .output()
        .expect("spawn werk-test");
    let events = std::fs::read_to_string(home.join("platform/scripts/events.log")).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&t);
    (out.status.code().unwrap_or(-1),
     format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
     events)
}

/// The case events of one suite: what borg-prove's `check: test <file>` reads.
fn case_events<'a>(events: &'a str, card: &str, suite: &str) -> Vec<&'a str> {
    events.lines()
        .filter(|l| l.starts_with("test.case."))
        .filter(|l| l.split('\t').any(|f| f == format!("card={card}")))
        .filter(|l| l.split('\t').any(|f| f == format!("file={suite}")))
        .collect()
}

#[test]
fn werk_test_runs_a_target_repo_manifest_4522() {
    let (code, out, events) = run_werk_test("e2e-green", "94522", OK_SUITE, Some("designing/tests/check-shapes.sh\n"));
    assert!(out.contains("scope(manifest): 1 suite(s) from werk-test.suites"), "{out}");
    assert!(out.contains("designing/tests/check-shapes.sh"), "the suite ran by its repo path: {out}");
    assert!(!out.contains("doc-coherence-ratchet"), "chorus's doc ratchet is not a target repo's lane: {out}");
    assert_eq!(code, 0, "{out}");
    // the suite's cases reach the spine under this card and the suite's repo path
    let cases = case_events(&events, "94522", "designing/tests/check-shapes.sh");
    assert!(!cases.is_empty() && cases.iter().all(|l| l.starts_with("test.case.passed")), "{events}");
}

#[test]
fn negative_proof_a_red_target_suite_makes_the_card_red_4522() {
    let (code, out, events) = run_werk_test("e2e-red", "94523", RED_SUITE, Some("designing/tests/check-shapes.sh\n"));
    assert_eq!(code, 1, "a failing manifest suite is red, never clean: {out}");
    assert!(events.lines().any(|l| l.starts_with("test.failed") && l.contains("designing/tests/check-shapes.sh")), "{events}");
}

#[test]
fn negative_proof_a_target_repo_without_a_manifest_runs_nothing_4522() {
    let (code, out, events) = run_werk_test("e2e-none", "94524", OK_SUITE, None);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("target-repo-no-manifest"), "{out}");
    assert!(case_events(&events, "94524", "designing/tests/check-shapes.sh").is_empty(), "nothing ran: {events}");
}
