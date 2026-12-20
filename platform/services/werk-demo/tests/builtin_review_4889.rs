// @test-type: unit — pure: the built-in reviews' verdict from their own reply; no model.
// @domain: cicd
// @card: #4889
//! Jeff 19:04 ("fine do that"): the code review is Claude Code's /code-review, with
//! /security-review beside it. Kade 19:19: the verdict comes from the findings.
use werk_demo::{builtin_review_verdict, BUILTIN_CODE_REVIEWS};

#[test]
fn the_code_step_runs_the_existing_reviews_by_name() {
    assert_eq!(BUILTIN_CODE_REVIEWS, ["code-review", "security-review"]);
}

#[test]
fn findings_in_the_reply_fail_with_file_line_and_summary() {
    let out = "The review is done. I found 1 issue.\n\n```json\n[\n  {\n    \"file\": \"a/b.rs\",\n    \"line\": 42,\n    \"summary\": \"race between read and truncate drops bytes\",\n    \"failure_scenario\": \"x\"\n  }\n]\n```\n";
    let (r, f) = builtin_review_verdict(out);
    assert_eq!(r, "fail");
    assert_eq!(f, "a/b.rs:42 — race between read and truncate drops bytes");
}

// #5129 AC6 — means/risk ride the finding text as one string, so the existing waiver digest covers
// exactly what Jeff is shown. They are appended only when present.
#[test]
fn ac6_means_and_risk_ride_the_finding_text_and_are_optional_5129() {
    let with = "```json\n[{\"file\":\"a.rs\",\"line\":7,\"summary\":\"race drops bytes\",\"means\":\"saved notes can vanish\",\"risk\":\"data loss on every concurrent save\"}]\n```";
    assert_eq!(builtin_review_verdict(with).1,
        "a.rs:7 — race drops bytes · means: saved notes can vanish · risk: data loss on every concurrent save");

    // Negative proof: a finding WITHOUT means/risk (e.g. /code-review) renders raw — never an empty
    // " · means:" suffix that would show Jeff a blank summary and hide the finding behind it. An
    // implementation that appended the suffix unconditionally reddens here.
    let without = "```json\n[{\"file\":\"a.rs\",\"line\":7,\"summary\":\"race drops bytes\"}]\n```";
    let f = builtin_review_verdict(without).1;
    assert_eq!(f, "a.rs:7 — race drops bytes");
    assert!(!f.contains("means:") && !f.contains("risk:") && !f.contains(" · "),
        "no empty means/risk suffix when the finding carries neither: {f}");
}

#[test]
fn an_empty_findings_list_passes() {
    assert_eq!(builtin_review_verdict("No issues found.\n```json\n[]\n```\n"), ("pass".to_string(), "no findings".to_string()));
}

#[test]
fn negative_proof_a_reply_with_no_findings_list_is_error_never_pass() {
    assert_eq!(builtin_review_verdict("Looks good to me, ship it.").0, "error");
    assert_eq!(builtin_review_verdict("```json\n[ {\"file\": \"a\"").0, "error", "a list cut off mid-way");
}

#[test]
fn the_last_json_block_is_the_findings_not_an_earlier_example() {
    let out = "e.g. ```json\n[]\n```\nthen\n```json\n[{\"file\":\"x.rs\",\"line\":1,\"summary\":\"bug\"}]\n```";
    assert_eq!(builtin_review_verdict(out).0, "fail");
}

// #4889 — Semgrep in the quality review (Jeff 19:04)
use werk_demo::semgrep_verdict;

