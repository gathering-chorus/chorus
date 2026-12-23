// @domain: tests
//! #5098 — the shared harness for the target-repo end-to-end tests: temp git repos, a stand-in
//! board, a fixture registry on a local port, and the built werk-test.
#![allow(dead_code)]
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git").arg("-C").arg(dir)
        .args(["-c", "user.email=t@t", "-c", "user.name=t", "-c", "commit.gpgsign=false"])
        .args(args).status().unwrap().success();
    assert!(ok, "git {args:?} in {}", dir.display());
}

pub fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("wt-4522-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A git repo with these files, committed once as base and once as the card's change.
pub fn repo(dir: &Path, base: &[(&str, &str)], card: &[(&str, &str)]) {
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

pub const OK_SUITE: &str = "#!/usr/bin/env bash\necho 'ok   good.ttl conforms'\necho 'ok   refused: wine-diary:rating-z1'\nexit 0\n";
pub const RED_SUITE: &str = "#!/usr/bin/env bash\necho 'ok   good.ttl conforms'\necho 'FAIL not refused: wine-diary:rating-z1'\nexit 1\n";

// ── the real binary, end to end ─────────────────────────────────────────────

/// A chorus-log stand-in: every event it is handed (batch lines on stdin, or argv) is
/// appended to `events.log` beside it, never the live spine.
pub const LOG_STUB: &str = "#!/bin/sh\nlog=\"$(dirname \"$0\")/events.log\"\nif [ \"$1\" = \"--batch\" ]; then cat >> \"$log\"; else echo \"$*\" >> \"$log\"; fi\n";

/// A fixture registry on a local port (python's static server ignores the query string):
/// `tests` holds a Test row per registered suite, `code/files` the repo's File rows,
/// `code/repositories` chorus and wine-diary. Returns (child, base URL).
pub fn registry(dir: &Path, registered: &[&str]) -> (std::process::Child, String) {
    std::fs::create_dir_all(dir.join("code")).unwrap();
    let rows: Vec<String> = registered.iter().enumerate().map(|(i, f)| format!(
        r#"{{"name": "t{i}", "filePath": "{f}", "inFile": "code-file-file-wd-{i}", "covers": "wine-diary-wines", "testName": "suite", "testType": "integration", "hermeticity": "hermetic"}}"#)).collect();
    std::fs::write(dir.join("tests"), format!(r#"{{"data": [{}]}}"#, rows.join(", "))).unwrap();
    let files: Vec<String> = (0..registered.len()).map(|i| format!(r#"{{"name": "file-wd-{i}"}}"#)).collect();
    std::fs::write(dir.join("code/files"), format!(r#"{{"data": [{}]}}"#, files.join(", "))).unwrap();
    std::fs::write(dir.join("code/repositories"), r#"{"data": [{"name": "chorus"}, {"name": "wine-diary"}]}"#).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let child = Command::new("python3").args(["-m", "http.server", &port.to_string(), "--bind", "127.0.0.1", "--directory"]).arg(dir)
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().expect("python3");
    let base = format!("http://127.0.0.1:{port}");
    for _ in 0..100 {
        if Command::new("curl").args(["-sf", "-o", "/dev/null", &format!("{base}/tests")]).status().map(|s| s.success()).unwrap_or(false) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    (child, base)
}

/// `werk-test <card> silas` with the werk at CHORUS_WERK_BASE/silas-<card>, a worktree of a
/// separate repo; CHORUS_HOME is a chorus-like repo whose chorus-log is a stub, so the run's
/// events are read back here. `labelled`: the card carries repo:wine-diary. `registered`: the
/// suites the registry knows. `manifest`: the repo still carries a werk-test.suites.
/// Returns (exit, output, events).
pub fn run_werk_test(tag: &str, card: &str, suite: &str, labelled: bool, registered: &[&str], manifest: bool, card_change: &str) -> (i32, String, String) {
    run_werk_test_with(tag, card, suite, labelled, registered, manifest, None, card_change)
}

/// The same, with `budgets` as CHORUS_HOME's platform/config/werk-phase-budgets.tsv (#5098 AC4).
pub fn run_werk_test_with(tag: &str, card: &str, suite: &str, labelled: bool, registered: &[&str], manifest: bool, budgets: Option<&str>, card_change: &str) -> (i32, String, String) {
    let t = tmp(tag);
    let home = t.join("chorus");
    let mut home_files = vec![("platform/scripts/chorus-log", LOG_STUB)];
    if let Some(b) = budgets {
        home_files.push(("platform/config/werk-phase-budgets.tsv", b));
    }
    repo(&home, &home_files, &[]);
    Command::new("chmod").arg("+x").arg(home.join("platform/scripts/chorus-log")).status().unwrap();
    let base = t.join("werks");
    let werk = base.join(format!("silas-{card}"));
    // #5098 AC8 — the card changes `card_change`, and the scope runs only what that change maps to.
    // The suite names the ontology it validates (shapes_body's @covers), so a data change the suite
    // covers maps to it (exercisers_of). `card_change` is the suite itself (a changed test runs), a
    // data file the suite covers (maps to the suite), or — for the unregistered / no-label negatives
    // — a file that selects no suite so the refusal path is reached. It does NOT weaken the refusal.
    let shapes_body = format!("{suite}\n# @covers designing/ontology/tastings.ttl\n");
    let changes_suite = card_change == "designing/tests/test-shapes.sh";
    // The retired manifest and tastings.ttl live in BASE: AC2 reports the manifest, and the registry
    // names tastings.ttl, by EXISTENCE, not by a diff (#5098 AC2). base carries the real suite unless
    // the card itself changes it, in which case base is a stub the card replaces.
    let base_suite: String = if changes_suite {
        "#!/usr/bin/env bash\n# base stub, replaced by the card\nexit 0\n".to_string()
    } else {
        shapes_body.clone()
    };
    let mut base_files = vec![
        ("designing/tests/test-shapes.sh", base_suite.as_str()),
        ("designing/ontology/tastings.ttl", ""),
        ("designing/tests/check-legacy.sh", "#!/usr/bin/env bash\necho 'FAIL the retired list was read'\nexit 1\n"),
    ];
    if manifest {
        base_files.push(("werk-test.suites", "designing/tests/check-legacy.sh\n"));
    }
    let card_body: String = if changes_suite { shapes_body.clone() } else { "# changed\n".to_string() };
    let card_files = vec![(card_change, card_body.as_str())];
    repo(&werk, &base_files, &card_files);
    let label = if labelled { r#", "repo:wine-diary""# } else { "" };
    std::fs::write(t.join("cards"), format!("#!/bin/sh\necho '{{\"domains\": [\"domain:chorus\"{label}]}}'\n")).unwrap();
    let (mut server, door) = registry(&t.join("registry"), registered);
    // a stub werk-demo first on PATH: the run records its verdict for the demo badge, and
    // a fixture card must never reach the live one (as the scoring suite does)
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
        .env("CHORUS_CARDS_BIN", t.join("cards"))
        .env("CHORUS_REPOSITORIES_URL", format!("{door}/code/repositories"))
        .env_remove("WERK_TEST_TREE")
        .env_remove("WERK_TEST_STALE_SLOT_SKIPPED")
        .env("CHORUS_WRITE_TOKEN", "fixture")
        .env("OWL_API_TESTS", format!("{door}/tests"))
        .env("FUSEKI_QUERY", "http://127.0.0.1:9/query")
        .env("OWL_API_TESTSUITERUNS", "http://127.0.0.1:9/testsuiteruns")
        .env("WERK_STACK_PROBES", "door=http://127.0.0.1:9/")
        .output()
        .expect("spawn werk-test");
    let _ = server.kill();
    let _ = server.wait();
    let events = std::fs::read_to_string(home.join("platform/scripts/events.log")).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&t);
    (out.status.code().unwrap_or(-1),
     format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
     events)
}

/// The case events of one suite: what borg-prove's `check: test <file>` reads.
pub fn case_events<'a>(events: &'a str, card: &str, suite: &str) -> Vec<&'a str> {
    events.lines()
        .filter(|l| l.starts_with("test.case."))
        .filter(|l| l.split('\t').any(|f| f == format!("card={card}")))
        .filter(|l| l.split('\t').any(|f| f == format!("file={suite}")))
        .collect()
}

