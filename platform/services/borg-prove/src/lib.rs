// @domain: code — its tests cover the AC-line core, like core_4456 and card_ac_lines_4760 (#4965)
//! borg-prove (#4456). The pure half: a card's AC lines in (#4760), a result per AC out, and
//! the route a failed step takes. main.rs does the I/O (store, HTTP, dagu).

/// One acceptance criterion and the check that proves it (one AC line of the card, #4760).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub ac: String,        // ac-<card>-<n>, n = the AC's place on the card (e.g. ac-4456-2)
    pub statement: String, // the AC sentence as the card says it
    pub kind: String,      // checkKind: http | sparql | test | crawl | none
    pub target: String,    // checkTarget: a URL (http), an ASK query (sparql), a test name (test)
    pub expect: String,    // checkExpect: text the answer must hold; sparql: true|false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Met(String),
    NotMet(String),
    /// No runnable check, or the system did not answer: never counted as met.
    Unmeasured(String),
    /// #4823 AC2 — `check: by #N`: a later card proves it, and is not Done yet.
    /// It does not strand the land; it never makes a card Proven on its own.
    Deferred(String),
}

impl Outcome {
    pub fn word(&self) -> &'static str {
        match self {
            Outcome::Met(_) => "met",
            Outcome::NotMet(_) => "not met",
            Outcome::Unmeasured(_) => "unmeasured",
            Outcome::Deferred(_) => "deferred",
        }
    }
    pub fn evidence(&self) -> &str {
        match self {
            Outcome::Met(e) | Outcome::NotMet(e) | Outcome::Unmeasured(e) | Outcome::Deferred(e) => e,
        }
    }
}

/// What a probe of the running system saw. None = it did not answer.
pub type Seen = Option<String>;

/// Judge one check from what its probe saw. Pure: the probe is done elsewhere.
pub fn judge(c: &Check, seen: &Seen) -> Outcome {
    match c.kind.as_str() {
        "none" | "" => Outcome::Unmeasured("no runnable check on this AC".into()),
        // #4889 — never met at its own land: the next land re-runs the inner check
        "after" => Outcome::Deferred(format!("after land: `{}` re-runs at the next land", c.target)),
        // #4823 AC2 — what the later card's status is (`cards view`), or nothing
        "by" => match seen.as_deref().map(str::trim) {
            Some("Done") => Outcome::Met(format!("proven by #{} (Done)", c.target)),
            Some(st) => Outcome::Deferred(format!("deferred to #{}, which is {st}", c.target)),
            None => Outcome::Unmeasured(format!("the board did not answer for #{}", c.target)),
        },
        "http" | "sparql" | "test" | "crawl" => {
            let Some(body) = seen else {
                return Outcome::Unmeasured(if c.kind == "test" {
                    format!("test {}: no result yet (no case event from this card's runs, nor from main's nightly since the land)", c.target)
                } else if c.kind == "crawl" {
                    format!("crawl {}: no crawl of main at or after the land yet", c.target)
                } else {
                    format!("{} {} did not answer", c.kind, c.target)
                });
            };
            // #4889 (land 11-05) — the lookup itself failed: said as the error it is
            if c.kind == "test" && body.starts_with("error: ") {
                return Outcome::Unmeasured(format!("test {}: {}", c.target, body));
            }
            // #4889 — a skipped case in the test's newest run measured nothing
            if c.kind == "test" && body.trim() == "skip" {
                return Outcome::Unmeasured(format!("test {}: its newest run skipped a case", c.target));
            }
            let want = c.expect.trim();
            if want.is_empty() {
                return Outcome::Unmeasured("the check names nothing to expect".into());
            }
            let got = if c.kind == "sparql" { ask_value(body) } else { None };
            let ok = match got {
                Some(b) => b.to_string() == want,
                // a status or a test result is the whole answer, not a substring
                None if is_status(want) || c.kind == "test" => body.trim() == want,
                None => body.contains(want),
            };
            let line = first_line_with(body, want);
            if ok {
                Outcome::Met(format!("{} {} → {}", c.kind, c.target, line))
            } else {
                Outcome::NotMet(format!("{} {} → expected {:?}, saw {}", c.kind, c.target, want, short(body)))
            }
        }
        other => Outcome::Unmeasured(format!("unknown check kind '{other}'")),
    }
}

/// An ASK result's boolean (`{"boolean": true}`), if the body is one.
fn ask_value(body: &str) -> Option<bool> {
    let i = body.find("\"boolean\"")?;
    let rest = body[i + 9..].trim_start().strip_prefix(':')?.trim_start();
    if rest.starts_with("true") { Some(true) } else if rest.starts_with("false") { Some(false) } else { None }
}

fn first_line_with(body: &str, want: &str) -> String {
    body.lines().find(|l| l.contains(want)).map(|l| short(l.trim())).unwrap_or_else(|| short(body))
}

fn short(s: &str) -> String {
    let s = s.replace('\n', " ");
    if s.chars().count() > 160 { s.chars().take(160).collect::<String>() + "…" } else { s }
}

/// #4760 — the card's AC, read from the card itself (Jeff 2026-10-27: "so we
/// dont need cardac"). Each `- [ ]` / `- [x]` line under `## AC` is one AC, in
/// card order; its check rides at the end of the line:
///   `check: http <path> [status|text]`  (expect defaults to 200)
///   `check: sparql <ASK query> <true|false>`
///   `check: test <file> [case]`   (the test FILE, then optionally a CASE inside it;
///                                   expects that case's latest result to be pass — #5128 AC2)
/// A line with no `check:` is kind none: unmeasured, and refused at intake.
pub fn checks_from_card(card: u32, desc: &str) -> Vec<Check> {
    ac_lines(card, desc).into_iter().map(|(_, c)| c).collect()
}

