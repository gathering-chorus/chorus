// @domain: builds — placed by chorus-crawl's domain rules (#4538)
//! #3431 — hermetic real-git tests for the ported `chorus-werk remove` semantics.
//! Every test brings its own world: a bare "origin", a canonical clone, and real
//! worktrees under a temp werk_base. No shims for the teardown path — the point
//! of the port is that the git behavior itself is now the verb's own domain.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use werk_teardown::{non_generated_dirty, subjects_reference_card, teardown_werk, Teardown, TeardownError, GENERATED_FILES};

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
fn tmp(tag: &str) -> PathBuf {
    let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let p = std::env::temp_dir().join(format!("wteardown-{}-{}-{}-{}", tag, std::process::id(), n, seq));
    fs::create_dir_all(&p).unwrap();
    p
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git").args(args).current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t")
        .output().unwrap();
    assert!(out.status.success(), "git {:?} failed in {}: {}", args, dir.display(),
        String::from_utf8_lossy(&out.stderr));
}

fn git_out(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new("git").args(args).current_dir(dir).output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string())
}

/// Bare origin + canonical clone with one commit on main. Returns (origin, home).
fn scenario() -> (PathBuf, PathBuf) {
    let origin = tmp("origin");
    git(&origin, &["init", "--bare", "--initial-branch=main", "."]);
    let home = tmp("home");
    git(&home, &["clone", &origin.to_string_lossy(), "."]);
    fs::write(home.join("seed.txt"), "seed").unwrap();
    git(&home, &["add", "-A"]);
    git(&home, &["commit", "-m", "seed"]);
    git(&home, &["push", "origin", "main"]);
    (origin, home)
}

/// Create the card's werk: worktree at werk_base/<role>-<card> on branch <role>/<card>.
fn add_werk(home: &Path, werk_base: &Path, role: &str, card: u64) -> PathBuf {
    let werk = werk_base.join(format!("{}-{}", role, card));
    git(home, &["worktree", "add", "-b", &format!("{}/{}", role, card),
        &werk.to_string_lossy(), "origin/main"]);
    werk
}

fn collect_emit(events: &mut Vec<String>) -> impl FnMut(&str, &[(&str, &str)]) + '_ {
    move |event, extras| {
        let kv: Vec<String> = extras.iter().map(|(k, v)| format!("{}={}", k, v)).collect();
        events.push(format!("{} {}", event, kv.join(" ")));
    }
}

#[test]
fn clean_removal_of_merged_branch_tier1() {
    let (_origin, home) = scenario();
    let base = tmp("base");
    let werk = add_werk(&home, &base, "kade", 42);
    // commit on the branch, then an acp-style commit referencing #42 on main (squash analogue)
    fs::write(werk.join("w.txt"), "w").unwrap();
    git(&werk, &["add", "-A"]);
    git(&werk, &["commit", "-m", "kade: #42 — work"]);
    fs::write(home.join("squash.txt"), "sq").unwrap();
    git(&home, &["add", "-A"]);
    git(&home, &["commit", "-m", "#42 (kade) (#999)"]);
    git(&home, &["push", "origin", "main"]);

    let mut events = Vec::new();
    let res = teardown_werk(&home, &base, "kade", 42, &mut collect_emit(&mut events));
    assert_eq!(res, Ok(Teardown::Removed));
    assert!(!werk.exists(), "worktree dir should be gone");
    let (branch_exists, _) = git_out(&home, &["rev-parse", "--verify", "refs/heads/kade/42"]);
    assert!(!branch_exists, "local branch should be deleted");
    assert!(events.iter().any(|e| e.starts_with("card.branch.closed") && e.contains("branch=kade/42")),
        "spine event emitted: {:?}", events);
}