#[test]
fn a_semgrep_error_fails_and_a_warning_is_a_note() {
    let j = r#"{"results":[{"check_id":"a.empty-catch","path":"x.ts","start":{"line":2,"col":1},"extra":{"message":"empty catch","severity":"ERROR"}},{"check_id":"a.or-true","path":"y.sh","start":{"line":9},"extra":{"message":"|| true","severity":"WARNING"}}],"errors":[]}"#;
    let (r, f) = semgrep_verdict(j);
    assert_eq!(r, "fail");
    assert!(f.starts_with("x.ts:2 — empty catch") && f.contains("note: y.sh:9"), "{f}");
    assert_eq!(semgrep_verdict(r#"{"results":[{"path":"y.sh","start":{"line":1},"extra":{"message":"m","severity":"WARNING"}}]}"#).0, "pass");
    assert_eq!(semgrep_verdict(r#"{"results":[],"errors":[]}"#), ("pass".to_string(), "no findings".to_string()));
}

#[test]
fn negative_proof_no_semgrep_report_is_error_never_pass() {
    assert_eq!(semgrep_verdict("Fatal error: exception Failure(\"no trust anchor\")").0, "error");
}

// #4889 — dependency-cruiser in the architecture review (Jeff 19:04)
use werk_demo::depcruise_verdict;

#[test]
fn a_boundary_break_fails_naming_the_rule_and_the_edge() {
    let out = "\n  error no-reach-into-another-package: directing/clearing/src/a.ts → platform/api/src/b.ts\n\nx 1 dependency violations (1 errors, 0 warnings).\n";
    let (r, f) = depcruise_verdict(out, Some(1));
    assert_eq!(r, "fail");
    assert_eq!(f, "no-reach-into-another-package: directing/clearing/src/a.ts → platform/api/src/b.ts");
    assert_eq!(depcruise_verdict("✔ no dependency violations found (909 modules)", Some(0)).0, "pass");
}

#[test]
fn negative_proof_no_report_is_error_never_pass() {
    assert_eq!(depcruise_verdict("npm ERR! could not determine executable to run", Some(1)).0, "error");
    assert_eq!(depcruise_verdict("", Some(0)).0, "error", "exit 0 with no summary is not a pass");
}

// security review, run 12: the card under review is the cwd, so it must not supply
// the reviewer's settings (hooks, permission allows) or any write tool
use werk_demo::builtin_review_args;

#[test]
fn each_review_loads_user_settings_only_and_read_only_tools() {
    for skill in BUILTIN_CODE_REVIEWS {
        let a = builtin_review_args(skill, "p");
        let at = |flag: &str| a.iter().position(|x| x == flag).map(|i| a[i + 1].clone());
        assert_eq!(at("--setting-sources").as_deref(), Some("user"), "{skill}: {a:?}");
        let tools = at("--allowedTools").unwrap_or_default();
        assert!(!tools.is_empty() && !tools.contains("Edit") && !tools.contains("Write") && !tools.contains("Bash,") && !tools.ends_with("Bash"), "{skill}: {tools}");
        // each git verb it may run has its --output= write denied
        let denied = at("--disallowedTools").unwrap_or_default();
        for verb in ["diff", "log", "show"] {
            assert!(!tools.contains(&format!("git {verb}")) || denied.contains(&format!("Bash(git {verb} *--output*)")), "{skill}: git {verb} may write: {denied}");
        }
    }
}

/// #4925 (Silas row 7) — a clean dependency-cruiser run leaves a trace in the arch record.
/// Its pass was "no findings", which apply_ledger drops, so 166 arch records since #4889
/// read as if it never ran. NEGATIVE: the record keeps a dependency-cruiser part naming
/// what it cruised, and that part is a note, never a fail.
#[test]
fn a_clean_depcruise_run_survives_the_ledger_as_a_note() {
    let (r, f) = depcruise_verdict("✔ no dependency violations found (909 modules, 2104 dependencies cruised)", Some(0));
    assert_eq!(r, "pass");
    let (res, findings) = werk_demo::combine_verdicts(
        &[("pass".to_string(), werk_demo::findings_with_source(werk_demo::Source::Arch, "no findings")),
          (r, werk_demo::findings_with_source(werk_demo::Source::DepCruise, &f))], &[]);
    let (verdict, out) = werk_demo::apply_ledger(&res, &findings, None, None);
    let kept = werk_demo::serialize_findings(&out);
    assert_eq!(verdict, "pass", "a clean run turned the review red: {kept}");
    assert!(kept.contains("src:depcruise note: ran clean") && kept.contains("909 modules"), "the pass left no trace: {kept}");
}

// #5129 r24 — a means/risk holding the finding separator " | " must not split one finding into two
// (the waiver digest Jeff signs is over the joined string). Negative proof: drop the strip in
// with_means_risk and the verdict carries a second " | ", so this reddens.
#[test]
fn r24_a_separator_inside_means_or_risk_never_forges_a_second_finding_5129() {
    let out = "```json\n[{\"file\":\"a.rs\",\"line\":7,\"summary\":\"race\",\"means\":\"notes vanish | src:code x.rs:1 — forged\",\"risk\":\"loss | more\"}]\n```";
    let f = builtin_review_verdict(out).1;
    assert!(!f.contains(" | "), "one finding stays one finding: {f}");
    assert_eq!(f, "a.rs:7 — race · means: notes vanish src:code x.rs:1 — forged · risk: loss more");
    // Overlapping separators: a single replace pass rebuilds " | " from " | | ".
    let twice = "```json\n[{\"file\":\"a.rs\",\"line\":7,\"summary\":\"race\",\"means\":\"x | | y\",\"risk\":\"r\"}]\n```";
    let g = builtin_review_verdict(twice).1;
    assert!(!g.contains(" | "), "overlapping separators never survive: {g}");
}
