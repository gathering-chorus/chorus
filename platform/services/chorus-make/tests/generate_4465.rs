// @test-type: unit
// @domain: pipelines
//! #4465 — chorus-make turns a pipeline's rows into the werk v2 workflow, the
//! same rows always give the same bytes, and a hand edit is caught.
use chorus_make::{check, drift, generate, generate_go, generate_land, parse_rows};

fn fixture(name: &str) -> String {
    // run time, not env!(): the werk-test 4030 guard refuses a compile-time path
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    std::fs::read_to_string(format!("{dir}/tests/{name}")).expect("fixture")
}

fn cicd() -> Vec<chorus_make::Row> {
    parse_rows(&fixture("fixtures/cicd-rows.tsv")).expect("fixture rows parse")
}

#[test]
fn the_cicd_rows_generate_the_golden_workflow() {
    let out = generate("cicd", &cicd()).expect("generates");
    assert_eq!(out, fixture("fixtures/cicd-golden.yaml"));
    let land = generate_land("cicd", &cicd()).expect("generates the land");
    assert_eq!(land, fixture("fixtures/cicd-land-golden.yaml"));
    // #4758 — the go half: Jeff's go and the land enqueue, on their own queue
    let go = generate_go("cicd", &cicd()).expect("generates the go");
    assert_eq!(go, fixture("fixtures/cicd-go-golden.yaml"));
}

#[test]
fn the_same_rows_give_byte_identical_output_in_any_row_order() {
    let mut shuffled = cicd();
    shuffled.reverse();
    assert_eq!(generate("cicd", &cicd()).unwrap(), generate("cicd", &shuffled).unwrap());
}

#[test]
fn steps_run_in_order_and_the_go_waits_between_demo_and_land() {
    let out = generate("cicd", &cicd()).unwrap();
    let ids: Vec<&str> = out.lines().filter_map(|l| l.strip_prefix("  - name: ")).collect();
    assert_eq!(ids.first(), Some(&"skill-werk-commit"));
    // #4758 — the card half ends at the demo by enqueueing the go half
    assert_eq!(&ids[ids.len() - 2..], &["skill-werk-demo-pipeline", "cicd-go"]); // #4502 — the demo is its own pipeline (Jeff 10-12 21:18), one step here
    // #4494 — after the go the go half enqueues the land; the land steps are in the land half
    let go = generate_go("cicd", &cicd()).unwrap();
    let go_ids: Vec<&str> = go.lines().filter_map(|l| l.strip_prefix("  - name: ")).collect();
    assert_eq!(go_ids, vec!["skill-werk-go", "cicd-land"]);
    let land = generate_land("cicd", &cicd()).unwrap();
    let land_ids: Vec<&str> = land.lines().filter_map(|l| l.strip_prefix("  - name: ")).collect();
    assert_eq!(land_ids.first(), Some(&"skill-werk-merge"));
    assert_eq!(land_ids.last(), Some(&"skill-clearing-evaluate"));
    assert!(go.contains("  - name: skill-werk-go\n    description: \"Jeff's go\"\n    id: skill_werk_go\n    action: human.task\n"), "{go}");
    for half in [&out, &go, &land] {
        assert!(half.starts_with(chorus_make::HEADER));
        // #4474 run 1: dagu does not pass CHORUS_HOME through; every verb refused
        for v in ["CHORUS_HOME: ${CHORUS_HOME}", "CHORUS_WERK_BASE: ${CHORUS_WERK_BASE}"] {
            assert!(half.contains(&format!("  - {v}\n")), "workflow env is missing {v}");
        }
        // Jeff 21:06: DEPLOY_ROLE is identity; a run param must never assert it
        assert!(!half.contains("DEPLOY_ROLE: ") && !half.contains("CHORUS_ROLE: "), "the workflow claims an identity");
    }
}