#[test]
fn dirty_werk_refused_nothing_lost() {
    let (_origin, home) = scenario();
    let base = tmp("base");
    let werk = add_werk(&home, &base, "kade", 7);
    fs::write(werk.join("uncommitted.txt"), "precious").unwrap();

    let mut events = Vec::new();
    let res = teardown_werk(&home, &base, "kade", 7, &mut collect_emit(&mut events));
    assert!(matches!(res, Err(TeardownError::Dirty(_))), "got {:?}", res);
    assert!(werk.join("uncommitted.txt").exists(), "dirty werk must be untouched");
    let (branch_exists, _) = git_out(&home, &["rev-parse", "--verify", "refs/heads/kade/7"]);
    assert!(branch_exists, "branch must survive a refused remove");
}

#[test]
fn unmerged_branch_refused_tier2() {
    let (_origin, home) = scenario();
    let base = tmp("base");
    let werk = add_werk(&home, &base, "kade", 9);
    fs::write(werk.join("real-work.txt"), "not on main").unwrap();
    git(&werk, &["add", "-A"]);
    git(&werk, &["commit", "-m", "kade: real unmerged work"]); // no #9 on main

    let mut events = Vec::new();
    let res = teardown_werk(&home, &base, "kade", 9, &mut collect_emit(&mut events));
    assert!(matches!(res, Err(TeardownError::Unmerged(_))), "got {:?}", res);
    let (branch_exists, _) = git_out(&home, &["rev-parse", "--verify", "refs/heads/kade/9"]);
    assert!(branch_exists, "unmerged branch must NOT be deleted");
}

#[test]
fn empty_branch_no_commits_removes_clean() {
    // branch identical to origin/main (fresh pull, nothing committed): cherry
    // reports nothing, Tier 2 passes, teardown proceeds.
    let (_origin, home) = scenario();
    let base = tmp("base");
    let werk = add_werk(&home, &base, "kade", 11);

    let mut events = Vec::new();
    let res = teardown_werk(&home, &base, "kade", 11, &mut collect_emit(&mut events));
    assert_eq!(res, Ok(Teardown::Removed));
    assert!(!werk.exists());
}

#[test]
fn already_removed_is_idempotent() {
    let (_origin, home) = scenario();
    let base = tmp("base");
    let mut events = Vec::new();
    let res = teardown_werk(&home, &base, "kade", 99, &mut collect_emit(&mut events));
    assert_eq!(res, Ok(Teardown::AlreadyRemoved));
    assert!(events.is_empty(), "no spine event on a full no-op: {:?}", events);
}

#[test]
fn remote_only_orphan_propagates_delete() {
    // #3498: local werk + branch gone, remote ref still exists → delete propagates.
    let (_origin, home) = scenario();
    let base = tmp("base");
    let werk = add_werk(&home, &base, "kade", 55);
    git(&home, &["push", "origin", "kade/55"]);
    // tear down locally by hand (the pre-#3498 failure shape)
    git(&home, &["worktree", "remove", "--force", &werk.to_string_lossy()]);
    git(&home, &["branch", "-D", "kade/55"]);

    let mut events = Vec::new();
    let res = teardown_werk(&home, &base, "kade", 55, &mut collect_emit(&mut events));
    assert_eq!(res, Ok(Teardown::OrphanPropagated));
    let (remote_has, _) = git_out(&home, &["ls-remote", "--exit-code", "--heads", "origin", "kade/55"]);
    assert!(!remote_has, "orphaned remote ref must be deleted");
    assert!(events.iter().any(|e| e.contains("via=orphan-propagate")), "events: {:?}", events);
}

#[test]
fn remote_ref_deleted_on_normal_removal() {
    let (_origin, home) = scenario();
    let base = tmp("base");
    let werk = add_werk(&home, &base, "kade", 60);
    git(&home, &["push", "origin", "kade/60"]);
    let _ = werk;

    let mut events = Vec::new();
    let res = teardown_werk(&home, &base, "kade", 60, &mut collect_emit(&mut events));
    assert_eq!(res, Ok(Teardown::Removed));
    let (remote_has, _) = git_out(&home, &["ls-remote", "--exit-code", "--heads", "origin", "kade/60"]);
    assert!(!remote_has, "remote ref must be cleaned up on removal");
}