/// #4875 — the same AC walk with each line's box state (true = `- [x]`), so the go message and
/// borg-prove read the card's AC through ONE parser (Jeff 09:28: "yes").
pub fn ac_lines(card: u32, desc: &str) -> Vec<(bool, Check)> {
    let mut in_ac = false;
    let mut out = Vec::new();
    for line in desc.lines() {
        let t = line.trim();
        if let Some(h) = t.strip_prefix("## ") {
            in_ac = h.trim() == "AC";
            continue;
        }
        let done = t.starts_with("- [x] ") || t.starts_with("- [X] ");
        let Some(body) = t.strip_prefix("- [ ] ").or_else(|| t.strip_prefix("- [x] ")).or_else(|| t.strip_prefix("- [X] ")) else { continue };
        if !in_ac {
            continue;
        }
        let (statement, check) = match body.rfind("check:") {
            Some(i) => (body[..i].trim(), body[i + 6..].trim()),
            None => (body.trim(), ""),
        };
        let (kind, rest) = check.split_once(char::is_whitespace).map(|(k, r)| (k, r.trim())).unwrap_or((check, ""));
        let (target, expect) = match kind {
            "test" => (rest.to_string(), "pass".to_string()),
            // #4824 — `check: crawl <class>`: that row of the crawl reads missing=0
            "crawl" => (rest.to_string(), "missing=0".to_string()),
            // #4889 (Kade 19:56) — `check: after <check>`: proven only after the land, by
            // the next land's re-run; at its own land it reads deferred, never met
            "after" if !rest.is_empty() => (rest.to_string(), "later".to_string()),
            // #4823 — `check: by #N`: card N proves it; it is met when N is Done
            "by" => match rest.trim_start_matches('#').parse::<u32>() {
                Ok(n) => (n.to_string(), "Done".to_string()),
                Err(_) => (String::new(), String::new()),
            },
            "sparql" => match rest.rsplit_once(char::is_whitespace) {
                Some((q, e)) if e == "true" || e == "false" => (q.trim().to_string(), e.to_string()),
                _ => (rest.to_string(), String::new()),
            },
            "http" => match rest.split_once(char::is_whitespace) {
                Some((u, e)) => (u.to_string(), e.trim().to_string()),
                None => (rest.to_string(), "200".to_string()),
            },
            _ => (rest.to_string(), String::new()),
        };
        out.push((done, Check {
            ac: format!("ac-{card}-{}", out.len() + 1),
            statement: statement.to_string(),
            kind: if kind.is_empty() { "none".into() } else { kind.to_string() },
            target,
            expect,
        }));
    }
    out
}

/// #4889 — the check an `after` check defers: its target parsed as a check of its own,
/// under the same AC id. None for any other kind, or an inner check that names nothing.
pub fn inner_check(c: &Check) -> Option<Check> {
    if c.kind != "after" { return None; }
    let (_, mut inner) = ac_lines(0, &format!("## AC\n- [ ] {} check: {}\n", c.statement, c.target)).into_iter().next()?;
    if inner.kind == "none" || inner.kind == "after" || inner.target.is_empty() { return None; }
    inner.ac = c.ac.clone();
    Some(inner)
}

/// #4889 — what the next land does with one open deferred check's re-run: met clears it,
/// not met reopens its card, unmeasured keeps it open. Pure.
#[derive(Debug, PartialEq, Eq)]
pub enum Rerun { Cleared, Reopen, KeepOpen }
/// #4889 (code review, run 9) — whether a deferred check stays in the registry after a
/// re-run: kept while unmeasured, and kept when its reopen did not take (a failed
/// reopen never drops the check, so the next land tries again). Pure.
pub fn keeps_deferral(action: &Rerun, reopened: bool) -> bool {
    match action { Rerun::Cleared => false, Rerun::KeepOpen => true, Rerun::Reopen => !reopened }
}

pub fn rerun_action(o: &Outcome) -> Rerun {
    match o {
        Outcome::Met(_) => Rerun::Cleared,
        Outcome::NotMet(_) => Rerun::Reopen,
        Outcome::Unmeasured(_) | Outcome::Deferred(_) => Rerun::KeepOpen,
    }
}

/// Intake (Proving step 1): a card is Rejected when it has no AC, an AC
/// has no runnable check, or two AC share one check. Every gap is named.
pub fn intake(checks: &[Check]) -> Result<(), Vec<String>> {
    if checks.is_empty() {
        return Err(vec!["the card has no AC lines under ## AC: every AC needs a check that can fail".into()]);
    }
    let mut errs: Vec<String> = checks
        .iter()
        .filter(|c| matches!(c.kind.as_str(), "none" | "") || c.target.trim().is_empty() || c.expect.trim().is_empty())
        .map(|c| format!("{}: no runnable check ({:?})", c.ac, c.statement))
        .collect();
    // #5128 AC2 — uniqueness at pull: each AC's check proves THAT AC alone, so no two may
    // name the same check. The check UNIT is kind+target — for a `test` check the target is
    // `<file> <case>`, so two AC naming DIFFERENT cases in one suite file are distinct (the
    // whole point: extend an existing suite, one case per AC), while the SAME file+case is a
    // collision. An `after` check shares identity with the inner check it defers, told apart
    // by that inner target, never by the word "after" (mirrors werk-demo's ac_check_problems).
    let mut seen: Vec<((String, String, String), String)> = Vec::new();
    for c in checks {
        if matches!(c.kind.as_str(), "none" | "") || c.target.trim().is_empty() { continue; }
        // #5128 (code review) — the key includes EXPECT, to agree with werk-demo's
        // ac_check_problems (which keys on the whole check string): two AC with the same
        // kind+target but different expectations (e.g. `http /x 200` vs `http /x 404`) are
        // distinct checks, not a collision — so the two gates no longer disagree at pull.
        let key = match inner_check(c) {
            Some(i) => (i.kind, i.target, i.expect),
            None => (c.kind.clone(), c.target.clone(), c.expect.clone()),
        };
        if key.1.trim().is_empty() { continue; }
        match seen.iter().find(|(k, _)| *k == key) {
            // #5128 — name the WHOLE check (kind, target AND expect): expect is in the
            // key now, so a collision message that omits it hides what actually clashed.
            Some((_, first)) => {
                let check = format!("{} {} {}", key.0, key.1, key.2);
                errs.push(format!("{}: shares its check `{}` with {}", c.ac, check.trim_end(), first));
            }
            None => seen.push((key, c.ac.clone())),
        }
    }
    if errs.is_empty() { Ok(()) } else { Err(errs) }
}

/// #4683 — a card with no AC check (#4760: on its AC lines) has nothing to prove. Never
/// "Proven". #4889 (Jeff 18:21, "prove in prod"): it no longer lands as before: it fails.
pub const NO_ROWS: &str = "unproven: no AC has a check";

/// #4889 — the land's prove step passes only on Proven: Not met, Unproven and a card with
/// no checks all hold accept and reopen the card. Pure.
pub fn prod_passes(v: &str) -> bool {
    v == "Proven"
}

/// The verdict over every AC: Proven only when every one is met; Not met when
/// any is not met; Unproven when none failed but some could not be measured
/// (an unmeasured AC is never a pass, and never a regression either).
pub fn verdict(results: &[(Check, Outcome)]) -> &'static str {
    if results.iter().any(|(_, o)| matches!(o, Outcome::NotMet(_))) {
        "Not met"
    } else if results.iter().any(|(_, o)| matches!(o, Outcome::Met(_)))
        && results.iter().all(|(_, o)| matches!(o, Outcome::Met(_) | Outcome::Deferred(_)))
    {
        "Proven"
    } else {
        "Unproven"
    }
}

