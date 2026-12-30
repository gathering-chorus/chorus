// @test-type: unit
// @domain: pipelines
//! #4540 — chorus-make writes the pipelines whose Pipeline row says how they
//! run: cicd-test (werk-test as steps) and the 03:00 nightly that calls it.
use chorus_make::{generate_straight, parse_pipe, parse_rows, Row};

fn fixture(name: &str) -> String {
    // run time, not env!(): the werk-test 4030 guard refuses a compile-time path
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    std::fs::read_to_string(format!("{dir}/tests/fixtures/{name}")).expect("fixture")
}

fn rows(name: &str) -> Vec<Row> {
    parse_rows(&fixture(name)).expect("rows parse")
}

fn known() -> Vec<String> {
    ["cicd", "cicd-test", "nightly", "athena"].iter().map(|s| s.to_string()).collect()
}

#[test]
fn cicd_test_and_nightly_generate_their_goldens() {
    let pipe = parse_pipe(&fixture("cicd-test-pipe.tsv")).unwrap();
    assert_eq!(generate_straight("cicd-test", &pipe, &rows("cicd-test-rows.tsv"), &known()).unwrap(), fixture("cicd-test-golden.yaml"));
    let pipe = parse_pipe(&fixture("nightly-pipe.tsv")).unwrap();
    assert_eq!(generate_straight("nightly", &pipe, &rows("nightly-rows.tsv"), &known()).unwrap(), fixture("nightly-golden.yaml"));
}

#[test]
fn the_child_carries_the_parents_trace_and_the_nightly_calls_it_with_scope_all() {
    let child = generate_straight("cicd-test", &parse_pipe(&fixture("cicd-test-pipe.tsv")).unwrap(), &rows("cicd-test-rows.tsv"), &known()).unwrap();
    assert!(child.contains("  - CHORUS_TRACE_ID: ${TRACE}\n"), "{child}");
    let nightly = generate_straight("nightly", &parse_pipe(&fixture("nightly-pipe.tsv")).unwrap(), &rows("nightly-rows.tsv"), &known()).unwrap();
    assert!(nightly.contains("    action: dag.run\n    with:\n      dag: cicd-test\n"), "{nightly}");
    assert!(nightly.contains("TRACE=${CHORUS_TRACE_ID} SCOPE=all"), "{nightly}");
    assert!(nightly.contains("schedule: \"0 3 * * *\"\nqueue: nightly\n"), "{nightly}");
    assert!(nightly.contains("  abort:\n") && nightly.contains("  exit:\n"), "{nightly}");
}

/// Wren 10-16: every type runs to the end and only the verdict fails.
#[test]
fn the_type_steps_continue_on_failure_and_the_verdict_does_not() {
    let child = generate_straight("cicd-test", &parse_pipe(&fixture("cicd-test-pipe.tsv")).unwrap(), &rows("cicd-test-rows.tsv"), &known()).unwrap();
    let block = |name: &str| -> String {
        let i = child.find(&format!("  - name: {name}\n")).unwrap();
        let rest = &child[i + 4..];
        rest[..rest.find("\n  - name: ").unwrap_or(rest.len())].to_string()
    };
    for s in ["skill-werk-test-run", "skill-werk-test-perf", "skill-werk-test-report"] {
        assert!(block(s).contains("failure: true"), "{s}: {}", block(s));
    }
    assert!(!block("skill-werk-test-verdict").contains("continue_on"), "the verdict is the gate");
}

/// AC7 NEGATIVE PROOF: change the modeled order and the generated order changes.
#[test]
fn negative_proof_swapping_two_modeled_steps_swaps_them_in_the_dag() {
    let pipe = parse_pipe(&fixture("cicd-test-pipe.tsv")).unwrap();
    let names = |rs: &[Row]| -> Vec<String> {
        generate_straight("cicd-test", &pipe, rs, &known()).unwrap().lines()
            .filter_map(|l| l.strip_prefix("  - name: ")).map(String::from).collect()
    };
    let mut rs = rows("cicd-test-rows.tsv");
    let before = names(&rs);
    for r in rs.iter_mut() {
        match r.step.as_str() {
            "run" => r.step_order = 4,
            "perf" => r.step_order = 3,
            _ => {}
        }
    }
    let after = names(&rs);
    assert_ne!(before, after);
    let pos = |v: &[String], n: &str| v.iter().position(|x| x == n).unwrap();
    assert!(pos(&after, "skill-werk-test-perf") < pos(&after, "skill-werk-test-run"));
}