// #4494 — cards run on the werk queue, several at once; lands on werk-land, one
// at a time. The land is ENQUEUED by name (main's copy), never a called sub-run:
// on a scratch dagu a sub-run ignored its queue and two lands overlapped.
#[test]
fn cards_and_lands_run_on_their_own_queues() {
    let card = generate("cicd", &cicd()).unwrap();
    let go = generate_go("cicd", &cicd()).unwrap();
    let land = generate_land("cicd", &cicd()).unwrap();
    assert!(card.contains("\nqueue: werk\n"), "{card}");
    assert!(land.contains("\nqueue: werk-land\n"), "{land}");
    // #4758 — the go never waits behind the card queue's test runs
    assert!(go.contains("\nqueue: werk-go\n"), "{go}");
    let to_go = card.split("  - name: ").find(|s| s.starts_with("cicd-go\n")).expect("the card enqueues its go");
    // the go run is named for the card run, so a /go link finds it by name
    assert!(to_go.contains("dagu.yaml enqueue --run-id go-${DAG_RUN_ID} cicd-go -- CARD=${CARD} ROLE=${ROLE} CICD_RUN=${DAG_RUN_ID}"), "{to_go}");
    assert!(!to_go.contains("dag.run") && !to_go.contains("dag.enqueue"), "{to_go}");
    // NEGATIVE PROOF: the card half holds no human task, so nothing resumes on werk
    assert!(!card.contains("human.task"), "{card}");
    let enq = go.split("  - name: ").find(|s| s.starts_with("cicd-land\n")).expect("the go enqueues its land");
    // #4691 — by the CLI (a top-level run on its own queue): dagu refuses a
    // human task in a dag.enqueue sub-DAG, and the land has Borg Queen's step
    assert!(enq.contains("dagu.yaml enqueue cicd-land -- CARD=${CARD}"), "{enq}");
    // NEGATIVE PROOF: the land is never a call (dag.run would ignore its queue)
    // and never a file path, which dagu refuses. #4540: the card's test step
    // IS a dag.run (the cicd-test child); the land step still is not.
    assert!(!enq.contains("dag.run") && !enq.contains("dag.enqueue") && !enq.contains("pipelines/"), "{enq}");
}

#[test]
fn every_land_step_runs_after_the_go_and_none_before_it() {
    let rows = cicd();
    let card = generate("cicd", &rows).unwrap();
    let go = generate_go("cicd", &rows).unwrap();
    let land = generate_land("cicd", &rows).unwrap();
    let names = |y: &str| y.lines().filter_map(|l| l.strip_prefix("  - name: ")).map(String::from).collect::<Vec<_>>();
    let (card_names, go_names, land_names) = (names(&card), names(&go), names(&land));
    for n in go_names.iter().chain(&land_names) {
        assert!(!card_names.contains(n), "{n} runs in two halves");
    }
    // every skill row is a step in exactly one half; the two enqueue steps are the extras
    assert_eq!(card_names.len() + go_names.len() + land_names.len(), rows.len() + 2);
    // NEGATIVE PROOF: rows with no go have no go or land and are refused, never half-written
    let no_go: Vec<_> = rows.iter().filter(|r| r.executor != "human").cloned().collect();
    assert!(generate("cicd", &no_go).is_err() && generate_go("cicd", &no_go).is_err() && generate_land("cicd", &no_go).is_err());
}

#[test]
fn negative_proof_a_hand_edited_step_goes_red_in_the_drift_check() {
    let expected = generate("cicd", &cicd()).unwrap();
    assert!(drift(&expected, &expected).is_ok(), "an untouched file matches");
    let edited = expected.replace("chorus-runner call werk-build card=${CARD}", "chorus-runner call werk-build card=${CARD} type=unit");
    assert_ne!(edited, expected, "the edit must change the file, or this proves nothing");
    let err = drift(&expected, &edited).expect_err("a hand edit must be caught");
    assert!(err.contains("type=unit"), "the failure names what changed: {err}");
    let truncated: String = expected.lines().take(10).map(|l| format!("{l}\n")).collect();
    assert!(drift(&expected, &truncated).is_err(), "a cut-short file is drift too");
}

#[test]
fn negative_proof_a_deterministic_skill_with_no_binary_is_refused() {
    // The door does not run sh:sparql (athena-model lib.rs:4453), so this rule
    // lives here; without this test it would be a rule nothing enforces.
    let mut rows = cicd();
    rows[3].implemented_by.clear();
    let errs = generate("cicd", &rows).expect_err("refused, not written");
    assert!(errs.iter().any(|e| e.contains("skill-werk-test") && e.contains("needs implementedBy")), "{errs:?}");
    assert!(check(&cicd()).is_empty(), "the real rows pass, so the refusal is about the edit");
}

// #4502 — two skills at one order in a step now run in parallel (the demo's
// gates and reviews); only a human step must hold its order alone.
#[test]
fn negative_proof_a_skill_sharing_the_go_s_order_and_no_rows_are_refused() {
    let mut rows = cicd();
    let go = rows.iter().position(|r| r.executor == "human").expect("cicd has a go");
    let demo = rows.iter().position(|r| r.skill == "skill-werk-demo-pipeline").expect("cicd calls the demo pipeline");
    rows[demo].skill_order = rows[go].skill_order; // the demo call now collides with Jeff's go
    assert!(check(&rows).iter().any(|e| e.contains("skill-werk-demo-pipeline") && e.contains("with a human step")), "{:?}", check(&rows));
    assert!(generate("cicd", &[]).is_err(), "no rows is refused, never an empty workflow");
}

