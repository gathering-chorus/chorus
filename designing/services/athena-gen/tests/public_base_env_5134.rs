// @domain: domains
// @test-type: integration — the settings template read as text; the behaviour (default byte-identical,
// env override) is proven in every generated product's own build, which reads the same setting.
// @card: #5134
//! #5134 AC1 — the generated server reads its public base URL from a runtime setting
//! (`<PRODUCT>_SERVER_PUBLIC_BASE`), whose default is built from the model's own host+path, so a
//! product that sets nothing is byte-identical. NEGATIVE PROOF: a settings template that ignores the
//! env, or hard-codes the default host, fails the check here — a build could not be pointed elsewhere.
use std::path::PathBuf;

fn template(name: &str) -> String {
    std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("templates").join(name)).unwrap()
}

const PUBLIC_BASE_READ: &str = "optional(\"server.public_base\", &file,";
const DEFAULT_FROM_MODEL: &str = "format!(\"https://{}{}/\", optional(\"public.host\", &file, \"\"), optional(\"public.path\", &file, \"\"))";
const BASE_PATH_DERIVED: &str = "base_path: base_path_of(&public_base),";

fn settings_wired(t: &str) -> bool {
    t.contains(PUBLIC_BASE_READ) && t.contains(DEFAULT_FROM_MODEL) && t.contains(BASE_PATH_DERIVED)
}

#[test]
fn ac1_settings_reads_public_base_from_env_default_from_model() {
    assert!(settings_wired(&template("settings.rs")),
        "settings does not read server.public_base with a model-derived default, or does not derive base_path");
}

/// NEGATIVE PROOF: a settings template that drops the env read (base fixed), or hard-codes the
/// default host (wrong per product), fails the check — so neither could ship.
#[test]
fn ac1_negative_proof_a_fixed_or_hardcoded_base_is_caught() {
    let fixed = template("settings.rs").replace(PUBLIC_BASE_READ, "ignore_env(");
    assert!(!settings_wired(&fixed), "a settings template that ignores the env passed the check");
    let hardcoded = template("settings.rs").replace(DEFAULT_FROM_MODEL, "\"https://chorusconsulting.ai/wine-diary/\"");
    assert!(!settings_wired(&hardcoded), "a hard-coded default host passed the check");
    // a settings that hard-codes base_path (drops the base_path_of derivation) also fails
    let fixed_path = template("settings.rs").replace(BASE_PATH_DERIVED, "base_path: format!(\"/{PRODUCT}\"),");
    assert!(!settings_wired(&fixed_path), "a hard-coded base_path (no base_path_of) passed the check");
}
