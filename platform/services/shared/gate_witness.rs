// #5129 AC3 — the demo.gate.result witness parse: the SINGLE source for both werk-demo (the
// producer's in-run carry — last_reviewed / prior round) and chorus-go (the land's waiver check).
// Shared via `include!` so the two crates cannot diverge, with no cross-crate dependency (ADR-032,
// exactly like review_gates.rs). Add or change the witness format HERE, once — never a second parser.
//
// A demo.gate.result witness line (one-line JSONL, values sanitized single-line by record_gate_at):
//   {"event":"demo.gate.result","card_id":N,...,"gate":"code","result":"pass|fail|error",
//    "round":"..","patch_id":"..","commit":"<40hex>","findings":".."}

/// One JSON STRING field's value from a witness line. A match counts only as a KEY when the next
/// non-whitespace char after the name is ':' — so `"type":"result"` does not false-match
/// field="result" (the #4502 extract_json_str rule). Numeric fields (card_id) are not read here.
/// Pure.
pub fn witness_field(line: &str, field: &str) -> Option<String> {
    let needle = format!("\"{field}\"");
    let mut from = 0;
    loop {
        let hit = line[from..].find(&needle)? + from;
        let after = hit + needle.len();
        from = after; // advance so a non-key match cannot loop forever
        let tail = line[after..].trim_start();
        let Some(rest) = tail.strip_prefix(':') else { continue };
        let rest = rest.trim_start();
        // a string value: "..."; a non-string value (number) is not this accessor's job
        let Some(rest) = rest.strip_prefix('"') else { continue };
        let end = rest.find('"')?;
        return Some(rest[..end].to_string());
    }
}

/// The latest recorded (result, commit, findings) for `gate` on `card` — the LAST demo.gate.result
/// line wins (a re-run gate overwrites). None when the gate has no recorded verdict that names a
/// commit. Pure over the witness text. Both last_reviewed (werk-demo in-run) and the land read this.
pub fn gate_verdict_at(witness: &str, card: u64, gate: &str) -> Option<(String, String, String)> {
    let card_key = format!("\"card_id\":{card},");
    let gate_key = format!("\"gate\":\"{gate}\"");
    witness.lines().rev()
        .filter(|l| l.contains("\"event\":\"demo.gate.result\"") && l.contains(&card_key) && l.contains(&gate_key))
        .find_map(|l| {
            let commit = witness_field(l, "commit")?;
            (!commit.is_empty()).then(|| (
                witness_field(l, "result").unwrap_or_default(),
                commit,
                witness_field(l, "findings").unwrap_or_default(),
            ))
        })
}

/// #5129 AC3 — is `gate`'s review SATISFIED for a land at `head`? The gate's latest verdict whose
/// `commit == head` must be "pass", OR "fail" with the gate named in this round's signed-go
/// `waived`. The commit==HEAD bind is the #4642/11-01 triple-bind: verdict.commit == go.signedRound
/// == land HEAD, so a verdict from any OTHER commit does not count and a re-slice voids a stale
/// waiver for free. No verdict at head, or an "error"/empty verdict, is NOT satisfied (it blocks —
/// you cannot waive a review that never produced a verdict at the landed tree). Pure.
pub fn gate_satisfied_at(witness: &str, card: u64, gate: &str, head: &str, waived: &[String]) -> bool {
    match gate_verdict_at(witness, card, gate) {
        Some((result, commit, _)) if commit == head => {
            result == "pass" || (result == "fail" && waived.iter().any(|w| w == gate))
        }
        _ => false,
    }
}