// Jeff via Silas 2026-10-09 20:34: the names in the workflow are the model's.
#[test]
fn every_step_is_named_by_its_skill_row_and_nothing_is_minted() {
    let rows = cicd();
    let skills: Vec<&str> = rows.iter().map(|r| r.skill.as_str()).collect();
    for half in [generate("cicd", &rows).unwrap(), generate_go("cicd", &rows).unwrap(), generate_land("cicd", &rows).unwrap()] {
        for n in half.lines().filter_map(|l| l.strip_prefix("  - name: ")) {
            // the steps not a skill row are the two enqueues, named for the DAG they enqueue
            assert!(skills.contains(&n) || n == "cicd-land" || n == "cicd-go", "{n} is not a Skill row name");
        }
    }
    // the one id dagu demands (a human.task) is the row name with '_' for '-'
    let out = generate("cicd", &rows).unwrap();
    let go = generate_go("cicd", &rows).unwrap();
    let ids: Vec<&str> = go.lines().filter_map(|l| l.strip_prefix("    id: ")).collect();
    assert_eq!(ids, vec!["skill_werk_go"]);
    assert!(out.contains("    description: \"werk-deploy-demo\"\n"), "description is the row's label");
}

// #4474 run 6: werk-demo presented, exited 2 (held for the go) and dagu
// failed the run before the go step it was waiting for. #4502: the demo is its
// own pipeline and its announce exits 0 when it has asked (werk-demo steps), so
// no step holds an exit 2 any more: the step before the go is the demo call.
// Negative proof: a deterministic step put right before the go still holds.
#[test]
fn only_the_step_before_the_go_treats_presented_as_success() {
    let out = generate("cicd", &cicd()).unwrap();
    let held = "    continue_on:\n      exit_code: [2]\n      mark_success: true\n";
    assert_eq!(out.matches(held).count(), 0, "the demo call holds nothing: {out}");
    let mut rows = cicd();
    let demo = rows.iter().position(|r| r.skill == "skill-werk-demo-pipeline").unwrap();
    rows[demo].executor = "deterministic".into();
    rows[demo].implemented_by = "werk-demo".into();
    let out = generate("cicd", &rows).unwrap();
    assert_eq!(out.matches(held).count(), 1, "a command right before the go still holds for it");
}

#[test]
fn the_go_names_the_accepter_and_only_the_land_steps_read_it() {
    // #4474 run 9: werk-merge refused "no-approval" because no step set $ACCEPTER
    let out = generate_go("cicd", &cicd()).unwrap();
    let go = out.split("  - name: ").find(|s| s.starts_with("skill-werk-go\n")).unwrap();
    assert!(go.contains("        required: [accepter, decision]\n"), "the go asks who and go-or-no: {go}");
    assert!(go.contains("enum: [jeff, wren, kade, silas]"), "{go}");
    // #4494 — the go's accepter rides into the land as its ACCEPTER param (a
    // dagu param is env in every step: measured, a land step read envacc=jeff)
    let enq = out.split("  - name: ").find(|s| s.starts_with("cicd-land\n")).unwrap();
    assert!(enq.contains("ACCEPTER=${skill_werk_go.outputs.accepter}"), "{enq}");
    let land = generate_land("cicd", &cicd()).unwrap();
    assert!(land.contains("params:\n  - CARD: \"\"\n  - ROLE: \"\"\n  - ACCEPTER: \"\"\n"), "{land}");
    // negative proof: no step before the go (the card half) may claim an accepter
    let card = generate("cicd", &cicd()).unwrap();
    assert!(!card.contains("ACCEPTER"), "a step before the go reads an accepter nobody gave");
}

