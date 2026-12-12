// @test-type: unit — signal:api is fixture-data
// @domain: services
//! #5117 reopen AC1 — the runner knows the product-domains task. Measured 2026-12-12 07:42 after
//! the #5117 land: `chorus-runner call: no such tool: crawl-product-domains-silas`, because the
//! task's input shape (CrawlProductDomainsInput) was in the model but not in the runner's
//! generated table, so its Domain, Page and Endpoint rows were never written. #4085 AC11 put the
//! shape in the table; AC2 renamed the task to a product's name (chorus-…), so the
//! arch-verb-naming policy reads it.
//! The row under test is the one land-5117-rows writes, read from that script, never copied.
//! NEGATIVE PROOF: the same row against a table without the shape is not a tool, and is named.
use chorus_runner::skills::{argv, skill_tools, RunsAs, TOOL_INPUTS};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo() -> PathBuf {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    Path::new(&dir).join("../../..").canonicalize().unwrap()
}

/// The Skill row land-5117-rows writes, as the door serves its fields.
fn land_row() -> Value {
    let script = repo().join("platform/scripts/land-5117-rows");
    let out = Command::new("python3")
        .arg("-c")
        .arg(
            "import importlib.machinery,importlib.util,json,sys\n\
             l=importlib.machinery.SourceFileLoader('l',sys.argv[1]);s=importlib.util.spec_from_loader('l',l)\n\
             m=importlib.util.module_from_spec(s);l.exec_module(m);print(json.dumps(m.SKILLS[0]))",
        )
        .arg(&script)
        .output()
        .expect("python3 runs");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice(&out.stdout).unwrap()
}

fn inputs() -> Map<String, Value> {
    serde_json::from_str(TOOL_INPUTS).unwrap()
}

#[test]
fn the_product_domains_task_is_a_runner_tool_with_its_product_name() {
    let row = land_row();
    let (tools, unmeasured) = skill_tools(&[row], &inputs());
    assert!(unmeasured.is_empty(), "{:?}", unmeasured.iter().map(|u| &u.reason).collect::<Vec<_>>());
    assert_eq!(tools.len(), 1);
    let t = &tools[0];
    assert_eq!(t.name, "chorus-crawl-product-domains-silas");
    // AC2: named after a Product row (chorus), as arch-verb-naming-and-atomic-core reads it
    assert!(t.name.starts_with("chorus-"), "{}", t.name);
    assert_eq!(t.runs_as, RunsAs::OwnerAnyCaller);
    assert_eq!(t.binary, "crawl-products");
    let mut args = Map::new();
    args.insert("product".into(), Value::String("wine-diary".into()));
    assert_eq!(argv(&t.template, &args, "kade"), vec!["--domains", "wine-diary", "--owner", "silas"]);
}

#[test]
fn negative_proof_without_its_input_shape_the_task_is_no_tool_and_is_named() {
    let row = land_row();
    let mut table = inputs();
    assert!(table.remove("CrawlProductDomainsInput").is_some(), "the shape moved: this proof proves nothing");
    let (tools, unmeasured) = skill_tools(&[row], &table);
    assert!(tools.is_empty());
    assert_eq!(unmeasured.len(), 1);
    assert_eq!(unmeasured[0].skill, "chorus-crawl-product-domains-silas");
    assert!(unmeasured[0].reason.contains("CrawlProductDomainsInput"), "{}", unmeasured[0].reason);
}
