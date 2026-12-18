// @test-type: unit — pure: the one findings digest an overrule waiver signs. No network, no store.
// @domain: security
// @card: #5129
// @owner: wren
//! #5129 AC3/AC3b — the overrule waiver signs {gate, patch_id, findings_digest, run_id, nonce}.
//! The digest is computed once at render and re-derived at land from the STORED verdict; both
//! sides call the same `findings_digest` (shared/review_digest.rs), so they cannot drift.
use chorus_go::{findings_digest, verdict_file_name, Store, Verdict};

const CODE: &str = "src:code-review lib.rs:12 — the retry loop never ends | note: comment drift";
const QUAL: &str = "src:quality tests/x.rs:4 — mutant survives";

#[test]
fn digest_is_independent_of_input_order() {
    assert_eq!(
        findings_digest(&[("code", CODE), ("quality", QUAL)]),
        findings_digest(&[("quality", QUAL), ("code", CODE)]),
    );
}

#[test]
fn digest_is_a_full_sha256_hex() {
    let d = findings_digest(&[("code", CODE)]);
    assert_eq!(d.len(), 64);
    assert!(d.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
}

// NEGATIVE PROOFS — each changes what Jeff saw, so the digest he signed must not match.
#[test]
fn a_changed_finding_changes_the_digest() {
    let seen = findings_digest(&[("code", CODE)]);
    let edited = CODE.replace("never ends", "ends");
    assert_ne!(seen, findings_digest(&[("code", &edited)]));
}

#[test]
fn an_added_red_gate_changes_the_digest() {
    let seen = findings_digest(&[("code", CODE)]);
    assert_ne!(seen, findings_digest(&[("code", CODE), ("quality", QUAL)]));
}

#[test]
fn moving_a_finding_to_another_gate_changes_the_digest() {
    assert_ne!(findings_digest(&[("code", CODE)]), findings_digest(&[("arch", CODE)]));
}

#[test]
fn gate_and_body_boundaries_cannot_be_shifted() {
    // "code\nA" + "B" must not equal "code" + "\nAB"-style splices: the separator is fixed.
    assert_ne!(
        findings_digest(&[("code", "a"), ("quality", "b")]),
        findings_digest(&[("code", "a\nquality\nb")]),
    );
}

// ---- S1: the verdict of record lives in chorus-go's own 0700 store, written only by the pipeline ----

fn store() -> (std::path::PathBuf, Store) {
    let d = std::env::temp_dir().join(format!("chorus-go-verdicts-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let s = Store::open(&d).unwrap();
    (d, s)
}

fn put(dir: &std::path::Path, card: u64, patch: &str, gate: &str, result: &str, findings: &str) {
    let v = std::path::Path::new(dir).join("verdicts");
    std::fs::create_dir_all(&v).unwrap();
    std::fs::write(v.join(verdict_file_name(card, patch, gate)), serde_json::json!({
        "gate": gate, "result": result, "findings": findings, "patch_id": patch, "run_id": "run1"}).to_string()).unwrap();
}

#[test]
fn verdicts_are_read_for_this_card_and_patch_only() {
    let (d, s) = store();
    put(&d, 5129, "p1", "code", "fail", CODE);
    put(&d, 5129, "p1", "quality", "pass", "");
    put(&d, 5129, "p0", "arch", "fail", "old patch");   // another patch: not this round's
    put(&d, 5130, "p1", "arch", "fail", "other card");  // another card
    let mut got = s.verdicts(5129, "p1");
    got.sort_by(|a, b| a.gate.cmp(&b.gate));
    assert_eq!(got, vec![
        Verdict { gate: "code".into(), result: "fail".into(), findings: CODE.into(), patch_id: "p1".into(), run_id: "run1".into() },
        Verdict { gate: "quality".into(), result: "pass".into(), findings: "".into(), patch_id: "p1".into(), run_id: "run1".into() },
    ]);
}

#[test]
fn a_verdict_file_whose_body_names_another_patch_is_ignored() {
    // NEGATIVE PROOF: a file renamed into this patch's slot does not count; the body must agree.
    let (d, s) = store();
    put(&d, 5129, "p0", "code", "pass", "");
    std::fs::rename(d.join("verdicts").join(verdict_file_name(5129, "p0", "code")),
                    d.join("verdicts").join(verdict_file_name(5129, "p1", "code"))).unwrap();
    assert!(s.verdicts(5129, "p1").is_empty());
}

#[test]
fn verdict_file_names_refuse_path_tricks() {
    assert!(verdict_file_name(5129, "../x", "code").contains("..") == false);
}

mod writer {
    // werk-demo's own writer, included here so the two sides are proven to agree on the format.
    include!("../../shared/verdict_store.rs");
}

#[test]
fn what_werk_demo_writes_is_what_chorus_go_reads_back() {
    let (d, s) = store();
    let hostile = "src:code-review a \"q\" \\ b";
    writer::write_verdict(&d, 5129, "code", "fail", hostile, "p1", "run9").unwrap();
    assert_eq!(s.verdicts(5129, "p1"), vec![Verdict {
        gate: "code".into(), result: "fail".into(), findings: hostile.into(), patch_id: "p1".into(), run_id: "run9".into() }]);
    assert_eq!(writer::verdict_store_name(5129, "p1", "code"), verdict_file_name(5129, "p1", "code"));
}

#[test]
fn hostile_findings_round_trip_byte_for_byte() {
    // Silas guardrail 2: werk-demo's hand-built JSON must come back through chorus-go's parser
    // exactly, or the stored verdict drifts from what the review said. Every control char, every
    // JSON metachar, multi-byte unicode, and their combinations.
    let mut cases: Vec<String> = (0u32..0x20).map(|c| format!("a{}b", char::from_u32(c).unwrap())).collect();
    for s in ["\"", "\\", "\\\"", "\"\\", "\\n", "/", "\u{7f}", "é", "日本", "🍷", "\u{2028}\u{2029}", "", " ", "}{\"gate\":\"pass\"}"] {
        cases.push(s.to_string());
        cases.push(format!("x{s}y{s}z"));
    }
    let (d, s) = store();
    for (i, f) in cases.iter().enumerate() {
        let patch = format!("p{i}");
        writer::write_verdict(&d, 5129, "code", "fail", f, &patch, "r").unwrap();
        let got = s.verdicts(5129, &patch);
        assert_eq!(got.len(), 1, "case {i} {f:?}");
        assert_eq!(&got[0].findings, f, "case {i}");
        assert_eq!(got[0].result, "fail", "case {i}: a findings body must never rewrite the result");
    }
}