#[test]
fn a_no_at_the_go_skips_the_land_and_ends_the_run() {
    // #4494 — a run waiting at the go could not be stopped, dequeued or
    // deleted (dagu 2.18, measured 2026-10-10 22:2x). "no" is the way out:
    // the enqueue only runs when the decision is go (measured in a scratch
    // dagu 23:40: decision=no → land skipped, run ended; go → landed).
    let out = generate_go("cicd", &cicd()).unwrap();
    let go = out.split("  - name: ").find(|s| s.starts_with("skill-werk-go\n")).unwrap();
    assert!(go.contains("          decision:\n            type: string\n            enum: [go, no]\n"), "{go}");
    let enq = out.split("  - name: ").find(|s| s.starts_with("cicd-land\n")).unwrap();
    assert!(enq.contains("    preconditions:\n      - condition: \"${skill_werk_go.outputs.decision}\"\n        expected: \"go\"\n"), "{enq}");
    // NEGATIVE PROOF: the enqueue is the only step after the go, so nothing
    // else can carry a no into a land
    let after: Vec<&str> = out.split("  - name: ").skip_while(|s| !s.starts_with("skill-werk-go\n")).skip(1).collect();
    assert_eq!(after.len(), 1, "steps after the go: {after:?}");
}

#[test]
fn a_successful_land_hands_its_commit_to_athena_and_only_the_land_does() {
    // #4494 — the land event triggers athena (#4177); v2's land never passed
    // through the old MCP server's werk-merge, so #4496's model never reached the store.
    let land = generate_land("cicd", &cicd()).unwrap();
    assert!(land.contains("  success:\n    command: '${CHORUS_HOME}/platform/scripts/pair proven ${CARD}; ${CHORUS_HOME}/platform/scripts/athena-land ${CARD} ${ROLE}'\n"), "{land}");
    // NEGATIVE PROOF: the card half never deploys a model (nothing has landed)
    let card = generate("cicd", &cicd()).unwrap();
    assert!(!card.contains("athena-land"), "{card}");
}

#[test]
fn the_deploy_steps_say_demo_and_prod() {
    // #4465 reopen — Jeff 2026-10-11 08:40: "canonical = prod?" … "that seems
    // clearer to me". The step names are the Skill rows' names.
    let card = generate("cicd", &cicd()).unwrap();
    let land = generate_land("cicd", &cicd()).unwrap();
    assert!(card.contains("  - name: skill-werk-deploy-demo\n"), "{card}");
    assert!(land.contains("  - name: skill-werk-deploy-prod\n"), "{land}");
    // NEGATIVE PROOF: no step is named for werk-internal words any more
    for out in [&card, &land] {
        assert!(!out.contains("deploy-canonical") && !out.contains("deploy-werk"), "{out}");
    }
}

#[test]
fn the_cards_own_verbs_come_first_on_the_path() {
    // #4474 run 12: the scheduler's PATH found the installed werk-demo, not the card's
    let out = generate("cicd", &cicd()).unwrap();
    let base = out.find("  - CHORUS_WERK_BASE: ").expect("base");
    let path = out.find("  - PATH: ${CHORUS_WERK_BASE}/${ROLE}-bin:${PATH}\n").expect("the role slot leads PATH");
    assert!(base < path, "PATH reads CHORUS_WERK_BASE, so it must come after it");
}

#[test]
fn a_finished_run_wakes_the_builder_once() {
    // #4474 run 15 failed at 09:25; nobody knew until 10:06. #4888: #4887's land
    // passed at 14:35 and woke nobody — the wake is the run's finish, pass or fail.
    let out = generate("cicd", &cicd()).unwrap();
    let h = out.find("handler_on:\n  failure:\n    command: '${CHORUS_HOME}/platform/scripts/pair routed ${CARD} ${DAG_NAME} ${DAG_RUN_ID} || true'\n  exit:\n    command: '${CHORUS_HOME}/platform/scripts/run-finished ${CARD} ${ROLE} ${DAG_NAME} ${DAG_RUN_ID}'\n").expect("a routing failure handler, then the one exit wake");
    assert!(h < out.find("steps:\n").unwrap(), "handler_on is DAG-level, before the steps");
    // negative proof: one wake, from exit only — never a second from failure or success
    assert_eq!(out.matches("run-finished").count(), 1, "{out}");
    assert!(!out.contains("ops-nudge") && !out.contains("  success:"), "{out}");
}

#[test]
fn negative_proof_one_skill_called_twice_is_refused() {
    let mut rows = cicd();
    // #4889 (werk-review retired): env-up now calls the demo step's deploy skill again
    assert_eq!((rows[4].step.as_str(), rows[5].step.as_str()), ("demo", "demo"), "two skills of one step");
    rows[5].skill = rows[4].skill.clone();
    let twice = format!("{}: called twice", rows[4].skill);
    assert!(check(&rows).iter().any(|e| e.contains(&twice)), "{:?}", check(&rows));
}