/// `step=route,…` (what chorus-make writes) → pairs.
pub fn parse_routes(s: &str) -> Vec<(String, String)> {
    s.split(',')
        .filter_map(|p| p.split_once('='))
        .map(|(a, b)| (a.trim().to_string(), b.trim().to_string()))
        .filter(|(a, b)| !a.is_empty() && !b.is_empty())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// before the land: the card goes back to the step that owns the fix
    Reopen { step: String },
    /// after the land, routed into Operating: a ticket card, keyed so a repeat
    /// raises its count instead of opening another
    Ticket { step: String, key: String },
    /// the failed step names no route: say so, never guess
    Unrouted,
}

/// Operating's steps (value-stream-operating). A route into one opens a ticket.
pub const OPERATING: [&str; 6] = [
    "value-stream-step-borg-plant", "value-stream-step-borg-tend", "value-stream-step-borg-read",
    "value-stream-step-borg-surface", "value-stream-step-borg-prune", "value-stream-step-borg-feed",
];

pub fn route_for(failed_step: &str, routes: &[(String, String)], role: &str) -> Route {
    match routes.iter().find(|(s, _)| s == failed_step) {
        None => Route::Unrouted,
        Some((s, to)) if OPERATING.contains(&to.as_str()) => {
            Route::Ticket { step: to.clone(), key: format!("{role}|{s}|failed") }
        }
        Some((_, to)) => Route::Reopen { step: to.clone() },
    }
}

fn term(t: &str) -> String {
    let t = t.trim();
    if let Some(iri) = t.strip_prefix('<').and_then(|x| x.strip_suffix('>')) {
        return iri.to_string();
    }
    if let Some(rest) = t.strip_prefix('"') {
        if let Some(end) = rest.rfind('"') {
            return rest[..end].replace("\\\"", "\"").replace("\\\\", "\\").replace("\\t", " ").replace("\\n", "\n");
        }
    }
    t.to_string()
}

/// The first step `dagu status` marks failed, by name; empty when none is.
pub fn failed_in_status(status: &str) -> String {
    status
        .lines()
        .find(|l| l.contains("[failed]"))
        .map(|l| l.trim_start_matches(|c: char| "├└│─ ".contains(c)))
        .and_then(|l| l.split_whitespace().next())
        .unwrap_or_default()
        .to_string()
}

/// Three digits: an HTTP status code.
pub fn is_status(s: &str) -> bool {
    let s = s.trim();
    s.len() == 3 && s.chars().all(|c| c.is_ascii_digit())
}

/// The single value of a one-column SPARQL TSV result; None when it has no row.
pub fn tsv_value(tsv: &str) -> Option<String> {
    let v = tsv.lines().nth(1)?.split('\t').next()?.trim();
    (!v.is_empty()).then(|| term(v))
}

/// #5128 AC2 — a `test` check's target is `<file> [case]`: the first whitespace token is the
/// test FILE, the rest (trimmed, if any) the CASE name within it. The check UNIT is file+case;
/// the query must match the named case in the named file and NEVER truncate to the file. Pure.
pub fn test_target_parts(target: &str) -> (String, Option<String>) {
    match target.trim().split_once(char::is_whitespace) {
        Some((file, case)) if !case.trim().is_empty() => (file.to_string(), Some(unquote(case.trim()).to_string())),
        _ => (target.trim().to_string(), None),
    }
}

/// #5175 — strip ONE surrounding pair of double quotes. An AC groups a multi-word case in quotes
/// (`check: test <file> "a b c"`); the quotes are the AC's grouping, not part of the test.case
/// event's `case` label, so a filter built from the quoted form (`case="\"a b c\""`) never matches
/// its own event — the way every AC's case read unmeasured on #5175's land. Only a MATCHED leading
/// + trailing pair is stripped; an interior or unbalanced quote is left for test_match_clauses to
/// escape, so the query break-out guard still holds. Pure.
pub fn unquote(s: &str) -> &str {
    s.strip_prefix('"').and_then(|t| t.strip_suffix('"')).unwrap_or(s)
}

/// The LogQL label filter + extra line filters for a `test` target's file (+ optional case):
/// with a case, the file is matched AND `case="<case>"` is required (never file-OR-case); with
/// no case the single token is matched as a file OR a case, as before #5128. Pure.
fn test_match_clauses(target: &str) -> (String, String) {
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let (file, case) = test_target_parts(target);
    let f = esc(&file);
    match case {
        // #5128 AC2 — file AND case: two label stages so they AND, and the case tightens the
        // cheap line prefilter too. A named case with no matching event yields no answer →
        // Unmeasured (never a silent pass).
        Some(c) => {
            let cc = esc(&c);
            // #5128 (code review) — the case is matched by the `case=` LABEL after `| json`
            // (JSON-decoded, authoritative). It is NOT used as a raw line prefilter: a case name
            // holding a quote or backslash is JSON-encoded in the log line, so `|= "<case>"` would
            // never match its own event. Keep only the file as the cheap line prefilter.
            (format!(" |= \"{f}\""), format!(" | file=~\".*{f}\" or file=\"{f}\" | case=\"{cc}\""))
        }
        // file-only (or a bare case name): the single token, matched as file OR case, unchanged.
        None => (format!(" |= \"{f}\""), format!(" | file=~\".*{f}\" or file=\"{f}\" or case=\"{f}\"")),
    }
}

/// #4536 — a `test` check's query: the test's case events, named by file and (since #5128)
/// an optional case, from runs of THE CARD BEING PROVED only (Silas 08:11: the latest of
/// any run read Abby's #4530 branch as 3706's result while main had it red).
/// Matched on the exact event after cheap line filters; file/case are escaped so each stays
/// one string inside the LogQL.
pub fn test_logql(target: &str, card: u32) -> String {
    let (line, label) = test_match_clauses(target);
    format!(
        // cheap line filters (card, file, case) before `| json`: a json stage over
        // every case line in the window does not answer (test-diff, 10-15).
        // card_id is a JSON number on card runs ("card_id":4530); the exact
        // match is the label filter after json, so 45301 never answers for 4530.
        "{{job=\"platform-chorus\", appName=\"chorus-events\"}} |= \"\\\"card_id\\\":{card}\"{line} |~ \"test.case.(passed|failed|skipped)\" | json | event=~\"test.case.(passed|failed|skipped)\" | card_id=\"{card}\"{label}"
    )
}

/// #5175 — one `test` check may name several tests, joined by ` and test ` (an AC proven by two
/// cases writes `check: test <f1> "<c1>" and test <f2> "<c2>"`; ac_lines already stripped the
/// leading `test `, and each ` and test ` split consumes the next one's prefix). One entry per
/// named test, in order; a single-test target has no separator and returns one entry. Pure.
pub fn test_targets(target: &str) -> Vec<String> {
    target.split(" and test ").map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect()
}

