// @test-type: integration — a real temp git repo, no model, no network.
// @domain: cicd
// @card: #5123
//! R11/R11a — the code review's AC item (does each AC's check really test it) is the gate-code
//! SKILL review, and it reads the WHOLE branch (origin/main...HEAD), so a proof test added in an
//! EARLIER round is still in range and never called missing (#5141 runs 5/8/12 called the 360 px
//! and MVG proofs missing while both were in the branch). The other gates keep #4889's
//! incremental range. gate_ranges is the one path run_one_gate uses; this drives it on a temp repo.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use werk_demo::{branch_diff_range, gate_ranges, incremental_base, skill_review_range, unrelated_checks};

fn tmp(tag: &str) -> PathBuf {
    // #5128 — a per-call counter so two tests that share a tag (e.g. both via
    // repo_with_proof_in_round_1's "r11") never collide on one path and race in
    // git-init under cargo's default parallel run.
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!("wd5123-{}-{}-{}", tag, std::process::id(), n));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}
fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git").arg("-C").arg(dir).args(args)
        .env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t").output().unwrap();
    assert!(o.status.success(), "git {:?}: {}", args, String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

const PROOF: &str = "proof_test.rs";
const PROOF_MARK: &str = "mvg_360px_long_side_5141";

// Build: origin/main at commit0; ROUND 1 adds the proof test; ROUND 2 is a later, unrelated
// commit. Returns (dir, round1_commit). The incremental base for round 2 is round1, so the
// incremental diff (round1..HEAD) excludes the proof the round-1 commit introduced.
fn repo_with_proof_in_round_1() -> (PathBuf, String) {
    let dir = tmp("r11");
    git(&dir, &["init", "-q"]);
    fs::write(dir.join("base.txt"), "base\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "c0"]);
    git(&dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]); // origin/main = commit0
    fs::write(dir.join(PROOF), format!("#[test] fn {PROOF_MARK}() {{}}\n")).unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "round 1 adds the proof test"]);
    let round1 = git(&dir, &["rev-parse", "HEAD"]);
    fs::write(dir.join("other.rs"), "fn x() {}\n").unwrap(); // round 2: unrelated later commit
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "round 2"]);
    (dir, round1)
}

// R11 (the fix, end to end): in a LATER round, gate-code's reviewed diff still holds a proof
// added in an EARLIER round, while gate-arch's incremental diff does not. If the gate-code
// whole-branch choice is removed, code falls to the incremental range and this test reddens
// (#3734 — the proof the test exists to catch is reachable).
#[test]
fn gate_code_diff_holds_an_earlier_round_proof_while_arch_does_not_5123() {
    let (dir, round1) = repo_with_proof_in_round_1();
    let w = dir.to_str().unwrap();

    let (_since_code, code_range) = gate_ranges(w, "code", Some(&round1));
    let code_diff = branch_diff_range(w, &code_range).unwrap();
    assert!(code_diff.contains(PROOF_MARK),
        "gate-code must read the whole branch, so the earlier-round proof is in its diff (range {code_range})");

    let (since_arch, arch_range) = gate_ranges(w, "arch", Some(&round1));
    assert_eq!(since_arch.as_deref(), Some(round1.as_str()), "arch keeps the incremental base");
    let arch_diff = branch_diff_range(w, &arch_range).unwrap();
    assert!(!arch_diff.contains(PROOF_MARK),
        "gate-arch reads the incremental range (round1..HEAD), which excludes the round-1 proof (range {arch_range})");

    let _ = fs::remove_dir_all(&dir);
}

// no prior round: every gate reads the whole branch (nothing to be incremental from).
#[test]
fn no_prior_round_reads_whole_branch_for_every_gate_5123() {
    let (dir, _round1) = repo_with_proof_in_round_1();
    let w = dir.to_str().unwrap();
    assert_eq!(gate_ranges(w, "code", None).1, "origin/main...HEAD");
    assert_eq!(gate_ranges(w, "arch", None).1, "origin/main...HEAD");
    let _ = fs::remove_dir_all(&dir);
}

// pure-unit guard on the choice itself, so a refactor that keeps gate_ranges honest is pinned.
#[test]
fn skill_review_range_is_whole_branch_for_code_only_5123() {
    assert_eq!(skill_review_range("code", "abc..HEAD"), "origin/main...HEAD");
    assert_eq!(skill_review_range("arch", "abc..HEAD"), "abc..HEAD");
    assert_eq!(skill_review_range("quality", "abc..HEAD"), "abc..HEAD");
}