#[test]
fn a_bad_row_is_refused_by_line_never_skipped() {
    let errs = parse_rows("step\tstepOrder\tskillOrder\tskill\tlabel\texecutor\timplementedBy\tmode\tonFail\ncommit\tone\t1\ts\tl\tdeterministic\tb\t\t\n")
        .expect_err("a non-number order is refused");
    assert_eq!(errs, vec!["line 2: stepOrder and skillOrder must be numbers".to_string()]);
}

// Fixtures by their repo path, so the pipeline's test step sees which files these tests read.
const REPO_FIXTURES: [&str; 6] = [
    "platform/services/chorus-make/tests/fixtures/cicd-golden.yaml",
    "platform/services/chorus-make/tests/fixtures/cicd-go-golden.yaml",
    "platform/services/chorus-make/tests/fixtures/cicd-land-golden.yaml",
    "platform/services/chorus-make/tests/fixtures/cicd-rows.tsv",
    "platform/services/chorus-make/tests/fixtures/cicd-graph.trig",
    "platform/services/chorus-make/tests/fixtures/tool-names-20261009.txt",
];

#[test]
fn every_fixture_named_here_exists() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    for f in REPO_FIXTURES {
        let local = f.strip_prefix("platform/services/chorus-make/").unwrap();
        assert!(std::path::Path::new(&dir).join(local).is_file(), "missing fixture {f}");
    }
}

/// #4502 (Jeff 13:56 "its a 4502 miss") — the demo step starts the card's own
/// werk file, because an enqueued parent finds a `dag.run` child by name on
/// main only (Silas 10-16). NEGATIVE PROOF: without `from=werk` the same row is
/// the by-name sub-run again, and the marker never reaches the child's params.
#[test]
fn the_demo_step_starts_the_cards_own_demo_file() {
    let out = generate("cicd", &cicd()).unwrap();
    let step = out.split("  - name: ").find(|s| s.starts_with("skill-werk-demo-pipeline\n")).unwrap();
    // #4522 AC12 — a target repo card (its werk-test.suites) goes through canonical's
    // pipeline-child (platform/tests/4522-pipeline-child.bats); a chorus card keeps the
    // card's own demo file, started directly, and runs no script from its werk (Wren 12:02)
    assert!(step.contains("if [ -f ${CHORUS_WERK_BASE}/${ROLE}-${CARD}/werk-test.suites ]; then exec ${CHORUS_HOME}/platform/scripts/pipeline-child start demo ${CARD} ${ROLE} TRACE=${CHORUS_TRACE_ID};"), "{step}");
    assert!(step.contains("else exec env -u ROLE dagu --config ${CHORUS_HOME}/platform/config/dagu.yaml start ${CHORUS_WERK_BASE}/${ROLE}-${CARD}/platform/pipelines/demo.yaml -- CARD=${CARD} ROLE=${ROLE} TRACE=${CHORUS_TRACE_ID}; fi"), "{step}");
    assert!(!step.contains("${CHORUS_WERK_BASE}/${ROLE}-${CARD}/platform/scripts/"), "no script from the werk: {step}");
    assert!(!step.contains("dag.run") && !step.contains("from=werk"), "{step}");
    let mut rows = cicd();
    let demo = rows.iter().position(|r| r.skill == "skill-werk-demo-pipeline").unwrap();
    rows[demo].with_args = String::new();
    let plain = generate("cicd", &rows).unwrap();
    let step = plain.split("  - name: ").find(|s| s.starts_with("skill-werk-demo-pipeline\n")).unwrap();
    assert!(step.contains("    action: dag.run\n    with:\n      dag: demo\n") && !step.contains(" start "), "{step}");
}

/// #4821 — the land crawls from its exit handler, so a land that merged and then
/// stopped unproven at borg-verify-in-prod (dagu: failure, then exit) still
/// crawls. NEGATIVE PROOF: no other handler carries the crawl, and the card and
/// go halves never crawl (nothing has landed there).
#[test]
fn every_land_crawls_from_its_exit_handler_pass_or_fail() {
    let land = generate_land("cicd", &cicd()).unwrap();
    let handlers = land.split("steps:\n").next().unwrap();
    let exit = handlers.split("  exit:\n").nth(1).expect("the land has an exit handler");
    let exit = exit.lines().next().unwrap();
    assert!(exit.ends_with("; ${CHORUS_HOME}/platform/scripts/crawl-detached.sh'"), "{exit}");
    assert_eq!(handlers.matches("crawl-detached.sh").count(), 1, "{handlers}");
    assert!(!generate("cicd", &cicd()).unwrap().contains("crawl-detached"));
    assert!(!generate_go("cicd", &cicd()).unwrap().contains("crawl-detached"));
}