/// #5175 — the combined result of a multi-test `test` check: met only when EVERY named test is.
/// An `error:` lookup anywhere is the result (can't trust the rest); else a known `fail` anywhere
/// is the result; else any test with no event keeps the whole check unmeasured (`None` — one
/// missing test never reads as a pass); else a `skip` anywhere is unmeasured; else `pass`. judge()
/// reads the single string unchanged (None/`error:`/`skip` → unmeasured, `fail` → not met). Pure.
pub fn combine_test_seen(seens: &[Seen]) -> Seen {
    if seens.is_empty() {
        return None;
    }
    if let Some(e) = seens.iter().flatten().find(|v| v.starts_with("error:")) {
        return Some(e.clone());
    }
    if seens.iter().flatten().any(|v| v.as_str() == "fail") {
        return Some("fail".to_string());
    }
    if seens.iter().any(Option::is_none) {
        return None;
    }
    if seens.iter().flatten().any(|v| v.as_str() == "skip") {
        return Some("skip".to_string());
    }
    Some("pass".to_string())
}

/// #4889 (land 11-05) — the `Created:` time a `cards view` names (RFC3339). No run of a
/// card is older, so it starts every Loki window for the card's own runs (not 30 days,
/// which Loki split into hundreds of sub-queries and refused with 429). Pure.
pub fn card_created(view: &str) -> Option<String> {
    view.lines().map(str::trim).find_map(|l| l.strip_prefix("Created:")).map(|v| v.trim().to_string()).filter(|v| v.len() >= 20 && v.ends_with('Z'))
}

/// `YYYY-MM-DDTHH:MM:SSZ` to seconds since the epoch (UTC). Pure.
pub fn rfc3339_epoch(t: &str) -> Option<u64> {
    let n = |a: usize, b: usize| t.get(a..b)?.parse::<i64>().ok();
    let (y, m, d, hh, mm, ss) = (n(0, 4)?, n(5, 7)?, n(8, 10)?, n(11, 13)?, n(14, 16)?, n(17, 19)?);
    // days from civil (Howard Hinnant)
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    u64::try_from(days * 86400 + hh * 3600 + mm * 60 + ss).ok()
}

/// #4889 (code review, run 20) — Loki refuses a window wider than its max query length
/// (30 days by default), so the card's window starts at its creation or 29 days ago,
/// whichever is later: an old card is still measured from its recent runs. Pure.
pub fn window_start(created: u64, now: u64) -> u64 {
    created.max(now.saturating_sub(29 * 86400))
}

/// #4889 (land 11-05) — one Loki answer: 200 is read for its newest case (None = no
/// events); any other status is an error, never "no result yet" (a 429 read as no
/// result held #4889's land twice). Pure.
pub fn loki_seen(code: &str, body: &str) -> Result<Option<(u128, String)>, String> {
    if code.trim() == "200" { Ok(latest_case(body)) } else { Err(format!("error: Loki answered {} (unmeasured, not \"no result\")", code.trim())) }
}

/// #4889 — the card's own answer and main's nightly answer to one test check: an error
/// in either is the result (said as an error); else the newer of the two.
pub fn test_seen(own: Result<Option<(u128, String)>, String>, main: Result<Option<(u128, String)>, String>) -> Option<String> {
    match (own, main) {
        (Err(e), _) | (_, Err(e)) => Some(e),
        (Ok(a), Ok(b)) => newer(a, b),
    }
}

/// #4536 — the newest result in a Loki query_range answer: "pass" or "fail".
/// No events (or an unreadable answer) is None — never a pass.
pub fn latest_case_result(body: &str) -> Option<String> {
    latest_case(body).map(|(_, r)| r)
}

/// #4824 — the newest result with its Loki timestamp (ns), so two answers
/// (the card's own runs, main's nightly since the land) can be compared.
/// #4889 — how many case lines the test check asks Loki for. An answer that holds
/// this many lines may have cut off the newest run's oldest cases (/code-review).
pub const CASE_LIMIT: usize = 2000;

