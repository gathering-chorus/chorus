// @test-type: unit
// @domain: services
//! #5081 AC3 — the MCP athena-validate tool hands `--product <name>` to the verb
//! unchanged. The tool is generated from the skill row (inputShape AthenaVerbInput,
//! arguments "{args}"), so there is no second list of flags here: the binary's own
//! known_args is the one list, and these cases prove the tool path adds nothing and
//! drops nothing on the way.
use chorus_runner::client::args_from_pairs;
use chorus_runner::skills::{argv, check_args, coerce_args};
use serde_json::{Map, Value};

fn athena_schema() -> Map<String, Value> {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let all: Value = serde_json::from_str(&std::fs::read_to_string(format!("{dir}/src/tool_inputs.json")).unwrap()).unwrap();
    all["AthenaVerbInput"].as_object().cloned().expect("AthenaVerbInput in tool_inputs.json")
}

fn tool_argv(pairs: &[&str]) -> Result<Vec<String>, String> {
    let schema = athena_schema();
    let pairs: Vec<String> = pairs.iter().map(|p| p.to_string()).collect();
    let args = args_from_pairs(&pairs)?.as_object().cloned().unwrap_or_default();
    let args = coerce_args(&args, &schema);
    check_args(&args, &schema)?;
    Ok(argv("{args}", &args, "wren"))
}

#[test]
fn product_and_its_name_reach_the_verb_in_order() {
    assert_eq!(tool_argv(&["args=--product", "args=wine-diary"]).unwrap(), vec!["--product", "wine-diary"]);
}

#[test]
fn negative_proof_an_unknown_flag_reaches_the_verb_unchanged_so_the_verb_refuses_it_by_name() {
    // the tool must not swallow or rewrite it: the refusal belongs to the binary's one list
    assert_eq!(tool_argv(&["args=--bogus"]).unwrap(), vec!["--bogus"]);
}