/// Wren 10-16 NEGATIVE PROOF: a step that calls a pipeline the graph does not
/// hold is refused, never written as a call to nothing.
#[test]
fn negative_proof_a_call_to_a_pipeline_the_graph_lacks_is_refused() {
    let pipe = parse_pipe(&fixture("nightly-pipe.tsv")).unwrap();
    let errs = generate_straight("nightly", &pipe, &rows("nightly-rows.tsv"), &["cicd".to_string()]).unwrap_err();
    assert!(errs.iter().any(|e| e.contains("calls pipeline 'cicd-test', which the graph does not hold")), "{errs:?}");
}

#[test]
fn negative_proof_a_pipeline_row_with_no_queue_or_a_stray_field_is_refused() {
    assert!(parse_pipe("params\tCARD\n").is_err(), "no queue");
    assert!(parse_pipe("queue\tq\nqeueu\tx\n").unwrap_err().iter().any(|e| e.contains("unknown Pipeline field 'qeueu'")));
    assert!(parse_pipe("queue\tq\nparams\tCARD\ntraceParam\tTRACE\n").is_err(), "a trace param it does not take");
}

/// Silas 10-16, measured on a scratch dagu: the child's own failure handler
/// doubled the card's nudge. #4888 — the wake is the exit handler now. NEGATIVE
/// PROOF both ways: the child has no wake; a top-level straight pipeline with no
/// exit of its own gets run-finished, and the nightly keeps its own notify.
#[test]
fn a_child_pipeline_has_no_wake_and_a_top_level_one_wakes_from_exit() {
    let child = generate_straight("cicd-test", &parse_pipe(&fixture("cicd-test-pipe.tsv")).unwrap(), &rows("cicd-test-rows.tsv"), &known()).unwrap();
    assert!(!child.contains("  failure:\n") && !child.contains("  exit:\n"), "{child}");
    let top = parse_pipe("queue\twerk\nparams\tCARD ROLE\n").unwrap();
    let out = generate_straight("x", &top, &rows("cicd-test-rows.tsv"), &known()).unwrap();
    assert!(out.contains("  exit:\n    command: '${CHORUS_HOME}/platform/scripts/run-finished "), "{out}");
    assert!(!out.contains("ops-nudge"), "{out}");
    let nightly = generate_straight("nightly", &parse_pipe(&fixture("nightly-pipe.tsv")).unwrap(), &rows("nightly-rows.tsv"), &known()).unwrap();
    assert!(nightly.contains("werk-test notify") && !nightly.contains("run-finished"), "{nightly}");
}

/// #4540 — the graph read: a Pipeline row's run fields become parse_pipe input;
/// a row that sets none is empty (cicd stays the shape it always was).
#[test]
fn the_pipeline_rows_run_fields_read_from_the_store() {
    let tsv = "?queue\t?schedule\t?params\t?traceParam\t?onAbort\t?onExit\n\"nightly\"\t\"0 3 * * *\"\t\"CARD ROLE\"\t\t\"werk-test report --scope=all --stopped\"\t\"werk-test notify\"\n";
    let pipe = parse_pipe(&chorus_make::pipe_tsv_from_sparql(tsv)).unwrap();
    assert_eq!(pipe, parse_pipe(&fixture("nightly-pipe.tsv")).unwrap());
    // NEGATIVE PROOF: no run fields set reads as nothing, never a default queue
    assert_eq!(chorus_make::pipe_tsv_from_sparql("?queue\t?schedule\t?params\t?traceParam\t?onAbort\t?onExit\n\t\t\t\t\t\n"), "");
    assert_eq!(chorus_make::labels_from_sparql("?label\n\"cicd\"\n\"cicd-test\"\n"), vec!["cicd", "cicd-test"]);
}

