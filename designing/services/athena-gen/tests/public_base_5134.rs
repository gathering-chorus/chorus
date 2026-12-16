// @domain: domains
// @test-type: integration — the templates read as text; the generated product's own embedded
// static_files tests (served_at_a_configured_base_with_og_stamped + its negative proof) run under
// every product's `cargo test`, so the behaviour is proven where it is generated.
// @card: #5134
//! #5134 — one build serves a product at any public base. The serve prefix and og: come from a
//! runtime setting (`<PRODUCT>_SERVER_PUBLIC_BASE`), default built from the model host+path, so a
//! product that sets nothing is byte-identical. NEGATIVE PROOFS: reverting each wiring in the
//! template text turns its check red here; the generated product's own test catches a hard-coded
//! `/<product>/` prefix left behind.
use std::path::PathBuf;

fn template(name: &str) -> String {
    std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("templates").join(name)).unwrap()
}

// --- static_files.rs: lookup takes the base + public_base, and stamps og: on index.html ---
const LOOKUP_SIG: &str = "pub fn lookup(dir: &str, base: &str, public_base: &str, path: &str) -> Option<Served>";
const BASE_PREFIX: &str = "let prefix = format!(\"{base}/\");";
const OG_ON_INDEX: &str = "if rel == \"index.html\" { template_og(b, public_base) } else { b }";
const OG_STAMP: &str = "replace_meta(&s, \"og:url\", public_base)";

fn static_files_wired(t: &str) -> bool {
    t.contains(LOOKUP_SIG) && t.contains(BASE_PREFIX) && t.contains(OG_ON_INDEX) && t.contains(OG_STAMP)
        // the baked prefix is gone: no `/<product>/` literal decides the serve path any more
        && !t.contains("let prefix = format!(\"/{PRODUCT}/\");")
}

#[test]
fn ac2_static_files_serves_from_the_base_and_stamps_og() {
    assert!(static_files_wired(&template("static_files.rs")),
        "static_files lookup does not take the base/public_base or does not stamp og:");
}

/// NEGATIVE PROOF: the old baked-prefix lookup (serves only `/<product>/`, no og:) fails the check.
#[test]
fn ac2_negative_proof_a_baked_prefix_is_caught() {
    let reverted = template("static_files.rs")
        .replace(BASE_PREFIX, "let prefix = format!(\"/{PRODUCT}/\");");
    assert!(!static_files_wired(&reverted), "a baked /<product>/ prefix passed the wiring check");
    let no_og = template("static_files.rs").replace(OG_ON_INDEX, "b");
    assert!(!static_files_wired(&no_og), "a lookup that never stamps og: passed the wiring check");
}

// --- settings.rs: public_base from env (default from model host+path), base_path derived ---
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

/// NEGATIVE PROOF: a settings template that drops the env read (base is fixed) fails the check, so a
/// build could not be pointed at another path.
#[test]
fn ac1_negative_proof_a_fixed_base_is_caught() {
    let fixed = template("settings.rs").replace(PUBLIC_BASE_READ, "ignore_env(");
    assert!(!settings_wired(&fixed), "a settings template that ignores the env passed the check");
    // and the default MUST come from the model, never a hard-coded host (which would be wrong per product)
    let hardcoded = template("settings.rs").replace(DEFAULT_FROM_MODEL, "\"https://chorusconsulting.ai/wine-diary/\"");
    assert!(!settings_wired(&hardcoded), "a hard-coded default host passed the check");
}

// --- main.rs: the page fallback passes the base + public_base into lookup ---
const MAIN_CALL: &str = "static_files::lookup(&s.static_dir, &s.base_path, &s.public_base, path)";

#[test]
fn ac2_main_passes_the_base_and_public_base_into_lookup() {
    assert!(template("main.rs").contains(MAIN_CALL), "main does not pass the base/public_base to lookup");
}

/// NEGATIVE PROOF: the old two-argument call (no base, no public_base) fails the check.
#[test]
fn ac2_negative_proof_the_old_call_is_caught() {
    let old = template("main.rs").replace(MAIN_CALL, "static_files::lookup(&s.static_dir, path)");
    assert!(!old.contains(MAIN_CALL), "the old two-argument call still matched");
}