pub fn latest_case(body: &str) -> Option<(u128, String)> {
    // #4889 (Kade 18:08) — the WHOLE newest run of the test decides, not its
    // newest single case: Loki answered limit=1, so one passing case hid a failed
    // one, and a skipped case was never read. Cases are grouped by their run's
    // trace; the run with the newest case is the answer: any failed case → fail,
    // else any skipped case → skip (unmeasured), else pass.
    let mut cases: Vec<(u128, String, &'static str)> = Vec::new();
    let mut rest = body;
    while let Some(i) = rest.find("[\"") {
        rest = &rest[i + 2..];
        let Some(end) = rest.find('"') else { break };
        let Ok(ts) = rest[..end].parse::<u128>() else { continue };
        rest = &rest[end + 1..];
        let Some(open) = rest.find('"') else { break };
        rest = &rest[open + 1..];
        // the log line, JSON-escaped inside the answer
        let mut line = String::new();
        let mut close = rest.len();
        let mut chars = rest.char_indices();
        while let Some((k, c)) = chars.next() {
            match c {
                '\\' => { if let Some((_, n)) = chars.next() { line.push(n); } }
                '"' => { close = k; break; }
                _ => line.push(c),
            }
        }
        rest = &rest[close..];
        let result = if line.contains("\"event\":\"test.case.failed\"") { "fail" }
            else if line.contains("\"event\":\"test.case.skipped\"") { "skip" }
            else if line.contains("\"event\":\"test.case.passed\"") { "pass" }
            else { continue };
        // a case with no trace is a run of its own: never grouped with others
        let run = json_field(&line, "trace").filter(|t| !t.is_empty()).unwrap_or_else(|| format!("untraced-{ts}"));
        cases.push((ts, run, result));
    }
    let (newest, run) = cases.iter().max_by_key(|(t, _, _)| *t).map(|(t, r, _)| (*t, r.clone()))?;
    let of_run: Vec<&str> = cases.iter().filter(|(_, r, _)| *r == run).map(|(_, _, x)| *x).collect();
    // a full answer whose oldest line is still the newest run may have lost cases
    let oldest_is_newest_run = cases.iter().min_by_key(|(t, _, _)| *t).map(|(_, r, _)| *r == run).unwrap_or(false);
    let truncated = cases.len() >= CASE_LIMIT && oldest_is_newest_run;
    let verdict = if of_run.contains(&"fail") { "fail" }
        else if truncated || of_run.contains(&"skip") { "skip" }
        else { "pass" };
    Some((newest, verdict.to_string()))
}

/// The string value of `"key":"…"` in one flat JSON line (no nesting needed here).
fn json_field(line: &str, key: &str) -> Option<String> {
    let k = format!("\"{key}\":\"");
    let i = line.find(&k)? + k.len();
    let j = line[i..].find('"')?;
    Some(line[i..i + j].to_string())
}

/// #4824 — a `test` check's query on MAIN: the nightly's case events for the
/// test (role nightly, no card), read from the land on. The card's own runs
/// only run the tests its diff touches, so a test the AC names but the diff
/// does not (4535 on #4805) had no answer at all. Never another card's branch:
/// only the nightly runs main.
pub fn test_logql_main(target: &str) -> String {
    // #5128 AC2 — same file+case match as the card query, without the card_id (main's nightly).
    let (line, label) = test_match_clauses(target);
    format!(
        "{{job=\"platform-chorus\", appName=\"chorus-events\", role=\"nightly\"}}{line} |~ \"test.case.(passed|failed|skipped)\" | json | event=~\"test.case.(passed|failed|skipped)\"{label}"
    )
}

/// #4824 — of the card's answer and main's answer since the land, the newer.
pub fn newer(a: Option<(u128, String)>, b: Option<(u128, String)>) -> Option<String> {
    match (a, b) {
        (Some(x), Some(y)) => Some(if y.0 > x.0 { y.1 } else { x.1 }),
        (x, y) => x.or(y).map(|(_, r)| r),
    }
}

/// #4824 — a `crawl` check: the crawl's row for one class, as
/// `missing=N stale=M head=<sha>`, from /api/crawler/validate. None when the
/// answer has no such row.
pub fn crawl_row(body: &str, class: &str) -> Option<(String, String)> {
    // std only (ADR-032 §1): the validate answer is read by its fixed keys
    let head = str_after(body, "\"head\":\"")?;
    let at = body.find(&format!("\"class\":\"{}\"", class.replace('"', "\\\"")))?;
    let row = &body[at..];
    let row = &row[..row.find('}').unwrap_or(row.len())];
    Some((head, format!("missing={} stale={}", list_len(row, "missing")?, list_len(row, "stale")?)))
}

/// The string value that starts right after `key` (up to its closing quote).
fn str_after(body: &str, key: &str) -> Option<String> {
    let rest = &body[body.find(key)? + key.len()..];
    Some(rest[..rest.find('"')?].to_string())
}

/// How many strings a JSON list of strings holds: `"<name>":[ "a", "b\"c" ]` → 2.
fn list_len(row: &str, name: &str) -> Option<usize> {
    let key = format!("\"{name}\":[");
    let rest = &row[row.find(&key)? + key.len()..];
    let (mut n, mut in_str, mut esc) = (0, false, false);
    for c in rest.chars() {
        match (in_str, esc, c) {
            (true, true, _) => esc = false,
            (true, false, '\\') => esc = true,
            (true, false, '"') => in_str = false,
            (false, _, '"') => { in_str = true; n += 1; }
            (false, _, ']') => return Some(n),
            _ => {}
        }
    }
    None
}

/// #4683 AC3 — the ACs a red verdict files children for: every one not met
/// or not measured.
pub fn reds(results: &[(Check, Outcome)]) -> Vec<&(Check, Outcome)> {
    // #4823 — a deferred AC already has its card (the one that proves it): no child
    results.iter().filter(|(_, o)| !matches!(o, Outcome::Met(_) | Outcome::Deferred(_))).collect()
}

/// The child's title names the parent and the AC, so a rerun finds it.
pub fn child_title(parent: u32, c: &Check) -> String {
    let s: String = c.statement.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = if s.chars().count() > 80 { format!("{}…", s.chars().take(79).collect::<String>().trim_end()) } else { s };
    format!("#{parent} {} not proven in prod: {s}", c.ac)
}

/// The child's description carries the card floor (Experience + AC) and
/// borg-prove's evidence.
pub fn child_desc(parent: u32, c: &Check, o: &Outcome) -> String {
    format!(
        "## Experience\nborg-prove checked #{parent} in prod after its land and {} {} ({} check on {}).\n\nEvidence: {}\n\n## AC\n- [ ] {}: {}  check: {}\n",
        c.ac, o.word(), c.kind, c.target, o.evidence(), c.ac, c.statement, child_check(c)
    )
}

/// #4760 — the child's one AC is the parent's AC, carrying the parent's own
/// check, so the child passes intake at pull and proves the same thing.
fn child_check(c: &Check) -> String {
    match c.kind.as_str() {
        "test" => format!("test {}", c.target),
        "http" | "sparql" => format!("{} {} {}", c.kind, c.target, c.expect).trim_end().to_string(),
        _ => "none".into(),
    }
}

/// The parent's owner from `cards view` ("  Owner:    Kade"), lowercased.
pub fn owner_of(view: &str) -> Option<String> {
    view.lines().find_map(|l| l.trim().strip_prefix("Owner:")).map(|o| o.trim().to_lowercase()).filter(|o| !o.is_empty())
}

/// Titles of the parent's children from `cards view` ("  Children (2):" then
/// "    #4700 [Later] title" lines). None when the count the view states is not
/// the count read (Silas, Abby at the demo): a format change must refuse,
/// never silently file a second child.
pub fn child_titles(view: &str) -> Option<Vec<String>> {
    let mut lines = view.lines().map(str::trim);
    let Some(head) = lines.by_ref().find(|t| t.starts_with("Children (")) else { return Some(Vec::new()) };
    let n: usize = head.trim_start_matches("Children (").split(')').next()?.parse().ok()?;
    let out: Vec<String> = lines.take(n)
        .filter_map(|t| t.strip_prefix('#').and_then(|r| r.split_once("] ")).map(|(_, title)| title.to_string()))
        .collect();
    (out.len() == n).then_some(out)
}

/// #4683 (Silas, Wren in the demo reviews) — record must judge what prod
/// measured, not measure again: prod writes its results, record reads them.
/// One row per AC, tab-separated, with tabs, newlines and backslashes escaped.
pub fn results_to_tsv(results: &[(Check, Outcome)]) -> String {
    let esc = |s: &str| s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n");
    let mut out = String::from("ac\tstatement\tkind\ttarget\texpect\toutcome\tevidence\n");
    for (c, o) in results {
        let f = [&c.ac, &c.statement, &c.kind, &c.target, &c.expect, o.word(), o.evidence()];
        out.push_str(&f.iter().map(|x| esc(x)).collect::<Vec<_>>().join("\t"));
        out.push('\n');
    }
    out
}

pub fn results_from_tsv(tsv: &str) -> Result<Vec<(Check, Outcome)>, String> {
    let unesc = |s: &str| {
        let (mut out, mut it) = (String::new(), s.chars());
        while let Some(ch) = it.next() {
            if ch != '\\' { out.push(ch); continue; }
            match it.next() { Some('t') => out.push('\t'), Some('n') => out.push('\n'), Some(x) => out.push(x), None => {} }
        }
        out
    };
    let mut lines = tsv.lines();
    if lines.next() != Some("ac\tstatement\tkind\ttarget\texpect\toutcome\tevidence") {
        return Err("not a borg-prove results file".into());
    }
    lines.filter(|l| !l.is_empty()).map(|l| {
        let f: Vec<String> = l.split('\t').map(unesc).collect();
        if f.len() != 7 { return Err(format!("a results row has {} fields, not 7", f.len())); }
        let c = Check { ac: f[0].clone(), statement: f[1].clone(), kind: f[2].clone(), target: f[3].clone(), expect: f[4].clone() };
        let o = match f[5].as_str() {
            "met" => Outcome::Met(f[6].clone()),
            "not met" => Outcome::NotMet(f[6].clone()),
            "unmeasured" => Outcome::Unmeasured(f[6].clone()),
            "deferred" => Outcome::Deferred(f[6].clone()),
            w => return Err(format!("unknown outcome '{w}'")),
        };
        Ok((c, o))
    }).collect()
}

/// #4760 — the land runs `record` itself, so nobody waits on a human step,
/// and the verdict file must still be written by her account. Run as anyone else, record hands itself to her through
/// `sudo -n -u <queen>` with the run named in its args (sudo drops the env);
/// run as her, it records. The sudoers line allows only `borg-prove record`.
pub fn queen_hop(me: &str, queen: &str, exe: &str, card: &str, role: &str, run: &str, home: &str) -> Option<Vec<String>> {
    if me == queen {
        return None;
    }
    Some(["-n", "-u", queen, exe, "record", card, role, run, home].iter().map(|s| s.to_string()).collect())
}

/// #4773 AC4 / AC5 — Deployment manifest record verified by borg-prove
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeploymentRecord {
    pub name: String,
    pub card_id: String,
    pub deployed_unit: String,
    pub deployed_commit: String,
    pub cdhash: String,
    pub sha256: String,
    pub target_machine: String,
}

/// #4773 AC4 / AC5 — Parse deployment rows for a card from door JSON response, returning Err if JSON is invalid
/// #5018 — the door's Deployment rows for one card. The bare list is one page of 100
/// rows; #4555's land added 36, so #5018's row (the 102nd) was never read and its land
/// failed "missing deployment manifest". Asking by card reads every row the card has. Pure.
pub fn deployments_url(door: &str, card: u32) -> String {
    format!("{}/v1/cicd/deployments?cardId={}", door.trim_end_matches('/'), card)
}

pub fn parse_deployments_for_card_checked(json: &str, card: u32) -> Result<Vec<DeploymentRecord>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let data = v.get("data").and_then(|d| d.as_array())
        .ok_or_else(|| "missing data array in response".to_string())?;
    let card_str = card.to_string();

    let records = data.iter().filter_map(|row| {
        let card_id = row.get("cardId")?.as_str()?;
        if card_id != card_str { return None; }
        let deployed_unit = row.get("deployedUnit").and_then(|s| s.as_str()).unwrap_or("").to_string();
        Some(DeploymentRecord {
            name: row.get("name")?.as_str()?.to_string(),
            card_id: card_id.to_string(),
            deployed_unit,
            deployed_commit: row.get("deployedCommit").and_then(|s| s.as_str()).unwrap_or("").to_string(),
            cdhash: row.get("cdhash").and_then(|s| s.as_str()).unwrap_or("").to_string(),
            sha256: row.get("sha256").and_then(|s| s.as_str()).unwrap_or("").to_string(),
            target_machine: row.get("targetMachine").and_then(|s| s.as_str()).unwrap_or("").to_string(),
        })
    }).collect();
    Ok(records)
}