#[test]
fn werk_mcp_marker_cleaned_before_dirty_check() {
    // #3016: an untracked .werk-mcp dir must not trip the dirty refusal.
    // (.werk-mcp with no label file — the launchctl path needs no daemon here.)
    let (_origin, home) = scenario();
    let base = tmp("base");
    let werk = add_werk(&home, &base, "kade", 71);
    fs::create_dir_all(werk.join(".werk-mcp")).unwrap();

    let mut events = Vec::new();
    let res = teardown_werk(&home, &base, "kade", 71, &mut collect_emit(&mut events));
    assert_eq!(res, Ok(Teardown::Removed), "untracked .werk-mcp must not refuse remove");
}

#[test]
fn card_boundary_300_does_not_match_3000() {
    assert!(subjects_reference_card("#300 (kade) (#12)", 300));
    assert!(!subjects_reference_card("#3000 (kade) (#12)", 300));
    assert!(subjects_reference_card("wren: #3000 — thing", 3000));
    assert!(subjects_reference_card("end of line #300", 300));
    assert!(!subjects_reference_card("no refs here", 300));
    // #3001 then #300 later on the same line still matches 300
    assert!(subjects_reference_card("#3001 relates to #300", 300));
}

// ── #3638: pipeline-regenerated churn must not wedge a clean teardown ──
// The run's own gate steps rewrite knowledge/doc-coherence.md AFTER werk-commit,
// so a fully-landed card arrives at accept "dirty" with derived churn. Hit twice
// live (#3634, #3421) — both needed a manual clean + chorus-werk remove.

/// Seed the scenario with a TRACKED generated file so a werk can dirty it.
/// #3928 — the report is GITIGNORED now, not tracked. The fixture mirrors that:
/// the pipeline still writes the file, git simply never sees it.
fn scenario_with_generated() -> (PathBuf, PathBuf) {
    let (origin, home) = scenario();
    fs::create_dir_all(home.join("knowledge")).unwrap();
    fs::write(home.join(".gitignore"), "knowledge/doc-coherence.md\n").unwrap();
    git(&home, &["add", "-A"]);
    git(&home, &["commit", "-m", "ignore the generated report"]);
    git(&home, &["push", "origin", "main"]);
    fs::write(home.join("knowledge/doc-coherence.md"), "generated v1\n").unwrap();
    (origin, home)
}

#[test]
fn generated_report_cannot_dirty_a_werk_at_all() {
    // #3928 — this used to assert that generated churn was DISCARDED. The cause
    // is gone: the report is gitignored, so regenerating it leaves the werk
    // clean and there is nothing to excuse. Same outcome, no tolerance.
    let (_origin, home) = scenario_with_generated();
    let base = tmp("base");
    let werk = add_werk(&home, &base, "kade", 77);
    fs::write(werk.join("w.txt"), "w").unwrap();
    git(&werk, &["add", "-A"]);
    git(&werk, &["commit", "-m", "kade: #77 — work"]);
    fs::write(home.join("squash77.txt"), "sq").unwrap();
    git(&home, &["add", "-A"]);
    git(&home, &["commit", "-m", "#77 (kade) (#998)"]);
    git(&home, &["push", "origin", "main"]);
    // the pipeline regenerates the report inside the werk, as it always does
    fs::create_dir_all(werk.join("knowledge")).unwrap();
    fs::write(werk.join("knowledge/doc-coherence.md"), "generated v2 — pipeline churn\n").unwrap();

    let mut events = Vec::new();
    let res = teardown_werk(&home, &base, "kade", 77, &mut collect_emit(&mut events));
    assert_eq!(res, Ok(Teardown::Removed), "an ignored report is not dirt");
    assert!(!werk.exists(), "worktree removed");
    assert!(!events.iter().any(|e| e.starts_with("teardown.generated.discarded")),
        "nothing to discard — the file never entered git: {:?}", events);
}

