// #5129 AC3 — the ONE findings digest (Silas, 2026-12-18). werk-demo computes it when a review is
// red and shows it on the go page; chorus-go re-derives it at land from the STORED verdict and
// exact-matches it against the digest Jeff's passkey signed. Both sides `include!` this file
// (ADR-032, no cross-crate dep), so render and land cannot drift apart.
//
// Input: every RED gate as (gate, findings), where findings is the stored, pipeline-written string
// byte for byte as rendered on the go page (record_gate_at already sanitized it). No synthetic ids,
// no re-parsing: hash exactly what Jeff saw. Gates are sorted by name so input order never matters.
pub fn findings_digest(red: &[(&str, &str)]) -> String {
    use sha2::{Digest, Sha256};
    let mut gates: Vec<&(&str, &str)> = red.iter().collect();
    gates.sort_by(|a, b| a.0.cmp(b.0).then(a.1.cmp(b.1)));
    let mut h = Sha256::new();
    // Each field is length-prefixed, so no body can splice itself into the gate boundary
    // ("a\nquality\nb" must not hash like two gates).
    for (gate, findings) in gates {
        h.update(format!("{}:{}\n{}:{}\n", gate.len(), gate, findings.len(), findings).as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}