pub fn parse_deployments_for_card(json: &str, card: u32) -> Vec<DeploymentRecord> {
    parse_deployments_for_card_checked(json, card).unwrap_or_default()
}

// #5065 AC8 — the product account and its installer's receipts, read the one way werk-deploy
// reads them: what a product runs is its newest installed receipt (its bin/ is 0700 to its own
// account, so no chorus account can codesign it)
include!("../../shared/product_receipt.rs");

/// #5065 AC8 — the product a card's land deployed (`"product"` on its canonical
/// deploy.completed, the same event units_from_deploy_log reads), if it was one. Pure.
pub fn product_from_deploy_log(log_content: &str, card: u32, land_trace: Option<&str>) -> Option<String> {
    let last = log_content.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v.get("event").and_then(|e| e.as_str()) == Some("deploy.completed"))
        .filter(|v| match v.get("card_id") {
            Some(serde_json::Value::Number(n)) => n.as_u64() == Some(card as u64),
            Some(serde_json::Value::String(s)) => s.parse::<u32>().ok() == Some(card),
            _ => false,
        })
        .filter(|v| v.get("target").and_then(|t| t.as_str()) == Some("canonical"))
        .filter(|v| land_trace.is_none_or(|tr| v.get("trace_id").and_then(|t| t.as_str()) == Some(tr)))
        .last()?;
    last.get("product").and_then(|p| p.as_str()).filter(|p| !p.is_empty()).map(str::to_string)
}

/// #4773 AC4 / AC5 — Extract deployed binary units for a card from werk-deploy logs.
/// Keys on the card's land: matches land_trace if provided, else the latest canonical deploy for this card.
pub fn units_from_deploy_log(log_content: &str, card: u32, land_trace: Option<&str>) -> Vec<String> {
    let mut matching_lines = Vec::new();
    for line in log_content.lines() {
        let Ok(val) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        let event = val.get("event").and_then(|v| v.as_str()).unwrap_or("");
        if event != "deploy.completed" { continue; }

        let card_id_matches = match val.get("card_id") {
            Some(serde_json::Value::Number(n)) => n.as_u64() == Some(card as u64),
            Some(serde_json::Value::String(s)) => s.parse::<u32>().ok() == Some(card),
            _ => false,
        };
        if !card_id_matches { continue; }

        let target = val.get("target").and_then(|v| v.as_str()).unwrap_or("");
        if target != "canonical" { continue; }

        let trace_id = val.get("trace_id").and_then(|v| v.as_str()).unwrap_or("");
        if let Some(tr) = land_trace {
            if trace_id == tr {
                matching_lines.push(val);
            }
        } else {
            matching_lines.push(val);
        }
    }

    let Some(last_event) = matching_lines.last() else {
        return Vec::new();
    };

    let mut units = Vec::new();
    if let Some(deployed) = last_event.get("deployed").and_then(|v| v.as_str()) {
        for item in deployed.split(',') {
            let item = item.trim();
            // Filter out operational/metadata labels (restart:*, athena-handoff[*])
            if item.is_empty() || item.contains(':') || item.contains('[') {
                continue;
            }
            // Skip TS daemons — they are npm-built in canonical, not codesigned binaries
            if matches!(item, "chorus-api" | "pulse" | "clearing" | "clearing-v2") {
                continue;
            }
            let unit = item.split('=').next().unwrap_or("").trim();
            if !unit.is_empty() && !units.iter().any(|u| u == unit) {
                units.push(unit.to_string());
            }
        }
    }
    units
}

/// #4773 — resolve running binary path for codesign cdhash: prefers `<bin_dir>/<bin>-bin` if that file exists,
/// falling back to `<bin_dir>/<bin>`. Unsigned wrapper scripts (like `werk-deploy`) delegate to `<bin>-bin`.
pub fn resolve_running_binary_path(bin_dir: &str, bin: &str) -> String {
    let candidate = format!("{bin_dir}/{bin}-bin");
    if std::path::Path::new(&candidate).is_file() {
        candidate
    } else {
        format!("{bin_dir}/{bin}")
    }
}