/// #5189 AC2 — a pipeline that names a WERK param points werk-test at that tree
/// (WERK_TEST_TREE, werk-test main.rs: empty means the card's own werk), so the
/// Wine Diary nightly runs werk-test on Wine Diary's own checkout, apart from the
/// Chorus nightly. NEGATIVE PROOF: a pipeline without WERK gets no such line.
#[test]
fn a_werk_param_points_werk_test_at_that_tree_5189() {
    let with_werk = fixture("cicd-test-pipe.tsv");
    let base = with_werk.replace("params\tCARD ROLE SCOPE TRACE WERK", "params\tCARD ROLE SCOPE TRACE");
    assert_ne!(base, with_werk, "the fixture names cicd-test's params, WERK among them");
    let out = generate_straight("cicd-test", &parse_pipe(&with_werk).unwrap(), &rows("cicd-test-rows.tsv"), &known()).unwrap();
    assert!(out.contains("  - WERK_TEST_TREE: ${WERK}\n"), "{out}");
    assert!(out.contains("  - WERK: \"\"\n"), "{out}");
    let without = generate_straight("cicd-test", &parse_pipe(&base).unwrap(), &rows("cicd-test-rows.tsv"), &known()).unwrap();
    assert!(!without.contains("WERK_TEST_TREE"), "{without}");
}

/// #5189 AC2 — the Wine Diary nightly: its own schedule and queue, the cicd-test child on Wine
/// Diary's own checkout, with a card and role of its own (a scheduled run has none to pass on).
/// NEGATIVE PROOF: the Chorus nightly still passes its parent's CARD and ROLE and names no tree.
#[test]
fn the_wine_diary_nightly_runs_on_its_own_checkout_apart_from_chorus_5189() {
    let known: Vec<String> = known().into_iter().chain(["wine-diary-nightly".to_string()]).collect();
    let wd = generate_straight("wine-diary-nightly", &parse_pipe(&fixture("wine-diary-nightly-pipe.tsv")).unwrap(), &rows("wine-diary-nightly-rows.tsv"), &known).unwrap();
    assert_eq!(wd, fixture("wine-diary-nightly-golden.yaml"));
    assert!(wd.contains("schedule: \"0 1 * * *\"\nqueue: wine-diary-nightly\n"), "{wd}");
    assert!(wd.contains("params: \"TRACE=${CHORUS_TRACE_ID} CARD=wine-diary ROLE=wine-diary-nightly SCOPE=diff WERK=${CHORUS_HOME}/../wine-diary\""), "{wd}");
    assert!(!wd.contains("CARD=${CARD}"), "its own card, never the parent's empty one: {wd}");
    let chorus = generate_straight("nightly", &parse_pipe(&fixture("nightly-pipe.tsv")).unwrap(), &rows("nightly-rows.tsv"), &known).unwrap();
    assert!(chorus.contains("CARD=${CARD} ROLE=${ROLE} TRACE=${CHORUS_TRACE_ID} SCOPE=all\""), "{chorus}");
    assert!(!chorus.contains("WERK=") && !chorus.contains("WERK_TEST_TREE"), "{chorus}");
}

/// #5191 — `graph wine-diary-nightly` calls cicd-test, which the graph holds no Pipeline row for (its
/// home is its file); a pipeline kept as a file counts as known, so the call is not refused.
/// NEGATIVE PROOF: with no such file, the same call is refused by name.
#[test]
fn a_pipeline_kept_as_a_file_counts_as_known() {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("pipes-5191-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let pipe = parse_pipe(&fixture("wine-diary-nightly-pipe.tsv")).unwrap();
    let rows = rows("wine-diary-nightly-rows.tsv");
    let refused = generate_straight("wine-diary-nightly", &pipe, &rows, &chorus_make::pipeline_files(&dir)).unwrap_err();
    assert!(refused.iter().any(|e| e.contains("calls pipeline 'cicd-test', which the graph does not hold")), "{refused:?}");
    std::fs::write(dir.join("cicd-test.yaml"), "steps: []\n").unwrap();
    std::fs::write(dir.join("notes.txt"), "not a pipeline").unwrap();
    assert_eq!(chorus_make::pipeline_files(&dir), vec!["cicd-test".to_string()]);
    assert_eq!(generate_straight("wine-diary-nightly", &pipe, &rows, &chorus_make::pipeline_files(&dir)).unwrap(),
        fixture("wine-diary-nightly-golden.yaml"));
    let _ = std::fs::remove_dir_all(&dir);
}