#[test]
fn generated_plus_real_dirt_still_refused_nothing_lost() {
    let (_origin, home) = scenario_with_generated();
    let base = tmp("base");
    let werk = add_werk(&home, &base, "kade", 78);
    // #3928 — the report is ignored, so it is invisible to git; the refusal must
    // still fire on the REAL dirt beside it and leave both files untouched.
    fs::create_dir_all(werk.join("knowledge")).unwrap();
    fs::write(werk.join("knowledge/doc-coherence.md"), "generated churn\n").unwrap();
    fs::write(werk.join("precious.txt"), "real uncommitted work").unwrap();

    let mut events = Vec::new();
    let res = teardown_werk(&home, &base, "kade", 78, &mut collect_emit(&mut events));
    match res {
        Err(TeardownError::Dirty(msg)) => {
            assert!(msg.contains("precious.txt"), "refusal names the REAL dirt: {}", msg);
        }
        other => panic!("expected Dirty refusal, got {:?}", other),
    }
    assert!(werk.join("precious.txt").exists(), "real work must be untouched");
    assert_eq!(fs::read_to_string(werk.join("knowledge/doc-coherence.md")).unwrap(),
        "generated churn\n", "on refusal, NOTHING is discarded — not even generated churn");
}

#[test]
fn non_generated_dirty_parses_porcelain() {
    // #3928 NEGATIVE PROOF: with the list empty, NOTHING is excused. The old
    // version asserted doc-coherence.md was filtered out; that tolerance is the
    // thing being removed, so the test that guarded it must invert.
    let porcelain = " M knowledge/doc-coherence.md\n?? new-file.txt\n M src/lib.rs\n";
    assert_eq!(
        non_generated_dirty(porcelain),
        vec!["knowledge/doc-coherence.md".to_string(), "new-file.txt".to_string(), "src/lib.rs".to_string()],
        "a TRACKED generated file is real dirt now — it should not be tracked at all",
    );
    assert!(non_generated_dirty("").is_empty());
    assert!(GENERATED_FILES.is_empty(), "the excuse list stays empty; ignore at the source instead");
}

// #5058 AC4 — the land clears the werk's build folder. target/ is gitignored, so it never
// dirties a werk, and the worktree remove takes it with the werk: a landed card leaves no
// build output behind. NEGATIVE PROOF: a refused teardown (real dirt) leaves target/ in
// place, and the same check sees it.
fn werk_with_build_output(home: &Path, base: &Path, card: u64) -> PathBuf {
    fs::write(home.join(".gitignore"), "target/\n").unwrap();
    git(home, &["add", "-A"]);
    git(home, &["commit", "-m", "ignore target"]);
    git(home, &["push", "origin", "main"]);
    let werk = add_werk(home, base, "silas", card);
    let deps = werk.join("target/acct/release/deps");
    fs::create_dir_all(&deps).unwrap();
    fs::write(deps.join("libbig.rlib"), vec![7u8; 1 << 20]).unwrap();
    werk
}

#[test]
fn land_clears_the_werks_build_folder() {
    let (_origin, home) = scenario();
    let base = tmp("base");
    let werk = werk_with_build_output(&home, &base, 5058);
    fs::write(home.join("squash.txt"), "sq").unwrap();
    git(&home, &["add", "-A"]);
    git(&home, &["commit", "-m", "#5058 (silas) (#1)"]);
    git(&home, &["push", "origin", "main"]);

    let mut events = Vec::new();
    let res = teardown_werk(&home, &base, "silas", 5058, &mut collect_emit(&mut events));
    assert_eq!(res, Ok(Teardown::Removed));
    assert!(!werk.join("target").exists(), "the landed werk's build folder must be gone");
}

#[test]
fn negative_proof_a_refused_teardown_leaves_the_build_folder() {
    let (_origin, home) = scenario();
    let base = tmp("base");
    let werk = werk_with_build_output(&home, &base, 5059);
    fs::write(werk.join("uncommitted.txt"), "precious").unwrap();

    let mut events = Vec::new();
    let res = teardown_werk(&home, &base, "silas", 5059, &mut collect_emit(&mut events));
    assert!(matches!(res, Err(TeardownError::Dirty(_))), "got {:?}", res);
    assert!(werk.join("target/acct/release/deps/libbig.rlib").exists(),
        "the check must see a build folder that was not cleared");
}