/// #4773 AC4 / AC5 — Verify deployment records against actual installed/running hashes.
/// Expects rows only for units the land's deploy.completed lists.
pub fn verify_manifest_records<F>(
    records: &[DeploymentRecord],
    expected_units: &[String],
    card: u32,
    read_running_cdhash: F,
) -> Result<usize, String>
where
    F: Fn(&str) -> Option<String>,
{
    verify_manifest_records_with(records, expected_units, card, |unit| {
        read_running_cdhash(unit).ok_or_else(|| format!("card #{card}: binary '{unit}' is not running or cdhash cannot be read"))
    })
}

/// #5065 AC8 (Borg Queen 16:59) — the same check with a reader that says why it could not
/// read: a product's receipt refusal (wrong owner, no receipt) reaches the verdict verbatim.
pub fn verify_manifest_records_with<F>(
    records: &[DeploymentRecord],
    expected_units: &[String],
    card: u32,
    read_running_cdhash: F,
) -> Result<usize, String>
where
    F: Fn(&str) -> Result<String, String>,
{
    if expected_units.is_empty() {
        return Ok(0);
    }
    let mut verified = 0;
    for unit in expected_units {
        let matching: Vec<&DeploymentRecord> = records.iter().filter(|r| &r.deployed_unit == unit).collect();
        if matching.is_empty() {
            return Err(format!("card #{card}: missing deployment manifest for expected unit '{unit}' (0 Deployment rows found)"));
        }
        let rec = matching.last().unwrap();
        if rec.cdhash.trim().is_empty() {
            return Err(format!("card #{card}: manifest record for '{unit}' has empty cdhash"));
        }
        let running_cdhash = read_running_cdhash(unit)?;

        if running_cdhash != rec.cdhash {
            return Err(format!(
                "card #{card}: manifest verification failed for '{unit}': running cdhash '{}' != manifest cdhash '{}'",
                running_cdhash, rec.cdhash
            ));
        }
        verified += 1;
    }
    Ok(verified)
}

#[cfg(test)]
mod tests_4773 {
    use super::*;