// incremental_base drops a prior commit main already holds (pre-rebase), keeps an in-branch one.
#[test]
fn incremental_base_keeps_in_branch_drops_on_main_5123() {
    assert_eq!(incremental_base(Some("abc"), true, false), Some("abc".to_string()));
    assert_eq!(incremental_base(Some("abc"), true, true), None);
    assert_eq!(incremental_base(Some(""), false, false), None);
    assert_eq!(incremental_base(None, false, false), None);
}

// R11a (pass clause): the AC item PASSES when the AC's check test exists in the branch.
#[test]
fn ac_item_passes_when_proof_exists_in_branch_5123() {
    let card_view = "- [ ] AC1: resize. check: test designing/handlers/thumbs.rs";
    let head_of = |p: &str| if p == "designing/handlers/thumbs.rs" {
        Some("//! thumbs #5123\n#[test] fn x() {}".to_string())
    } else {
        None
    };
    assert!(unrelated_checks(card_view, 5123, head_of).is_empty());
}

// R11a (fail clause, negative proof): the AC item FAILS when no such test exists anywhere.
#[test]
fn ac_item_fails_when_no_proof_anywhere_5123() {
    let card_view = "- [ ] AC1: resize. check: test designing/handlers/thumbs.rs";
    let head_of = |_p: &str| None;
    let problems = unrelated_checks(card_view, 5123, head_of);
    assert_eq!(problems.len(), 1);
    assert!(problems[0].contains("does not exist"));
}

// #5128 AC2 — a check that names a CASE in a SHARED suite passes when the case is defined in the
// file, EVEN THOUGH the file's header never names this card (a domain suite carries other cards'
// cases). The case, not the header, ties the check to the AC.
#[test]
fn ac_item_passes_when_the_named_case_is_in_a_shared_suite_5128() {
    let card_view = "- [ ] AC1: stop per-card suites. check: test platform/tests/4419-domain-tag-gate.bats new_per_card_suite_rejected";
    let read_file = |p: &str| if p == "platform/tests/4419-domain-tag-gate.bats" {
        // a shared suite: names #4419, not #5128 — but it DEFINES this card's case
        Some("# @card: 4419\n@test \"new_per_card_suite_rejected\" { true; }\n".to_string())
    } else { None };
    assert!(unrelated_checks(card_view, 5128, read_file).is_empty());
}

// #5128 AC2 NEGATIVE PROOF — a check that names a case NOT in the file is flagged, naming the case.
// (If uniqueness/matching truncated to the file, this would pass vacuously — the whole #5128 bug.)
#[test]
fn negative_proof_ac_item_fails_when_the_named_case_is_absent_5128() {
    let card_view = "- [ ] AC1: stop per-card suites. check: test platform/tests/4419-domain-tag-gate.bats no_such_case";
    let read_file = |p: &str| if p == "platform/tests/4419-domain-tag-gate.bats" {
        Some("# @card: 4419\n@test \"a_different_case\" { true; }\n".to_string())
    } else { None };
    let problems = unrelated_checks(card_view, 5128, read_file);
    assert_eq!(problems.len(), 1);
    assert!(problems[0].contains("no_such_case") && problems[0].contains("not found"), "{:?}", problems);
}

// #5128 (code review) NEGATIVE PROOF for the whole-token match: a case name that appears
// only as a SUBSTRING of a LONGER identifier is NOT this AC's case. The raw `contains` this
// replaced would have passed it green; the word-boundary match (case_in_file) flags it, so
// the guard can tell the two states apart (#3734).
#[test]
fn negative_proof_a_substring_of_a_longer_case_is_not_the_named_case_5128() {
    let card_view = "- [ ] AC1: stop per-card suites. check: test platform/tests/4419-domain-tag-gate.bats new_per_card_suite_rejected";
    let read_file = |p: &str| if p == "platform/tests/4419-domain-tag-gate.bats" {
        // the file defines a DIFFERENT, longer case that merely CONTAINS the named one.
        Some("# @card: 4419\n@test \"new_per_card_suite_rejected_extra\" { true; }\n".to_string())
    } else { None };
    let problems = unrelated_checks(card_view, 5128, read_file);
    assert_eq!(problems.len(), 1, "{:?}", problems);
    assert!(problems[0].contains("new_per_card_suite_rejected") && problems[0].contains("not found"), "{:?}", problems);
}