    #[test]
    fn parse_and_verify_valid_manifest_passes() {
        let json = r#"{
            "data": [
                {
                    "name": "dep-4773-werk-deploy-1731170000",
                    "cardId": "4773",
                    "deployedUnit": "werk-deploy",
                    "deployedCommit": "abcdef",
                    "cdhash": "hash123",
                    "sha256": "sha123",
                    "targetMachine": "library"
                }
            ]
        }"#;
        let records = parse_deployments_for_card(json, 4773);
        assert_eq!(records.len(), 1);
        let expected = vec!["werk-deploy".to_string()];
        let res = verify_manifest_records(&records, &expected, 4773, |bin| {
            assert_eq!(bin, "werk-deploy");
            Some("hash123".into())
        });
        assert_eq!(res, Ok(1));
    }

    #[test]
    fn zero_expected_units_passes_with_zero_records() {
        let json = r#"{"data": []}"#;
        let records = parse_deployments_for_card(json, 4773);
        let expected: Vec<String> = vec![];
        let res = verify_manifest_records(&records, &expected, 4773, |_| None);
        assert_eq!(res, Ok(0));
    }

    #[test]
    fn negative_proof_missing_manifest_is_refused() {
        let json = r#"{"data": []}"#;
        let records = parse_deployments_for_card(json, 4773);
        let expected = vec!["werk-deploy".to_string()];
        let res = verify_manifest_records(&records, &expected, 4773, |_| Some("hash123".into()));
        assert!(res.is_err(), "empty manifest must fail when unit expected");
        assert!(res.unwrap_err().contains("missing deployment manifest for expected unit 'werk-deploy'"));
    }

    #[test]
    fn negative_proof_empty_cdhash_is_refused() {
        let json = r#"{
            "data": [
                {
                    "name": "dep-4773-werk-deploy-1731170000",
                    "cardId": "4773",
                    "deployedUnit": "werk-deploy",
                    "deployedCommit": "abcdef",
                    "cdhash": "",
                    "sha256": "sha123",
                    "targetMachine": "library"
                }
            ]
        }"#;
        let records = parse_deployments_for_card(json, 4773);
        let expected = vec!["werk-deploy".to_string()];
        let res = verify_manifest_records(&records, &expected, 4773, |_| Some("hash123".into()));
        assert!(res.is_err(), "empty cdhash must fail");
        assert!(res.unwrap_err().contains("empty cdhash"));
    }

    #[test]
    fn negative_proof_hash_mismatch_is_refused() {
        let json = r#"{
            "data": [
                {
                    "name": "dep-4773-werk-deploy-1731170000",
                    "cardId": "4773",
                    "deployedUnit": "werk-deploy",
                    "deployedCommit": "abcdef",
                    "cdhash": "hash123",
                    "sha256": "sha123",
                    "targetMachine": "library"
                }
            ]
        }"#;
        let records = parse_deployments_for_card(json, 4773);
        let expected = vec!["werk-deploy".to_string()];
        let res = verify_manifest_records(&records, &expected, 4773, |bin| {
            assert_eq!(bin, "werk-deploy");
            Some("mismatch_hash".into())
        });
        assert!(res.is_err(), "mismatched hash must fail");
        assert!(res.unwrap_err().contains("running cdhash 'mismatch_hash' != manifest cdhash 'hash123'"));
    }

    #[test]
    fn test_units_from_deploy_log() {
        let log = r#"{"ts":1794241046155,"event":"deploy.completed","role":"wren","card_id":4773,"trace_id":"xyz","target":"canonical","deployed":"chorus-hooks,werk-deploy,restart:com.chorus.inject,athena-handoff[model=1]"}
{"ts":1794241046156,"event":"deploy.completed","role":"wren","card_id":9999,"trace_id":"xyz","target":"canonical","deployed":"other-bin"}
{"ts":1794241046157,"event":"deploy.completed","role":"wren","card_id":4773,"trace_id":"xyz","target":"werk","deployed":"ignore-me"}
"#;
        let units = units_from_deploy_log(log, 4773, None);
        assert_eq!(units, vec!["chorus-hooks".to_string(), "werk-deploy".to_string()]);

        let units_traced = units_from_deploy_log(log, 4773, Some("xyz"));
        assert_eq!(units_traced, vec!["chorus-hooks".to_string(), "werk-deploy".to_string()]);

        let units_other_trace = units_from_deploy_log(log, 4773, Some("diff-trace"));
        assert!(units_other_trace.is_empty());
    }

    /// #5065 AC8 — a product land is named by its deploy.completed; a chorus land is not.
    /// NEGATIVE PROOF: another card's, a werk target's, or another trace's product is not read.
    #[test]
    fn a_product_land_is_read_from_its_deploy_completed_5065() {
        let log = r#"{"event":"deploy.completed","card_id":5064,"trace_id":"t1","target":"canonical","deployed":"wine-diary-api=abc","product":"wine-diary"}
{"event":"deploy.completed","card_id":4773,"trace_id":"t2","target":"canonical","deployed":"werk-deploy"}
{"event":"deploy.completed","card_id":5066,"trace_id":"t3","target":"werk","deployed":"x=1","product":"other"}
"#;
        assert_eq!(product_from_deploy_log(log, 5064, None).as_deref(), Some("wine-diary"));
        assert_eq!(product_from_deploy_log(log, 5064, Some("t1")).as_deref(), Some("wine-diary"));
        assert_eq!(product_from_deploy_log(log, 5064, Some("other-trace")), None);
        assert_eq!(product_from_deploy_log(log, 4773, None), None, "a chorus land has no product");
        assert_eq!(product_from_deploy_log(log, 5066, None), None, "a werk deploy is not the land");
        assert_eq!(units_from_deploy_log(log, 5064, None), vec!["wine-diary-api".to_string()]);
    }

    /// #5065 AC8 — a product's row is proved against its account's newest installed receipt.
    /// NEGATIVE PROOFS (prove red): no row; the receipt's cdhash is not the row's; a receipt
    /// whose owner is not the product's account (its refusal said verbatim).
    #[test]
    fn a_product_row_is_proved_against_its_receipt_5065() {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("bp-5065-{}-{n}", std::process::id()));
        for d in ["receipts", "bin"] { std::fs::create_dir_all(root.join(d)).unwrap(); }
        std::fs::write(root.join("receipts/1796420430390-25bde886a110.installed"),
            "cdhash\tH1\nbinary\twine-diary-api\ncommit\t25bde886\ncard\t5064\n").unwrap();
        let me = String::from_utf8(std::process::Command::new("/usr/bin/id").arg("-un").output().unwrap().stdout).unwrap().trim().to_string();
        let r = root.to_str().unwrap().to_string();
        let read = |seam: Option<String>| { let r = r.clone(); move |bin: &str| {
            match &seam { Some(s) => std::env::set_var("CHORUS_PRODUCT_ACCOUNT", s), None => std::env::remove_var("CHORUS_PRODUCT_ACCOUNT") }
            let got = running_from_receipts(&r, "wine-diary", bin).map(|(_, h)| h);
            std::env::remove_var("CHORUS_PRODUCT_ACCOUNT");
            got
        }};
        let row = |h: &str| vec![DeploymentRecord { name: "dep-5064-wine-diary-api-1".into(), card_id: "5064".into(),
            deployed_unit: "wine-diary-api".into(), deployed_commit: "25bde886".into(), cdhash: h.into(),
            sha256: String::new(), target_machine: "library".into() }];
        let want = vec!["wine-diary-api".to_string()];
        assert_eq!(verify_manifest_records_with(&row("H1"), &want, 5064, read(Some(me.clone()))), Ok(1));
        let e = verify_manifest_records_with(&[], &want, 5064, read(Some(me.clone()))).unwrap_err();
        assert!(e.contains("missing deployment manifest"), "{e}");
        let e = verify_manifest_records_with(&row("H2"), &want, 5064, read(Some(me.clone()))).unwrap_err();
        assert!(e.contains("running cdhash 'H1' != manifest cdhash 'H2'"), "{e}");
        // the fixture is owned by the runner: without the seam that is not the product's account
        let e = verify_manifest_records_with(&row("H1"), &want, 5064, read(None)).unwrap_err();
        assert!(e.contains("never runs as") || e.contains("not the product's own account"), "{e}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_parse_deployments_for_card_checked_invalid_json() {
        assert!(parse_deployments_for_card_checked("not-json", 4773).is_err());
        assert!(parse_deployments_for_card_checked("{}", 4773).is_err());
    }

    #[test]
    fn test_resolve_running_binary_path_prefers_bin_suffix() {
        let tmp = std::env::temp_dir().join(format!("test_running_path_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()));
        std::fs::create_dir_all(&tmp).expect("create tmp dir");
        let script = tmp.join("tool_z");
        let binary = tmp.join("tool_z-bin");
        std::fs::write(&script, "#!/bin/sh\nexec tool_z-bin\n").expect("write script");
        std::fs::write(&binary, "mach-o-binary").expect("write binary");

        let resolved = resolve_running_binary_path(tmp.to_str().unwrap(), "tool_z");
        assert_eq!(resolved, binary.to_str().unwrap(), "must prefer <bin>-bin when present");

        let _ = std::fs::remove_file(&binary);
        let resolved_fallback = resolve_running_binary_path(tmp.to_str().unwrap(), "tool_z");
        assert_eq!(resolved_fallback, script.to_str().unwrap(), "must fall back to <bin> when -bin absent");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}

/// #4959 AC6 — the runtime policies' answer (policy-validate --runtime, against prod after
/// the land) as results: each policy over its baseline is its own NotMet row, so record()
/// files one child for it; a run that could not measure is Unmeasured (never met, #3734);
/// a clean run is one Met row. The child's check is the live policy suite, so it passes
/// intake and proves the same thing. Pure.
pub fn policy_results(card: u32, code: Option<i32>, out: &str) -> Vec<(Check, Outcome)> {
    let row = |name: &str, statement: String| Check {
        ac: format!("ac-{card}-policy-{name}"),
        statement,
        kind: "test".into(),
        target: "platform/tests/4959-borg-prove-policies-live.bats".into(),
        expect: String::new(),
    };
    let summary = out.lines().rev().find(|l| l.starts_with("policy-validate:")).unwrap_or("").to_string();
    match code {
        Some(0) => vec![(row("runtime", "every runtime policy at or below its baseline in prod".into()), Outcome::Met(summary))],
        Some(1) => {
            let fails: Vec<(Check, Outcome)> = out.lines().filter_map(|l| l.strip_prefix("FAIL ")).map(|f| {
                let name = f.split_whitespace().next().unwrap_or("unnamed");
                (row(name, format!("policy {name} at or below its baseline in prod")), Outcome::NotMet(format!("FAIL {f}")))
            }).collect();
            if fails.is_empty() {
                vec![(row("runtime", "the runtime policies measured in prod".into()), Outcome::Unmeasured(format!("exit 1 named no failing policy: {summary}")))]
            } else { fails }
        }
        _ => vec![(row("runtime", "the runtime policies measured in prod".into()),
                   Outcome::Unmeasured(format!("policy-validate --runtime could not measure (exit {}): {}",
                       code.map_or("none".into(), |c| c.to_string()),
                       out.lines().filter(|l| l.starts_with("BROKEN ")).collect::<Vec<_>>().join("; "))))],
    }
}

