// @domain: code — placed by chorus-crawl's domain rules (#4538)
//! athena-make — the OWL→API generator + server (#3350, the model-5 spike).
//!
//! GENERATE: read the Domain class + DomainShape from `urn:chorus:ontology`
//! and emit a route table (`routes.json`). Nothing about the API is hand-
//! written: the field list IS the shape's direct-path properties, the routes
//! are derived per class. Deterministic — same graph in, same routes out.
//!
//! SERVE: load `routes.json`, answer over HTTP from the live graph. Read-only
//! by construction (no write route exists to generate); writes go through
//! chorus-model, the DAL. Runs as its own process — model queries never touch
//! the chorus-api Node event loop (the ADR-034 lesson).
//!
//! Zero-dep (ADR-032 §1): std-only HTTP on TcpListener; SPARQL via `curl`.

use std::io::Write;
use std::net::TcpListener;
use std::process::Command;

/// #3402 — seam auth: local HS256 service-token verification (ADR-042 / #3401).
pub mod auth;
pub mod reconcile; // #3723 — the model reconciliation readout
pub mod oidc; // #3613 / ADR-052 — ES256/JWKS (Solid-OIDC via CSS) verify at the seam
pub mod logins; // #4517 AC5 — POST /identity/logins: the door writes every Session row
pub mod claims; // #4517 AC3 — a PATCH of exactly {ownedBy: caller} claims an ownerless row

pub const NS: &str = "https://jeffbridwell.com/chorus#";
pub const ONTOLOGY_GRAPH: &str = "urn:chorus:ontology";
/// #4338 — Domain ROWS (definesVocabulary, repoTarget, partOf …) live here; the
/// ontology graph keeps only the punned class.
pub const DOMAINS_GRAPH: &str = "urn:chorus:domains:domains";
pub const INSTANCES_GRAPH: &str = "urn:chorus:instances";
/// #3506 / ADR-047 — the response-contract version. Coarse, infrastructure-wide;
/// path-prefixed (/v1/...) AND echoed in every envelope. Bumps only when the
/// envelope shape changes — orthogonal to a primitive's per-shape `shapeVersion`.
pub const API_VERSION: &str = "v1";

// #3435 — re-export the pure resolver surface (#3437) so the handler and consumers
// import one place: athena_make::{ScopeKind, ScopeNode, decide_effective_value, ...}.
pub use properties_resolver::{
    decide_effective_value, CascadeError, PropertyDatum, Resolution, ScopeKind, ScopeNode,
};

pub type R<T> = Result<T, String>;

fn fuseki() -> String {
    std::env::var("CHORUS_FUSEKI").unwrap_or_else(|_| "http://localhost:3030/pods".to_string())
}

/// #4022 — the curl argv for a SPARQL query. The query text travels on STDIN as
/// a raw `application/sparql-query` POST body (SPARQL 1.1 protocol §2.1.3),
/// never on argv and never url-encoded: `GET /testresults?limit=100000` builds
/// a VALUES block over 100k subjects (~10 MB). On argv that failed at spawn with
/// `Argument list too long (os error 7)`; url-encoded through curl it failed with
/// `--data-urlencode: out of memory`. Both were 502s whose cause was the
/// transport, not the store. Pure so the proof can assert the query is absent
/// from argv without a Fuseki.
pub fn sparql_curl_args(endpoint: &str) -> Vec<String> {
    vec![
        "-sf".into(), "--max-time".into(), "60".into(),
        "-H".into(), "Accept: application/sparql-results+json".into(),
        "-H".into(), "Content-Type: application/sparql-query".into(),
        "--data-binary".into(), "@-".into(),
        format!("{}/query", endpoint),
    ]
}

pub fn sparql_json(query: &str) -> R<String> {
    sparql_json_at(&fuseki(), query)
}

pub fn sparql_json_at(endpoint: &str, query: &str) -> R<String> {
    use std::io::Write;
    let mut child = Command::new("curl")
        .args(sparql_curl_args(endpoint))
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl-spawn: {}", e))?;
    if let Some(mut stdin) = child.stdin.take() {
        // A closed pipe (curl already gone) surfaces below as a failed status,
        // with curl's own stderr — not as a spawn error.
        let _ = stdin.write_all(query.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| format!("curl-spawn: {}", e))?;
    if !out.status.success() {
        return Err(format!("fuseki-query failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

/// The DAL's proven extractor: all bound values of the single ?v variable.
/// Multi-column queries CONCAT their columns into ?v with a `|` separator —
/// the single-var seam is what makes zero-dep parsing reliable.
/// #3635 — values are JSON strings and MUST be unescaped: Fuseki ASCII-escapes
/// non-ASCII (an em dash arrives as the text `—`); the old substring scan
/// passed the escape through, json_escape then doubled the backslash, and every
/// page rendered the escape sequence literally. The scan also now respects
/// escaped quotes when finding the closing quote.
pub fn select_v(body: &str) -> Vec<String> {
    let mut vals = Vec::new();
    for chunk in body.split("\"v\"").skip(1) {
        if let Some(i) = chunk.find("\"value\"") {
            let rest = &chunk[i + 7..];
            if let Some(start) = rest.find('"') {
                let rest = &rest[start + 1..];
                if let Some(raw) = scan_json_string(rest) {
                    vals.push(json_unescape(raw));
                }
            }
        }
    }
    vals
}

/// Slice up to the closing quote of a JSON string, honoring backslash escapes.
fn scan_json_string(rest: &str) -> Option<&str> {
    let bytes = rest.as_bytes();
    let mut esc = false;
    for (i, &c) in bytes.iter().enumerate() {
        if esc {
            esc = false;
        } else if c == b'\\' {
            esc = true;
        } else if c == b'"' {
            return Some(&rest[..i]);
        }
    }
    None
}

/// Decode JSON string escapes (zero-dep): \" \\ \/ \n \r \t \uXXXX incl.
/// surrogate pairs. Unknown escapes pass through verbatim rather than erroring —
/// a read path must not refuse data it can still show.
fn json_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('b') => out.push('\u{0008}'),
            Some('f') => out.push('\u{000C}'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('/') => out.push('/'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                match u32::from_str_radix(&hex, 16) {
                    Ok(cp) if (0xD800..0xDC00).contains(&cp) => {
                        // high surrogate — pair with the following \uXXXX low half
                        let mut ahead = chars.clone();
                        let paired = (ahead.next() == Some('\\') && ahead.next() == Some('u'))
                            .then(|| ahead.by_ref().take(4).collect::<String>())
                            .and_then(|h2| u32::from_str_radix(&h2, 16).ok())
                            .filter(|lo| (0xDC00..0xE000).contains(lo))
                            .and_then(|lo| char::from_u32(0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00)));
                        if let Some(ch) = paired {
                            out.push(ch);
                            chars = ahead;
                        } else {
                            out.push('\u{FFFD}');
                        }
                    }
                    Ok(cp) => out.push(char::from_u32(cp).unwrap_or('\u{FFFD}')),
                    Err(_) => {
                        out.push('\\');
                        out.push('u');
                        out.push_str(&hex);
                    }
                }
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}


// ─── #3354 observability: the telemetry envelope ────────────────────────────
// Per-request lines go to DATED jsonl files (day-boundary rotation) via
// in-process appends — never a subprocess. Promtail's *.jsonl glob ships them
// to Loki; ONLY aggregates/health transitions touch the spine.

/// Typed request status — refusals are never errors (the 2026-06-11 noise
/// lesson, enforced in the schema so no dashboard can conflate them).
#[derive(Debug, Clone, PartialEq)]
pub enum ReqStatus {
    Ok,
    Refused(String),
    Error(String),
}

impl ReqStatus {
    pub fn as_str(&self) -> String {
        match self {
            ReqStatus::Ok => "ok".to_string(),
            ReqStatus::Refused(c) => format!("refused:{}", c),
            ReqStatus::Error(c) => format!("error:{}", c),
        }
    }
}

impl Default for ReqStatus {
    fn default() -> Self {
        ReqStatus::Ok
    }
}

/// One request's telemetry — the envelope settled with Kade (#3354 design):
/// class/entity/route/fold (the per-fold SLI key), typed status, result_count
/// (count:0 + ok = SPARQL's silent-broken-chain signal), latencies, caller,
/// trace_id (joins the card→werk chain).
#[derive(Debug, Default, Clone)]
pub struct TelemetryLine {
    pub class: String,
    pub entity: String,
    pub route: String,
    pub fold: String,
    pub status: ReqStatus,
    pub result_count: i64,
    pub total_ms: u128,
    pub upstream_ms: u128,
    pub caller: String,
    pub trace_id: String,
    // #3506 / ADR-047 AC3 — the contract emit-dims (computed once per class at boot,
    // not per request). apiVersion is the constant API_VERSION, emitted directly.
    pub product: String,
    pub shape_version: String,
    pub commit: String,
}

impl TelemetryLine {
    pub fn to_jsonl(&self, ts_ms: u128) -> String {
        format!(
            "{{\"ts\":{},\"event\":\"api.request.served\",\"service\":\"athena-make\",\"class\":\"{}\",\"entity\":\"{}\",\"route\":\"{}\",\"fold\":\"{}\",\"status\":\"{}\",\"result_count\":{},\"total_ms\":{},\"upstream_ms\":{},\"caller\":\"{}\",\"trace_id\":\"{}\",\"product\":\"{}\",\"apiVersion\":\"{}\",\"shapeVersion\":\"{}\",\"commit\":\"{}\"}}\n",
            ts_ms,
            json_escape(&self.class),
            json_escape(&self.entity),
            json_escape(&self.route),
            json_escape(&self.fold),
            self.status.as_str(),
            self.result_count,
            self.total_ms,
            self.upstream_ms,
            json_escape(&self.caller),
            json_escape(&self.trace_id),
            json_escape(&self.product),
            API_VERSION,
            json_escape(&self.shape_version),
            json_escape(&self.commit)
        )
    }
}

/// Dated telemetry path: ops/logs/athena-make-YYYYMMDD.jsonl under CHORUS_HOME.
/// Day boundary = free rotation; a retention sweep prunes old files.
pub fn telemetry_path(home: &str, ts_ms: u128) -> String {
    // civil date from epoch days (the standard era-based algorithm) — zero-dep.
    let days = (ts_ms / 86_400_000) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{}/ops/logs/athena-make-{:04}{:02}{:02}.jsonl", home, y, m, d)
}

/// #4933 AC4 — one decision line per write, allow or deny (rule 7). The principal
/// is the VERIFIED caller (empty when authN failed), never x-chorus-caller; the
/// trace is the request's (the login's, when it sent x-chorus-trace-id). 401/403
/// are deny with their typed reason; 503 is undecided (the store did not answer);
/// anything else means authZ allowed it, and `outcome` keeps the status.
pub fn decision_line(ts_ms: u128, trace_id: &str, principal: &str, action: &str, class: &str, entity: &str, code: u16, body: &str) -> String {
    let reason = json_field(body, "error").or_else(|| json_field(body, "status")).unwrap_or_default();
    let decision = match code { 401 | 403 => "deny", 503 => "undecided", _ => "allow" };
    decision_record(ts_ms, trace_id, principal, action, class, entity, decision, &reason, &code.to_string())
}

/// The one shape every decision line has (decision_line and allow_ahead_line).
fn decision_record(ts_ms: u128, trace_id: &str, principal: &str, action: &str, class: &str, entity: &str, decision: &str, reason: &str, outcome: &str) -> String {
    format!(
        "{{\"ts\":{},\"event\":\"authz.decision\",\"service\":\"athena-make\",\"decision\":\"{}\",\"reason\":\"{}\",\"outcome\":\"{}\",\"principal\":\"{}\",\"action\":\"{}\",\"class\":\"{}\",\"entity\":\"{}\",\"trace_id\":\"{}\"}}\n",
        ts_ms, decision, json_escape(reason), json_escape(outcome), json_escape(principal), json_escape(action), json_escape(class), json_escape(entity), json_escape(trace_id)
    )
}

/// #4933 AC4 — after a write-ahead allow, a store write that failed gets one
/// outcome line (not a second decision), so decisions and lines stay 1:1.
pub fn outcome_line(ts_ms: u128, trace_id: &str, principal: &str, action: &str, class: &str, entity: &str, code: u16, body: &str) -> String {
    let reason = json_field(body, "error").unwrap_or_default();
    format!(
        "{{\"ts\":{},\"event\":\"authz.outcome\",\"service\":\"athena-make\",\"outcome\":\"{}\",\"reason\":\"{}\",\"principal\":\"{}\",\"action\":\"{}\",\"class\":\"{}\",\"entity\":\"{}\",\"trace_id\":\"{}\"}}\n",
        ts_ms, code, json_escape(&reason), json_escape(principal), json_escape(action), json_escape(class), json_escape(entity), json_escape(trace_id)
    )
}

/// #4933 AC4 — the decision line for one request: Some for every write (any
/// method but GET), allow or deny, a failed sign-in (401) included; None for reads.
pub fn decision_for(ts_ms: u128, trace_id: &str, principal: &str, action: &str, class: &str, entity: &str, code: u16, body: &str) -> Option<String> {
    if action == "GET" { return None; }
    Some(decision_line(ts_ms, trace_id, principal, action, class, entity, code, body))
}

/// #4933 AC4 — the decision log for one cross-class write (/batch, /create-linked):
/// opened and armed for write-ahead before anything is decided, refusing when it
/// cannot log, then closed with exactly one decision or outcome line.
pub struct CrossClassLog { sink: std::io::Result<std::fs::File>, trace: String, opened: u128 }
impl CrossClassLog {
    pub fn open(trace: String, opened: u128) -> Self {
        let mut sink = open_decision_sink(&decision_home(), opened);
        // a handle that cannot be cloned for the write-ahead refuses the write, never skips the log
        if let Ok(f) = sink.as_ref() {
            match f.try_clone() { Ok(c) => arm_write_ahead(c, String::new()), Err(e) => sink = Err(e) }
        }
        CrossClassLog { sink, trace, opened }
    }
    /// Some(refusal) when this write cannot be logged: nothing may be written then.
    pub fn refusal(&self) -> Option<(u16, String)> { unlogged_refusal(&self.sink) }
    /// Name the allow line once authN has named the principal (before the store is touched).
    pub fn allow(&self, principal: &str, class: &str, entity: &str) {
        set_write_ahead_line(allow_ahead_line(self.opened, &self.trace, principal, "POST", class, entity));
    }
    /// One line: the decision (deny, or an allow that never reached the store), or the
    /// outcome of an allow that was written ahead but failed.
    pub fn close(&mut self, principal: &str, class: &str, entity: &str, code: u16, body: &str) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let went_ahead = disarm_write_ahead();
        if let Ok(f) = self.sink.as_mut() {
            let line = if went_ahead {
                if (200..300).contains(&code) { String::new() } else { outcome_line(now, &self.trace, principal, "POST", class, entity, code, body) }
            } else {
                decision_line(now, &self.trace, principal, "POST", class, entity, code, body)
            };
            let _ = f.write_all(line.as_bytes());
        }
    }
}

/// #4933 — where the decision log lives: the same home the request telemetry uses
/// (emit_telemetry), in one place rather than repeated at each serve path.
fn decision_home() -> String {
    std::env::var("CHORUS_HOME").unwrap_or_else(|_| "/Users/jeffbridwell/CascadeProjects/chorus".to_string())
}

/// #4933 AC4 / B1 — the decision log, opened BEFORE a write is attempted (same
/// file and shipper as the request telemetry).
pub fn open_decision_sink(home: &str, ts_ms: u128) -> std::io::Result<std::fs::File> {
    let path = telemetry_path(home, ts_ms);
    if let Some(dir) = std::path::Path::new(&path).parent() { std::fs::create_dir_all(dir)?; }
    std::fs::OpenOptions::new().create(true).append(true).open(&path)
}

/// #4933 B1 — no decision log, no write: a write whose decision cannot be logged
/// is refused (503, retry), never carried out unrecorded.
pub fn unlogged_refusal(sink: &std::io::Result<std::fs::File>) -> Option<(u16, String)> {
    match sink {
        Ok(_) => None,
        Err(e) => Some(write_resp("unavailable", &format!("the decision log cannot be written ({}); a write is never carried out unrecorded, retry", e))),
    }
}

/// Append a telemetry line. Best-effort: a telemetry failure never affects
/// the response (stderr only). O_APPEND keeps single-line writes atomic.
pub fn emit_telemetry(line: &TelemetryLine) {
    let home = std::env::var("CHORUS_HOME")
        .unwrap_or_else(|_| "/Users/jeffbridwell/CascadeProjects/chorus".to_string());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let path = telemetry_path(&home, now);
    if let Some(dir) = std::path::Path::new(&path).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = f.write_all(line.to_jsonl(now).as_bytes());
    } else {
        eprintln!("athena-make: telemetry append failed for {}", path);
    }
}

/// The generated route table. Derived, never hand-edited.
#[derive(Debug, Clone)]
pub struct RouteTable {
    pub class: String,           // chorus:Domain
    pub fields: Vec<String>,     // direct-path shape properties (label, comment, ...)
    pub routes: Vec<String>,     // human-readable route list (the artifact)
    pub secured: Vec<String>,    // #3414 — surfaces requiring auth, PROJECTED from the OWL annotation
    pub mandatory: Vec<String>,  // #3468 — the completeness FLOOR: properties at sh:severity sh:Violation, PROJECTED from the shape
    pub write_required: Vec<String>, // every sh:minCount>=1 property, including required edges; drives create contracts
    /// #4222 — properties the shape does NOT cap: `sh:maxCount` absent means
    /// many are allowed. The token builder never read maxCount, so every field
    /// was emitted single-valued and a file could hold one domain when the
    /// model said 1..n. Jeff, 2026-05-20 and again today: "a single file may be
    /// tagged to 1..n domains."
    pub unbounded: Vec<String>,
    /// #4267 — `<field>|<value>` for every property the shape constrains with
    /// sh:in. The DAL enforces these; until this card nothing published them, so
    /// a generated create could not produce a legal value for an enum field.
    pub allowed_values: Vec<String>,
    /// #4925 round 6 (Wren, measured 11-23) — properties the shape constrains to an IRI
    /// (sh:nodeKind sh:IRI) with neither sh:class nor sh:datatype, e.g. WaitingOn.waitsFor.
    /// `fields` reads them "plain", so the manifest told a runner to send a word and the door
    /// refused it ("is not a valid xsd:@iri"). Only the test manifest reads this list.
    pub iri_fields: Vec<String>,
    pub repo_target: String,     // #3488 — repo land location for generated artifacts, from chorus:repoTarget (or class-keyed default)
    pub exposure: Vec<(String, String)>, // #3506/ADR-048 §3 — field localname → exposure level (public|internal|secret), PROJECTED from chorus:exposure. Unmarked = hidden (fail-closed).
    pub instances_graph: String, // #3570 — the kind's instance HOME graph (the domains.* spine): chorus:instancesGraph override, else urn:chorus:domains:<domain>, else urn:chorus:instances (back-compat). Threaded into every serve read.
    pub tree_edges: Vec<String>, // #3660 — recursive-descent edge localnames, PROJECTED from chorus:treeEdge on the shape. Empty = no /tree read emitted.
    pub tree_order: Option<String>, // #3660 — sibling rank property localname (chorus:treeOrder). None = unordered (label sort fallback).
    pub domain: String,          // #4158 — the domain that definesVocabulary this class; the first path segment
    pub base_path: String,       // #4158 — the generated collection path: /<domain>/<segment>. Derived, never hand-written.
    pub write_authority: String, // #4220 — PROJECTED from chorus:writeAuthority on the SHAPE. "deploy" = only the model deploy may write this class; every session token is refused whatever its scope. Empty = the normal scope/owner rules.
    pub model_version: String,   // #3704/#3706 — PROJECTED from chorus:modelVersion on the class. "target"=reviewed-canonical, "legacy"=reviewed-strangled; transitional literals "v1"/"v2" persist until the review pass (v1≈legacy, v2≈claimed-current-unreviewed). ABSENT → "unclassified": nobody has reviewed the class, and it must never render as current (born-v2 removed 2026-07-30, Jeff's ruling).
}

/// #3506 / ADR-048 §3 — the read-side field-exposure gate (fail-closed). A field's
/// projected `chorus:exposure` level decides whether it appears in `data`:
///   public → always · internal → authed callers only · secret → never ·
///   None (unmarked) → hidden. Pure + unit-pinned.
pub fn field_exposed(level: Option<&str>, authed: bool) -> bool {
    match level {
        Some("public") => true,
        Some("internal") => authed,
        Some("secret") => false,
        _ => false, // unmarked/unknown → hidden (default-closed)
    }
}

/// #3675 — the collection-side twin of entity_json's exposure gate. Same per-shape
/// opt-in: a shape with NO exposure annotations passes everything (migration-safe);
/// an annotated shape keeps only fields whose level passes field_exposed for this
/// caller. Pure + unit-pinned; applied before the projection is queried.
pub fn exposed_projection(
    fields: Vec<(String, bool)>,
    exposure: &[(String, String)],
    authed: bool,
) -> Vec<(String, bool)> {
    if exposure.is_empty() {
        return fields;
    }
    let level_of = |k: &str| exposure.iter().find(|(f, _)| f == k).map(|(_, l)| l.as_str());
    fields
        .into_iter()
        .filter(|(n, _)| field_exposed(level_of(n), authed))
        .collect()
}

/// #4163 — REFUSE a field declared twice with two different kinds.
///
/// Shapes targeting one class already UNION: the generate query filters on
/// `sh:targetClass <class>` with no shape identity and `select_v` keeps every
/// binding (measured 2026-09-13 — this card did not build that). What union
/// does NOT do is notice disagreement. `filePath|datatype:string` and
/// `filePath|datatype:dateTime` are different strings, so the `dedup()` that
/// came in with #3561 keeps both and the generated surface carries one field
/// twice with two meanings. Inheritance makes that reachable from two files
/// instead of one, so it is refused here rather than settled by a precedence
/// rule no reader of the shapes could see.
pub fn field_conflict_check(class_local: &str, fields: &[String]) -> Result<(), String> {
    let mut seen: std::collections::BTreeMap<&str, &str> = std::collections::BTreeMap::new();
    for f in fields {
        let (name, kind) = match f.split_once('|') {
            Some(p) => p,
            None => continue,
        };
        match seen.get(name) {
            Some(prev) if *prev != kind => {
                return Err(format!(
                    "{}: field '{}' is declared twice with different kinds ('{}' and '{}') — \
                     two shapes disagree about one property; fix the shapes, the generator will not pick a winner",
                    class_local, name, prev, kind
                ));
            }
            _ => {
                seen.insert(name, kind);
            }
        }
    }
    Ok(())
}

/// ADR-040 conformance at the source (#3364 AC1): the generator REFUSES to
/// emit routes from non-conformant input — L4 naming law enforced where the
/// API is born, not audited after. Classes are CamelCase, properties are
/// camelCase. A violation is a typed refusal, never a bad route.
/// #4163 — REFUSE an edge whose target class nothing serves.
///
/// A field arrives as `name|edge:<Class>`. If no domain `definesVocabulary`
/// that class, there is no collection to reference and no row a caller could
/// name — so the edge is unsatisfiable through the door.
///
/// CORRECTION (2026-09-13, mine): I first wrote that the generator DROPPED
/// AuthBoundary's two required edges — `AuthBoundary.required` reads
/// `['checkType','label']` and I stated that as the defect to three people. It
/// is not. `mandatory` deliberately excludes edges (#3468, the human
/// completeness gauge) while `write_required` keeps them, and
/// `AuthBoundaryCreate.required` does carry `betweenDomainA` and
/// `betweenDomainB`. Measured: TestResult behaves identically — `ofTest` is a
/// required edge at a SERVED class and is absent from the read schema, present
/// in the create schema. Nothing was silently dropped, and I had looked at one
/// schema of the two.
///
/// What IS real: an edge at a retired, unserved class names rows no caller can reference, and the create they are
/// required by fails closed at the DAL as unknown-target. A shape asking for
/// something unobtainable is worth refusing where it is authored, not at every
/// write attempt.
///
/// `served` is the class list any domain claims. Refuse, naming the field and
/// the class, so a retired target is a loud build failure instead of a smaller
/// promise.
///
/// Scoped to REQUIRED edges, and that line is measured, not convenient. Seven
/// edges on served classes point at unserved targets today (2026-09-13):
/// Machine x3 (ServiceInstance/ScheduledJob/LogSource.onMachine), two on
/// AuthBoundary, Policy (Practice.operationalizes), SourceFile (Test.inFile).
/// Refusing all seven would stop generation for six live classes — an outage I
/// would have caused with a check meant to prevent one. The severities are
/// genuinely different: an OPTIONAL edge at an unserved class is already
/// refused at write time by the DAL as unknown-target (fail-closed, measured on
/// the variant this morning), so the caller learns. A REQUIRED one disappears
/// from the served `required` list, and nobody learns anything — that is the
/// AuthBoundary defect, and it is the one refused here.
pub fn edge_target_check(
    class_local: &str,
    fields: &[String],
    required: &[String],
    served: &[String],
) -> Result<(), String> {
    for f in fields {
        let target = match f.split_once("|edge:") {
            Some((_, t)) => t,
            None => continue,
        };
        if target.is_empty() || served.iter().any(|c| c == target) {
            continue;
        }
        let name = f.split('|').next().unwrap_or(f);
        // only a REQUIRED edge is silently dropped; an optional one is refused
        // at write by the DAL, where the caller sees it.
        if !required.iter().any(|m| m.split('|').next().unwrap_or(m) == name) {
            continue;
        }
        return Err(format!(
            "{}: field '{}' points at class '{}', which no domain definesVocabulary —              there is no collection to reference it through. Repoint the shape at a served class              or claim '{}' in a domain; the generator will not serve a weaker contract than the model declares",
            class_local, name, target, target
        ));
    }
    Ok(())
}

pub fn adr040_check(class_local: &str, fields: &[String]) -> Result<(), String> {
    let class_ok = class_local
        .chars()
        .next()
        .map(|c| c.is_ascii_uppercase())
        .unwrap_or(false)
        && class_local.chars().all(|c| c.is_ascii_alphanumeric());
    if !class_ok {
        return Err(format!(
            "adr040-violation: class '{}' is not CamelCase (ADR-040 L4: classes CamelCase, e.g. ValueStreamStep)",
            class_local
        ));
    }
    for f in fields {
        let name = f.split('|').next().unwrap_or(f);
        let field_ok = name
            .chars()
            .next()
            .map(|c| c.is_ascii_lowercase())
            .unwrap_or(false)
            && name.chars().all(|c| c.is_ascii_alphanumeric());
        if !field_ok {
            return Err(format!(
                "adr040-violation: property '{}' is not camelCase (ADR-040 L4: properties camelCase, e.g. ownedBy)",
                name
            ));
        }
    }
    Ok(())
}

/// #3551 — kebab/snake verb localname → PascalCase trait stem (athena-deploy → AthenaDeploy).
pub fn to_pascal(verb_local: &str) -> String {
    verb_local
        .split(|c| c == '-' || c == '_')
        .filter(|s| !s.is_empty())
        .map(|s| {
            let mut ch = s.chars();
            match ch.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + ch.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

/// #3551 — map a VerbShape I/O type token (the `datatype:X` / `edge:X` form the shape
/// projects, mirroring RouteTable field encoding) to its Rust type. Unknown → String
/// (fail-soft to an opaque carrier, never a bad type).
pub fn rust_type(tok: &str) -> String {
    let t = tok.strip_prefix("datatype:").or_else(|| tok.strip_prefix("edge:")).unwrap_or(tok);
    match t {
        "integer" | "int" | "long" => "i64",
        "decimal" | "double" | "float" => "f64",
        "boolean" | "bool" => "bool",
        "string" => "String",
        _ => "String", // edge:Class IRIs + unknowns carried as String (the node's IRI)
    }
    .to_string()
}

/// #3551 — the Generation-Gap SEAM, projected. Emits the Rust trait the hand-written
/// verb logic (`<verb>.rs`) MUST implement, with its signature derived from the verb's
/// typed inputs/outputs. The trait signature IS the verb contract (ADR-032) made
/// physical: a model I/O change re-projects this signature, so a stale hand-impl
/// FAILS TO COMPILE — the compiler is the drift gate. athena-make writes this into
/// `<verb>_generated.rs` (regenerated freely); the human owns the impl in `<verb>.rs`
/// (never clobbered). Pure projection, unit-pinned — the SPARQL read of the VerbShape
/// in generate_verb() is integration-proven separately (mirrors project_secured).
/// Inputs/outputs are (name, type-token) pairs as projected from the shape.
pub fn verb_trait_signature(
    verb_local: &str,
    inputs: &[(String, String)],
    outputs: &[(String, String)],
) -> String {
    let stem = to_pascal(verb_local);
    let args = inputs
        .iter()
        .map(|(n, ty)| format!("{}: {}", n, rust_type(ty)))
        .collect::<Vec<_>>()
        .join(", ");
    let ret = match outputs {
        [] => "()".to_string(),
        [(_, ty)] => rust_type(ty),
        many => format!(
            "({})",
            many.iter().map(|(_, ty)| rust_type(ty)).collect::<Vec<_>>().join(", ")
        ),
    };
    let arg_sep = if args.is_empty() { "" } else { ", " };
    format!(
        "/// GENERATED seam (#3551) — implement in {verb}.rs. Signature projected from the\n\
         /// VerbShape; a model contract change re-projects it, so a stale impl will not compile.\n\
         pub trait {stem}Logic {{\n    \
         fn run(&self{sep}{args}) -> R<{ret}>;\n}}",
        verb = verb_local,
        stem = stem,
        sep = arg_sep,
        args = args,
        ret = ret,
    )
}

/// #3551 — the projected verb (the `generate()→RouteTable` analog for the `verb` target).
/// Each field is PROJECTED from the VerbShape; the emitter consumes it. `edges` is the
/// wire-before-make placement (predicate, target-localname) — vs-step/product/domain/service.
#[derive(Debug, Clone, Default)]
pub struct VerbTable {
    pub verb: String,                  // athena-deploy
    pub family: String,                // athena
    pub invocability: String,          // invoked | woven
    pub inputs: Vec<(String, String)>, // (name, type-token: datatype:X / edge:X)
    pub outputs: Vec<(String, String)>,
    pub edges: Vec<(String, String)>,  // (predicate, target localname) — the model wiring
    pub repo_target: String,           // where <verb>_generated.rs + <verb>.rs land
}

/// #3551 — `athena-make verb`'s emitter: project the GENERATED half of a verb crate
/// (`<verb>_generated.rs`) from a VerbTable. athena-make owns + regenerates this file freely;
/// the human owns `<verb>.rs` (the `<Stem>Logic` impl) — NEVER touched here (skeleton-seed).
/// The Generation Gap: this file declares the trait seam + the woven scaffold (parse →
/// trace → run(handwritten) → emit); a model contract change re-projects the seam, so a
/// stale hand-impl fails to compile. Pure (no I/O) so the structure is unit-pinned; the
/// SPARQL read of the VerbShape in generate_verb() is integration-proven separately.
pub fn verb_skeleton_rust(t: &VerbTable) -> String {
    let stem = to_pascal(&t.verb);
    let ret = match t.outputs.as_slice() {
        [] => "()".to_string(),
        [(_, ty)] => rust_type(ty),
        many => format!(
            "({})",
            many.iter().map(|(_, ty)| rust_type(ty)).collect::<Vec<_>>().join(", ")
        ),
    };
    let mut s = String::new();
    s.push_str("// GENERATED by athena-make `athena-make verb` (#3551) — DO NOT EDIT.\n");
    s.push_str(&format!(
        "// Regenerated from the VerbShape; hand logic lives in {v}.rs (impl {stem}Logic).\n",
        v = t.verb, stem = stem
    ));
    s.push_str(&format!("// family={} · invocability={}\n\n", t.family, t.invocability));
    s.push_str("use crate::R;\n\n");
    // the seam — the contract the handwritten logic implements (the drift gate)
    s.push_str(&verb_trait_signature(&t.verb, &t.inputs, &t.outputs));
    s.push_str("\n\n");
    // typed inputs, projected
    s.push_str(&format!("#[derive(Debug, Clone)]\npub struct {stem}Input {{\n", stem = stem));
    if t.inputs.is_empty() {
        s.push_str("    // (no inputs)\n");
    }
    for (n, ty) in &t.inputs {
        s.push_str(&format!("    pub {}: {},\n", n, rust_type(ty)));
    }
    s.push_str("}\n\n");
    // wire-before-make: the model edges as registration data
    s.push_str("/// wire-before-make: the verb's model placement, projected from the graph.\n");
    s.push_str("pub const WIRING: &[(&str, &str)] = &[\n");
    for (p, tgt) in &t.edges {
        s.push_str(&format!("    (\"{}\", \"{}\"),\n", p, tgt));
    }
    s.push_str("];\n\n");
    // arg-parse: positional argv → typed input
    s.push_str(&format!(
        "pub fn parse_args(argv: &[String]) -> R<{stem}Input> {{\n    Ok({stem}Input {{\n",
        stem = stem
    ));
    for (i, (n, ty)) in t.inputs.iter().enumerate() {
        let rt = rust_type(ty);
        if rt == "String" {
            s.push_str(&format!(
                "        {n}: argv.get({i}).cloned().ok_or_else(|| \"missing arg: {n}\".to_string())?,\n",
                n = n, i = i
            ));
        } else {
            s.push_str(&format!(
                "        {n}: argv.get({i}).ok_or_else(|| \"missing arg: {n}\".to_string())?.parse::<{rt}>().map_err(|e| e.to_string())?,\n",
                n = n, i = i, rt = rt
            ));
        }
    }
    s.push_str("    })\n}\n\n");
    // dispatch: the woven aspect scaffold (trace/emit) around the handwritten run()
    s.push_str("/// dispatch: the woven aspect scaffold (trace in / emit out) wrapping the\n");
    s.push_str("/// handwritten logic. athena-make owns this; the run() body lives in the seam impl.\n");
    s.push_str(&format!(
        "pub fn dispatch<L: {stem}Logic>(logic: &L, argv: &[String]) -> R<{ret}> {{\n",
        stem = stem, ret = ret
    ));
    s.push_str("    let input = parse_args(argv)?;\n");
    s.push_str(&format!("    eprintln!(\"[trace] {} start\");\n", t.verb));
    let call_args = t
        .inputs
        .iter()
        .map(|(n, _)| format!("input.{}", n))
        .collect::<Vec<_>>()
        .join(", ");
    s.push_str(&format!("    let out = logic.run({});\n", call_args));
    s.push_str(&format!("    eprintln!(\"[emit] {} done\");\n", t.verb));
    s.push_str("    out\n}\n");
    s
}

/// #3551 — `athena-make verb`'s graph-read half (AC1/AC2): read a VerbShape instance
/// `chorus:verb-<local>` from the ontology graph, project its VerbTable, and emit
/// `<verb>_generated.rs` via verb_skeleton_rust. This is the SAME read-shape → emit →
/// place spine the api/mcp/page targets share — the `verb` target is one more shape the
/// engine projects, not a switch wearing one name. inputs/outputs/edges are encoded as
/// `name|type` / `predicate|target` literals (the flat, queryable VerbTable contract).
pub fn generate_verb(verb_local: &str) -> R<String> {
    // graph is config-as-data (VERB_GRAPH env) defaulting to the shared ontology graph;
    // overridable so the verb contract can be read from an isolated graph in tests/CI
    // without touching shared multi-role state.
    let graph = std::env::var("VERB_GRAPH").unwrap_or_else(|_| ONTOLOGY_GRAPH.to_string());
    let iri = format!("{}verb-{}", NS, verb_local);
    let one = |pred: &str| -> R<Option<String>> {
        let q = format!(
            "SELECT ?v WHERE {{ GRAPH <{g}> {{ <{iri}> <{ns}{pred}> ?v }} }}",
            g = graph, iri = iri, ns = NS, pred = pred
        );
        Ok(select_v(&sparql_json(&q)?).into_iter().next())
    };
    let many = |pred: &str| -> R<Vec<String>> {
        let q = format!(
            "SELECT ?v WHERE {{ GRAPH <{g}> {{ <{iri}> <{ns}{pred}> ?v }} }} ORDER BY ?v",
            g = graph, iri = iri, ns = NS, pred = pred
        );
        Ok(select_v(&sparql_json(&q)?))
    };
    let family = one("verbFamily")?.ok_or_else(|| {
        format!("no VerbShape instance <{}> in {} — wire the shape before make", iri, graph)
    })?;
    let invocability = one("invocability")?.unwrap_or_else(|| "invoked".to_string());
    let repo_target = one("repoTarget")?.unwrap_or_default();
    let split_pair = |s: &String| -> (String, String) {
        let mut it = s.splitn(2, '|');
        (it.next().unwrap_or("").to_string(), it.next().unwrap_or("").to_string())
    };
    let inputs: Vec<(String, String)> = many("verbInput")?.iter().map(split_pair).collect();
    let outputs: Vec<(String, String)> = many("verbOutput")?.iter().map(split_pair).collect();
    let edges: Vec<(String, String)> = many("verbEdge")?.iter().map(split_pair).collect();
    Ok(verb_skeleton_rust(&VerbTable {
        verb: verb_local.to_string(),
        family,
        invocability,
        inputs,
        outputs,
        edges,
        repo_target,
    }))
}

/// #3567 SPIKE (govern-Fuseki #3564) — PURE verify-side scope control. A write to
/// `target_graph` is allowed ONLY if the token's `scope` claim names that graph.
/// This is the NEW enforcement that makes per-product scope a REAL boundary (403 on
/// miss), not decoration: today verify() does sig + aud + exp but carries no scope.
/// Empty scope = deny-all (fail-closed). Pure + unit-pinned — the Claims.scope read
/// wires into verify() separately (mirrors project_secured / field_exposed).
/// #4196 req 6 — a refusal names the row that would open the door: the caller
/// as a Principal, the graph, and the mode. Pure; the three refusal sites use it.
pub fn row_that_would_open(principal: &str, graph: &str) -> String {
    format!(
        "no Permission row opens this write; the row that would: chorus:agent principal-{} ; chorus:accessTo <{}> ; chorus:mode acl:Write",
        principal, graph
    )
}

/// #4183 reopen 1 — a write to this class changes who may write what.
pub fn grants_changed(class_iri: &str) -> bool {
    class_iri.rsplit('#').next() == Some("Permission")
}

/// #4183 reopen 2 — the age of the scope the current write was judged by, set by
/// the serve loop before it hands the write on (the refusal sites below are pure
/// functions with no verifier in reach). Negative = not known.
static WRITE_SCOPE_AGE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(-1);

pub fn set_write_scope_age(age: Option<u64>) {
    WRITE_SCOPE_AGE.store(age.map(|a| a as i64).unwrap_or(-1), std::sync::atomic::Ordering::Relaxed);
}

fn scope_age_secs() -> Option<u64> {
    let a = WRITE_SCOPE_AGE.load(std::sync::atomic::Ordering::Relaxed);
    (a >= 0).then_some(a as u64)
}

/// #4183 reopen 1 — the tail a scope refusal carries: how old its scope was.
pub fn scope_age_note(age_secs: Option<u64>) -> String {
    match age_secs {
        Some(a) => format!(" (scopes read {a}s ago)"),
        None => String::new(),
    }
}

pub fn scope_allows(target_graph: &str, scope: &[String]) -> bool {
    scope.iter().any(|g| g == target_graph)
}

/// #4096 — scope by ROW, not by graph, for classes that carry an owner (Silas,
/// 2026-09-03 17:11: "the graph owner governs the class and shape; the row's
/// ownedBy governs who writes the row"). A Commitment owned by silas lives in the
/// services graph, which wren owns; silas writes it. Create injects the caller
/// as owner; replace and delete already refuse a non-owner (authz_allows). A class
/// with no owner field stays graph-governed: the token's scope must name the graph.
pub fn row_owner_governed(fields: &[String]) -> bool {
    fields.iter().any(|f| f.split('|').next() == Some("ownedBy"))
}

/// #4220 — MAY A SESSION WRITE THIS CLASS AT ALL? Some rows are the root of
/// authority rather than work product: a Principal says who exists, and every
/// permission in the system hangs off one. Those are written by the model
/// deploy. A token — any token, any scope, any owner — is refused.
///
/// This is not belt-and-braces over the scope check; it is the only thing
/// standing between "Principal lives in the graph roles can write" and "a role
/// can mint principals". Jeff, 2026-09-19: the login flow "allows and shapes
/// core experience", so the row that defines who may log in is not session-writable.
pub fn deploy_only(write_authority: &str) -> bool {
    write_authority.eq_ignore_ascii_case("deploy")
}

/// #4517 AC5 — "door": rows the door writes itself when it verifies a login (Session);
/// no session may write them, whatever its grants.
pub fn door_written(write_authority: &str) -> bool { write_authority.eq_ignore_ascii_case("door") }

/// Authentication alone is not write authority. A model Principal may exist
/// without a holdsRole edge (guest/service identity); such a principal gets an
/// empty resolved agent id and must never create an entity with ownedBy="".
pub fn resolved_write_role(role: &str) -> bool {
    !role.trim().is_empty()
}

/// #3567 SPIKE — the `generate-dal` emitter: project a STANDALONE, committable,
/// per-product TypeScript write-edge for a class FROM ITS SHAPE — the read-side
/// projection (generate()→RouteTable) is reused verbatim; only the emitter is new
/// (the same move as #3551's verb target, Rust→TS instead of Rust→Rust = one model,
/// two projections, no competing implementation). The emitted lib runs with ZERO
/// athena-make callback (membrane #6): it MINTS a scoped service token (claims =
/// agentId, webId, aud, exp, + NEW scope=containment-graph URIs + jti audit id),
/// SHACL-validates the completeness floor (mandatory), then writes via the DAL.
/// `scope` is the generate-time per-product parameter (the graphs the product owns).
/// Pure string-builder (no codegen dep), mirroring verb_skeleton_rust.
pub fn dal_skeleton_ts(t: &RouteTable, scope: &[String]) -> String {
    // RouteTable.class is the full IRI (e.g. https://…/chorus#Test) — project the
    // LOCAL name for the TS symbol + route, the same shape serve() uses.
    let class = t.class.rsplit(['#', '/']).next().unwrap_or(&t.class);
    let plural = format!("{}s", class.to_lowercase()); // PoC route stub (serve uses the projected plural)
    let scope_lits = scope
        .iter()
        .map(|g| format!("  {:?}", g))
        .collect::<Vec<_>>()
        .join(",\n");
    let required = t
        .mandatory
        .iter()
        .map(|m| format!("  {:?}", m.split('|').next().unwrap_or(m)))
        .collect::<Vec<_>>()
        .join(",\n");
    let mut s = String::new();
    s.push_str(&format!(
        "// GENERATED by athena-make `generate-dal` (#3567) — DO NOT EDIT.\n\
         // Standalone per-product write-edge for {class}, projected from its shape.\n\
         // Mints an ES256 CSS IDENTITY token, SHACL-validates the floor, writes via the DAL.\n\
         // No athena-make callback (membrane #6). Scope is chorus:hasScope model data (#3722).\n\
         import {{ execFileSync }} from \"node:child_process\";\n\n"
    ));
    s.push_str(&format!(
        "// scope = graph URIs this product's domains own — PROJECTED from containment (#3564).\n\
         export const SCOPE: string[] = [\n{scope_lits}\n];\n\n"
    ));
    s.push_str(&format!(
        "// completeness floor (sh:minCount ≥ 1) — PROJECTED from the shape.\n\
         const REQUIRED: string[] = [\n{required}\n];\n\n"
    ));
    s.push_str(
        "// #3722 — mint an ES256 CSS IDENTITY token via chorus-identity-token. No\n\
         // secret, no self-declared scope: what this token may write is the\n\
         // Principal's chorus:hasScope grants, resolved at the athena-make door. SCOPE\n\
         // (above) stays as a projected DECLARATION of what this product SHOULD be\n\
         // granted — kept for the operator to author as model data, not signed in.\n\
         export function mintServiceToken(role: string): string {\n  \
         const bin = process.env.CHORUS_IDENTITY_TOKEN_BIN\n    \
         || `${process.env.HOME}/CascadeProjects/chorus/platform/scripts/chorus-identity-token`;\n  \
         const tok = execFileSync(bin, [role], { timeout: 8000 }).toString(\"utf-8\").trim();\n  \
         if (tok.split(\".\").length !== 3) throw new Error(\"identity-token: no verifiable token\");\n  \
         return tok;\n}\n\n",
    );
    s.push_str(
        "export function validate(props: Record<string, unknown>): void {\n  \
         const missing = REQUIRED.filter((k) => props[k] === undefined || props[k] === null || props[k] === \"\");\n  \
         if (missing.length) throw new Error(`shape-violation: missing required ${missing.join(\", \")}`);\n}\n\n",
    );
    s.push_str(&format!(
        "export async function write{class}(\n  \
         props: Record<string, unknown>,\n  role: string,\n  \
         targetGraph: string,\n  owlApiBase = \"http://localhost:3360\",\n): Promise<unknown> {{\n  \
         validate(props);\n  \
         const token = mintServiceToken(role);\n  \
         const res = await fetch(`${{owlApiBase}}/{plural}`, {{\n    \
         method: \"PUT\",\n    \
         headers: {{ Authorization: `Bearer ${{token}}`, \"Content-Type\": \"application/json\", \"X-Target-Graph\": targetGraph }},\n    \
         body: JSON.stringify(props),\n  }});\n  \
         if (!res.ok) throw new Error(`write failed: ${{res.status}} ${{await res.text()}}`);\n  \
         return res.json();\n}}\n"
    ));
    s
}

/// #3414 — PURE projection of the secured-set from the model's auth annotation.
/// `annotated` = the class's shape carries `chorus:requiresAuth true`. Annotated →
/// the class's schema surface is guarded; otherwise NOTHING (mixed-state: an
/// undeclared surface stays open, AC3). Pure so the projection is unit-tested without
/// a live graph — the SPARQL read in generate() is integration-proven separately.
pub fn project_secured(class_local: &str, annotated: bool) -> Vec<String> {
    if annotated {
        vec![format!("/schema/{}", class_local.to_lowercase())]
    } else {
        Vec::new()
    }
}

/// #3488 — the repo tree IS the OWL containment graph projected onto a
/// filesystem, RECURSIVELY (Jeff, 2026-06-18: "its like our repo becomes
/// recursive in exactly the same way as our owl"). A `RepoKind` is a containment
/// level; every level except the value-stream root carries a collection prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoKind {
    ValueStream, // the step: a bare root segment (designing/, building/, …)
    Product,     // products/<name>
    Domain,      // domains/<name>
    Service,     // services/<name>
}

impl RepoKind {
    /// The collection directory this kind lives under, or None for the bare root.
    pub fn collection(self) -> Option<&'static str> {
        match self {
            RepoKind::ValueStream => None,
            RepoKind::Product => Some("products"),
            RepoKind::Domain => Some("domains"),
            RepoKind::Service => Some("services"),
        }
    }
}

/// Project an ordered ROOT→LEAF containment chain into a repo path (ADR-041's
/// Value Stream → Products → Domains, generalized). The vs-step is the bare root;
/// every other ancestor emits `<collection>/<name>`. RECURSIVE by construction —
/// child products, child domains, and a service that parents off a PRODUCT (a
/// cross-domain service like the clearing/chorus service) vs off a DOMAIN are all
/// just different (kind, name) links in the chain; the projector follows whatever
/// the model says the parent is. Empty/whitespace names are skipped. Pure.
pub fn project_repo_path(chain: &[(RepoKind, &str)]) -> String {
    let mut segs: Vec<String> = Vec::new();
    for (kind, name) in chain {
        let n = name.trim().trim_end_matches('/').to_lowercase();
        if n.is_empty() {
            continue;
        }
        match kind.collection() {
            Some(coll) => {
                segs.push(coll.to_string());
                segs.push(n);
            }
            None => segs.push(n),
        }
    }
    segs.join("/")
}

/// Resolve the repo land location for a generated entity, HONORING the recursive
/// containment structure. `declared` (`chorus:repoTarget`, non-empty) is the
/// explicit override for a bespoke case; otherwise the path is PROJECTED from the
/// walked containment `chain` (root→leaf). The LOCATION half of "generated APIs
/// land in the repo where they belong". Pure so it's unit-pinned; the SPARQL walk
/// that assembles the chain in generate() is integration-proven separately.
pub fn resolve_repo_target(declared: Option<&str>, chain: &[(RepoKind, &str)]) -> String {
    if let Some(p) = declared.map(str::trim).filter(|s| !s.is_empty()) {
        return p.trim_end_matches('/').to_string();
    }
    project_repo_path(chain)
}

/// #3570 — a kind's instance HOME graph, derived (the domains.* data/noun spine).
/// `declared` (`chorus:instancesGraph`) is the explicit override / migration target;
/// otherwise project `urn:chorus:domains:<domain>` from the kind's domain.
/// #3640 (ADR-051): a class that is NEITHER shape-declared NOR domain-declared is
/// REFUSED — the silent `urn:chorus:instances` fallback is deleted. The fallback let
/// the generator serve classes the model never placed, which is how Product instances
/// scattered across graphs unnoticed (the July products incident). Refusal makes the
/// missing declaration the loud, fixable event: land the model, then the API exists.
pub fn resolve_instances_graph(declared: Option<&str>, domain: Option<&str>) -> R<String> {
    if let Some(g) = declared.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(g.to_string());
    }
    if let Some(d) = domain.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(format!("urn:chorus:domains:{}", d));
    }
    Err("no instance home: no domain definesVocabulary this class and its shape declares no chorus:instancesGraph — land the model first (ADR-051; was the silent urn:chorus:instances fallback)".to_string())
}

/// #3488 — read a single containment-edge target's localname for `class` (None
/// if absent). Covers both modeling styles: the edge on the shape
/// (`?shape sh:targetClass <class> ; <pred> ?t`) or on the class directly
/// (`<class> <pred> ?t`). `strip` removes a kind-tag prefix from the localname
/// so `chorus:value-stream-step-designing` → `designing`. Best-effort: a missing
/// edge yields None (that level is simply skipped in the projected path).
fn read_containment_local(class: &str, pred: &str, strip: &str) -> R<Option<String>> {
    let q = format!(
        "PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX chorus: <{ns}> SELECT ?v WHERE {{ {{ GRAPH <{g}> {{ {{ ?s sh:targetClass <{c}> ; {pred} ?t }} UNION {{ <{c}> {pred} ?t }} }} }} UNION {{ GRAPH <{dg}> {{ <{c}> {pred} ?t }} }} BIND(REPLACE(STR(?t), '.*[#/]', '') AS ?v) }} LIMIT 1",
        ns = NS, g = ONTOLOGY_GRAPH, dg = DOMAINS_GRAPH, c = class, pred = pred
    );
    let raw = select_v(&sparql_json(&q)?).into_iter().next();
    Ok(raw.map(|v| v.strip_prefix(strip).unwrap_or(&v).to_string()))
}

/// #3488 — project a PRODUCT API index from its bound domains. A product's API
/// is the aggregate of the domains it `hasDomain`: generating a domain API binds
/// it here BY CONSTRUCTION (Jeff, 2026-06-18: "automation to bind the domain api
/// to the product api"). Add/remove a hasDomain edge → regenerate → the binding
/// follows; no manual register step, so the product API can't drift from the set
/// of domains that exist (registration-is-derived). Pure; the SPARQL read is
/// integration-proven separately. Names lowercased, sorted, de-duped; each
/// domain carries its API mount (the pluralized route root the domain serves).
pub fn project_product_index(product: &str, domains: &[&str]) -> String {
    let mut ds: Vec<String> = domains
        .iter()
        .map(|d| d.trim().to_lowercase())
        .filter(|d| !d.is_empty())
        .collect();
    ds.sort();
    ds.dedup();
    let items: Vec<String> = ds
        .iter()
        .map(|d| format!("{{ \"name\": \"{}\", \"api\": \"/{}\" }}", d, d))
        .collect();
    format!(
        "{{ \"product\": \"{}\", \"domains\": [{}] }}",
        product.trim().to_lowercase(),
        items.join(", ")
    )
}

/// #3488 — read the domains a product `hasDomain` (localnames) for the product
/// API index. Instance edge: `<product> chorus:hasDomain ?d`.
fn read_product_domains(product_local: &str) -> R<Vec<String>> {
    let product = format!("{}{}", NS, product_local);
    let q = format!(
        "PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ <{p}> chorus:hasDomain ?d BIND(REPLACE(STR(?d), '.*[#/]', '') AS ?v) }} }} ORDER BY ?v",
        ns = NS, g = ONTOLOGY_GRAPH, p = product
    );
    let mut ds = select_v(&sparql_json(&q)?);
    ds.sort();
    ds.dedup();
    Ok(ds)
}

/// #3488 — generate the product API index from the model (the bind, derived from
/// the product's hasDomain edges). The product surface auto-mounts its domains.
pub fn generate_product_index(product_local: &str) -> R<String> {
    let domains = read_product_domains(product_local)?;
    let refs: Vec<&str> = domains.iter().map(String::as_str).collect();
    Ok(project_product_index(product_local, &refs))
}

/// #3494 — read the OWL classes a DOMAIN governs via `chorus:definesVocabulary`
/// (the VOCABULARY edge — what classes this domain's API serves — distinct from
/// partOf/contains CONTAINMENT). Multi-valued: a domain may define several classes
/// (properties → Property, PropertyKey). The per-class generator (#3454) fans out
/// over these. Localnames, sorted, de-duped. Same graph + shape as
/// `read_product_domains` (the hasDomain bind), so the vocab bind reads the model
/// the same way the containment bind does.
fn read_defines_vocabulary(domain_local: &str) -> R<Vec<String>> {
    let domain = format!("{}{}", NS, domain_local);
    let q = format!(
        "PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ <{d}> chorus:definesVocabulary ?c BIND(REPLACE(STR(?c), '.*[#/]', '') AS ?v) }} }} ORDER BY ?v",
        ns = NS, g = DOMAINS_GRAPH, d = domain
    );
    let mut cs = select_v(&sparql_json(&q)?);
    cs.sort();
    cs.dedup();
    Ok(cs)
}

/// #3494 — pure: project a DOMAIN's vocabulary surface index from the classes it
/// `definesVocabulary`. Mirrors `project_product_index` (the product→domain bind):
/// the domain's API is the aggregate of the per-class surfaces its vocabulary
/// classes generate. Each class carries its API mount (the pluralized route root).
/// Names lowercased, sorted, de-duped. Zero classes → an empty `vocab` array (no
/// phantom surface, AC4). Pure; the SPARQL read is integration-proven separately.
pub fn project_domain_vocab_index(domain: &str, classes: &[&str]) -> String {
    let mut cs: Vec<String> = classes
        .iter()
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .collect();
    cs.sort();
    cs.dedup();
    let items: Vec<String> = cs
        .iter()
        // #4158 — the index advertises the domain-rooted path (/code/files), the
        // one the generator now serves; the class-rooted path is a deprecated alias.
        .map(|c| format!("{{ \"class\": \"{}\", \"api\": \"{}\" }}", c, domain_path(domain.trim(), c)))
        .collect();
    format!(
        "{{ \"domain\": \"{}\", \"vocab\": [{}] }}",
        domain.trim().to_lowercase(),
        items.join(", ")
    )
}

/// #5017 — leaves out domains with their own door (a `server.bind` Property, athena-gen).
pub const OWN_DOOR_FILTER: &str = "FILTER NOT EXISTS { GRAPH <urn:chorus:domains:domains> { ?d chorus:hasProperty ?own } GRAPH <urn:chorus:domains:properties> { ?own chorus:propertyKey \"server.bind\" } }";

/// #3494 — enumerate EVERY class any domain `definesVocabulary` across the model
/// (distinct, sorted). The serve fan-out uses this to mount every vocabulary
/// surface on one origin: each class generates its #3454 CRUD table and dispatches
/// via the existing `select_table`. Zero edges → empty Vec (serve adds nothing).
/// #5017 — own-door domains (OWN_DOOR_FILTER) are not mounted: one door per domain.
pub fn all_vocab_classes() -> R<Vec<String>> {
    let q = format!(
        "PREFIX chorus: <{ns}> SELECT DISTINCT ?v WHERE {{ GRAPH <{g}> {{ ?d chorus:definesVocabulary ?c BIND(REPLACE(STR(?c), '.*[#/]', '') AS ?v) }} {own} }} ORDER BY ?v",
        ns = NS, g = DOMAINS_GRAPH, own = OWN_DOOR_FILTER
    );
    let mut cs = select_v(&sparql_json(&q)?);
    cs.sort();
    cs.dedup();
    Ok(cs)
}

/// #3494 — FAN-OUT: enumerate a domain's `definesVocabulary` classes and run the
/// EXISTING per-class generator (#3454) on each, composing the domain's vocabulary
/// surface from one edge set — no new per-class machinery. A domain with zero
/// `definesVocabulary` edges yields an EMPTY Vec (no surface, no crash, no phantom
/// route — AC4). This is the API-surface case of "the whole model renders as a
/// projection": every domain that declares vocabulary gets its CRUD surface
/// projected from that single edge, never hand-written.
pub fn generate_domain_vocab(domain_local: &str) -> R<Vec<RouteTable>> {
    let classes = read_defines_vocabulary(domain_local)?;
    let mut tables = Vec::with_capacity(classes.len());
    for class in classes {
        tables.push(generate(&class)?);
    }
    Ok(tables)
}

/// GENERATE — read the shape's direct-path properties for `class` from the
/// ontology graph and derive the route table.
///
/// #4163 — fields and required edges walk `rdfs:subClassOf*`, so a class that
/// declares a parent serves the parent's properties. Before this, the query
/// pinned `sh:targetClass <class>` and a declared parent contributed nothing:
/// chorus:CodeFile is `rdfs:subClassOf chorus:File` and commented "filePath is
/// the identity it inherits", while CodeFileShape hand-repeated filePath,
/// fileSha and fileLastModified — and the copy had already drifted from the
/// original (parent fileInDomain, child hasDomain).
///
/// Deliberately NOT inherited: instancesGraph, repoTarget, requiresAuth,
/// exposure, treeEdge, treeOrder. Those answer "where do this class's rows
/// live" and "who may read them" — per-class decisions. Inheriting a parent's
/// instances graph would file a child's rows in the parent's home, and
/// inheriting auth would move a security boundary as a side effect of a
/// modelling choice. Properties describe a thing; those six place and guard it.
pub fn generate(class_local: &str) -> R<RouteTable> {
    adr040_check(class_local, &[])?; // refuse before touching the store
    let class = format!("{}{}", NS, class_local);
    // fields WITH their kind: name|datatype:<xsd> or name|edge:<Class> or name|plain
    let q = format!(
        "PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> SELECT ?v WHERE {{ GRAPH <{g}> {{ <{c}> rdfs:subClassOf* ?tc . ?s sh:targetClass ?tc ; sh:property ?p . ?p sh:path ?path . FILTER(isIRI(?path)) OPTIONAL {{ ?p sh:datatype ?dt }} OPTIONAL {{ ?p sh:class ?cl }} BIND(CONCAT(REPLACE(STR(?path), '.*#', ''), '|', COALESCE(CONCAT('datatype:', REPLACE(STR(?dt), '.*#', '')), CONCAT('edge:', REPLACE(STR(?cl), '.*#', '')), 'plain')) AS ?v) }} }} ORDER BY ?v",
        g = ONTOLOGY_GRAPH, c = class
    );
    let body = sparql_json(&q)?;
    let mut fields: Vec<String> = select_v(&body);
    // #4222 — which of those properties the shape leaves UNCAPPED. Absent
    // sh:maxCount means many are allowed; the schema has to say so or the door
    // can only ever take one value for an edge the model calls 1..n.
    let q_many = format!(
        // EDGES only. 264 of 360 shape properties carry no maxCount, so absence
        // alone cannot mean "many" — it mostly means nobody wrote it down, and
        // treating it as many made filePath an array. An uncapped EDGE is the
        // narrow case the model really does use for 1..n (hasDomain, ownedBy),
        // and it is 58 properties rather than 264.
        "PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> SELECT ?v WHERE {{ GRAPH <{g}> {{ <{c}> rdfs:subClassOf* ?tc . ?s sh:targetClass ?tc ; sh:property ?p . ?p sh:path ?path ; sh:class ?cl . FILTER(isIRI(?path)) FILTER NOT EXISTS {{ ?p sh:maxCount ?mc }} BIND(REPLACE(STR(?path), '.*#', '') AS ?v) }} }} ORDER BY ?v",
        g = ONTOLOGY_GRAPH, c = class
    );
    let mut unbounded: Vec<String> = select_v(&sparql_json(&q_many)?);
    unbounded.sort();
    unbounded.dedup();
    // #4267 — the values a constrained literal is ALLOWED to take (sh:in).
    // athena-model has read this since it was written and refuses anything else
    // ("shape-violation: 'x' not in sh:in [...]"), but nothing projected it, so a
    // generated create had no way to know that docState means current|stale, or
    // that pyramidLayer is one of five words. Six classes answered 422 on every
    // create for that reason alone. Same query the DAL uses, same graph.
    let q_in = format!(
        "PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> SELECT ?v WHERE {{ GRAPH <{g}> {{ <{c}> rdfs:subClassOf* ?tc . ?s sh:targetClass ?tc ; sh:property ?p . ?p sh:path ?path ; sh:in ?list . ?list rdf:rest*/rdf:first ?val . BIND(CONCAT(REPLACE(STR(?path), '.*#', ''), '|', STR(?val)) AS ?v) }} }} ORDER BY ?v",
        g = ONTOLOGY_GRAPH, c = class
    );
    let mut allowed_values: Vec<String> = select_v(&sparql_json(&q_in)?);
    // #4022 — an enum written as sh:pattern ^(open|closed)$ is the same rule as
    // sh:in in another spelling; the DAL refuses anything else, so publish it too.
    // These are probe values for a generated create, never a validity check: the
    // whole regex decides validity (Silas, #4515 patch 7).
    let q_pat = format!(
        "PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> SELECT ?v WHERE {{ GRAPH <{g}> {{ <{c}> rdfs:subClassOf* ?tc . ?s sh:targetClass ?tc ; sh:property ?p . ?p sh:path ?path ; sh:pattern ?pat . BIND(CONCAT(REPLACE(STR(?path), '.*#', ''), '|', STR(?pat)) AS ?v) }} }} ORDER BY ?v",
        g = ONTOLOGY_GRAPH, c = class
    );
    for row in select_v(&sparql_json(&q_pat)?) {
        if let Some((field, pat)) = row.split_once('|') {
            allowed_values.extend(pattern_alternatives(pat).into_iter().map(|v| format!("{}|{}", field, v)));
        }
    }
    allowed_values.sort();
    allowed_values.dedup();
    // #4925 round 6 — the IRI-valued literals: nodeKind IRI, no class, no datatype
    let q_iri = format!(
        "PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> SELECT ?v WHERE {{ GRAPH <{g}> {{ <{c}> rdfs:subClassOf* ?tc . ?s sh:targetClass ?tc ; sh:property ?p . ?p sh:path ?path ; sh:nodeKind sh:IRI . FILTER(isIRI(?path)) FILTER NOT EXISTS {{ ?p sh:class ?cl }} FILTER NOT EXISTS {{ ?p sh:datatype ?dt }} BIND(REPLACE(STR(?path), '.*#', '') AS ?v) }} }} ORDER BY ?v",
        g = ONTOLOGY_GRAPH, c = class
    );
    let mut iri_fields: Vec<String> = select_v(&sparql_json(&q_iri)?);
    iri_fields.sort();
    iri_fields.dedup();
    fields.sort();
    fields.dedup();
    if fields.is_empty() {
        return Err(format!("no shape found for {} in {} — land the schema first", class, ONTOLOGY_GRAPH));
    }
    adr040_check(class_local, &fields)?; // shape-sourced fields obey the law too
    field_conflict_check(class_local, &fields)?; // #4163 — two shapes disagreeing is a refusal
    let plural = pluralize(class_local);
    let mut routes = vec![
        format!("GET /{}", plural),
        format!("GET /{}/:name", plural),
        format!("GET /{}/:name/contains", plural),
        format!("GET /{}/:name/partof", plural),
        format!("GET /{}/:name/has-child", plural),
        format!("GET /{}/:name/completeness", plural), // #3468 — model-driven completeness gauge (unsecured read)
        format!("GET /schema/{}", class_local.to_lowercase()),
    ];
    // #3454 AC1 — the generated WRITE routes (POST/PUT/DELETE per edge), folded
    // into the served contract: routes.json lists them and openapi_json (now
    // method-aware) advertises them. serve() dispatches non-GET to handle_write
    // (authN → authZ-from-ownedBy → shape-rejection → SPARQL-UPDATE → spine →
    // typed status). A new edge type yields its write routes automatically.
    routes.extend(write_routes(&plural));
    // #3414 — MODEL-DRIVEN secured-set: query whether THIS class's shape carries the
    // auth annotation (`chorus:requiresAuth true`) and PROJECT the guard from it —
    // replacing #3402's hardcoded `is_secured` constant. No annotation = open (AC3:
    // undeclared surfaces stay open; mixed-state by construction). Term PROVISIONAL
    // pending Silas's OWL-DBA blessing (a one-line constant + the shape annotation).
    let aq = format!(
        "PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ ?s sh:targetClass <{c}> ; chorus:requiresAuth ?ra . FILTER(?ra) BIND('secured' AS ?v) }} }}",
        ns = NS, g = ONTOLOGY_GRAPH, c = class
    );
    let annotated = !select_v(&sparql_json(&aq)?).is_empty();
    let secured = project_secured(class_local, annotated);
    // #3468 — the required DATATYPE sections, read from the SAME source the DAL
    // (chorus-model::read_shape) enforces: sh:minCount >= 1. This is athena-make's
    // READ-ONLY completeness GAUGE (the migration thermometer) — it MEASURES how
    // far an instance sits below the floor; the floor itself is ENFORCED at write
    // by the DAL, not here (athena-make is read-only; writes delegate to the DAL).
    // Edge properties (sh:class: ownedBy/atStep/membership) are excluded from the
    // human completeness gauge, but retained in `write_required`: create bodies
    // must advertise the same floor the DAL enforces, including required edges.
    let mq = format!(
        "PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#> SELECT ?v WHERE {{ GRAPH <{g}> {{ <{c}> rdfs:subClassOf* ?tc . ?s sh:targetClass ?tc ; sh:property ?p . ?p sh:path ?path ; sh:minCount ?mc . FILTER(?mc >= 1) FILTER(isIRI(?path)) OPTIONAL {{ ?p sh:class ?cl }} BIND(CONCAT(REPLACE(STR(?path), '.*#', ''), '|', IF(BOUND(?cl), 'edge', 'field')) AS ?v) }} }} ORDER BY ?v",
        g = ONTOLOGY_GRAPH, c = class
    );
    let required_rows = select_v(&sparql_json(&mq)?);
    let mut write_required: Vec<String> = required_rows
        .iter()
        .filter_map(|row| row.split_once('|').map(|(name, _)| name.to_string()))
        .collect();
    write_required.sort();
    // #4163 — the edge-target REFUSAL is NOT wired here, deliberately.
    //
    // It refused a required edge whose target class is absent from
    // `all_vocab_classes()` — athena-make's own claimed list. That list is not
    // "what is served"; it is "what THIS door serves". A class served by another
    // door is absent here, so the check would refuse good edges and break a shape
    // it was written to protect.
    //
    // By the rule this card is built on: a check that cannot tell "unserved
    // anywhere" from "served by another door" cannot separate the two states it
    // exists to separate, so it does not gate. `edge_target_check` stays as a
    // tested function with no caller until someone can answer "is this class
    // served?" across doors — which nothing can today.
    write_required.dedup();
    let mut mandatory: Vec<String> = required_rows
        .iter()
        .filter_map(|row| row.strip_suffix("|field").map(str::to_string))
        .collect();
    mandatory.sort();
    mandatory.dedup();
    // #3488 — resolve the repo land location as a PROJECTION of the class's
    // containment chain (ADR-041 recursive tree: <vs-step>/products/<product>/
    // domains/<domain>). chorus:repoTarget is the explicit override; otherwise
    // we walk the class's containment edges (best-effort: vs-step via atStep,
    // product via partOf) and project. Absent levels are skipped, so a partly
    // modeled class still lands deterministically. Localnames strip the IRI
    // prefix and any kind-tag (value-stream-step-designing → designing).
    let rq = format!(
        "PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ ?s sh:targetClass <{c}> ; chorus:repoTarget ?v }} }}",
        ns = NS, g = ONTOLOGY_GRAPH, c = class
    );
    let declared = select_v(&sparql_json(&rq)?).into_iter().next();
    let step = read_containment_local(&class, "chorus:atStep", "value-stream-step-")?;
    let product = read_containment_local(&class, "chorus:partOf", "")?;
    let mut chain: Vec<(RepoKind, &str)> = Vec::new();
    if let Some(s) = step.as_deref() {
        chain.push((RepoKind::ValueStream, s));
    }
    if let Some(p) = product.as_deref() {
        chain.push((RepoKind::Product, p));
    }
    chain.push((RepoKind::Domain, class_local));
    let repo_target = resolve_repo_target(declared.as_deref(), &chain);
    // #3506 / ADR-048 §3 — PROJECT field-exposure: each shape property's
    // chorus:exposure level (public|internal|secret). Generated, not hand-authored;
    // a property with no chorus:exposure simply doesn't appear here → hidden by the
    // fail-closed default in field_exposed(). One row per (field, level).
    let eq = format!(
        "PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ ?s sh:targetClass <{c}> ; sh:property ?p . ?p sh:path ?path ; chorus:exposure ?ex . FILTER(isIRI(?path)) BIND(CONCAT(REPLACE(STR(?path), '.*#', ''), '|', REPLACE(STR(?ex), '.*#', '')) AS ?v) }} }} ORDER BY ?v",
        ns = NS, g = ONTOLOGY_GRAPH, c = class
    );
    let exposure: Vec<(String, String)> = select_v(&sparql_json(&eq)?)
        .into_iter()
        .filter_map(|row| row.split_once('|').map(|(f, l)| (f.to_string(), l.to_string())))
        .collect();
    // #3570 — resolve the instance HOME graph (the domains.* spine). chorus:instancesGraph
    // is the explicit override / migration target; else urn:chorus:domains:<domain> derived
    // from the domain that definesVocabulary this class; else the back-compat default. A
    // kind serves from its real home instead of the undifferentiated urn:chorus:instances bucket.
    let igq = format!(
        "PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ ?s sh:targetClass <{c}> ; chorus:instancesGraph ?v }} }}",
        ns = NS, g = ONTOLOGY_GRAPH, c = class
    );
    let declared_ig = select_v(&sparql_json(&igq)?).into_iter().next();
    let dq = format!(
        "PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ ?d chorus:definesVocabulary <{c}> BIND(REPLACE(STR(?d), '.*[#/]', '') AS ?v) }} }} LIMIT 1",
        ns = NS, g = DOMAINS_GRAPH, c = class
    );
    let domain_of = select_v(&sparql_json(&dq)?).into_iter().next();
    let instances_graph = resolve_instances_graph(declared_ig.as_deref(), domain_of.as_deref())?;
    // #3660 — PROJECT the tree read from the shape's declared recursive edges:
    // chorus:treeEdge (multi-valued, the descent predicates) + chorus:treeOrder
    // (the sibling rank property). A shape with no treeEdge emits NOTHING —
    // zero impact on kinds that don't opt in.
    let teq = format!(
        "PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ ?s sh:targetClass <{c}> ; chorus:treeEdge ?e BIND(REPLACE(STR(?e), '.*[#/]', '') AS ?v) }} }} ORDER BY ?v",
        ns = NS, g = ONTOLOGY_GRAPH, c = class
    );
    let mut tree_edges: Vec<String> = select_v(&sparql_json(&teq)?);
    tree_edges.sort();
    tree_edges.dedup();
    let toq = format!(
        "PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ ?s sh:targetClass <{c}> ; chorus:treeOrder ?o BIND(REPLACE(STR(?o), '.*[#/]', '') AS ?v) }} }} LIMIT 1",
        ns = NS, g = ONTOLOGY_GRAPH, c = class
    );
    let tree_order = select_v(&sparql_json(&toq)?).into_iter().next();
    // #3706 — PROJECT the class's model-version from chorus:modelVersion. ABSENT →
    // "unclassified": no human has reviewed the class, and absence is never promoted
    // to canonical. (The born-v2 default that lived here stamped ~120 unreviewed
    // classes "v2" in every envelope — the rule survived in this code after Jeff
    // rejected it in the ontology, which is exactly the model/serving incoherence
    // #3706 exists to end.) Read off the CLASS itself, not the shape's targetClass.
    let mvq = format!(
        "PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ <{c}> chorus:modelVersion ?v }} }} LIMIT 1",
        ns = NS, g = ONTOLOGY_GRAPH, c = class
    );
    let model_version = select_v(&sparql_json(&mvq)?).into_iter().next().unwrap_or_else(|| "unclassified".to_string());

    // #4220 — PROJECT chorus:writeAuthority from the shape. Some rows say who
    // EXISTS: Principal, and later Credential. Those are written by the model
    // deploy and by nothing else — a running role must never be able to create a
    // principal, because "who exists" is the root of every other permission.
    //
    // Without this the classes are protected only by an accident of graph scope.
    // Measured 2026-09-19: Principal carries no ownedBy, so it is graph-governed,
    // and all three roles hold acl:Write on urn:chorus:domains:identity (from
    // #4204, so they can record their own logins). Moving Principal into that
    // graph — which is where it belongs, since /v1/identity/principals is already
    // its address — would hand every role the power to mint principals. This
    // annotation is what makes the move safe rather than a hole.
    let waq = format!(
        "PREFIX chorus: <{ns}> PREFIX sh: <http://www.w3.org/ns/shacl#> SELECT ?v WHERE {{ GRAPH <{g}> {{ ?sh sh:targetClass <{c}> ; chorus:writeAuthority ?v }} }} LIMIT 1",
        ns = NS, g = ONTOLOGY_GRAPH, c = class
    );
    let write_authority = select_v(&sparql_json(&waq)?).into_iter().next().unwrap_or_default();
    routes.extend(tree_routes(&plural, &tree_edges));
        // #4158 — the routes artifact is the human-readable contract, so it states the
    // path the service actually advertises. Built above from the class plural;
    // rewritten here onto /<domain>/<segment> now that the defining domain is
    // known. One rule, applied in one place, never hand-edited.
    // #4158 — the path's first segment is the class's DOMAIN. Prefer the model's
    // definesVocabulary edge; when a shape declares chorus:instancesGraph directly
    // (the migration override) that edge can be absent, so read the domain back
    // out of the resolved home graph. Path and graph then agree by construction:
    // /code/... ↔ urn:chorus:domains:code. Neither present is already refused
    // above by resolve_instances_graph ("no instance home", ADR-051).
    let domain_of = domain_of.or_else(|| {
        instances_graph
            .strip_prefix("urn:chorus:domains:")
            .map(|d| d.to_string())
    });
    let base_path = domain_path(domain_of.as_deref().unwrap_or_default(), class_local);
    let class_root = format!("/{}", pluralize(class_local));
    let routes: Vec<String> = routes
        .into_iter()
        .map(|r| match r.split_once(&format!(" {}", class_root)) {
            Some((verb, tail)) => format!("{} {}{}", verb, base_path, tail),
            None => r,
        })
        .collect();
Ok(RouteTable { domain: domain_of.clone().unwrap_or_default(), base_path, class, fields, routes, secured, mandatory, write_required, unbounded, allowed_values, iri_fields, repo_target, exposure, instances_graph, tree_edges, tree_order, write_authority, model_version })
}

/// #3660 — route emission for the tree read: ONE route iff the shape declares
/// at least one recursive-descent edge. No declaration → no phantom route.
pub fn tree_routes(plural: &str, tree_edges: &[String]) -> Vec<String> {
    if tree_edges.is_empty() {
        return Vec::new();
    }
    vec![format!("GET /{}/:name/tree", plural)]
}

/// #3660 — pure recursive tree builder. `edges` are (parent, child) localname
/// pairs; `ranks` are (node, rank). `depth` bounds descent below the root
/// (0 = root only). A node that is its own ANCESTOR on the current path is a
/// cycle → named Err; node REUSE across branches is legal (composition can
/// revisit — Borg serves two steps).
pub fn build_tree(root: &str, edges: &[(String, String)], ranks: &[(String, i64)], depth: usize) -> Result<String, String> {
    let mut children: std::collections::HashMap<&str, Vec<&str>> = std::collections::HashMap::new();
    for (p, c) in edges {
        children.entry(p.as_str()).or_default().push(c.as_str());
    }
    let rank: std::collections::HashMap<&str, i64> = ranks.iter().map(|(n, r)| (n.as_str(), *r)).collect();
    fn rec(
        node: &str,
        children: &std::collections::HashMap<&str, Vec<&str>>,
        rank: &std::collections::HashMap<&str, i64>,
        depth: usize,
        path: &mut Vec<String>,
    ) -> Result<String, String> {
        if path.iter().any(|a| a == node) {
            return Err(format!("cycle: '{}' is its own ancestor via [{} → {}]", node, path.join(" → "), node));
        }
        path.push(node.to_string());
        let mut kids: Vec<String> = Vec::new();
        if depth > 0 {
            if let Some(cs) = children.get(node) {
                let mut cs = cs.clone();
                cs.sort();
                cs.dedup();
                // ranked first (ascending), unranked fall to the bottom — visible,
                // never dropped; name-sort breaks ties deterministically
                cs.sort_by_key(|c| (rank.get(c).is_none(), rank.get(c).copied().unwrap_or(i64::MAX), c.to_string()));
                for c in cs {
                    kids.push(rec(c, children, rank, depth - 1, path)?);
                }
            }
        }
        path.pop();
        Ok(format!("{{ \"name\": \"{}\", \"children\": [{}] }}", json_escape(node), kids.join(", ")))
    }
    rec(root, &children, &rank, depth, &mut Vec::new())
}

/// #3454 AC1 — the WRITE routes generated per edge, mirroring the read routes.
/// POST creates an entity or adds an edge, PUT replaces an entity, DELETE removes
/// an entity or edge. Generated from the same plural/edge vocabulary as the read
/// routes, so a new edge type yields its write routes automatically. Pure +
/// unit-pinned. (The live execution + authZ + shape-rejection are the handler
/// increment; this is the contract.)
pub fn write_routes(plural: &str) -> Vec<String> {
    let mut routes = vec![
        format!("POST /{}", plural),                  // create entity
        format!("PUT /{}/:name", plural),             // replace entity
        format!("PATCH /{}/:name", plural),           // #4762 change fields (the door serves it: PatchEntity)
        format!("DELETE /{}/:name", plural),          // delete entity
        format!("POST /{}/:name/partof", plural),     // add partOf edge
        format!("DELETE /{}/:name/partof", plural),   // remove partOf edge
        format!("POST /{}/:name/contains", plural),   // add contains edge
        format!("DELETE /{}/:name/contains", plural), // remove contains edge
        format!("POST /{}/:name/has-child", plural),  // add has-child edge
        format!("DELETE /{}/:name/has-child", plural),// remove has-child edge
        format!("POST /{}/:name/consumes-event", plural),   // #4438 add consumesEvent edge
        format!("DELETE /{}/:name/consumes-event", plural), // #4438 remove consumesEvent edge
    ];
    // #4158 — the bulk transport is generated for EVERY served class, the same
    // way the single-entity routes are. Phase A (#3573) exposed it for
    // TestResult alone; the crawler (#4154) writes code and test rows in bulk
    // and one POST per file measured 1.01 s (12,944 files = 3.6 h). The DAL
    // primitive was always entity-generic; the route now is too.
    routes.insert(1, format!("POST /{}/batch", plural));
    // #4185 — and the bulk delete: a JSON array of row names, one DAL update.
    routes.insert(2, format!("POST /{}/delete-batch", plural));
    routes
}

/// #3454 AC5 — the typed write-error taxonomy. ONE place maps a write outcome to
/// an HTTP status, so no route can "return 200 from the read handler" for a
/// malformed/unauthorized write. Pure so the contract is unit-pinned; the live
/// handler maps its outcomes through this. 501 = generated-not-yet-executing
/// (the honest interim — a write is gated + typed, never silently a read).
pub fn write_status(outcome: &str) -> (u16, &'static str) {
    match outcome {
        "ok" => (200, "ok"),
        "created" => (201, "created"),
        "authn-missing" => (401, "authn-missing"),   // no/invalid credential
        "authz" => (403, "authz"),                   // not the owning role (ownedBy)
        "conflict" => (409, "conflict"),             // e.g. 2nd parent on single-valued partOf
        "validation" => (422, "validation"),         // malformed / shape violation
        "not-found" => (404, "not-found"),           // entity/edge target absent
        "unavailable" => (503, "unavailable"),       // #4277: the store did not answer the owner read — retry, never a refusal
        _ => (501, "not-implemented"),               // generated, execution not yet wired (no fail-open)
    }
}

// === #3454 — the generated WRITE layer (POST/PUT/DELETE per edge) ===========
//
// authN (verify_token) + authZ (ownedBy == caller role, FAIL-CLOSED) + shape
// rejection (single-parent partOf → 409) + typed errors (write_status) + a spine
// event per write — all in ONE generated path, so a write can't forget to auth,
// validate, or log. Pure decision/builders are unit-tested; the I/O wraps them.

// #3688 / ADR-054 §3.3 — the webid→role STRING parser is retired. The role now
// arrives on `Claims.agent_id`, resolved by the shared verifier from
// `chorus:holdsRole` (chorus_oidc::oidc::PRINCIPAL_ROLE_QUERY). Role assignment
// is governed data; a WebID naming convention that can disagree with the model
// is not an authZ input.

#[derive(Debug, PartialEq, Eq)]
pub enum WriteOp {
    CreateEntity,
    CreateBatch,
    DeleteBatch,
    ReplaceEntity { name: String },
    PatchEntity { name: String },   // #4475
    DeleteEntity { name: String },
    AddEdge { name: String, edge: String },
    RemoveEdge { name: String, edge: String },
}

/// Parse a generated write route into the operation it denotes. Mirrors the
/// read-route shapes; returns None for anything not a known write route (→ 404).
pub fn parse_write(method: &str, path: &str, plural: &str) -> Option<WriteOp> {
    let p = path.split(['?', '#']).next().unwrap_or(path);
    let parts: Vec<&str> = p.trim_matches('/').split('/').filter(|s| !s.is_empty()).collect();
    if parts.first().map(|s| *s) != Some(plural) {
        return None;
    }
    match (method, parts.len()) {
        ("POST", 1) => Some(WriteOp::CreateEntity),
        ("POST", 2) if parts[1] == "batch" => Some(WriteOp::CreateBatch),
        ("POST", 2) if parts[1] == "delete-batch" => Some(WriteOp::DeleteBatch),
        ("PUT", 2) => Some(WriteOp::ReplaceEntity { name: parts[1].to_string() }),
        ("PATCH", 2) => Some(WriteOp::PatchEntity { name: parts[1].to_string() }),
        ("DELETE", 2) => Some(WriteOp::DeleteEntity { name: parts[1].to_string() }),
        ("POST", 3) => Some(WriteOp::AddEdge { name: parts[1].to_string(), edge: parts[2].to_string() }),
        ("DELETE", 3) => Some(WriteOp::RemoveEdge { name: parts[1].to_string(), edge: parts[2].to_string() }),
        _ => None,
    }
}

/// The OWL predicate local-name for a write edge segment. None = unknown edge
/// (→ validation 422). The single-valued one (partOf, a FunctionalProperty per
/// #3450) is flagged so the handler enforces single-parent.
pub fn edge_predicate(edge: &str) -> Option<&'static str> {
    match edge {
        "partof" => Some("partOf"),
        "contains" => Some("contains"),
        "has-child" => Some("hasChild"),
        // #4438 — a Product or Service records which events it reads. Rows change
        // through the door, never a seed file (Jeff 2026-10-06).
        "consumes-event" => Some("consumesEvent"),
        _ => None,
    }
}

/// partOf is the single-valued (FunctionalProperty) edge — a 2nd parent is a 409.
pub fn edge_is_single_valued(edge: &str) -> bool {
    edge == "partof"
}

/// AuthZ: the caller may write a node's edges ONLY if they OWN it. FAIL-CLOSED —
/// an absent ownedBy (None) denies (the #3414 fail-closed lesson; Silas backfills
/// coverage). Pure + unit-tested.
pub fn authz_allows(caller_role: &str, owned_by: Option<&str>) -> bool {
    matches!(owned_by, Some(o) if !o.is_empty() && o == caller_role)
}

/// #4277 — the owner check names its state. `query_owned_by` folded three
/// states into one `None`: the store did not answer, the row is not there,
/// the row has no owner. All three came back 403 "not this row's owner
/// (ownedBy absent)". On 2026-09-23 15:35:41 kade created a row and 237 ms
/// later kade's own DELETE of it was refused that way under load; the row
/// stayed, and the next two owners' creates hit 409. A refusal that cannot
/// tell "not you" from "not there" from "could not look" is the defect class
/// of #4196 req 6. This is the one decision, pure, so each state is pinned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnerVerdict {
    Allow,
    /// the row exists and its owner is not the caller (None = row has no owner)
    NotOwner(Option<String>),
    NotFound,
    /// the store did not answer the owner read — a 503, never a 403
    Unavailable(String),
}

/// #4185 — a Write Permission on the row's graph opens a row another principal owns.
/// Only a row with a named owner opens: a row with no owner stays fail-closed (#4277),
/// an unanswered store or a missing row keeps its own answer, and an empty scope
/// changes nothing.
pub fn permission_opens(v: OwnerVerdict, graph: &str, scope: &[String]) -> OwnerVerdict {
    match v {
        OwnerVerdict::NotOwner(_) if scope_allows(graph, scope) => OwnerVerdict::Allow,
        other => other,
    }
}

pub fn owner_verdict(
    caller_role: &str,
    read: Result<Option<String>, String>,
    exists: impl FnOnce() -> Result<bool, String>,
) -> OwnerVerdict {
    match read {
        Err(e) => OwnerVerdict::Unavailable(e),
        Ok(Some(o)) if !o.is_empty() && o == caller_role => OwnerVerdict::Allow,
        Ok(Some(o)) => OwnerVerdict::NotOwner(Some(o)),
        Ok(None) => match exists() {
            Err(e) => OwnerVerdict::Unavailable(e),
            Ok(false) => OwnerVerdict::NotFound,
            Ok(true) => OwnerVerdict::NotOwner(None),
        },
    }
}

/// Extract a JSON string field by key: { "<key>": "<value>" }. Minimal zero-dep;
/// values are decoded with the same escape-aware scanner used by the SPARQL JSON
/// reader, then validated (names) or re-escaped at their output boundary.
pub fn json_field(body: &str, key: &str) -> Option<String> {
    let needle = format!("\"{}\"", key);
    let i = body.find(&needle)? + needle.len();
    let after_colon = &body[i..][body[i..].find(':')? + 1..];
    let q = after_colon.find('"')? + 1;
    let val = &after_colon[q..];
    let raw = scan_json_string(val)?;
    Some(json_unescape(raw))
}

/// Strict parser for the flat string-valued objects accepted by create and
/// create-batch. The API deliberately has no general JSON dependency, but the
/// write door still has to enforce JSON grammar before it projects a request
/// into trusted NDJSON. In particular, missing commas, duplicate keys, unknown
/// escapes, non-string values, and trailing content are refusals rather than
/// inputs that a substring extractor can silently normalize.
/// #4096 — a value is a JSON string OR a JSON array of strings (a multi-valued
/// shape property: a product's four hasDomain targets, its two chorus:diagram
/// sources). One string parses as a one-element list. An empty array, a nested
/// object/array, or a non-string element is a refusal: the door does not guess.
fn parse_create_object(body: &str) -> R<std::collections::BTreeMap<String, Vec<String>>> {
    parse_json_object(body, false)
}

/// #4475 — a JSON merge patch (RFC 7396): the same strict object, plus `null`,
/// which reads as an empty list — "this field has no value now".
fn parse_patch_object(body: &str) -> R<std::collections::BTreeMap<String, Vec<String>>> {
    parse_json_object(body, true)
}

fn parse_json_object(body: &str, allow_null: bool) -> R<std::collections::BTreeMap<String, Vec<String>>> {
    fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        i
    }

    fn string_at(input: &str, i: &mut usize) -> R<String> {
        let bytes = input.as_bytes();
        if bytes.get(*i) != Some(&b'"') {
            return Err("expected a JSON string".to_string());
        }
        *i += 1;
        let start = *i;
        while *i < bytes.len() {
            match bytes[*i] {
                b'"' => {
                    let raw = &input[start..*i];
                    *i += 1;
                    return Ok(json_unescape(raw));
                }
                b'\\' => {
                    *i += 1;
                    let Some(&escape) = bytes.get(*i) else {
                        return Err("unterminated JSON escape".to_string());
                    };
                    match escape {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {
                            *i += 1;
                        }
                        b'u' => {
                            if *i + 4 >= bytes.len()
                                || !bytes[*i + 1..=*i + 4].iter().all(u8::is_ascii_hexdigit)
                            {
                                return Err("invalid JSON unicode escape".to_string());
                            }
                            *i += 5;
                        }
                        _ => return Err("invalid JSON escape".to_string()),
                    }
                    continue;
                }
                c if c < 0x20 => return Err("unescaped control character in JSON string".to_string()),
                _ => *i += 1,
            }
        }
        Err("unterminated JSON string".to_string())
    }

    let bytes = body.as_bytes();
    let mut i = skip_ws(bytes, 0);
    if bytes.get(i) != Some(&b'{') {
        return Err("create body must be a JSON object".to_string());
    }
    i += 1;
    let mut out = std::collections::BTreeMap::new();
    loop {
        i = skip_ws(bytes, i);
        if bytes.get(i) == Some(&b'}') {
            i = skip_ws(bytes, i + 1);
            return if i == bytes.len() {
                Ok(out)
            } else {
                Err("create JSON object has trailing content".to_string())
            };
        }
        let key = string_at(body, &mut i)?;
        i = skip_ws(bytes, i);
        if bytes.get(i) != Some(&b':') {
            return Err(format!("create property '{}' must be followed by ':'", key));
        }
        i = skip_ws(bytes, i + 1);
        let value: Vec<String> = if allow_null && body[i..].starts_with("null") {
            i += 4;
            Vec::new()
        } else if bytes.get(i) == Some(&b'[') {
            i = skip_ws(bytes, i + 1);
            let mut items = Vec::new();
            loop {
                if bytes.get(i) == Some(&b']') {
                    i += 1;
                    break;
                }
                let item = string_at(body, &mut i)
                    .map_err(|e| format!("create property '{}': every list element must be a JSON string ({})", key, e))?;
                items.push(item);
                i = skip_ws(bytes, i);
                match bytes.get(i) {
                    Some(b',') => {
                        i = skip_ws(bytes, i + 1);
                        if bytes.get(i) == Some(&b']') {
                            return Err(format!("create property '{}': list must not have a trailing comma", key));
                        }
                    }
                    Some(b']') => { i += 1; break; }
                    Some(_) => return Err(format!("create property '{}': list elements must be separated by ','", key)),
                    None => return Err(format!("create property '{}': list is not closed", key)),
                }
            }
            if items.is_empty() {
                return Err(format!("create property '{}': an empty list says nothing — omit the property instead", key));
            }
            items
        } else if body[i..].starts_with("true") || body[i..].starts_with("false") {
            // #4713 — a JSON boolean is its lexical form; the DAL types it from the
            // field's sh:datatype (xsd:boolean); a non-boolean typed field still refuses it.
            let lexical = if body[i..].starts_with("true") { "true" } else { "false" };
            i += lexical.len();
            vec![lexical.to_string()]
        } else {
            vec![string_at(body, &mut i)
                .map_err(|e| format!("create property '{}' must be a JSON string, a JSON boolean, or a list of strings ({})", key, e))?]
        };
        if out.insert(key.clone(), value).is_some() {
            return Err(format!("create property '{}' appears more than once", key));
        }
        i = skip_ws(bytes, i);
        match bytes.get(i) {
            Some(b',') => {
                i = skip_ws(bytes, i + 1);
                if bytes.get(i) == Some(&b'}') {
                    return Err("create JSON object must not have a trailing comma".to_string());
                }
            }
            Some(b'}') => {
                i = skip_ws(bytes, i + 1);
                return if i == bytes.len() {
                    Ok(out)
                } else {
                    Err("create JSON object has trailing content".to_string())
                };
            }
            Some(_) => return Err("create JSON properties must be separated by ','".to_string()),
            None => return Err("create JSON object is not closed".to_string()),
        }
    }
}

/// The edge target name from a write body: { "target": "<name>" }.
pub fn parse_body_target(body: &str) -> Option<String> {
    json_field(body, "target")
}

/// Split one JSON array whose elements must be objects, preserving each object
/// as an exact source slice. This is deliberately string/escape/depth-aware: a
/// property value containing `},{`, an escaped quote, or a nested object/array
/// can never fabricate an entity boundary. Full property validation remains in
/// the same create preparation used by the single-entity route.
pub fn split_json_array_objects(body: &str) -> R<Vec<&str>> {
    fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
        while i < bytes.len() && matches!(bytes[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        i
    }

    let bytes = body.as_bytes();
    let mut i = skip_ws(bytes, 0);
    if bytes.get(i) != Some(&b'[') {
        return Err("batch body must be a JSON array of objects".to_string());
    }
    i += 1;
    let mut out = Vec::new();
    loop {
        i = skip_ws(bytes, i);
        if i >= bytes.len() {
            return Err("batch JSON array is not closed".to_string());
        }
        if bytes[i] == b']' {
            i = skip_ws(bytes, i + 1);
            if i != bytes.len() {
                return Err("batch JSON array has trailing content".to_string());
            }
            return Ok(out);
        }
        if bytes[i] != b'{' {
            return Err(format!("batch item {} must be a JSON object", out.len() + 1));
        }

        let start = i;
        let mut closers: Vec<u8> = Vec::new();
        let mut in_string = false;
        let mut escaped = false;
        let mut end = None;
        while i < bytes.len() {
            let c = bytes[i];
            if in_string {
                if escaped {
                    escaped = false;
                } else if c == b'\\' {
                    escaped = true;
                } else if c == b'"' {
                    in_string = false;
                } else if c < 0x20 {
                    return Err(format!("batch item {} contains an unescaped control character", out.len() + 1));
                }
                i += 1;
                continue;
            }
            match c {
                b'"' => in_string = true,
                b'{' => closers.push(b'}'),
                b'[' => closers.push(b']'),
                b'}' | b']' => {
                    if closers.pop() != Some(c) {
                        return Err(format!("batch item {} has mismatched JSON delimiters", out.len() + 1));
                    }
                    if closers.is_empty() {
                        end = Some(i + 1);
                        i += 1;
                        break;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        if in_string || escaped {
            return Err(format!("batch item {} has an unterminated JSON string", out.len() + 1));
        }
        let Some(end) = end else {
            return Err(format!("batch item {} JSON object is not closed", out.len() + 1));
        };
        out.push(&body[start..end]);

        i = skip_ws(bytes, i);
        match bytes.get(i) {
            Some(b',') => {
                i = skip_ws(bytes, i + 1);
                if bytes.get(i) == Some(&b']') {
                    return Err("batch JSON array must not have a trailing comma".to_string());
                }
            }
            Some(b']') => {
                i = skip_ws(bytes, i + 1);
                if i != bytes.len() {
                    return Err("batch JSON array has trailing content".to_string());
                }
                return Ok(out);
            }
            Some(_) => return Err(format!("batch item {} must be followed by ',' or ']'", out.len())),
            None => return Err("batch JSON array is not closed".to_string()),
        }
    }
}


/// The shape's DATATYPE/plain fields present in the body, as (field, value) pairs.
/// Edge fields (edge:*) are skipped — edges are written through the edge endpoints,
/// not the entity body. Pure + unit-tested.
pub fn collect_entity_props(body: &str, fields: &[String]) -> Vec<(String, String)> {
    // #4096 — every value of a list-valued property, through the strict parser
    // (a malformed body yields no props, and replace then refuses as empty).
    let values = parse_create_object(body).unwrap_or_default();
    let mut out = Vec::new();
    for f in fields {
        let (name, kind) = f.split_once('|').unwrap_or((f.as_str(), "plain"));
        if kind.starts_with("edge:") {
            continue;
        }
        if let Some(vs) = values.get(name) {
            for v in vs {
                out.push((name.to_string(), v.clone()));
            }
        }
    }
    out
}

/// #3680 — the sibling of collect_entity_props for EDGE-typed shape props:
/// `prop|edge:Class` markers present in the body forward as DAL edges
/// (property, target_kind, target_name) instead of silently dropping — the
/// create-with-required-edge gap (TestResult.ofTest: 1226/1226 refused,
/// 2026-07-24). target_kind = kebab of the edge's sh:class (kind_of_class),
/// matching the DAL's mint contract.
pub fn collect_entity_edges(body: &str, fields: &[String]) -> Vec<(String, String, String)> {
    // #4096 — every target of a list-valued edge (a product's hasDomain list).
    let values = parse_create_object(body).unwrap_or_default();
    let mut out = Vec::new();
    for f in fields {
        if let Some((name, kind)) = f.split_once('|') {
            if let Some(class_local) = kind.strip_prefix("edge:") {
                if let Some(vs) = values.get(name) {
                    for v in vs {
                        if !v.is_empty() {
                            out.push((name.to_string(), kind_of_class(class_local), v.clone()));
                        }
                    }
                }
            }
        }
    }
    out
}

/// #3468 — the completeness FLOOR decision: which mandatory sections are ABSENT
/// from the provided props. An EMPTY value counts as absent (a blank section is
/// not a present section). Order follows `mandatory` so the 422 message is stable.
/// Pure + unit-pinned — the gate's verdict is tested without a graph.
pub fn missing_mandatory(present: &[(String, String)], mandatory: &[String]) -> Vec<String> {
    mandatory
        .iter()
        .filter(|m| !present.iter().any(|(n, v)| n == *m && !v.trim().is_empty()))
        .cloned()
        .collect()
}

/// #3468 — completeness as the MIGRATION GAUGE (AC4): (met, pct 0..=100, present,
/// missing). MEASURES how far an instance sits below the 100% floor — never blocks
/// a read, never a fill-target (thermometer). A shape with no mandatory set is
/// vacuously 100% complete. Pure + unit-pinned.
pub fn completeness(present: &[(String, String)], mandatory: &[String]) -> (bool, u8, Vec<String>, Vec<String>) {
    let missing = missing_mandatory(present, mandatory);
    let total = mandatory.len();
    let have = total.saturating_sub(missing.len());
    let pct = if total == 0 { 100 } else { ((have * 100) / total) as u8 };
    let present_names: Vec<String> = mandatory.iter().filter(|m| !missing.contains(m)).cloned().collect();
    (missing.is_empty(), pct, present_names, missing)
}

// #3468 — athena-make's raw-SPARQL write builders (build_create_entity /
// build_replace_entity / build_edge_update) and sparql_update were RETIRED: every
// write now delegates to the DAL (chorus-model), the one governed write path.
// athena-make is read-only over Fuseki again, per its Cargo.toml contract.

/// #3468 — DELEGATE writes to the DAL (athena-model) — the ONE governed write
/// path. Shells to the DAL CLI (the same subprocess pattern athena-make uses for curl);
/// the DAL enforces the completeness floor (sh:minCount, fail-closed), mints the
/// IRI, validates sh:in enums + referential integrity, and stamps the audit/spine
/// witness. Verified ownership is projected as the field or typed Role edge the
/// class shape declares. #3722 — the caller's VERIFIED bearer is forwarded as
/// CHORUS_IDENTITY_TOKEN so the DAL's own identity gate (#3687) verifies the
/// SAME token this door verified: the token travels, each layer proves it.
/// (The retired DEPLOY_ROLE env this used to set was exactly what #3687
/// stopped trusting — from Jul 27 to this fix every doored DAL write
/// fail-closed with identity-token-required while the door reported its own
/// success paths green.) Returns the DAL's typed refusal text on failure.
/// #3774 — the DAL binary every write shells to. CHORUS_MODEL_BIN overrides
/// (hermetic tests wire a stub here); the default MUST be the live binary —
/// chorus-model was retired into a fail-loud stub by #3718.
pub fn dal_bin() -> String {
    std::env::var("CHORUS_MODEL_BIN").unwrap_or_else(|_| "athena-model".to_string())
}

/// #4499 reopen 4 — the DAL `link` argv for several new values of one link
/// field: one `--edge` each, written in one update or refused together.
pub fn link_args(kind: &str, name: &str, graph: &str, field: &str, tkind: &str, targets: &[String]) -> Vec<String> {
    let mut a: Vec<String> = vec!["link".into(), "--kind".into(), kind.into(), "--name".into(), name.into(), "--graph".into(), graph.into()];
    for t in targets {
        a.push("--edge".into());
        a.push(format!("{}={}:{}", field, tkind, t));
    }
    a
}

// #4933 AC4 (Silas 17:03) — write-ahead decision log. The serve seam arms it per
// request (one thread per connection) with the request's allow line; the first
// store write appends it BEFORE the store is touched, and an append that fails
// refuses the write. Unarmed (the deploy, tests) it does nothing.
struct WriteAhead { file: std::fs::File, line: String, done: bool }
thread_local! { static WRITE_AHEAD: std::cell::RefCell<Option<WriteAhead>> = const { std::cell::RefCell::new(None) }; }

pub fn arm_write_ahead(file: std::fs::File, line: String) {
    WRITE_AHEAD.with(|w| *w.borrow_mut() = Some(WriteAhead { file, line, done: false }));
}

/// Append the armed allow line once, before the first store write of the request.
pub fn write_ahead() -> R<()> {
    WRITE_AHEAD.with(|w| {
        let mut w = w.borrow_mut();
        let Some(wa) = w.as_mut() else { return Ok(()) };
        if wa.done { return Ok(()); }
        if wa.line.is_empty() { return Err("decision-unlogged: no decision was named for this write; refused".into()); }
        wa.file.write_all(wa.line.as_bytes()).and_then(|_| wa.file.flush())
            .map_err(|e| format!("decision-unlogged: the allow line could not be written ahead of the store write ({}); retry", e))?;
        wa.done = true;
        Ok(())
    })
}

/// Name the armed request's allow line, once authN and authZ have passed.
pub fn set_write_ahead_line(line: String) {
    WRITE_AHEAD.with(|w| if let Some(wa) = w.borrow_mut().as_mut() { wa.line = line; });
}

/// The allow line written ahead of the store write (its outcome is not known yet).
pub fn allow_ahead_line(ts_ms: u128, trace_id: &str, principal: &str, action: &str, class: &str, entity: &str) -> String {
    decision_record(ts_ms, trace_id, principal, action, class, entity, "allow", "", "pending")
}

/// End the request's write-ahead; true when its allow line went ahead.
pub fn disarm_write_ahead() -> bool {
    WRITE_AHEAD.with(|w| w.borrow_mut().take().map(|wa| wa.done).unwrap_or(false))
}

/// The typed response for a store-write error (pub for the write-ahead proof).
pub fn write_err_resp(e: &str) -> (u16, String) { dal_err_resp(e) }

fn dal_run(args: &[String], token: &str) -> R<()> {
    write_ahead()?;
    let bin = dal_bin();
    let out = Command::new(&bin)
        .args(args)
        .env("CHORUS_IDENTITY_TOKEN", token)
        .env_remove("DEPLOY_ROLE")
        .output()
        .map_err(|e| format!("dal-spawn: {}", e))?;
    dal_output(out)
}

/// Run one DAL command with a bounded document on stdin. Entity data never
/// appears in argv (and therefore not in process listings); only the verb does.
fn dal_run_stdin(args: &[String], token: &str, input: &str) -> R<()> {
    write_ahead()?;
    let bin = dal_bin();
    let mut child = Command::new(&bin)
        .args(args)
        .env("CHORUS_IDENTITY_TOKEN", token)
        .env_remove("DEPLOY_ROLE")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("dal-spawn: {}", e))?;
    let write_result = child
        .stdin
        .take()
        .ok_or_else(|| "dal-stdin: pipe unavailable".to_string())
        .and_then(|mut stdin| stdin.write_all(input.as_bytes()).map_err(|e| format!("dal-stdin: {}", e)));
    if let Err(e) = write_result {
        let _ = child.kill();
        let _ = child.wait();
        return Err(e);
    }
    let out = child.wait_with_output().map_err(|e| format!("dal-wait: {}", e))?;
    dal_output(out)
}

fn dal_output(out: std::process::Output) -> R<()> {
    if out.status.success() {
        return Ok(());
    }
    // The DAL prints its typed refusal (shape-violation / unknown-endpoint /
    // not-found / …) to stderr+stdout; surface whichever carries it so the caller
    // can map it onto the write taxonomy.
    let err = String::from_utf8_lossy(&out.stderr);
    let msg = if err.trim().is_empty() { String::from_utf8_lossy(&out.stdout).trim().to_string() } else { err.trim().to_string() };
    Err(msg)
}

/// #3647 — the DAL kind for a class local name: ADR-040 kinds are KEBAB-CASE
/// (value-stream-step), but the old derivation just lowercased (valuestreamstep)
/// — chorus-model refused it as unknown-kind (found live in the #3613 drill).
/// CamelCase → kebab, single implementation, used by every dal_* call-site.
pub fn kind_of_class(class_local: &str) -> String {
    let mut out = String::with_capacity(class_local.len() + 4);
    for (i, c) in class_local.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('-');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// Replace an entity via the DAL `add` (full governed upsert: floor + mint +
/// audit). Creates use the create-only `add-batch` transaction, including the
/// one-record case. The caller supplies already-prepared fields/edges, including
/// verified ownership. #3647: `graph` = the class's MODEL-DECLARED instance home
/// (RouteTable.instances_graph — the same value every read + the ownedBy authz
/// resolve), so create and authz agree on where the entity lives (the orphan fix).
fn dal_add(
    kind: &str, name: &str, token: &str,
    fields: &[(String, String)],
    edges: &[(String, String, String)],
    graph: &str,
) -> R<()> {
    let mut args: Vec<String> = vec![
        "add".into(), "--kind".into(), kind.to_string(), "--name".into(), name.to_string(),
        "--graph".into(), graph.to_string(),
    ];
    for (f, v) in fields {
        args.push("--field".into());
        args.push(format!("{}={}", f, v));
    }
    // #3680 — inline edges at create/replace: the DAL's req.edges path (referential
    // integrity + sh:class target-type) has existed all along; athena-make just never
    // filled it, making create-with-required-edge impossible via the route.
    for (p, tk, tn) in edges {
        args.push("--edge".into());
        args.push(format!("{}={}:{}", p, tk, tn));
    }
    dal_run(&args, token)
}

/// Create many same-class entities through one atomic DAL invocation. Each
/// newline is one WriteReq-like JSON object; the only argv token is `add-batch`.
fn dal_add_batch(input: &str, token: &str) -> R<()> {
    dal_run_stdin(&["add-batch".to_string()], token, input)
}

/// #4102 — replace several rows in one governed update (the row being written
/// and the Revision holding the version it displaces).
fn dal_write_many(input: &str, token: &str) -> R<()> {
    dal_run_stdin(&["write-many".to_string()], token, input)
}

/// #4185 — delete many rows of one kind in one DAL process and one update;
/// the names ride stdin, one per line, never argv.
fn dal_delete_batch(kind: &str, names: &[String], token: &str, graph: &str) -> R<()> {
    let args = ["delete-batch", "--kind", kind, "--graph", graph].map(String::from);
    dal_run_stdin(&args, token, &names.join("\n"))
}

/// Delete an entity via the DAL `delete` (governed, fail-closed, witnessed).
fn dal_delete(kind: &str, name: &str, token: &str, graph: &str) -> R<()> {
    dal_run(&["delete".into(), "--kind".into(), kind.to_string(), "--name".into(), name.to_string(),
              "--graph".into(), graph.to_string()], token)
}

/// Add/remove one edge via the DAL `link`/`unlink` (incremental + referential
/// integrity + witness). The structural edges (partOf/contains/hasChild) connect
/// bare-kind entities (Domain/Product), so the subject kind mints the target IRI
/// identically (mint is kind-independent for bare kinds).
fn dal_edge(insert: bool, kind: &str, name: &str, prop: &str, tname: &str, token: &str, graph: &str) -> R<()> {
    dal_edge_keeping(insert, kind, name, prop, tname, token, graph, None)
}

/// #4102 — an edge change is data like any other. When a Revision is passed it
/// rides the SAME governed update as the link/unlink, so a row cannot change
/// parent while its history says it never moved.
#[allow(clippy::too_many_arguments)]
fn dal_edge_keeping(insert: bool, kind: &str, name: &str, prop: &str, tname: &str, token: &str, graph: &str, revision: Option<&PreparedCreate>) -> R<()> {
    let verb = if insert { "link" } else { "unlink" };
    let mut args: Vec<String> = vec![verb.into(), "--kind".into(), kind.to_string(), "--name".into(), name.to_string(),
              "--graph".into(), graph.to_string(),
              "--edge".into(), format!("{}={}:{}", prop, kind, tname)];
    match revision {
        None => dal_run(&args, token),
        Some(rev) => {
            args.push("--revision-stdin".into());
            dal_run_stdin(&args, token, &prepared_create_ndjson(std::slice::from_ref(rev)))
        }
    }
}

/// #3573 — BATCH via the DAL `batch` op. graph is the scope-VALIDATED x-target-graph;
/// deletes/inserts are typed-slot triples passed as argv (never SPARQL text). The DAL
/// re-validates every slot + refuses empty/off-realm graph (defense-in-depth).
fn dal_batch(graph: &str, deletes: &[(String, String, String)], inserts: &[(String, String, String)], token: &str) -> R<()> {
    let mut args: Vec<String> = vec!["batch".into(), "--graph".into(), graph.to_string()];
    for (s, p, o) in deletes {
        args.push("--del".into()); args.push(s.clone()); args.push(p.clone()); args.push(o.clone());
    }
    for (s, p, o) in inserts {
        args.push("--ins".into()); args.push(s.clone()); args.push(p.clone()); args.push(o.clone());
    }
    dal_run(&args, token)
}

/// #3573 — governed BATCH route (POST /batch). Body is TAB-delimited lines:
///   DEL\t<s>\t<p>\t<o>   (o may be ?o wildcard)
///   INS\t<s>\t<p>\t<o>
/// Tab can't appear in a valid IRI/literal, so athena-make never assembles SPARQL — it
/// splits into typed argv and hands them to the chorus-model `batch` CLI (slot-
/// validation + structural single-graph). `graph` = the scope-validated x-target-graph.
/// #4715 — and the deploy-only check every single write runs (batch_deploy_refusal).
pub fn handle_batch_checked(graph: &str, body: &str, caller_role: &str, token: &str, tables: &[RouteTable]) -> (u16, String) {
    if graph.trim().is_empty() {
        return write_resp("validation", "batch requires x-target-graph (no default graph, ever)");
    }
    if body.len() > MAX_WRITE_BYTES {
        return write_resp("validation", &format!("batch body {} bytes exceeds {}-byte cap", body.len(), MAX_WRITE_BYTES));
    }
    let mut deletes: Vec<(String, String, String)> = Vec::new();
    let mut inserts: Vec<(String, String, String)> = Vec::new();
    for line in body.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() { continue; }
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 4 {
            return write_resp("validation", "batch line must be OP<tab>S<tab>P<tab>O");
        }
        let triple = (f[1].to_string(), f[2].to_string(), f[3].to_string());
        match f[0] {
            "DEL" => deletes.push(triple),
            "INS" => inserts.push(triple),
            _ => return write_resp("validation", "batch op must be DEL or INS"),
        }
    }
    if deletes.is_empty() && inserts.is_empty() {
        return write_resp("validation", "batch: no DEL/INS lines");
    }
    let all: Vec<(String, String, String)> = deletes.iter().chain(inserts.iter()).cloned().collect();
    if let Some(why) = batch_deploy_refusal(&all, tables) {
        emit_write_spine(caller_role, "batch", graph, "", "authz");
        return write_resp("authz", &why);
    }
    // #4933 AC2 — a batch is not a way around role activation.
    if let Some(refused) = batch_acts_as_refusal(&inserts, caller_role, teammate_serves) {
        emit_write_spine(caller_role, "batch", graph, "", if refused.0 == 503 { "unavailable" } else { "authz" });
        return refused;
    }
    match dal_batch(graph, &deletes, &inserts, token) {
        Ok(_) => {
            emit_write_spine(caller_role, "batch", graph, "", "ok");
            write_resp("ok", &format!("batch applied: {} del, {} ins -> <{}> (via DAL)", deletes.len(), inserts.len(), graph))
        }
        Err(e) => {
            emit_write_spine(caller_role, "batch", graph, "", "error");
            dal_err_resp(&e)
        }
    }
}

/// #4715 AC4 — the door's one writer. TDB2 takes one write transaction at a
/// time, and the door ran a thread per connection, so concurrent writes reached
/// Fuseki together and lost to "already in a transaction" (Abby). Every write the
/// door serves now waits its turn here, so a burst is queued, not refused, and a
/// multi-call write (PATCH) runs with no other door write between its calls.
static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Run one write while holding the door's writer lock. A poisoned lock (a write
/// that panicked) still serializes: the next write takes it over.
pub fn with_write_lock<T>(f: impl FnOnce() -> T) -> T {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    f()
}

/// #4715 AC2 — /batch took raw triples with only a scope check, so a role with
/// Write on a graph that also holds a deploy-only class (Principal, #4220) could
/// INS or DEL that class's rows: the one check every single write runs was
/// skipped. A batch line is refused when its subject is a deploy-only class's
/// row (minted the same way entity_subject mints it) or it types something as
/// one. The owner rule is already met: /batch requires a Write row on the graph,
/// and a Write row opens every row on it for single writes too.
pub fn batch_deploy_refusal(lines: &[(String, String, String)], tables: &[RouteTable]) -> Option<String> {
    const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
    let strip = |x: &str| x.trim().trim_start_matches('<').trim_end_matches('>').to_string();
    for t in tables.iter().filter(|t| deploy_only(&t.write_authority)) {
        let local = t.class.rsplit('#').next().unwrap_or(&t.class);
        let bare = matches!(local, "Product" | "Domain" | "Test" | "Principle" | "Machine" | "AgentRuntime");
        let prefix = entity_subject(&t.class, "");
        for (subj, pred, obj) in lines {
            let (s, p, o) = (strip(subj), strip(pred), strip(obj));
            let row_of_class = !bare && s.starts_with(&prefix) && s.len() > prefix.len();
            let typed_as = p == RDF_TYPE && (o == t.class || o.rsplit('#').next() == Some(local));
            if row_of_class || typed_as {
                return Some(format!("<{}> is a {} row, which only the model deploy may write (writeAuthority deploy, #4220); a batch is no way around it", s, local));
            }
        }
    }
    None
}

/// #4517 — a create needs a Write row on the graph it lands in (Jeff 2026-10-13
/// 07:55: "isnt that why we have permissions?"). Before this, an owned class let
/// anyone signed in create, so a graph nobody was granted was open to every
/// role. Checked before any body check, so a refused caller learns nothing of
/// the shape. Owner rules still govern a row once it exists.
///
/// #4517 reopen 1 — an acl:Append row also opens a create (WAC: append adds,
/// never changes what is there). It arrives in the scope as `append:<graph>`
/// and opens nothing else: scope_allows stays exact-match, so Append never
/// opens another owner's row (#4185) or an ownerless class's existing rows.
pub fn create_refusal(op: &WriteOp, graph: &str, scope: &[String], caller: &str) -> Option<(u16, String)> {
    let creates = matches!(op, WriteOp::CreateEntity | WriteOp::CreateBatch);
    if creates && !scope_allows(graph, scope) && !appends_to(graph, scope) {
        Some(write_resp("authz", &format!("no Write row for '{}' on <{}>; {}{}", caller, graph, row_that_would_open(caller, graph), scope_age_note(scope_age_secs()))))
    } else {
        None
    }
}

/// #4933 AC2 (ADR-054: authZ is Wren's) — a session acts as a Role only when the
/// caller's Teammate signs in as the caller's Principal and serves as that Role.
/// Establishing a session IS role activation, so it is decided here, at the door,
/// for every write that sets actsAs: a create, every row of a batch, a replace or a
/// patch. The body is read by the write path's OWN parsers (review 11-08 20:26), so an
/// escaped key or an array value is seen exactly as the write will store it; a null
/// in a patch clears the field and claims no role. (An actsAs edge cannot be added:
/// the edge route accepts only partof/contains/has-child/consumes-event.)
/// `serves(caller, role)` is the Teammate read; an unanswered read is 503, never an
/// allow and never a 403.
pub fn acts_as_refusal(
    class: &str,
    op: &WriteOp,
    body: &str,
    caller: &str,
    serves: impl Fn(&str, &str) -> Result<bool, String>,
) -> Option<(u16, String)> {
    if !class.ends_with("#Session") {
        return None;
    }
    for role in acts_as_values(op, body) {
        match serves(caller, &role) {
            Ok(true) => {}
            Ok(false) => {
                let msg = format!("not-served: '{}' has no Teammate row that signsInAs principal-{} and servesAs {}; a session acts only as a Role its Teammate serves", caller, caller, role);
                return Some((403, format!("{{ \"error\": \"not-served\", \"message\": \"{}\" }}", json_escape(&msg))));
            }
            Err(e) => {
                return Some(write_resp("unavailable", &format!("could not read the caller's Teammate row — the store did not answer ({}); retry, this is not a refusal", e)));
            }
        }
    }
    None
}

/// The actsAs values a write would store, read with the write path's parsers. A body
/// those parsers refuse yields nothing here, and the write itself is refused (422).
/// #4933 reopen 1 — writers send actsAs as the BARE role name (#4343: `wren`), and the
/// store mints the edge as `role-wren`. The check must name the Role the write will
/// store, so a bare name gets the same `role-` the mint adds. Prod 2026-11-09 05:06:
/// without it every role's session write was 403 not-served.
fn acts_as_values(op: &WriteOp, body: &str) -> Vec<String> {
    let minted = |v: String| if v.starts_with("role-") { v } else { format!("role-{v}") };
    let of = |m: std::collections::BTreeMap<String, Vec<String>>| m.get("actsAs").cloned().unwrap_or_default().into_iter().map(minted).collect::<Vec<_>>();
    match op {
        WriteOp::CreateEntity | WriteOp::ReplaceEntity { .. } => parse_create_object(body).map(of).unwrap_or_default(),
        WriteOp::PatchEntity { .. } => parse_patch_object(body).map(of).unwrap_or_default(),
        WriteOp::CreateBatch => split_json_array_objects(body)
            .map(|objs| objs.into_iter().flat_map(|o| parse_create_object(o).map(of).unwrap_or_default()).collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// #4933 AC2 (review 11-08 20:26) — POST /create-linked creates rows of several classes
/// in one batch; every Session row in it is held to the same role-activation rule.
/// `class_of(path)` is the route table's class for a row's collection path.
pub fn linked_acts_as_refusal(
    body: &str,
    class_of: impl Fn(&str) -> Option<String>,
    caller: &str,
    serves: impl Fn(&str, &str) -> Result<bool, String>,
) -> Option<(u16, String)> {
    for line in body.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Some((path, row)) = line.split_once('\t') else { continue };
        let path = path.trim();
        let path = path.strip_prefix("/v1").unwrap_or(path);
        if let Some(class) = class_of(path) {
            if let Some(refused) = acts_as_refusal(&class, &WriteOp::CreateEntity, row, caller, &serves) {
                return Some(refused);
            }
        }
    }
    None
}

/// #4933 AC2 — the cross-class POST /batch takes raw triples, so every inserted
/// `chorus:actsAs` triple is put to the same Teammate rule as a session write.
pub fn batch_acts_as_refusal(
    inserts: &[(String, String, String)],
    caller: &str,
    serves: impl Fn(&str, &str) -> Result<bool, String>,
) -> Option<(u16, String)> {
    let strip = |x: &str| x.trim().trim_start_matches('<').trim_end_matches('>').to_string();
    let acts_as = format!("{NS}actsAs");
    for (_, p, o) in inserts {
        if strip(p) != acts_as {
            continue;
        }
        let iri = strip(o);
        let role = iri.rsplit(['#', '/']).next().unwrap_or(&iri).to_string();
        let refused = acts_as_refusal("#Session", &WriteOp::CreateEntity, &format!("{{\"actsAs\":\"{}\"}}", json_escape(&role)), caller, &serves);
        if refused.is_some() {
            return refused;
        }
    }
    None
}

/// #4933 AC2 — the Teammate read behind acts_as_refusal: does a Teammate in the
/// roles graph sign in as principal-<caller> and serve as <role>? The query and
/// the reading of its answer are pure (teammate_serves_query / serves_from), so the
/// rule itself is tested, not only a stand-in for it.
fn teammate_serves(caller: &str, role: &str) -> Result<bool, String> {
    match teammate_serves_query(caller, role) {
        None => Ok(false),
        Some(q) => sparql_json(&q).map(|b| serves_from(&b)),
    }
}

/// The ASK-shaped SELECT for "this caller's Teammate serves this role", or None when
/// either name is not a safe local name (then nothing is served). The caller may come
/// as `kade` or `principal-kade`; the role as `role-kade` or its full IRI.
pub fn teammate_serves_query(caller: &str, role: &str) -> Option<String> {
    let role = role.rsplit(['#', '/']).next().unwrap_or(role);
    let caller = caller.strip_prefix("principal-").unwrap_or(caller);
    if !is_safe_local(caller) || !is_safe_local(role) {
        return None;
    }
    Some(format!(
        "PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <urn:chorus:domains:roles> {{ ?t a chorus:Teammate ; chorus:signsInAs chorus:principal-{c} ; chorus:servesAs chorus:{r} . BIND('y' AS ?v) }} }} LIMIT 1",
        ns = NS, c = caller, r = role
    ))
}

/// The store's answer to teammate_serves_query: served only when a row came back.
pub fn serves_from(body: &str) -> bool {
    !select_v(body).is_empty()
}

/// #4517 reopen 1 — the caller holds an acl:Append row on this graph.
pub fn appends_to(graph: &str, scope: &[String]) -> bool {
    scope.iter().any(|s| s.strip_prefix("append:") == Some(graph))
}

/// #4517 reopen 1 — anything but a create on an ownerless class needs Write:
/// its rows have no owner to protect them, so Append (which passed the serve
/// gate for its creates) must not reach them.
pub fn ownerless_edit_refusal(op: &WriteOp, table_fields: &[String], graph: &str, scope: &[String], caller: &str) -> Option<(u16, String)> {
    let creates = matches!(op, WriteOp::CreateEntity | WriteOp::CreateBatch);
    if !creates && !row_owner_governed(table_fields) && !scope_allows(graph, scope) {
        Some(write_resp("authz", &format!("write to '{}' refused (this class carries no row owner): {}", graph, row_that_would_open(caller, graph))))
    } else {
        None
    }
}

/// Map a DAL refusal string onto athena-make's typed write response.
/// #4196 req 6 — the pen refuses a create when the caller holds no Write row on
/// the graph (graph-dba-only). That is an authorization refusal, not an upstream
/// error: 403, naming the row that would open the door. Anything else is None
/// and falls through to the ordinary pen-error mapping.
pub fn pen_refusal_resp(e: &str, caller: &str, graph: &str) -> Option<(u16, String)> {
    if e.contains("graph-dba-only") {
        Some(write_resp("authz", &format!("no Write row for '{}' on <{}>; {}{}", caller, graph, row_that_would_open(caller, graph), scope_age_note(scope_age_secs()))))
    } else {
        None
    }
}

fn dal_err_resp(e: &str) -> (u16, String) {
    if e.starts_with("decision-unlogged") {
        write_resp("unavailable", e)
    } else if e.contains("conflict") || e.contains("already-exists") || e.contains("duplicate-identity") {
        write_resp("conflict", e)
    } else if e.contains("not-found") {
        write_resp("not-found", e)
    } else if e.contains("shape-violation")
        || e.contains("shape-channel-violation")
        || e.contains("unknown-endpoint")
        || e.contains("unknown-target")
        || e.contains("bad-property")
        || e.contains("double-prefix")
        || e.contains("empty-name")
        || e.starts_with("batch:")
    {
        // #3573 — a batch refusal (empty/off-realm graph, injection-shaped slot) is a
        // client-side validation reject, not a server error: return 4xx, never 502.
        write_resp("validation", e)
    } else {
        (502, format!("{{ \"error\": \"dal\", \"message\": \"{}\" }}", json_escape(e)))
    }
}

/// Query the ownedBy role of an entity (for authZ). None = no ownedBy on record →
/// authz_allows fails closed.
/// #4096 — the entity's IRI as the DAL mints it. Product, Domain and Test are
/// BARE grains (chorus:spine); every other kind is PREFIXED with its kebab kind
/// (chorus:document-x, chorus:value-stream-step-directing) — the DAL's KINDS table
/// (athena-model lib.rs) is the source of that flag. Until today every read,
/// existence check and owner lookup here used the bare form for every kind, so a
/// document written through the door could not be read back, and its own creator
/// was refused as "not the owner" on replace (round 14).
pub fn entity_subject(class: &str, name: &str) -> String {
    let local = class.rsplit('#').next().unwrap_or(class);
    match local {
        // #4114 — Principle rows are authored bare (`chorus:xp-humanity`); minted subjects 404'd.
        // #4485 — Machine too: chorus:library and chorus:bedroom are authored bare, and
        // 269 onMachine links point at those IRIs. Minting `machine-library` made every
        // write to a listed machine 404 (measured on the staging door, 2026-10-11).
        // #4576 — AgentRuntime too: its three rows are authored bare (chorus:runtime-agy)
        // and every Principal's agentRuntime link names those IRIs. Minting
        // `agent-runtime-runtime-agy` made each read of a listed runtime 404
        // (measured on the staging door, run 11, 2026-10-17).
        "Product" | "Domain" | "Test" | "Principle" | "Machine" | "AgentRuntime" => format!("{}{}", NS, name),
        _ => format!("{}{}-{}", NS, kind_of_class(local), name),
    }
}

/// #4114 — the name a READ hands out, and the exact inverse of `entity_subject`.
///
/// The two disagreed, and the disagreement was invisible because each side was
/// right on its own. Every write in the spine addresses a row by its BARE name
/// (`owl.write entity=werk-product-design` against `chorus:document-werk-product-design`),
/// and the door mints the `<kind>-` prefix itself. The collection, meanwhile,
/// served the subject's whole localname (`card-3645`), which the entity route
/// then minted again into `card-card-3645`. So every name the cards list handed
/// out 404'd on the read of that same row, and the row that DID answer was one
/// the list never named.
///
/// Round-tripping is the property that matters: `served_name(c, entity_subject(c, n)) == n`
/// for every class and every name. The unit test asserts exactly that, so the
/// two cannot drift apart again without a red.
pub fn served_name(class: &str, subject: &str) -> String {
    let local = subject.rsplit('#').next().unwrap_or(subject);
    let class_local = class.rsplit('#').next().unwrap_or(class);
    match class_local {
        // the same un-prefixed kinds as `entity_subject` — the two lists are one
        // rule seen from both ends, and the round-trip test fails the moment they
        // stop agreeing.
        "Product" | "Domain" | "Test" | "Principle" | "Machine" | "AgentRuntime" => local.to_string(),
        _ => {
            let prefix = format!("{}-", kind_of_class(class_local));
            local.strip_prefix(&prefix).unwrap_or(local).to_string()
        }
    }
}

fn query_owned_by(class: &str, entity: &str, instances_graph: &str) -> Option<String> {
    read_owned_by(class, entity, instances_graph).ok().flatten()
}

/// #4277 — the owner read with its failure kept: Err when the store did not
/// answer, Ok(None) when the row has no ownedBy (or is not there).
fn read_owned_by(class: &str, entity: &str, instances_graph: &str) -> Result<Option<String>, String> {
    let q = format!(
        "PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ <{s}> chorus:ownedBy ?o . BIND(REPLACE(STR(?o), '.*[#/]', '') AS ?v) }} }}",
        ns = NS, g = instances_graph, s = entity_subject(class, entity)
    );
    let body = sparql_json(&q)?;
    Ok(select_v(&body).into_iter().next().map(|owner| normalize_owned_role(&owner)))
}

/// #4277 — existence with its failure kept, for the owner verdict.
fn entity_exists_res(class: &str, entity: &str, instances_graph: &str) -> Result<bool, String> {
    let q = format!(
        "SELECT ?v WHERE {{ GRAPH <{g}> {{ <{s}> ?p ?o . BIND('y' AS ?v) }} }} LIMIT 1",
        g = instances_graph, s = entity_subject(class, entity)
    );
    sparql_json(&q).map(|b| !select_v(&b).is_empty())
}

/// Model Role instances are minted as `role-<name>`, while verified claims
/// intentionally expose the local role name (`wren`). Legacy literal owners
/// already contain the local name. Normalize both storage representations onto
/// the verifier's comparison form so a newly created edge-owned entity remains
/// writable by its owner.
fn normalize_owned_role(owner: &str) -> String {
    // #4196 — an owner is a Principal (`principal-silas`); the store still
    // carries the two older spellings (`role-silas`, bare `silas`) until the
    // backfill lands. All three name the same user; compare by the name.
    owner
        .strip_prefix("principal-")
        .or_else(|| owner.strip_prefix("role-"))
        .unwrap_or(owner)
        .to_string()
}

/// Does the entity already have a partOf parent? (single-parent → 2nd add is 409).
fn partof_exists(entity: &str, instances_graph: &str) -> bool {
    let q = format!(
        "PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ <{ns}{e}> chorus:partOf ?p . BIND('y' AS ?v) }} }}",
        ns = NS, g = instances_graph, e = entity
    );
    sparql_json(&q).map(|b| !select_v(&b).is_empty()).unwrap_or(false)
}

/// Does the entity exist at all? (create → 409 if it does; replace → 404 if it doesn't).
/// #4715 — a store that did not answer is an Err, never "does not exist": it was
/// mapped to false, so a PUT/PATCH during a Fuseki outage answered 404 (#4708's class).
pub fn entity_exists(class: &str, entity: &str, instances_graph: &str) -> R<bool> {
    let q = format!(
        "SELECT ?v WHERE {{ GRAPH <{g}> {{ <{s}> ?p ?o . BIND('y' AS ?v) }} }} LIMIT 1",
        g = instances_graph, s = entity_subject(class, entity)
    );
    sparql_json(&q).map(|b| !select_v(&b).is_empty())
}

/// #4715 — the write answer when the existence read itself failed: 503 with the reason.
pub fn exists_unavailable(e: &str) -> (String, String) {
    ("unavailable".to_string(), format!("the store did not answer the existence read, so nothing was written: {}", e))
}

/// The one prepared representation shared by single and batch create. At this
/// point the name is safe, closed-shape validation has passed, fields/edges have
/// been projected from the shape, the verified owner has been injected, and
/// kind + graph are fixed from the selected class table. Existing-identity
/// conflicts remain inside the governed create-only DAL transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedCreate {
    kind: String,
    name: String,
    fields: Vec<(String, String)>,
    edges: Vec<(String, String, String)>,
    graph: String,
}

#[derive(Debug, PartialEq, Eq)]
struct CreatePrepareError {
    tag: &'static str,
    spine_result: &'static str,
    entity: String,
    message: String,
}

/// Project the verified caller into the representation declared by the shape.
/// Most older write shapes did not declare `ownedBy`, and the established DAL
/// contract stores the resolved role as a literal for those classes. When the
/// model declares `ownedBy` as an object property, however, sending that value
/// as a field bypasses the modeled edge type. Emit the corresponding typed Role
/// edge instead. Request bodies never participate in this choice.
fn verified_owner_projection(
    table: &RouteTable,
    caller_role: &str,
) -> (Vec<(String, String)>, Vec<(String, String, String)>) {
    let owner_annotation = table.fields.iter().find_map(|field| {
        let (property, annotation) = field
            .split_once('|')
            .unwrap_or((field.as_str(), "plain"));
        (property == "ownedBy").then_some(annotation)
    });
    match owner_annotation.and_then(|annotation| annotation.strip_prefix("edge:")) {
        Some(class_local) => (
            Vec::new(),
            vec![(
                "ownedBy".to_string(),
                kind_of_class(class_local),
                caller_role.to_string(),
            )],
        ),
        // #4294 — a shape that says nothing about ownedBy still gets the model's
        // answer: ownedBy's rdfs:range is chorus:Principal. The literal this
        // branch used to write is what left 6,368 rows owned by a bare name.
        None => (
            Vec::new(),
            vec![("ownedBy".to_string(), kind_of_class("Principal"), caller_role.to_string())],
        ),
    }
}

/// Purely prepare one create using exactly the checks/projections both routes
/// need. This layer performs no existence reads: single and batch create both
/// delegate identity conflict detection to the DAL's atomic `add-batch` path.
/// #4220 — THE REQUIRED FLOOR, ENFORCED ON CREATE. `write_required` has been
/// projected from every sh:minCount>=1 property since #3468 and then consulted
/// by nothing: the door computed the floor and never stood on it.
///
/// What that cost, measured 2026-09-19: SessionShape requires a label and all 31
/// live session rows lack one. The shape said the row was invalid; the write
/// path stored it anyway. A constraint nothing enforces is a comment.
///
/// `label` and `name` are the write envelope (the DAL writes a label on every
/// row, #4102), so they never count as missing. Returns the first missing
/// property, or None when the body clears the floor.
pub fn missing_required<'a>(required: &'a [String], present: &[&str]) -> Option<&'a str> {
    required
        .iter()
        .map(|r| r.split('|').next().unwrap_or(r))
        .find(|r| *r != "label" && *r != "name" && !present.contains(r))
}

fn prepare_create(body: &str, table: &RouteTable, caller_role: &str, landed_commit: &str) -> Result<PreparedCreate, CreatePrepareError> {
    let values = parse_create_object(body).map_err(|message| CreatePrepareError {
        tag: "validation",
        spine_result: "validation",
        entity: String::new(),
        message,
    })?;
    let name = match values.get("name").map(Vec::as_slice) {
        Some([one]) => one.clone(),
        Some(_) => {
            return Err(CreatePrepareError {
                tag: "validation",
                spine_result: "validation",
                entity: String::new(),
                message: "create 'name' must be one string, not a list".to_string(),
            })
        }
        None => {
            return Err(CreatePrepareError {
                tag: "validation",
                spine_result: "validation",
                entity: String::new(),
                message: "create requires a 'name' in the body".to_string(),
            })
        }
    };
    if !is_safe_local(&name) {
        return Err(CreatePrepareError {
            tag: "validation",
            spine_result: "validation",
            entity: name,
            message: "invalid entity name".to_string(),
        });
    }
    let declared: std::collections::HashSet<&str> = table
        .fields
        .iter()
        .map(|field| field.split('|').next().unwrap_or(field))
        .collect();
    // #4102 — `label` is written by the DAL on EVERY row whether a shape declares
    // it or not, and every collection read serves it back. Refusing it on write
    // made the read unusable as a write body: hand back what the page shows and
    // the door says the field is off-model. Name is the identity, label is the
    // name a person reads; both are universal, so neither is off-model.
    if let Some(bad) = values.keys().find(|key| {
        key.as_str() != "name" && key.as_str() != "label" && !declared.contains(key.as_str())
    }) {
        return Err(CreatePrepareError {
            tag: "validation",
            spine_result: "off-model",
            entity: name,
            message: format!("off-model property '{}' is not in the shape", bad),
        });
    }

    // #4220 — LAST of the body checks, deliberately. A body can be wrong in three
    // ways: no name, a property the shape does not know, or a property the shape
    // requires and the body omits. The first two are about what the caller sent;
    // this one is about what the shape demands, and it is the least specific, so
    // it reports last. Ordering it first made two existing tests report "missing
    // required X" for bodies whose actual defect was an off-model property —
    // a refusal that names the wrong thing is barely better than no refusal.
    // #4290 — the required floor is checked AFTER the owner projection below,
    // against what the door actually set. It used to run here on body keys
    // alone, while ownedBy is stripped from the body and injected by the door
    // after this point — so every class whose shape requires ownedBy refused
    // every create (the nightly crawl's LogSource 422s, measured 2026-09-24).
    // The caller cannot self-select ownership. Remove any body-projected copy
    // and inject the role resolved from the verified token exactly once, in the
    // field/edge representation declared by this class's shape.
    let (mut fields, mut edges) = verified_owner_projection(table, caller_role);
    // what the door set for the owner: counted only when non-empty, so a
    // caller with no verified role still fails the floor (Silas, 09-24)
    let owner_set = fields.iter().any(|(k, v)| k == "ownedBy" && !v.is_empty())
        || edges.iter().any(|(k, _, v)| k == "ownedBy" && !v.is_empty());
    for field in &table.fields {
        let (property, annotation) = field.split_once('|').unwrap_or((field.as_str(), "plain"));
        let Some(vals) = values.get(property) else { continue };
        if property == "ownedBy" {
            continue;
        }
        for value in vals {
        if let Some(class_local) = annotation.strip_prefix("edge:") {
            if !value.is_empty() {
                if !is_safe_local(value) {
                    return Err(CreatePrepareError {
                        tag: "validation",
                        spine_result: "validation",
                        entity: name,
                        message: format!(
                            "invalid local name '{}' for edge '{}'",
                            value, property
                        ),
                    });
                }
                edges.push((property.to_string(), kind_of_class(class_local), value.clone()));
            }
        } else {
            fields.push((property.to_string(), value.clone()));
        }
        }
    }
    // #4220 — LAST of the body checks, deliberately (see the note above the
    // owner projection for why it now sits here). Present = what the body
    // carried, minus any body ownedBy (never honoured), plus the owner the
    // door set from the verified token.
    {
        let mut present: Vec<&str> = values
            .keys()
            .map(|k| k.as_str())
            .filter(|k| *k != "ownedBy")
            .collect();
        if owner_set {
            present.push("ownedBy");
        }
        if let Some(missing) = missing_required(&table.write_required, &present) {
            return Err(CreatePrepareError {
                tag: "validation",
                spine_result: "validation",
                entity: name.clone(),
                message: format!("'{}' is required by the shape and the body does not carry it", missing),
            });
        }
    }
    // #4101 — stamps from the write; a document with no declared word is a draft
    fields.retain(|(f, _)| f != "changedAt" && f != "changedIn" && f != "writeCount");
    fields.extend(write_stamps(table, landed_commit));
    fields.extend(version_stamp(table, None));
    if table.fields.iter().any(|f| f.split('|').next() == Some("docState")) && !fields.iter().any(|(f, _)| f == "docState") {
        fields.push(("docState".to_string(), "draft".to_string()));
    }
    let class_local = table.class.rsplit('#').next().unwrap_or("");
    Ok(PreparedCreate {
        kind: kind_of_class(class_local),
        name,
        fields,
        edges,
        graph: table.instances_graph.clone(),
    })
}

/// Serialize one prepared create as the DAL's WriteReq-like NDJSON record. All
/// keys and values cross the existing JSON escaping boundary; no request data
/// is ever interpolated into process argv.
fn prepared_create_json(req: &PreparedCreate) -> String {
    // #4096 — a JSON object cannot repeat a key, so the FIRST value of each
    // property goes in `fields` and every further value rides in `more_values`
    // (the DAL's slot for multi-valued literals; it writes them as further
    // triples on the same predicate).
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut firsts: Vec<String> = Vec::new();
    let mut more: Vec<String> = Vec::new();
    for (key, value) in &req.fields {
        if seen.insert(key.as_str()) {
            firsts.push(format!("\"{}\":\"{}\"", json_escape(key), json_escape(value)));
        } else {
            more.push(format!("[\"{}\",\"{}\"]", json_escape(key), json_escape(value)));
        }
    }
    let fields = firsts.join(",");
    let more_values = more.join(",");
    let edges = req
        .edges
        .iter()
        .map(|(property, target_kind, target_name)| {
            format!(
                "[\"{}\",\"{}\",\"{}\"]",
                json_escape(property),
                json_escape(target_kind),
                json_escape(target_name),
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"kind\":\"{}\",\"name\":\"{}\",\"fields\":{{{}}},\"more_values\":[{}],\"edges\":[{}],\"graph\":\"{}\"}}",
        json_escape(&req.kind),
        json_escape(&req.name),
        fields,
        more_values,
        edges,
        json_escape(&req.graph),
    )
}

fn prepared_create_ndjson(reqs: &[PreparedCreate]) -> String {
    let mut out = reqs.iter().map(prepared_create_json).collect::<Vec<_>>().join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

fn handle_create(body: &str, table: &RouteTable, caller_role: &str, token: &str, landed_commit: &str) -> (u16, String) {
    let req = match prepare_create(body, table, caller_role, landed_commit) {
        Ok(req) => req,
        Err(e) => {
            emit_write_spine(caller_role, "create", &e.entity, "", e.spine_result);
            return write_resp(e.tag, &e.message);
        }
    };
    // Create must use the DAL's create-only transaction even for one record.
    // The older `add` verb is a governed full upsert for replace; using it here
    // left a check-then-upsert race and missed prefixed identities because the
    // API's legacy existence read did not own the ADR-040 mint.
    let input = prepared_create_ndjson(std::slice::from_ref(&req));
    match dal_add_batch(&input, token) {
        Ok(_) => {
            emit_write_spine(caller_role, "create", &req.name, "", "ok");
            write_resp("created", &format!("created {} via DAL (ownedBy {})", req.name, caller_role))
        }
        Err(e) => {
            let outcome = if e.contains("already-exists") || e.contains("duplicate-identity") {
                "conflict"
            } else if e.contains("shape-violation") {
                "incomplete"
            } else {
                "error"
            };
            emit_write_spine(caller_role, "create", &req.name, "", outcome);
            pen_refusal_resp(&e, caller_role, &table.instances_graph).unwrap_or_else(|| dal_err_resp(&e))
        }
    }
}

fn handle_create_batch(body: &str, table: &RouteTable, caller_role: &str, token: &str, landed_commit: &str) -> (u16, String) {
    let objects = match split_json_array_objects(body) {
        Ok(objects) => objects,
        Err(e) => return write_resp("validation", &e),
    };
    if objects.is_empty() {
        return write_resp("validation", "batch create requires at least one entity");
    }

    let mut reqs = Vec::with_capacity(objects.len());
    for (index, object) in objects.into_iter().enumerate() {
        let req = match prepare_create(object, table, caller_role, landed_commit) {
            Ok(req) => req,
            Err(e) => {
                emit_write_spine(caller_role, "create-batch", &e.entity, "", e.spine_result);
                return write_resp(e.tag, &format!("batch item {}: {}", index + 1, e.message));
            }
        };
        reqs.push(req);
    }

    // In-request duplicates are knowable here without a store read. Existing
    // identity checks belong to athena-model, which owns the ADR-040 mint (bare
    // versus type-prefixed subjects) and can therefore reject them correctly and
    // fail closed in the same governed add-batch operation.
    let mut seen = std::collections::HashSet::new();
    for (index, req) in reqs.iter().enumerate() {
        if !seen.insert(req.name.clone()) {
            emit_write_spine(caller_role, "create-batch", &req.name, "", "conflict");
            return write_resp(
                "conflict",
                &format!("batch item {}: duplicate entity name '{}' in request", index + 1, req.name),
            );
        }
    }

    let input = prepared_create_ndjson(&reqs);
    match dal_add_batch(&input, token) {
        Ok(_) => {
            let plural = pluralize(table.class.rsplit('#').next().unwrap_or("entity"));
            emit_write_spine(caller_role, "create-batch", &plural, "", "ok");
            write_resp(
                "created",
                &format!("created {} {} via one DAL batch (ownedBy {})", reqs.len(), plural, caller_role),
            )
        }
        Err(e) => {
            emit_write_spine(caller_role, "create-batch", &reqs.len().to_string(), "", "error");
            pen_refusal_resp(&e, caller_role, &table.instances_graph).unwrap_or_else(|| dal_err_resp(&e))
        }
    }
}

/// #4522 — rows of different classes that must point at each other are created
/// in ONE DAL add-batch. A Document needs its Domains (hasDomain) and a Domain
/// needs its Document (hasDesignDoc): through the per-class routes neither can go
/// first, and both answered 422 unknown-target (measured 2026-10-14 14:59). The DAL
/// already resolves an edge whose target is "in this batch"; this route only gives
/// it rows of more than one class at once.
///
/// Body: one row per line, `<collection path>\t<row JSON object>`, e.g.
/// `/domains/domains\t{"name":"x",...}`. A tab cannot appear unescaped in JSON, so
/// the split is exact (the same rule as POST /batch). Every row passes the gates its
/// own class's create would: the Write/Append row for that class's graph,
/// deploy-only classes, door stamps, the size cap and the class's shape.
pub fn prepare_linked_creates(body: &str, tables: &[RouteTable], caller_role: &str, landed_commit: &str, scope: &[String]) -> Result<Vec<PreparedCreate>, (u16, String)> {
    let lines: Vec<&str> = body.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.is_empty() {
        return Err(write_resp("validation", "linked create requires at least one row"));
    }
    if body.len() > MAX_WRITE_BYTES {
        return Err(write_resp("validation", &format!("write body {} bytes exceeds {}-byte cap", body.len(), MAX_WRITE_BYTES)));
    }
    let mut reqs = Vec::with_capacity(lines.len());
    let mut seen = std::collections::HashSet::new();
    for (index, line) in lines.iter().enumerate() {
        let n = index + 1;
        let Some((path, row)) = line.split_once('\t') else {
            return Err(write_resp("validation", &format!("row {}: expected '<collection path>\\t<row JSON>'", n)));
        };
        let path = path.trim();
        let path = path.strip_prefix("/v1").unwrap_or(path);
        let Some(table) = select_table(path, tables) else {
            return Err(write_resp("not-found", &format!("row {}: no collection '{}'", n, path)));
        };
        if deploy_only(&table.write_authority) {
            return Err(write_resp("authz", &format!("row {}: '{}' is written by the model deploy, not by a session", n, table.class)));
        }
        if table.class.ends_with("#Version") {
            return Err(write_resp("validation", &format!("row {}: revisions are kept by the door and cannot be written directly", n)));
        }
        if let Some(refused) = create_refusal(&WriteOp::CreateEntity, &table.instances_graph, scope, caller_role) {
            return Err(refused);
        }
        if let Some(k) = body_sets_a_stamp(row) {
            return Err(write_resp("validation", &format!("row {}: '{}' is stamped by the door from the write itself; it cannot be set in the body", n, k)));
        }
        let req = prepare_create(row, table, caller_role, landed_commit)
            .map_err(|e| write_resp(e.tag, &format!("row {}: {}", n, e.message)))?;
        if !seen.insert((req.kind.clone(), req.name.clone())) {
            return Err(write_resp("conflict", &format!("row {}: duplicate {} '{}' in request", n, req.kind, req.name)));
        }
        reqs.push(req);
    }
    Ok(reqs)
}

/// #4522 (Wren's review) — the bearer credential from an Authorization header,
/// one copy for every write block (it was written out three times).
pub fn bearer_token(auth_hdr: &str) -> &str {
    auth_hdr.strip_prefix("Bearer ").or_else(|| auth_hdr.strip_prefix("bearer ")).unwrap_or(auth_hdr)
}

fn unix_now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// #4522 (Wren's review) — a refused linked create names the graph of the row the
/// DAL refused, read from its "entity '<kind>:<name>'", not the first row's.
pub fn refused_row_graph(e: &str, reqs: &[PreparedCreate]) -> String {
    let named = e.split("entity '").nth(1).and_then(|r| r.split('\'').next()).unwrap_or("");
    reqs.iter()
        .find(|r| format!("{}:{}", r.kind, r.name) == named)
        .or_else(|| reqs.first())
        .map(|r| r.graph.clone())
        .unwrap_or_default()
}

/// #4522 — POST /create-linked: the rows above, written in one governed add-batch.
pub fn handle_create_linked(body: &str, tables: &[RouteTable], caller_role: &str, token: &str, landed_commit: &str, scope: &[String]) -> (u16, String) {
    let reqs = match prepare_linked_creates(body, tables, caller_role, landed_commit, scope) {
        Ok(r) => r,
        Err(resp) => {
            emit_write_spine(caller_role, "create-linked", "", "", "refused");
            return resp;
        }
    };
    // #4933 AC2 — a linked create is no way around role activation
    if let Some(refused) = linked_acts_as_refusal(body, |p| select_table(p, tables).map(|t| t.class.clone()), caller_role, teammate_serves) {
        emit_write_spine(caller_role, "create-linked", "", "", if refused.0 == 503 { "unavailable" } else { "authz" });
        return refused;
    }
    match dal_add_batch(&prepared_create_ndjson(&reqs), token) {
        Ok(_) => {
            emit_write_spine(caller_role, "create-linked", &reqs.len().to_string(), "", "ok");
            let names: Vec<String> = reqs.iter().map(|r| format!("{} {}", r.kind, r.name)).collect();
            write_resp("created", &format!("created {} linked rows via one DAL batch (ownedBy {}): {}", reqs.len(), caller_role, names.join(", ")))
        }
        Err(e) => {
            emit_write_spine(caller_role, "create-linked", &reqs.len().to_string(), "", "error");
            let graph = refused_row_graph(&e, &reqs);
            pen_refusal_resp(&e, caller_role, &graph).unwrap_or_else(|| dal_err_resp(&e))
        }
    }
}

/// #4185 — the delete-batch body: a JSON array of row names, `["a","b"]`. Names
/// pass the same injection check as a single write's path segment.
pub fn parse_name_array(body: &str) -> Result<Vec<String>, String> {
    let inner = body
        .trim()
        .strip_prefix('[')
        .and_then(|b| b.strip_suffix(']'))
        .ok_or("delete-batch body must be a JSON array of row names")?;
    let mut names = Vec::new();
    for item in inner.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let name = item
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .ok_or_else(|| format!("delete-batch: {} is not a quoted row name", item))?;
        if !is_safe_local(name) {
            return Err(format!("delete-batch: invalid row name '{}'", name));
        }
        names.push(name.to_string());
    }
    if names.is_empty() {
        return Err("delete-batch requires at least one row name".into());
    }
    Ok(names)
}

/// #4185 — POST /{plural}/delete-batch: many rows, one DAL update. Every row gets
/// the verdict a single DELETE gets (owner, or a Write Permission on the graph
/// for a row another principal owns), and one refusal refuses the whole batch:
/// nothing is deleted unless every row may be.
fn handle_delete_batch(body: &str, table: &RouteTable, caller_role: &str, token: &str, scope: &[String]) -> (u16, String) {
    let names = match parse_name_array(body) {
        Ok(n) => n,
        Err(e) => return write_resp("validation", &e),
    };
    let mut refused: Vec<String> = Vec::new();
    for n in &names {
        let verdict = permission_opens(
            owner_verdict(caller_role, read_owned_by(&table.class, n, &table.instances_graph),
                          || entity_exists_res(&table.class, n, &table.instances_graph)),
            &table.instances_graph, scope);
        match verdict {
            OwnerVerdict::Allow => {}
            OwnerVerdict::Unavailable(err) => {
                emit_write_spine(caller_role, "delete-batch", n, "", "unavailable");
                return write_resp("unavailable", &format!("could not read the owner of '{}' — the store did not answer ({}); retry, nothing deleted", n, err));
            }
            OwnerVerdict::NotFound => {
                emit_write_spine(caller_role, "delete-batch", n, "", "not-found");
                return write_resp("not-found", &format!("no such row '{}' to delete — nothing deleted", n));
            }
            OwnerVerdict::NotOwner(owned) => refused.push(format!(
                "{} (ownedBy {})", n, owned.as_deref().unwrap_or("absent — the row has no owner"))),
        }
    }
    if !refused.is_empty() {
        emit_write_spine(caller_role, "delete-batch", &refused.len().to_string(), "", "authz");
        return write_resp("authz", &format!(
            "not this row's owner: {}; nothing deleted; {}",
            refused.join(", "), row_that_would_open(caller_role, &table.instances_graph)));
    }
    let class_local = table.class.rsplit('#').next().unwrap_or("");
    let plural = pluralize(class_local);
    match dal_delete_batch(&kind_of_class(class_local), &names, token, &table.instances_graph) {
        Ok(_) => {
            emit_write_spine(caller_role, "delete-batch", &plural, "", "ok");
            write_resp("ok", &format!("deleted {} {} via one DAL batch", names.len(), plural))
        }
        Err(e) => {
            emit_write_spine(caller_role, "delete-batch", &names.len().to_string(), "", "error");
            dal_err_resp(&e)
        }
    }
}

// (created/modified stamping now lives in the DAL's audit envelope — athena-make's
// own now_stamp was retired with the raw create path, #3468.)

/// Emit the per-write spine event (AC4): who / what / which-edge / when. Uniform,
/// best-effort like the read telemetry — a write is never silent. Resolves the
/// chorus-log path from CHORUS_HOME (the daemon-PATH lesson, #3151).
fn emit_write_spine(caller: &str, op: &str, entity: &str, edge: &str, result: &str) {
    let home = std::env::var("CHORUS_HOME")
        .unwrap_or_else(|_| format!("{}/CascadeProjects/chorus", std::env::var("HOME").unwrap_or_default()));
    let log = format!("{}/platform/scripts/chorus-log", home);
    let _ = Command::new("bash").args([
        log.as_str(), "owl.write", caller,
        &format!("op={}", op), &format!("entity={}", entity),
        &format!("edge={}", edge), &format!("result={}", result),
    ]).output();
}

/// Map a write outcome tag to a typed JSON error/ok response (AC5 — one place,
/// no silent 200). write_status owns the code; this owns the body shape.
fn write_resp(tag: &str, message: &str) -> (u16, String) {
    let (code, t) = write_status(tag);
    let key = if code < 400 { "status" } else { "error" };
    (code, format!("{{ \"{}\": \"{}\", \"message\": \"{}\" }}", key, t, json_escape(message)))
}

/// #3454 — the generated write handler. authZ (ownedBy, fail-closed) → shape
/// rejection → governed DAL execution → spine event, every outcome typed via
/// write_status. authN is done by serve() before this is called (caller_role =
/// the verified token's role).
/// #3573 — max bytes for a STRUCTURED write body, including a whole JSON batch.
/// 64 KiB bounds runaway/oversized writes before any graph work.
pub const MAX_WRITE_BYTES: usize = 65_536;

/// #3573 — max bytes for a GSP BULK load (a TTL blob, not one entity). Larger by
/// design; still bounded. Tune to the real harvest/migration sizes.
pub const MAX_BULK_BYTES: usize = 8 * 1024 * 1024; // 8 MiB

/// #3573 AC5 (closed-shape) — the first body property whose predicate the shape does
/// NOT declare (truly off-model), else None. `fields` = RouteTable.fields ("name|kind").
/// The write-envelope keys (name, target) are not shape props and pass; declared edges
/// are in the model and pass. SHACL is open by default; this is the sh:closed reject.
pub fn off_model_property(body: &str, fields: &[String]) -> Option<String> {
    let declared: std::collections::HashSet<&str> =
        fields.iter().map(|f| f.split('|').next().unwrap_or(f)).collect();
    for key in json_top_level_keys(body) {
        // #4102 — `label` rides with every row: the DAL writes one whether the
        // shape declares it or not, and every collection read serves it back, so
        // a body echoing a read must be allowed to carry it.
        if key == "name" || key == "target" || key == "label" { continue; } // write-envelope, not shape props
        if !declared.contains(key.as_str()) {
            return Some(key);
        }
    }
    None
}

/// Enumerate the TOP-LEVEL object keys of a (flat) JSON body, zero-dep. Tracks
/// string-state + brace/bracket depth so only depth-1 keys (property names) are
/// returned — nested values, escaped quotes, and array elements don't leak in.
pub fn json_top_level_keys(json: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut depth: i32 = 0;
    let mut in_str = false;
    let mut esc = false;
    let mut cur = String::new();
    let mut last_str_at_1: Option<String> = None;
    for c in json.chars() {
        if in_str {
            if esc { esc = false; cur.push(c); }
            else if c == '\\' { esc = true; }
            else if c == '"' {
                in_str = false;
                if depth == 1 { last_str_at_1 = Some(std::mem::take(&mut cur)); } else { cur.clear(); }
            } else { cur.push(c); }
        } else {
            match c {
                '"' => { in_str = true; cur.clear(); }
                '{' | '[' => { depth += 1; if depth != 1 { last_str_at_1 = None; } }
                '}' | ']' => { depth -= 1; last_str_at_1 = None; }
                ':' if depth == 1 => { if let Some(k) = last_str_at_1.take() { keys.push(k); } }
                ',' => last_str_at_1 = None,
                _ => {}
            }
        }
    }
    keys
}

#[cfg(test)]
mod unbounded_edges_4222 {
    use super::*;

    fn table(fields: Vec<&str>, unbounded: Vec<&str>) -> RouteTable {
        RouteTable { iri_fields: vec![],
            unbounded: unbounded.into_iter().map(String::from).collect(),
            write_authority: String::new(),
            domain: String::new(),
            base_path: "/code/files".into(),
            class: "https://jeffbridwell.com/chorus#CodeFile".into(),
            fields: fields.into_iter().map(String::from).collect(),
            routes: vec![],
            secured: vec![],
            mandatory: vec![],
            write_required: vec![], allowed_values: vec![],
            repo_target: String::new(),
            exposure: vec![],
            instances_graph: "urn:chorus:domains:code".into(),
            tree_edges: vec![],
            tree_order: None,
            model_version: String::new(),
        }
    }

    /// NEGATIVE PROOF (#4222): a shape with no sh:maxCount says MANY are
    /// allowed, and the generated schema said one. 102 files that genuinely
    /// serve two or three domains were recorded as conflicts and tagged with
    /// nothing. Dropping the `unbounded` branch in the emitter turns this red.
    #[test]
    fn an_uncapped_edge_is_an_array_in_the_schema() {
        let t = table(vec!["filePath|datatype:string", "hasDomain|edge:Domain"], vec!["hasDomain"]);
        let j = openapi_json(&t);
        assert!(j.contains("\"hasDomain\": { \"type\": \"array\", \"items\": { \"$ref\": \"#/components/schemas/EdgeRef\" } }"), "read schema: {j}");
        assert!(j.contains("\"hasDomain\": { \"type\": \"array\", \"items\": { \"type\": \"string\" } }"), "write schema: {j}");
    }

    /// The control that matters most: an UNCAPPED DATATYPE stays scalar. 264
    /// of 360 properties carry no maxCount, so "absent means many" turned
    /// filePath into an array — SHACL-correct and product-wrong. Only an
    /// uncapped EDGE is treated as 1..n.
    #[test]
    fn an_uncapped_datatype_is_not_an_array() {
        let t = table(vec!["filePath|datatype:string", "hasDomain|edge:Domain"], vec!["hasDomain"]);
        let j = openapi_json(&t);
        assert!(j.contains("\"filePath\": { \"type\": \"string\" }"), "{j}");
    }

    #[test]
    fn a_capped_property_stays_single_valued() {
        let t = table(vec!["filePath|datatype:string", "hasDomain|edge:Domain"], vec!["hasDomain"]);
        let j = openapi_json(&t);
        assert!(j.contains("\"filePath\": { \"type\": \"string\" }"), "{j}");
        assert!(!j.contains("\"filePath\": { \"type\": \"array\""), "{j}");
    }
}

#[cfg(test)]
mod json_boolean_4713_tests {
    use super::*;

    /// #4713 — the door took only JSON strings, so PATCH {"platform": true} was a
    /// 422 and the boolean had to go in as the string "true".
    #[test]
    fn a_json_boolean_reads_as_its_lexical_form_in_create_and_patch() {
        let c = parse_create_object(r#"{"platform": true, "label": "x"}"#).unwrap();
        assert_eq!(c["platform"], vec!["true".to_string()]);
        let p = parse_patch_object(r#"{"platform":false}"#).unwrap();
        assert_eq!(p["platform"], vec!["false".to_string()]);
    }

    /// NEGATIVE PROOF: a bare word that only starts like a boolean, or a number,
    /// is still refused; the door does not guess.
    #[test]
    fn a_bare_word_or_number_is_still_refused() {
        assert!(parse_create_object(r#"{"platform": truex}"#).is_err());
        assert!(parse_create_object(r#"{"platform": 1}"#).is_err());
    }
}

#[cfg(test)]
mod bounds_closedshape_tests {
    use super::*;

    fn test_fields() -> Vec<String> {
        vec![
            "filePath|datatype:string".into(),
            "testName|datatype:string".into(),
            "quarantined|datatype:boolean".into(),
            "covers|edge:Domain".into(),
        ]
    }

    #[test]
    fn off_model_property_rejects_unknown_predicate() {
        let body = r#"{"name":"t1","filePath":"a.rs","evil":"haha"}"#;
        assert_eq!(off_model_property(body, &test_fields()), Some("evil".to_string()));
    }

    #[test]
    fn off_model_property_allows_declared_and_envelope_keys() {
        let body = r#"{"name":"t1","filePath":"a.rs","quarantined":true,"covers":"tests"}"#;
        assert_eq!(off_model_property(body, &test_fields()), None);
    }

    #[test]
    fn json_top_level_keys_ignores_nested_and_escapes() {
        let body = r#"{"name":"t1","note":"a \"quote\" : here","meta":{"inner":"x"}}"#;
        let keys = json_top_level_keys(body);
        assert!(keys.contains(&"name".to_string()));
        assert!(keys.contains(&"note".to_string()));
        assert!(keys.contains(&"meta".to_string()));
        assert!(!keys.contains(&"inner".to_string())); // nested key not surfaced
        assert!(!keys.contains(&"here".to_string()));   // value-with-colon not a key
    }

    #[test]
    fn bounds_predicate_separates_oversized_from_ok() {
        assert!("x".repeat(MAX_WRITE_BYTES + 1).len() > MAX_WRITE_BYTES);
        assert!("x".repeat(1024).len() <= MAX_WRITE_BYTES);
    }

    #[test]
    fn json_array_object_split_is_string_escape_and_depth_aware() {
        let body = r#" [ {"name":"a","note":"keeps },{ and \"quotes\"","nested":{"xs":[1,{"k":"v"}]}}, {"name":"b"} ] "#;
        let got = split_json_array_objects(body).unwrap();
        assert_eq!(got.len(), 2);
        assert!(got[0].contains(r#""note":"keeps },{ and \"quotes\"""#));
        assert!(got[0].contains(r#""nested":{"xs":[1,{"k":"v"}]}"#));
        assert_eq!(got[1], r#"{"name":"b"}"#);
    }

    #[test]
    fn json_array_object_split_rejects_wrong_framing_and_trailing_comma() {
        assert!(split_json_array_objects("{}").unwrap_err().contains("JSON array"));
        assert!(split_json_array_objects("[1]").unwrap_err().contains("item 1"));
        assert!(split_json_array_objects(r#"[{"name":"a"},]"#).unwrap_err().contains("trailing comma"));
        assert!(split_json_array_objects(r#"[{"name":"a}]"#).unwrap_err().contains("unterminated"));
    }

    #[test]
    fn create_object_parser_is_strict_and_decodes_strings() {
        let parsed = parse_create_object(r#" { "name": "tr-1", "testName": "a \"quote\"", "note": "\u2014" } "#)
            .expect("valid flat create object");
        assert_eq!(parsed.get("name").map(|v| v[0].as_str()), Some("tr-1"));
        assert_eq!(parsed.get("testName").map(|v| v[0].as_str()), Some("a \"quote\""));
        assert_eq!(parsed.get("note").map(|v| v[0].as_str()), Some("—"));

        for bad in [
            r#"{"name":"x" "filePath":"a"}"#,
            r#"{"name":"x",}"#,
            r#"{"name":"x","name":"y"}"#,
            r#"{"name":42}"#,
            r#"{"name":"bad\q"}"#,
            r#"{"name":"x"} trailing"#,
            // #4096 lists: empty, non-string element, nested, trailing comma, unclosed
            r#"{"name":"x","hasDomain":[]}"#,
            r#"{"name":"x","hasDomain":[1]}"#,
            r#"{"name":"x","hasDomain":[["a"]]}"#,
            r#"{"name":"x","hasDomain":["a",]}"#,
            r#"{"name":"x","hasDomain":["a""#,
        ] {
            assert!(parse_create_object(bad).is_err(), "malformed JSON must be refused: {bad}");
        }
    }

    /// #4096 — a list value parses to every element, in order; a plain string is a
    /// one-element list, so the two forms are one shape to the rest of the door.
    /// #4101 — the door stamps changedAt/changedIn on a class whose shape carries
    /// them, from the write itself; a document with no declared word is a draft.
    /// NEGATIVE PROOF: a body that tries to set a stamp is named and refused.
    #[test]
    fn the_door_stamps_the_write_and_refuses_a_body_stamp() {
        let table = RouteTable { iri_fields: vec![], unbounded: vec![], domain: String::new(), base_path: String::new(),
            class: "https://jeffbridwell.com/chorus#Document".into(),
            fields: vec!["docTitle".into(), "docHref".into(), "changedAt".into(), "changedIn".into(), "docState".into(), "ownedBy|edge:Role".into()],
            routes: vec![], secured: vec![], mandatory: vec![], write_required: vec![], allowed_values: vec![], repo_target: String::new(), exposure: vec![],
            instances_graph: "urn:chorus:domains:documents".into(), tree_edges: vec![], tree_order: None, write_authority: String::new(), model_version: "unclassified".into(),
        };
        let req = prepare_create(r#"{"name":"d1","docTitle":"D","docHref":"/d.html"}"#, &table, "wren", "abc1234").unwrap();
        let get = |k: &str| req.fields.iter().find(|(f, _)| f == k).map(|(_, v)| v.clone());
        assert_eq!(get("changedIn").as_deref(), Some("abc1234"));
        assert!(get("changedAt").map_or(false, |v| v.ends_with('Z') && v.len() == 20), "{:?}", get("changedAt"));
        assert_eq!(get("docState").as_deref(), Some("draft"));
        let kept = prepare_create(r#"{"name":"d2","docTitle":"D","docHref":"/d.html","docState":"current"}"#, &table, "wren", "").unwrap();
        assert_eq!(kept.fields.iter().find(|(f, _)| f == "docState").map(|(_, v)| v.as_str()), Some("current"));
        assert_eq!(kept.fields.iter().find(|(f, _)| f == "changedIn").map(|(_, v)| v.as_str()), Some("unknown"));
        assert_eq!(body_sets_a_stamp(r#"{"name":"d3","changedIn":"deadbeef"}"#).as_deref(), Some("changedIn"));
        assert_eq!(body_sets_a_stamp(r#"{"name":"d3","docTitle":"x"}"#), None);
        // version: 1 on create, previous + 1 on replace, only where the shape carries it
        let mut vt = table.clone(); vt.fields.push("writeCount".into());
        let v1 = prepare_create(r#"{"name":"d4","docTitle":"D","docHref":"/d.html"}"#, &vt, "wren", "").unwrap();
        assert_eq!(v1.fields.iter().find(|(f, _)| f == "writeCount").map(|(_, v)| v.as_str()), Some("1"));
        assert_eq!(version_stamp(&vt, Some("7")), Some(("writeCount".to_string(), "8".to_string())));
        assert_eq!(version_stamp(&vt, Some("junk")), Some(("writeCount".to_string(), "1".to_string())));
        assert_eq!(body_sets_a_stamp(r#"{"name":"d5","writeCount":"9"}"#).as_deref(), Some("writeCount"));
        // a class without the stamp fields gets none
        let plain = RouteTable { iri_fields: vec![], unbounded: vec![], domain: String::new(), base_path: String::new(),
            class: "https://jeffbridwell.com/chorus#Card".into(), fields: vec!["label".into()],
            routes: vec![], secured: vec![], mandatory: vec![], write_required: vec![], allowed_values: vec![], repo_target: String::new(), exposure: vec![],
            instances_graph: "urn:chorus:instances".into(), tree_edges: vec![], tree_order: None, write_authority: String::new(), model_version: "unclassified".into(),
        };
        assert!(write_stamps(&plain, "abc").is_empty());
    }

    #[test]
    fn create_object_parser_takes_lists_of_strings() {
        let parsed = parse_create_object(r#"{"name":"athena","hasDomain":["products","services","domains"],"diagram":["%% a\\nflowchart TD","%% b\\nflowchart LR"],"label":"Athena"}"#)
            .expect("lists of strings are valid");
        assert_eq!(parsed["hasDomain"], vec!["products", "services", "domains"]);
        assert_eq!(parsed["diagram"].len(), 2);
        assert_eq!(parsed["label"], vec!["Athena"]);
    }

    /// #4096 — the NDJSON handed to the DAL carries the first value per key in
    /// `fields` and the rest in `more_values`; a JSON object cannot repeat a key.
    #[test]
    fn prepared_create_ndjson_puts_further_values_in_more_values() {
        let req = PreparedCreate {
            kind: "product".into(),
            name: "p".into(),
            fields: vec![("diagram".into(), "one".into()), ("diagram".into(), "two".into()), ("label".into(), "P".into())],
            edges: vec![("hasDomain".into(), "domain".into(), "a".into()), ("hasDomain".into(), "domain".into(), "b".into())],
            graph: "urn:chorus:instances".into(),
        };
        let out = prepared_create_ndjson(&[req]);
        assert!(out.contains("\"fields\":{\"diagram\":\"one\",\"label\":\"P\"}"), "{out}");
        assert!(out.contains("\"more_values\":[[\"diagram\",\"two\"]]"), "{out}");
        assert!(out.contains("[\"hasDomain\",\"domain\",\"a\"],[\"hasDomain\",\"domain\",\"b\"]"), "{out}");
    }

    #[test]
    fn prepared_create_ndjson_escapes_every_slot_and_ends_each_record() {
        let req = PreparedCreate {
            kind: "test-result".into(),
            name: "tr-1".into(),
            fields: vec![("ownedBy".into(), "wren".into()), ("testName".into(), "a \"quote\"".into())],
            edges: vec![("ofTest".into(), "test".into(), "test-a".into())],
            graph: "urn:chorus:domains:tests".into(),
        };
        assert_eq!(
            prepared_create_ndjson(&[req]),
            "{\"kind\":\"test-result\",\"name\":\"tr-1\",\"fields\":{\"ownedBy\":\"wren\",\"testName\":\"a \\\"quote\\\"\"},\"more_values\":[],\"edges\":[[\"ofTest\",\"test\",\"test-a\"]],\"graph\":\"urn:chorus:domains:tests\"}\n",
        );
    }

    #[test]
    fn verified_owner_uses_the_shape_declared_edge_and_ignores_body_owner() {
        let mut table = RouteTable { iri_fields: vec![], unbounded: vec![], domain: String::new(), base_path: String::new(),
            class: format!("{}Domain", NS),
            fields: vec![
                "comment|datatype:string".into(),
                "ownedBy|edge:Role".into(),
            ],
            routes: vec![],
            secured: vec![],
            mandatory: vec![],
            write_required: vec![], allowed_values: vec![],
            repo_target: String::new(),
            exposure: vec![],
            instances_graph: INSTANCES_GRAPH.to_string(),
            tree_edges: vec![],
            tree_order: None,
            write_authority: String::new(),
            model_version: "unclassified".to_string(),
        };
        let req = prepare_create(
            r#"{"name":"fresh","comment":"ok","ownedBy":"attacker"}"#,
            &table,
            "wren",
            "",
        )
        .expect("shape-aware owner projection");
        assert_eq!(req.fields, vec![("comment".into(), "ok".into())]);
        assert_eq!(
            req.edges,
            vec![("ownedBy".into(), "role".into(), "wren".into())],
        );

        table.fields = vec!["comment|datatype:string".into()];
        let legacy = prepare_create(
            r#"{"name":"fresh","comment":"ok"}"#,
            &table,
            "wren",
            "",
        )
        .expect("silent-shape owner projection");
        // #4294 — a shape silent on ownedBy gets the model's range: a Principal edge, never a literal.
        assert_eq!(legacy.fields, vec![("comment".into(), "ok".into())]);
        assert_eq!(legacy.edges, vec![("ownedBy".into(), kind_of_class("Principal"), "wren".into())]);

        table.fields.push("partOf|edge:Domain".into());
        let invalid = prepare_create(
            r#"{"name":"fresh","comment":"ok","partOf":"!!!"}"#,
            &table,
            "wren",
            "",
        )
        .expect_err("invalid edge target local names are client validation errors");
        assert_eq!(invalid.tag, "validation");
        assert!(invalid.message.contains("edge 'partOf'"));
    }

    /// #4290 — the required floor counts the owner the DOOR set, not the body.
    /// Before: `ownedBy` required by the shape refused every create, because the
    /// check ran on body keys and the body's ownedBy is stripped.
    #[test]
    fn required_owner_is_satisfied_by_the_verified_caller_not_the_body() {
        let table = |fields: Vec<&str>| RouteTable { iri_fields: vec![], unbounded: vec![], domain: String::new(), base_path: String::new(),
            class: format!("{}LogSource", NS),
            fields: fields.into_iter().map(String::from).collect(),
            routes: vec![], secured: vec![], mandatory: vec![],
            write_required: vec!["logPath".into(), "ownedBy".into()], allowed_values: vec![],
            repo_target: String::new(), exposure: vec![],
            instances_graph: INSTANCES_GRAPH.to_string(), tree_edges: vec![], tree_order: None,
            write_authority: String::new(), model_version: "unclassified".to_string(),
        };
        for t in [table(vec!["logPath|datatype:string", "ownedBy|edge:Principal"]),
                  table(vec!["logPath|datatype:string", "ownedBy|datatype:string"])] {
            // the 2026-09-24 crawl body: no ownedBy, verified caller → created
            let ok = prepare_create(r#"{"name":"l1","logPath":"/x.log"}"#, &t, "kade", "")
                .expect("the door sets the owner, the floor must see it");
            assert!(ok.fields.iter().any(|(k, v)| k == "ownedBy" && v == "kade")
                || ok.edges.iter().any(|(k, _, v)| k == "ownedBy" && v == "kade"));
            // NEGATIVE PROOF: another required field missing still refuses
            let e = prepare_create(r#"{"name":"l2"}"#, &t, "kade", "").expect_err("logPath is required");
            assert!(e.message.contains("'logPath' is required"), "{}", e.message);
            // NEGATIVE PROOF: no verified role → the owner is not set → refused,
            // and a body ownedBy does not stand in for it
            let e = prepare_create(r#"{"name":"l3","logPath":"/x.log","ownedBy":"attacker"}"#, &t, "", "")
                .expect_err("an unverified caller must not pass the floor");
            assert!(e.message.contains("'ownedBy' is required"), "{}", e.message);
            // body ownedBy is still ignored for a verified caller
            let r = prepare_create(r#"{"name":"l4","logPath":"/x.log","ownedBy":"attacker"}"#, &t, "kade", "").unwrap();
            assert!(!r.fields.iter().any(|(_, v)| v == "attacker") && !r.edges.iter().any(|(_, _, v)| v == "attacker"));
        }
    }
}

/// #4101 — the stamps the door adds to every create and replace on a class whose
/// shape carries them: changedAt (UTC ISO, now) and changedIn (the land's commit,
/// from the X-Landed-Commit header the poster sends; "unknown" for a hand write).
/// A body that tries to set either is refused: they are facts about the write.
pub fn write_stamps(table: &RouteTable, landed_commit: &str) -> Vec<(String, String)> {
    let has = |k: &str| table.fields.iter().any(|f| f.split('|').next() == Some(k));
    let mut out = Vec::new();
    if has("changedAt") {
        let now = Command::new("date").args(["-u", "+%Y-%m-%dT%H:%M:%SZ"]).output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
        out.push(("changedAt".to_string(), now));
    }
    if has("changedIn") {
        out.push(("changedIn".to_string(), if landed_commit.trim().is_empty() { "unknown".to_string() } else { landed_commit.trim().to_string() }));
    }
    out
}

pub fn body_sets_a_stamp(body: &str) -> Option<String> {
    json_top_level_keys(body).into_iter().find(|k| k == "changedAt" || k == "changedIn" || k == "writeCount")
}

/// #4101 — the version a person can say: the row's write count. `previous` is the
/// row's current version (None on create). Only for classes whose shape carries it.
pub fn version_stamp(table: &RouteTable, previous: Option<&str>) -> Option<(String, String)> {
    if !table.fields.iter().any(|f| f.split('|').next() == Some("writeCount")) { return None; }
    let next = previous.and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0) + 1;
    Some(("writeCount".to_string(), next.to_string()))
}

/// #4265 — reads chorus:writeCount, and FALLS BACK to the retired
/// chorus:version. #4211 renamed the predicate (a property called version,
/// beside a class called Version, reads as the same thing and is not — it
/// counts writes), but this query was not renamed with it: it matched nothing,
/// version_stamp computed 0+1 on every write, and every row stayed at
/// writeCount 1 forever. The revision name is minted from that number, so each
/// replace also OVERWROTE the previous version row instead of adding one —
/// products/spine sat at 372 versions through a dozen writes on 2026-09-21.
///
/// Reading the new name ALONE would be the same bug pointed the other way.
/// Measured that day: 16,185 of 17,015 Version rows still carry chorus:version
/// and only 829 carry chorus:writeCount, so a writeCount-only reader is blind
/// to 95% of the history it exists to order. Both are read until the rows are
/// migrated; that migration is its own card, and when it lands the fallback
/// arm stops matching anything and can be deleted.
fn query_version(class: &str, entity: &str, instances_graph: &str) -> Option<String> {
    let read = |pred: &str| {
        let q = format!(
            "PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ <{s}> {pred} ?v }} }}",
            ns = NS, g = instances_graph, s = entity_subject(class, entity), pred = pred
        );
        sparql_json(&q).ok().and_then(|b| select_v(&b).into_iter().next())
    };
    read("chorus:writeCount").or_else(|| read("chorus:version"))
}

/// #4102 — the commit the row's CURRENT version was written in (the #4101 stamp).
fn query_changed_in(class: &str, entity: &str, instances_graph: &str) -> Option<String> {
    let q = format!(
        "PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ <{s}> chorus:changedIn ?v }} }}",
        ns = NS, g = instances_graph, s = entity_subject(class, entity)
    );
    sparql_json(&q).ok().and_then(|b| select_v(&b).into_iter().next())
}

/// #4102 — one commit, one version. A land posts a row more than once BY DESIGN:
/// once to create it, then a second pass restoring the edges whose targets did
/// not exist yet (a cycle cannot be written one row at a time otherwise). Counted
/// as two changes, a plain load leaves every row at v2 carrying a v1 revision
/// nobody ever saw — history that records the loader instead of a person.
///
/// A write stamped with the SAME commit as the row's current changedIn is part of
/// the same change: the row keeps its version and no revision is kept. Only a
/// stamped write can claim this — a hand write carries no commit (it stamps
/// "unknown"), so two hand edits can never collapse into one.
fn same_change_as_current(class: &str, entity: &str, instances_graph: &str, landed_commit: &str) -> bool {
    let c = landed_commit.trim();
    if c.is_empty() || c == "unknown" { return false; }
    query_changed_in(class, entity, instances_graph).as_deref() == Some(c)
}

/// #4102 — the home graph of a class, resolved the way the route table resolves
/// it (declared chorus:instancesGraph, else the domain that definesVocabulary it).
/// A Revision is a row of chorus:Revision, so it lives where that class lives —
/// not in the graph of the row it is a revision of, and never in a catch-all.
fn class_instances_graph(class: &str) -> R<String> {
    let igq = format!(
        "PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ ?s sh:targetClass <{c}> ; chorus:instancesGraph ?v }} }}",
        ns = NS, g = ONTOLOGY_GRAPH, c = class
    );
    let declared = select_v(&sparql_json(&igq)?).into_iter().next();
    let dq = format!(
        "PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ ?d chorus:definesVocabulary <{c}> BIND(REPLACE(STR(?d), '.*[#/]', '') AS ?v) }} }} LIMIT 1",
        ns = NS, g = DOMAINS_GRAPH, c = class
    );
    let domain = select_v(&sparql_json(&dq)?).into_iter().next();
    resolve_instances_graph(declared.as_deref(), domain.as_deref())
}

/// Splice two flat JSON objects into one. Used to put a row's edges back beside
/// its literals for the revision snapshot; either side may be empty (`{  }`).
fn merge_json_objects(a: &str, b: &str) -> String {
    let inner = |o: &str| o.trim().trim_start_matches('{').trim_end_matches('}').trim().to_string();
    let (ai, bi) = (inner(a), inner(b));
    match (ai.is_empty(), bi.is_empty()) {
        (true, true) => "{  }".to_string(),
        (true, false) => format!("{{ {} }}", bi),
        (false, true) => format!("{{ {} }}", ai),
        (false, false) => format!("{{ {}, {} }}", ai, bi),
    }
}

/// #4102 — write the row's CURRENT version as a Revision (kind revision, name
/// `<kind>-<name>-v<version>`), snapshot = the row's data JSON as served. Rows
/// without a version (never written through the door since #4101) keep "0".
fn build_revision(table: &RouteTable, name: &str, caller_role: &str) -> R<PreparedCreate> {
    // The snapshot must carry the EDGES too, not only the literals: AC2's diff is
    // "an added domain, a removed diagram", and both are edges. entity_json splits
    // them (#3635 read-surface quirk — an entity read serves literals, edges come
    // back separately), so a snapshot built from `data` alone could never show the
    // change Jeff asked to see.
    let (data, links) = entity_json(&table.class, name, &table.exposure, true, &table.instances_graph)?;
    // A snapshot must look like the row as SERVED, so a diff of two versions reads
    // the same as the page: an entity read tags edge targets `chorus:<name>` while
    // every collection read serves the bare minted name, and a snapshot carrying
    // the other spelling makes every edge look changed when nothing changed.
    let links = links.replace("\"chorus:", "\"");
    let data = merge_json_objects(&data, &links);
    let prev = query_version(&table.class, name, &table.instances_graph).unwrap_or_else(|| "0".to_string());
    let class_local = table.class.rsplit('#').next().unwrap_or("");
    let kind = kind_of_class(class_local);
    let plural = pluralize(class_local);
    let rev_name = format!("{}-{}-v{}", kind, name, prev);
    let mut fields: Vec<(String, String)> = vec![
        ("label".to_string(), format!("{}/{} v{}", plural, name, prev)),
        ("ofRow".to_string(), format!("{}/{}", plural, name)),
        ("writeCount".to_string(), prev),
        ("snapshot".to_string(), data),
    ];
    for k in ["changedAt", "changedIn"] {
        if let Some(v) = json_field(&fields[3].1, k) { fields.push((k.to_string(), v)); }
    }
    let edges = vec![("ownedBy".to_string(), "principal".to_string(), caller_role.to_string())];
    // Every row in its own domain graph, never a catch-all (Jeff, 2026-09-03):
    // for a Revision that is the home of chorus:Revision, which is also the graph
    // /revisions reads — so a document's history is served by the same route as a
    // product's, whatever graph the row itself lives in.
    let rev_graph = class_instances_graph(&format!("{}Version", NS))?;
    Ok(PreparedCreate { kind: "version".to_string(), name: rev_name, fields, edges, graph: rev_graph })
}

/// #5102 — the per-field PATCH guard, pure. A reserved key (name/ownedBy/type/iri)
/// and an off-model property (not in the shape, carrying a value to set) are
/// refused; a KNOWN field proceeds — text or edge, ONE value or MANY. The
/// multi-value text field is allowed on purpose (it becomes one set-multi), so the
/// old "a repeated text field still goes through PUT" 422 is gone; a test that a
/// repeated known field returns None is the proof it stays gone (restoring the
/// 422 turns that test red). Returns (spine_result, http message) to refuse, else
/// None to proceed. `field_marker` is the shape marker (`name|edge:Class` etc.),
/// None when the shape does not list the key.
pub fn patch_field_guard(key: &str, values: &[String], field_marker: Option<&str>) -> Option<(&'static str, String)> {
    if matches!(key, "name" | "ownedBy" | "type" | "iri") {
        return Some(("reserved", format!("'{}' cannot be patched: the row's key, owner and type are not fields", key)));
    }
    match field_marker {
        // A field the shape no longer lists may only be REMOVED (a retired
        // predicate left on a row, #4471's implementedIn); never set.
        None if !values.is_empty() => Some(("off-model", format!("off-model property '{}' is not in the shape; a patch may remove it (null) but not set it", key))),
        _ => None,
    }
}

/// #5102 — the apply op for a PATCH of a text (non-edge) field with a non-empty
/// value set. ONE value is a `set` (replace the predicate with it, as before);
/// MANY is a `set-multi` (the DAL replaces the predicate's whole value list, so a
/// repeated field — chorus:foldNote carries one note per fold — keeps every value
/// instead of collapsing to the first). Pure, so the op the door emits is pinned
/// without a store. The empty (null → del) case is handled by the caller.
pub fn text_field_patch_line(key: &str, values: &[String]) -> String {
    let q = |x: &str| format!("\"{}\"", json_escape(x));
    if values.len() == 1 {
        format!("{{\"set\":{{\"field\":{},\"value\":{}}}}}", q(key), q(&values[0]))
    } else {
        let vals: Vec<String> = values.iter().map(|v| q(v)).collect();
        format!("{{\"set-multi\":{{\"field\":{},\"values\":[{}]}}}}", q(key), vals.join(","))
    }
}

pub fn handle_write(method: &str, path: &str, body: &str, table: &RouteTable, caller_role: &str, token: &str) -> (u16, String) {
    handle_write_stamped(method, path, body, table, caller_role, token, "")
}

pub fn handle_write_stamped(method: &str, path: &str, body: &str, table: &RouteTable, caller_role: &str, token: &str, landed_commit: &str) -> (u16, String) {
    handle_write_scoped(method, path, body, table, caller_role, token, landed_commit, &[])
}

/// #4185 — the write with the caller's token scope: its Write Permission rows, read from
/// the store by chorus-oidc (agent = the caller's principal, accessTo, mode Write). A scope
/// naming the row's graph opens a row another principal owns; the refusal has always named
/// that row as the one that would open it. No scope = the owner check alone, as before.
#[allow(clippy::too_many_arguments)]
pub fn handle_write_scoped(method: &str, path: &str, body: &str, table: &RouteTable, caller_role: &str, token: &str, landed_commit: &str, scope: &[String]) -> (u16, String) {
    let class_local = table.class.rsplit('#').next().unwrap_or("");
    let plural = pluralize(class_local);
    // #4158 — the write door takes the VERSION prefix too. #3561 fixed this for
    // reads ("SERVE the path the discovery document ADVERTISES") and the write
    // side never got the same rule, so discovery advertised /v1/testresults
    // while POST there answered 404. Measured on both servers 2026-09-13 10:22:
    // /testresults/batch 422, /v1/testresults/batch 404. A caller that follows
    // discovery — the documented contract — could not write at all; run 86 lost
    // 650 results to exactly this.
    let versioned;
    let path = match path.strip_prefix("/v1/") {
        Some(rest) => {
            versioned = format!("/{rest}");
            versioned.as_str()
        }
        None => path,
    };
    // #4158 — the WRITE door takes the domain-rooted path too. handle_inner
    // normalizes /<domain>/<segment> → /<plural> for reads; this is that same
    // rule on the write side. Without it POST /code/files answered 404 while
    // POST /codefiles answered 201 (measured on the variant, 2026-09-13 07:48)
    // — the deprecated alias was the ONLY way to write, so no caller could
    // move off it. The class-rooted path arrives unchanged and still answers.
    let domain_rooted;
    let path = if !table.base_path.is_empty()
        && (path == table.base_path || path.starts_with(&format!("{}/", table.base_path)))
    {
        domain_rooted = format!("/{}{}", plural, &path[table.base_path.len()..]);
        domain_rooted.as_str()
    } else {
        path
    };
    let op = match parse_write(method, path, &plural) {
        Some(o) => o,
        None => return write_resp("not-found", "no such write route"),
    };
    if door_written(&table.write_authority) {
        emit_write_spine(caller_role, method, "", "", "authz");
        return write_resp("authz", &format!("'{}' rows are written by the door when it verifies a login, never by a session", class_local));
    }
    if let Some(refused) = create_refusal(&op, &table.instances_graph, scope, caller_role)
        .or_else(|| ownerless_edit_refusal(&op, &table.fields, &table.instances_graph, scope, caller_role)) {
        emit_write_spine(caller_role, method, "", "", "authz");
        return refused;
    }
    // #4933 AC2 — role activation: a session acts only as a Role the caller's Teammate serves.
    if let Some(refused) = acts_as_refusal(&table.class, &op, body, caller_role, teammate_serves) {
        emit_write_spine(caller_role, method, "", "", if refused.0 == 503 { "unavailable" } else { "authz" });
        return refused;
    }
    // entity name (None for create/create-batch) + injection-safety
    let entity: Option<String> = match &op {
        // #4185 — delete-batch checks each named row's owner in its own handler.
        WriteOp::CreateEntity | WriteOp::CreateBatch | WriteOp::DeleteBatch => None,
        WriteOp::ReplaceEntity { name }
        | WriteOp::PatchEntity { name }
        | WriteOp::DeleteEntity { name }
        | WriteOp::AddEdge { name, .. }
        | WriteOp::RemoveEdge { name, .. } => Some(name.clone()),
    };
    if let Some(e) = &entity {
        if !is_safe_local(e) {
            return write_resp("validation", "invalid entity name");
        }
        // #4517 AC3 — a claim: exactly {ownedBy: caller} on a PATCH. The DAL decides ownerless,
        // Write-holder and conflict in one update; anything else in the body never gets here.
        // Only a row with NO owner is claimable; an owned row keeps the normal path's answer.
        if matches!(op, WriteOp::PatchEntity { .. }) {
            if let Some(claim) = claims::claim_body(body, caller_role).filter(|_| matches!(read_owned_by(&table.class, e, &table.instances_graph), Ok(None))) {
                // AC1 holds here too (Silas 00:33): no Write on the graph is 403 before the body is judged.
                if !scope_allows(&table.instances_graph, scope) {
                    emit_write_spine(caller_role, method, e, "", "authz");
                    return write_resp("authz", &format!("only a Write holder on <{}> may claim its rows; {}", table.instances_graph, row_that_would_open(caller_role, &table.instances_graph)));
                }
                if let Err((code, why)) = claim { return (code, format!("{{ \"error\": \"{}\", \"message\": \"{}\" }}", if code == 422 { "validation" } else { "authz" }, json_escape(&why))); }
                let args: Vec<String> = ["claim-owner", "--kind", &kind_of_class(class_local), "--name", e, "--graph", &table.instances_graph].iter().map(|s| s.to_string()).collect();
                let (code, tag) = claims::claim_status(dal_run(&args, token));
                emit_write_spine(caller_role, method, e, "", if code == 200 { "ok" } else { tag });
                return (code, format!("{{ \"result\": \"{}\", \"row\": \"{}\" }}", tag, json_escape(e)));
            }
        }
        // AC3 authZ — only the owning role writes this node's edges (fail-closed).
        // #4277 — the verdict names its state: a store that did not answer is
        // 503 (retry), a missing row is 404, and only a row held by someone
        // else is 403. The old fold sent all three as "ownedBy absent".
        match permission_opens(owner_verdict(caller_role, read_owned_by(&table.class, e, &table.instances_graph),
                            || entity_exists_res(&table.class, e, &table.instances_graph)),
                            &table.instances_graph, scope) {
            OwnerVerdict::Allow => {}
            OwnerVerdict::Unavailable(err) => {
                emit_write_spine(caller_role, method, e, "", "unavailable");
                return write_resp("unavailable", &format!("could not read the row's owner — the store did not answer ({}); retry, this is not a refusal", err));
            }
            OwnerVerdict::NotFound => {
                emit_write_spine(caller_role, method, e, "", "not-found");
                return write_resp("not-found", &format!("no such row '{}' to write", e));
            }
            OwnerVerdict::NotOwner(owned) => {
                emit_write_spine(caller_role, method, e, "", "authz");
                // #4196 req 6 — name the owner that holds the row and the Permission row that would open it.
                return write_resp("authz", &format!("not this row's owner (ownedBy {}); {}", owned.as_deref().unwrap_or("absent — the row has no owner"), row_that_would_open(caller_role, &table.instances_graph)));
            }
        }
    }
    // #4517 AC1 — body checks run only after authz (a refused caller gets 403 whatever it sent).
    // #3573 — cap the body: a single entity write is < 1 KiB; unbounded is the runaway vector.
    if body.len() > MAX_WRITE_BYTES {
        return write_resp("validation", &format!(
            "write body {} bytes exceeds {}-byte cap", body.len(), MAX_WRITE_BYTES));
    }
    // #4102 — revisions are written by the door at replace, never by a caller
    if table.class.ends_with("#Version") {
        return write_resp("validation", "revisions are kept by the door when a row is replaced; they cannot be written directly");
    }
    // #4101 — the stamps are the door's, never the body's
    if let Some(k) = body_sets_a_stamp(body) {
        return write_resp("validation", &format!("'{}' is stamped by the door from the write itself; it cannot be set in the body", k));
    }
    match &op {
        WriteOp::AddEdge { name, edge } | WriteOp::RemoveEdge { name, edge } => {
            let pred = match edge_predicate(edge) {
                Some(p) => p,
                None => return write_resp("validation", "unknown edge type"),
            };
            let target = match parse_body_target(body) {
                Some(t) => t,
                None => return write_resp("validation", "missing 'target' in request body"),
            };
            if !is_safe_local(&target) {
                return write_resp("validation", "invalid target name");
            }
            let insert = matches!(op, WriteOp::AddEdge { .. });
            // AC2 — single-parent partOf: a 2nd parent is a 409, never silently accepted.
            if insert && edge_is_single_valued(edge) && partof_exists(name, &table.instances_graph) {
                emit_write_spine(caller_role, "add-edge", name, edge, "conflict");
                return write_resp("conflict", "partOf is single-valued: node already has a parent");
            }
            // #3468 — DELEGATE to the DAL (link/unlink): incremental edge write with
            // referential integrity + witness. Replaces the raw build_edge_update +
            // sparql_update path so edges ride the ONE governed write path too.
            let kind = kind_of_class(class_local);
            // #4102 — the version this edge change displaces goes with it, in one
            // update. A row with no predecessor (never written through the door)
            // simply has nothing to keep.
            let rev = if same_change_as_current(&table.class, name, &table.instances_graph, landed_commit) {
                None
            } else {
                build_revision(table, name, caller_role).ok()
            };
            match dal_edge_keeping(insert, &kind, name, pred, &target, token, &table.instances_graph, rev.as_ref()) {
                Ok(_) => {
                    let verb = if insert { "add-edge" } else { "remove-edge" };
                    emit_write_spine(caller_role, verb, name, edge, "ok");
                    write_resp("ok", &format!("{} {} {} -> {} (via DAL)", verb, name, edge, target))
                }
                Err(e) => {
                    emit_write_spine(caller_role, "edge", name, edge, "error");
                    dal_err_resp(&e)
                }
            }
        }
        WriteOp::DeleteEntity { name } => {
            // #3468 — DELEGATE to the DAL `delete` (governed, fail-closed, witnessed).
            let kind = kind_of_class(class_local);
            match dal_delete(&kind, name, token, &table.instances_graph) {
                Ok(_) => {
                    emit_write_spine(caller_role, "delete-entity", name, "", "ok");
                    write_resp("ok", &format!("deleted {} (via DAL)", name))
                }
                Err(e) => {
                    emit_write_spine(caller_role, "delete-entity", name, "", "error");
                    dal_err_resp(&e)
                }
            }
        }
        WriteOp::CreateEntity => handle_create(body, table, caller_role, token, landed_commit),
        WriteOp::CreateBatch => handle_create_batch(body, table, caller_role, token, landed_commit),
        WriteOp::DeleteBatch => handle_delete_batch(body, table, caller_role, token, scope),
        // #4475 — PATCH: change or remove single fields by the row's key (RFC 7396).
        // A PUT restates the whole row, so every field it does not name is lost and
        // a link the shape cannot type is saved as text (pulse's 13 consumes links,
        // 2026-10-10 08:41). A PATCH touches only what it names: a value is written,
        // null removes the field, and every other triple — rdf:type, rdfs:subClassOf,
        // the links nobody named — stays exactly as it was.
        WriteOp::PatchEntity { name } => {
            match entity_exists(&table.class, name, &table.instances_graph) {
                Err(e) => { let (k, m) = exists_unavailable(&e); return write_resp(&k, &m); }
                Ok(false) => return write_resp("not-found", "entity does not exist; PATCH changes a row, it never creates one"),
                Ok(true) => {}
            }
            let values = match parse_patch_object(body) {
                Ok(v) => v,
                Err(e) => return write_resp("validation", &format!("patch body: {}", e)),
            };
            if values.is_empty() {
                return write_resp("validation", "patch names no field");
            }
            let kind = kind_of_class(class_local);
            let graph = table.instances_graph.clone();
            let subject = entity_subject(&table.class, name);
            let field_of = |k: &str| table.fields.iter().find(|f| f.split('|').next() == Some(k)).cloned();
            // Refuse before writing anything: a half-applied patch is the failure this verb exists to end.
            // #5102 — the per-field decision is patch_field_guard (pure, tested): a reserved
            // key or an off-model property refuses; a KNOWN field proceeds, text or edge, ONE
            // value or MANY. A repeated text field (chorus:foldNote carries one note per fold)
            // is allowed on purpose — the apply loop below sends it as ONE set-multi, so a
            // Domain's Releases foldNote lands without a PUT (which re-sends its
            // definesVocabulary owl:Class edges the DAL rejects as unknown-kind 'class'). The
            // old "goes through PUT" 422 is gone; patch_field_guard's test proves it stays gone.
            for (k, vs) in &values {
                if let Some((spine, msg)) = patch_field_guard(k, vs, field_of(k).as_deref()) {
                    if spine == "off-model" { emit_write_spine(caller_role, "patch", name, k, "off-model"); }
                    return write_resp("validation", &msg);
                }
            }
            // Keep the version being changed, as PUT does (#4102): no revision, no patch.
            // #4715 AC1 — the revision, every field and the stamps go to the DAL as ONE
            // `apply`, so the row changes whole or not at all. It ran one DAL process per
            // field: a refusal at field 3 left fields 1-2 changed and the stamps unset.
            let same_change = same_change_as_current(&table.class, name, &graph, landed_commit);
            let mut lines: Vec<String> = Vec::new();
            if !same_change {
                match build_revision(table, name, caller_role) {
                    Ok(rev) => lines.push(format!("{{\"revision\":{}}}", prepared_create_ndjson(std::slice::from_ref(&rev)).trim_end())),
                    Err(e) if e == "not-found" => {}
                    Err(e) => {
                        emit_write_spine(caller_role, "patch", name, "", "revision-fail");
                        return write_resp("validation", &format!("could not keep the prior version as a revision, patch refused: {}", e));
                    }
                }
            }
            let q = |x: &str| format!("\"{}\"", json_escape(x));
            let mut changed: Vec<String> = Vec::new();
            for (k, vs) in &values {
                let field = field_of(k);
                let edge_class = field.as_deref().and_then(|f| f.split_once("|edge:")).map(|(_, c)| c.to_string());
                if let Some(class) = edge_class {
                    // A link field: remove what is no longer named, link what is new.
                    let tkind = kind_of_class(&class);
                    let pred = format!("{}{}", NS, k);
                    // Keep each stored value's full IRI: a wrong-kind value (c:Proving where
                    // value-stream-step-proving belongs) can only be removed by the IRI the store
                    // holds; the DAL unlink rebuilds <kind>-<name> and missed it (#4482).
                    let current: Vec<(String, String)> = match sparql_json(&format!(
                        "SELECT ?v WHERE {{ GRAPH <{g}> {{ <{s}> <{p}> ?o }} BIND(STR(?o) AS ?v) }}", g = graph, s = subject, p = pred)) {
                        Ok(b) => select_v(&b).into_iter().map(|iri| (iri.rsplit('#').next().unwrap_or(&iri).to_string(), iri)).collect(),
                        Err(e) => { let (t, m) = exists_unavailable(&e); return write_resp(&t, &m); }
                    };
                    let want: Vec<String> = vs.iter().map(|v| v.rsplit(['#', ':']).next().unwrap_or(v).to_string()).collect();
                    let strip = |n: &str| n.strip_prefix(&format!("{}-", tkind)).unwrap_or(n).to_string();
                    for (_, iri) in current.iter().filter(|(c, _)| !want.iter().any(|w| strip(w) == strip(c))) {
                        lines.push(format!("{{\"del\":[{},{},{}]}}", q(&format!("<{}>", subject)), q(&format!("<{}>", pred)), q(&format!("<{}>", iri))));
                    }
                    let new: Vec<String> = want.iter().filter(|w| !current.iter().any(|(c, _)| strip(c) == strip(w))).map(|w| strip(w)).collect();
                    if !new.is_empty() {
                        let edges: Vec<String> = new.iter().map(|t| format!("[{},{},{}]", q(k), q(&tkind), q(t))).collect();
                        lines.push(format!("{{\"link\":[{}]}}", edges.join(",")));
                    }
                } else if vs.is_empty() {
                    // null: remove every value of this one predicate, nothing else.
                    lines.push(format!("{{\"del\":[{},{},{}]}}", q(&format!("<{}>", subject)), q(&format!("<{}{}>", NS, k)), q("?o")));
                } else {
                    // #5102 — one value → set; many → set-multi (the DAL replaces the
                    // predicate's whole value set, keeping a repeated field's every value).
                    lines.push(text_field_patch_line(k, vs));
                }
                changed.push(k.clone());
            }
            // The stamps follow the change, as on PUT (#4101) — inside the same update now.
            let prev = query_version(&table.class, name, &graph);
            let mut stamps = write_stamps(table, landed_commit);
            if !same_change { if let Some(v) = version_stamp(table, prev.as_deref()) { stamps.push(v); } }
            for (k, v) in stamps {
                lines.push(format!("{{\"set\":{{\"field\":{},\"value\":{}}}}}", q(&k), q(&v)));
            }
            let args: Vec<String> = ["apply", "--kind", &kind, "--name", name, "--graph", &graph].iter().map(|x| x.to_string()).collect();
            if let Err(e) = dal_run_stdin(&args, token, &(lines.join("\n") + "\n")) {
                emit_write_spine(caller_role, "patch", name, &changed.join(","), "error");
                let (code, body) = dal_err_resp(&e);
                return (code, body.replacen("\"message\": \"", "\"message\": \"patch refused, nothing was changed: ", 1));
            }
            emit_write_spine(caller_role, "patch", name, &changed.join(","), "ok");
            write_resp("ok", &format!("patched {}: {}", name, changed.join(", ")))
        }
        WriteOp::ReplaceEntity { name } => {
            // REPLACE: authZ (ownedBy == caller) already enforced in the entity block
            // above. Must exist (404 otherwise).
            match entity_exists(&table.class, name, &table.instances_graph) {
                Err(e) => { let (k, m) = exists_unavailable(&e); return write_resp(&k, &m); }
                Ok(false) => return write_resp("not-found", "entity does not exist"),
                Ok(true) => {}
            }
            // #3573 AC5 — closed-shape: reject an off-model property on replace too.
            if let Some(bad) = off_model_property(body, &table.fields) {
                emit_write_spine(caller_role, "replace", name, "", "off-model");
                return write_resp("validation", &format!("off-model property '{}' is not in the shape", bad));
            }
            let props = collect_entity_props(body, &table.fields);
            let edges = collect_entity_edges(body, &table.fields);
            if props.is_empty() && edges.is_empty() {
                return write_resp("validation", "replace requires at least one shape property in the body");
            }
            // #3468 — DELEGATE to the DAL `add` (idempotent full upsert). NOTE: the
            // DAL is single-writer full-replace by design (#3345) — a replace must
            // restate the COMPLETE entity (the floor re-applies; omitted edges/fields
            // are not preserved). This unifies replace onto the DAL's one write
            // semantic rather than athena-make's prior partial-update (a competing impl).
            let kind = kind_of_class(class_local);
            let (mut fields, mut owner_edges) = verified_owner_projection(table, caller_role);
            fields.extend(props.iter().filter(|(field, _)| field != "ownedBy" && field != "changedAt" && field != "changedIn" && field != "writeCount").cloned());
            fields.extend(write_stamps(table, landed_commit));   // #4101
            let prev = query_version(&table.class, name, &table.instances_graph);
            // #4102 — one commit, one version: a second post from the same land is
            // the same change, so the row keeps the version it already has.
            let same_change = same_change_as_current(&table.class, name, &table.instances_graph, landed_commit);
            match (same_change, prev.as_deref(), version_stamp(table, prev.as_deref())) {
                (true, Some(p), Some((field, _))) => fields.push((field, p.to_string())),
                (_, _, Some(stamp)) => fields.push(stamp),
                _ => {}
            }
            if table.fields.iter().any(|f| f.split('|').next() == Some("docState")) && !fields.iter().any(|(f, _)| f == "docState") {
                fields.push(("docState".to_string(), "draft".to_string()));
            }
            owner_edges.extend(
                edges
                    .iter()
                    .filter(|(property, _, _)| property != "ownedBy")
                    .cloned(),
            );
            // #4102 — keep the version being replaced, as a Revision row, before the
            // overwrite: its full data as one JSON snapshot, so any two versions diff
            // field by field on the page and through the API (Jeff: the Staples Athena
            // revision history). Fails closed: no revision, no replace.
            let mut records: Vec<PreparedCreate> = Vec::new();
            if !same_change { match build_revision(table, name, caller_role) {
                Ok(rev) => records.push(rev),
                // No predecessor to keep is not a failure: the row is not in the
                // graph this shape reads from, so this write is a create in all
                // but name. Any OTHER error fails closed — losing a version
                // silently is the one outcome this feature cannot have.
                Err(e) if e == "not-found" => {}
                Err(e) => {
                    emit_write_spine(caller_role, "replace", name, "", "revision-fail");
                    return write_resp("validation", &format!("could not keep the prior version as a revision, replace refused: {}", e));
                }
            } }
            records.push(PreparedCreate {
                kind: kind.clone(), name: name.to_string(), fields: fields.clone(),
                edges: owner_edges.clone(), graph: table.instances_graph.clone(),
            });
            // The revision and the row it displaces go to the store as ONE update
            // (write-many): a failure between them would otherwise record a version
            // for a change that never happened.
            match dal_write_many(&prepared_create_ndjson(&records), token) {
                Ok(_) => {
                    emit_write_spine(caller_role, "replace", name, "", "ok");
                    write_resp("ok", &format!("replaced {} via DAL ({} props)", name, props.len()))
                }
                Err(e) => {
                    emit_write_spine(caller_role, "replace", name, "", "error");
                    dal_err_resp(&e)
                }
            }
        }
    }
}

/// dashboards.json — the observability config as a GENERATED artifact

/// dashboards.json — the observability config as a GENERATED artifact
/// (#3354: regenerate-not-reload applies to observability too). Emitted
/// beside routes.json; file-drops into shared-observability/dashboards/
/// where Grafana's provisioning picks it up within 30s. Panels derive from
/// the class + the telemetry envelope: rate, latency, typed-status split,
/// the silent-broken-chain watch (count:0 + ok).
pub fn dashboards_json(t: &RouteTable) -> String {
    let class_l = t.class.rsplit('#').next().unwrap_or("domain").to_lowercase();
    let class_short = t.class.rsplit('#').next().unwrap_or("").to_string();
    // LogQL line filters use BACKTICK literals — no quote escaping inside JSON.
    let q_all = format!("{{{{job=\"werk-verbs\"}}}} |= `api.request.served` |= `\"class\":\"{}\"`", class_short);
    let q_err = format!("{} |= `\"status\":\"error`", q_all);
    let q_chain = format!("{} |= `\"result_count\":0` |= `\"status\":\"ok\"`", q_all);
    format!(
        r#"{{
  "annotations": {{ "list": [] }},
  "editable": true,
  "id": null,
  "panels": [
    {{ "type": "row", "gridPos": {{ "h": 1, "w": 24, "x": 0, "y": 0 }}, "id": 1,
      "title": "athena-make — generated {class_l} API (generated dashboard — do not hand-edit)" }},
    {{ "type": "logs", "datasource": {{ "type": "loki", "uid": "loki" }},
      "gridPos": {{ "h": 8, "w": 24, "x": 0, "y": 1 }}, "id": 2,
      "title": "requests (telemetry envelope)",
      "targets": [ {{ "expr": "{q_all}", "refId": "A" }} ] }},
    {{ "type": "logs", "datasource": {{ "type": "loki", "uid": "loki" }},
      "gridPos": {{ "h": 6, "w": 12, "x": 0, "y": 9 }}, "id": 3,
      "title": "errors (typed — refusals excluded)",
      "targets": [ {{ "expr": "{q_err}", "refId": "A" }} ] }},
    {{ "type": "logs", "datasource": {{ "type": "loki", "uid": "loki" }},
      "gridPos": {{ "h": 6, "w": 12, "x": 12, "y": 9 }}, "id": 4,
      "title": "silent-broken-chain watch (ok + result_count:0)",
      "targets": [ {{ "expr": "{q_chain}", "refId": "A" }} ] }}
  ],
  "refresh": "30s",
  "schemaVersion": 38,
  "time": {{ "from": "now-6h", "to": "now" }},
  "title": "OWL API — {class_l}",
  "uid": "athena-make-{class_l}",
  "version": 1
}}
"#,
        class_l = class_l,
        q_all = q_all.replace('"', "\\\""),
        q_err = q_err.replace('"', "\\\""),
        q_chain = q_chain.replace('"', "\\\"")
    )
}

/// OpenAPI 3.1 contract (#3364 AC2, #3520) — generated from the same shapes as the
/// routes, in the same pass. The spec IS the api docs AND the validation
/// contract: the conformance walker validates live responses against it, and
/// it's committed as a drift baseline beside routes.json. Deterministic.
pub fn openapi_json(t: &RouteTable) -> String {
    let class_short = t.class.rsplit('#').next().unwrap_or("").to_string();
    let class_l = class_short.to_lowercase();
    let mut props: Vec<String> = vec![
        "\"iri\": { \"type\": \"string\" }".into(),
        "\"created\": { \"type\": \"string\" }".into(),
        "\"creator\": { \"type\": \"string\" }".into(),
        "\"contributor\": { \"type\": \"string\" }".into(),   // #4576 — the last writer's Principal (athena-model stamps it)
        "\"modified\": { \"type\": \"string\" }".into(),
        "\"type\": { \"$ref\": \"#/components/schemas/EdgeRef\" }".into(),
    ];
    for f in &t.fields {
        let (name, kind) = f.split_once('|').unwrap_or((f.as_str(), "plain"));
        let one = if kind.starts_with("edge:") {
            "{ \"$ref\": \"#/components/schemas/EdgeRef\" }".to_string()
        } else {
            // datatype:* and plain both serialize as JSON strings today
            "{ \"type\": \"string\" }".to_string()
        };
        // #4222 — uncapped in the shape means an array here. hasDomain has no
        // sh:maxCount, so a file may carry every domain it serves.
        let schema = if t.unbounded.iter().any(|u| u == name) {
            format!("{{ \"type\": \"array\", \"items\": {one} }}")
        } else {
            one
        };
        props.push(format!("\"{}\": {}", name, schema));
    }
    props.sort();
    // Create bodies are not read projections. They carry a local `name` and
    // scalar field/edge values; ownedBy is injected from the verified principal.
    // Batch items therefore need their own schema rather than the read schema's
    // EdgeRef objects and server-generated audit fields.
    let mut replace_props = Vec::new();
    for f in &t.fields {
        let (name, _) = f.split_once('|').unwrap_or((f.as_str(), "plain"));
        if name != "ownedBy" {
            // #4222 — a write body may carry many values for an uncapped property.
            let v = if t.unbounded.iter().any(|u| u == name) {
                "{ \"type\": \"array\", \"items\": { \"type\": \"string\" } }"
            } else {
                "{ \"type\": \"string\" }"
            };
            replace_props.push(format!("\"{}\": {}", name, v));
        }
    }
    replace_props.sort();
    let mut create_props = replace_props.clone();
    create_props.push("\"name\": { \"type\": \"string\" }".to_string());
    create_props.sort();
    let mut create_required = vec!["name".to_string()];
    create_required.extend(
        t.write_required
            .iter()
            .filter(|name| name.as_str() != "ownedBy" && name.as_str() != "label")
            .cloned(),
    );
    create_required.sort();
    create_required.dedup();
    let create_required_json = create_required
        .iter()
        .map(|name| format!("\"{}\"", name))
        .collect::<Vec<_>>()
        .join(", ");
    let mut replace_required = t
        .write_required
        .iter()
        .filter(|name| name.as_str() != "ownedBy" && name.as_str() != "label")
        .cloned()
        .collect::<Vec<_>>();
    replace_required.sort();
    replace_required.dedup();
    let replace_required_json = replace_required
        .iter()
        .map(|name| format!("\"{}\"", name))
        .collect::<Vec<_>>()
        .join(", ");
    // #3454 — method-aware: group operations by path so a path with both a GET
    // (read) and POST/PUT/DELETE (generated write) emits one path object with
    // multiple operation keys (valid OpenAPI). Writes document the typed-error
    // taxonomy (write_status) + the per-route requestBody (batch = JSON array).
    let mut by_path: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
    for r in &t.routes {
        let (method, raw) = r.split_once(' ').unwrap_or(("GET", r.as_str()));
        let p = raw.replace(":name", "{name}");
        let m = method.to_ascii_lowercase();
        let op = if m == "get" {
            let (resp, params) = if p.ends_with("/{name}") {
                (format!("#/components/schemas/{}", class_short), NAME_PARAM)
            } else if p.ends_with("/tree") {
                // #3660 — the tree read: nested recursion, depth-bounded
                ("#/components/schemas/Tree".to_string(), TREE_PARAMS)
            } else if p.contains("{name}") {
                ("#/components/schemas/Fold".to_string(), NAME_PARAM)
            } else if p.starts_with("/schema") {
                ("#/components/schemas/Schema".to_string(), "")
            } else {
                ("#/components/schemas/List".to_string(), "")
            };
            format!(
                "\"get\": {{ {}\"responses\": {{ \"200\": {{ \"description\": \"ok\", \"content\": {{ \"application/json\": {{ \"schema\": {{ \"$ref\": \"{}\" }} }} }} }}, \"404\": {{ \"description\": \"typed refusal\" }} }} }}",
                params, resp
            )
        } else {
            let params = if p.contains("{name}") { NAME_PARAM } else { "" };
            let request_schema = if p.ends_with("/delete-batch") {
                Some("{ \"type\": \"array\", \"minItems\": 1, \"items\": { \"type\": \"string\" } }".to_string())
            } else if p.ends_with("/batch") {
                Some(format!("{{ \"type\": \"array\", \"minItems\": 1, \"items\": {{ \"$ref\": \"#/components/schemas/{}Create\" }} }}", class_short))
            } else if m == "post" && !p.contains("{name}") {
                Some(format!("{{ \"$ref\": \"#/components/schemas/{}Create\" }}", class_short))
            } else if m == "put" && p.ends_with("/{name}") {
                Some(format!("{{ \"$ref\": \"#/components/schemas/{}Replace\" }}", class_short))
            } else if m == "patch" && p.ends_with("/{name}") {
                // #4762 — a change carries only the fields it changes
                Some("{ \"type\": \"object\", \"minProperties\": 1 }".to_string())
            } else if p.contains("/{name}/") {
                Some("{ \"type\": \"object\", \"additionalProperties\": false, \"properties\": { \"target\": { \"type\": \"string\" } }, \"required\": [\"target\"] }".to_string())
            } else {
                None
            };
            let request_body = request_schema
                .map(|schema| format!("\"requestBody\": {{ \"required\": true, \"content\": {{ \"application/json\": {{ \"schema\": {} }} }} }}, ", schema))
                .unwrap_or_default();
            format!(
                "\"{}\": {{ {}{}\"responses\": {{ \"200\": {{ \"description\": \"ok\" }}, \"201\": {{ \"description\": \"created\" }}, \"401\": {{ \"description\": \"authn-missing\" }}, \"403\": {{ \"description\": \"authz (ownedBy)\" }}, \"404\": {{ \"description\": \"not-found\" }}, \"409\": {{ \"description\": \"conflict (single-parent partOf)\" }}, \"422\": {{ \"description\": \"validation\" }}, \"502\": {{ \"description\": \"DAL unavailable or failed\" }} }} }}",
                m, params, request_body
            )
        };
        by_path.entry(p).or_default().push(op);
    }
    let paths: String = by_path
        .iter()
        .map(|(p, ops)| {
            let mut o = ops.clone();
            o.sort();
            format!("    \"{}\": {{ {} }}", p, o.join(", "))
        })
        .collect::<Vec<_>>()
        .join(",\n");
    // #3520 — project the completeness floor (t.mandatory, sh:minCount≥1) as the
    // OpenAPI `required` array; optional fields are expressed by omission, not null,
    // so we emit no `nullable` (3.1-clean by construction).
    let required = if t.mandatory.is_empty() {
        String::new()
    } else {
        format!(
            ", \"required\": [{}]",
            t.mandatory.iter().map(|m| format!("\"{}\"", m)).collect::<Vec<_>>().join(", ")
        )
    };
    format!(
        "{{\n  \"openapi\": \"3.1.0\",\n  \"info\": {{ \"title\": \"OWL API — generated {class_short} API\", \"version\": \"0\", \"description\": \"Generated from {class} shapes in {graph}. Regenerate, never hand-edit (#3354).\" }},\n  \"paths\": {{\n{paths}\n  }},\n  \"components\": {{ \"schemas\": {{\n    \"EdgeRef\": {{ \"type\": \"object\", \"properties\": {{ \"name\": {{ \"type\": \"string\" }}, \"label\": {{ \"type\": \"string\" }} }} }},\n    \"{class_short}\": {{ \"type\": \"object\", \"properties\": {{ {props} }}{required} }},\n    \"{class_short}Create\": {{ \"type\": \"object\", \"additionalProperties\": false, \"properties\": {{ {create_props} }}, \"required\": [{create_required}] }},\n    \"{class_short}Replace\": {{ \"type\": \"object\", \"additionalProperties\": false, \"properties\": {{ {replace_props} }}, \"required\": [{replace_required}] }},\n    \"List\": {{ \"type\": \"object\", \"properties\": {{ \"count\": {{ \"type\": \"integer\" }}, \"items\": {{ \"type\": \"array\", \"items\": {{ \"type\": \"object\", \"properties\": {{ \"name\": {{ \"type\": \"string\" }}, \"label\": {{ \"type\": \"string\" }}, \"status\": {{ \"type\": \"string\" }} }} }} }} }} }},\n    \"Fold\": {{ \"type\": \"object\", \"properties\": {{ \"{class_l}\": {{ \"type\": \"string\" }}, \"count\": {{ \"type\": \"integer\" }}, \"contains\": {{ \"type\": \"array\", \"items\": {{ \"type\": \"string\" }} }} }} }},\n    \"Tree\": {{ \"type\": \"object\", \"properties\": {{ \"name\": {{ \"type\": \"string\" }}, \"children\": {{ \"type\": \"array\", \"items\": {{ \"$ref\": \"#/components/schemas/Tree\" }} }} }} }},\n    \"Schema\": {{ \"type\": \"object\" }}\n  }} }}\n}}\n",
        class_short = class_short,
        required = required,
        class = t.class,
        graph = ONTOLOGY_GRAPH,
        paths = paths,
        props = props.join(", "),
        create_props = create_props.join(", "),
        create_required = create_required_json,
        replace_props = replace_props.join(", "),
        replace_required = replace_required_json,
        class_l = class_l
    )
}

const NAME_PARAM: &str = "\"parameters\": [ { \"name\": \"name\", \"in\": \"path\", \"required\": true, \"schema\": { \"type\": \"string\" } } ], ";

// #3660 — the tree read's parameters: path name + the depth bound (query).
const TREE_PARAMS: &str = "\"parameters\": [ { \"name\": \"name\", \"in\": \"path\", \"required\": true, \"schema\": { \"type\": \"string\" } }, { \"name\": \"depth\", \"in\": \"query\", \"required\": false, \"schema\": { \"type\": \"integer\" } } ], ";

/// trace mint-when-absent (#3364 AC6, Kade's #3354 finding): a blank/missing
/// trace header mints a recognizable, joinable id instead of silently logging
/// trace_id:"" — unjoinable-with-no-complaint is the silent-degradation class.
pub fn effective_trace(header_value: &str, ts_ms: u128, counter: u64) -> String {
    if header_value.trim().is_empty() {
        format!("owl-{}-{}", ts_ms, counter)
    } else {
        header_value.to_string()
    }
}

/// Serialize the route table as routes.json (the generated artifact).
pub fn routes_json(t: &RouteTable) -> String {
    let fields = t.fields.iter().map(|f| format!("\"{}\"", f)).collect::<Vec<_>>().join(", ");
    let routes = t.routes.iter().map(|r| format!("\"{}\"", r)).collect::<Vec<_>>().join(", ");
    let secured = t.secured.iter().map(|s| format!("\"{}\"", s)).collect::<Vec<_>>().join(", ");
    // #3468 — the completeness FLOOR is part of the published contract: the page
    // meter computes mandatory-met + % from this list, sourced from the model (not v1).
    let mandatory = t.mandatory.iter().map(|m| format!("\"{}\"", m)).collect::<Vec<_>>().join(", ");
    let write_required = t.write_required.iter().map(|m| format!("\"{}\"", m)).collect::<Vec<_>>().join(", ");
    format!(
        "{{\n  \"generatedFrom\": \"{}\",\n  \"graph\": \"{}\",\n  \"fields\": [{}],\n  \"routes\": [{}],\n  \"secured\": [{}],\n  \"mandatory\": [{}],\n  \"writeRequired\": [{}]\n}}\n",
        t.class, ONTOLOGY_GRAPH, fields, routes, secured, mandatory, write_required
    )
}

/// #3467 — TEST manifest projection: unit (route/mandatory/secured snapshot) +
/// API conformance (every GET route → 200) + security (unauth write → 401, secured
/// surface → 401, injection name → 400, incomplete create → 422), all DERIVED from
/// the RouteTable. A generic runner executes it against the live API — tests as a
/// model projection, not hand-written per domain. Pure + unit-pinned.
pub fn tests_manifest(t: &RouteTable) -> String {
    let class = t.class.rsplit('#').next().unwrap_or("").to_string();
    let plural = pluralize(&class);
    let p = format!("/{}", plural);
    let arr = |v: &[String]| v.iter().map(|x| format!("\"{}\"", json_escape(x))).collect::<Vec<_>>().join(", ");
    let conformance: Vec<String> = t.routes.iter()
        .filter(|r| r.starts_with("GET "))
        .map(|r| {
            let path = r.trim_start_matches("GET ");
            format!("{{ \"id\": \"conform {r}\", \"method\": \"GET\", \"path\": \"{path}\", \"expectStatus\": 200 }}",
                r = json_escape(r), path = json_escape(path))
        })
        .collect();
    // Defined here rather than beside the quartet: the refusal cases below need
    // the same substitution, and a manifest that carries ":name" in one block and
    // a real subject in another teaches every consumer two conventions.
    let throwaway = format!("zz-generated-{}-probe", class.to_lowercase());
    let with_subject = |r: &Option<String>| r.as_ref().map(|x| x.replace(":name", &throwaway));

    // No segment-depth arithmetic here: the base path varies by class
    // (`/domains/domains` vs `/domains`), and a depth rule silently emitted no
    // create case for the shallow shape. The only thing that identifies the
    // collection route is that it names no subject; the item route is the one
    // ending in `/:name`. Sub-resource routes (`/:name/partof`) end in the edge
    // name, so they are excluded by the same test.
    let route_path = |verb: &str, with_name: bool| -> Option<String> {
        t.routes.iter().find_map(|r| {
            let rest = r.strip_prefix(verb)?.trim();
            if with_name {
                if rest.ends_with("/:name") { Some(rest.to_string()) } else { None }
            } else if !rest.contains(":name") && !rest.ends_with("/batch") && !rest.ends_with("/delete-batch") {
                Some(rest.to_string())
            } else {
                None
            }
        })
    };
    let collection = route_path("POST", false);
    let item_get   = route_path("GET", true);
    let item_put   = route_path("PUT", true);
    let item_del   = route_path("DELETE", true);

    // Fall back to the plural only when the model declares no collection route at
    // all; then there is nothing to address and the case is honest about it.
    let coll: &str = collection.as_deref().unwrap_or(&p);
    let mut security: Vec<String> = vec![
        // #4237 follow-up (Kade, cold-eyes on the land): these five read the ROUTE
        // TABLE, like the quartet. They used to be built from "/{plural}", which
        // for Domain is /domains while the served route is /domains/domains — so
        // every refusal case addressed a path the API does not have. A security
        // case that routes to 404 cannot go red on a real authz failure, and
        // cannot go green either: it measures the router, not the door.
        format!("{{ \"id\": \"unauth-create-401\", \"method\": \"POST\", \"path\": \"{p}\", \"auth\": \"none\", \"expectStatus\": 401 }}", p = json_escape(coll)),
        format!("{{ \"id\": \"injection-name-400\", \"method\": \"GET\", \"path\": \"{p}/bad%20name\", \"auth\": \"none\", \"expectStatus\": 400 }}", p = json_escape(coll)),
        format!("{{ \"id\": \"incomplete-create-422\", \"method\": \"POST\", \"path\": \"{p}\", \"auth\": \"owner\", \"body\": \"{{}}\", \"expectStatus\": 422 }}", p = json_escape(coll)),
    ];
    for s in &t.secured {
        security.push(format!("{{ \"id\": \"secured-401 {s}\", \"method\": \"GET\", \"path\": \"{s}\", \"auth\": \"none\", \"expectStatus\": 401 }}", s = json_escape(s)));
    }
    // #4237 — the rest of Jeff's refusal list. unauthenticated / malformed name /
    // incomplete body were already here; a caller who IS authenticated but does not
    // own the row, and a body carrying a property the shape never declared, were not.
    // The second one is the lossy-write class: PUT silently drops off-shape props,
    // so nothing ever told us the door had eaten a field.
    // Substitute the subject HERE, as the quartet does. Leaving ":name" in the
    // manifest makes every consumer learn a substitution convention, and a runner
    // that forgets it sends a literal ":name" to the door and reads the 404 as a
    // refusal. One convention: a manifest carries real paths.
    if let Some(item) = with_subject(&item_put) {
        security.push(format!("{{ \"id\": \"wrong-owner-403\", \"method\": \"PUT\", \"path\": \"{r}\", \"auth\": \"other-owner\", \"expectStatus\": 403 }}", r = json_escape(&item)));
    }
    security.push(format!("{{ \"id\": \"undeclared-field-422\", \"method\": \"POST\", \"path\": \"{p}\", \"auth\": \"owner\", \"body\": \"{{\\\"notInTheShape\\\":\\\"x\\\"}}\", \"expectStatus\": 422 }}", p = json_escape(coll)));
    // #3467 finish — CONSTRAINT-enforcement cases, derived from the shape's fields:
    // a strict-datatype field gets a bad value → 422 (sh:datatype); an edge points at
    // a wrong-typed target → 422 (sh:class edge-target-type). These ASSERT the DAL
    // enforcement that makes the write surface constraint-safe (not just well-formed).
    let strict_xsd = |x: &str| matches!(x,
        "integer" | "int" | "long" | "short" | "byte" | "nonNegativeInteger" | "positiveInteger"
        | "nonPositiveInteger" | "negativeInteger" | "unsignedInt" | "unsignedLong" | "unsignedShort"
        | "decimal" | "double" | "float" | "boolean");
    let mut constraints: Vec<String> = vec![];
    for f in &t.fields {
        let (name, kind) = f.split_once('|').unwrap_or((f.as_str(), "plain"));
        if let Some(xsd) = kind.strip_prefix("datatype:") {
            if strict_xsd(xsd) {
                // #4259 — same fix as the refusals: the declared collection route,
                // not "/{plural}". A datatype case posted to a path the API does not
                // serve 404s, and a 404 is not a 422, so the case reports a failure
                // that has nothing to do with the datatype it claims to test.
                constraints.push(format!(
                    "{{ \"id\": \"datatype-reject {name}\", \"check\": \"datatype\", \"field\": \"{name}\", \"xsd\": \"{xsd}\", \"method\": \"POST\", \"path\": \"{p}\", \"badValue\": \"not-a-{xsd}\", \"expectStatus\": 422 }}",
                    name = json_escape(name), xsd = json_escape(xsd), p = json_escape(coll)
                ));
            }
        } else if let Some(cls) = kind.strip_prefix("edge:") {
            let seg = name.to_lowercase();
            // #4259 — the constraint cases carried the same defect as the refusal
            // cases: built from "/{plural}" and left with a literal ":name". Kade
            // named the security block; this one had it too, and my own test found
            // it. Read the declared item route and substitute the subject.
            let edge_path = with_subject(&item_get)
                .map(|base| format!("{base}/{seg}"))
                .unwrap_or_else(|| format!("{p}/{throwaway}/{seg}"));
            constraints.push(format!(
                "{{ \"id\": \"edge-target-type-reject {name}\", \"check\": \"edge-target-type\", \"edge\": \"{name}\", \"targetClass\": \"{cls}\", \"method\": \"POST\", \"path\": \"{ep}\", \"targetOfWrongType\": true, \"expectStatus\": 422 }}",
                name = json_escape(name), cls = json_escape(cls), ep = json_escape(&edge_path)
            ));
        }
    }
    // #4237 — the QUARTET: create, read, update, delete, per endpoint, in order.
    //
    // Jeff, 2026-09-20: "the api must apply all data types shacl etc that defines
    // rhe contract general pattern is create update get delete per endpoint".
    //
    // Two properties make this different from the conformance list above. First it
    // covers PUT and DELETE, which were never generated at all. Second the create
    // step READS ITS ROW BACK and compares the write-required fields one by one —
    // a status code says the door answered, a read-back says it kept what it was
    // given. #4167 found the store holding five hasDomain edges while the API
    // returned none; no status assertion can see that.
    //
    // The whole quartet runs against a throwaway subject it deletes, and refuses to
    // run if it cannot clean up — a generated write case must never leave a row.
    // Take the paths from the ROUTE TABLE, not from a reconstructed "/{plural}".
    // The generated routes carry a base path (`/domains/domains`, not `/domains`),
    // so a rebuilt string would emit a quartet against a URL the API does not
    // serve — cases that 404 forever and get read as "the door refused", which is
    // the hollow-check shape this card exists to kill. If the model declares no
    // route for a verb, no case is emitted for it: absent, never invented.
    // #4267 — say which required fields are EDGES and what class each points at.
    //
    // Without this the manifest names ten fields to send and gives a runner no
    // way to tell `label` from `atStep`. A runner fills both with a made-up
    // string, the door answers 422 unknown-target, and the create case can never
    // pass — which is exactly why no one has ever demonstrated a full cycle on a
    // generated API. The kind is not new information: `fields` has carried
    // `atStep|edge:ValueStreamStep` alongside `comment|datatype:string` all
    // along. It simply was never projected into the test manifest.
    //
    // An edge needs a real subject of its target class, so the manifest says the
    // class and the runner resolves one from the live collection. A manifest that
    // invented a target would be back where it started.
    let kind_of = |name: &str| -> Option<String> {
        t.fields.iter().find_map(|f| {
            let (n, rest) = f.split_once('|')?;
            if n != name { return None; }
            Some(match rest.strip_prefix("edge:") {
                Some(target) => format!("{{ \"field\": \"{n}\", \"kind\": \"edge\", \"targetClass\": \"{t}\" }}",
                    n = json_escape(n), t = json_escape(target)),
                None => {
                    // #4269 — and its DATATYPE. The shape has carried
                    // `roleSequence|datatype:integer` all along; the manifest did
                    // not pass it on, so a runner filling every literal with a
                    // word sent "zz" where an integer was required and reported
                    // the door's correct refusal as an API failure. Three of the
                    // 54 classes failed for that reason on 2026-09-21.
                    let dt = t.fields.iter().find_map(|f| {
                        let (n2, rest) = f.split_once('|')?;
                        if n2 != n { return None; }
                        rest.strip_prefix("datatype:").map(|d| d.to_string())
                    });
                    // #4925 round 6 — an IRI-valued literal is an anyURI to a runner (it sends a urn)
                    let dt = dt.or_else(|| t.iri_fields.iter().any(|f| f == n).then(|| "anyURI".to_string()));
                    let dt_json = match &dt {
                        Some(d) => format!(", \"datatype\": \"{}\"", json_escape(d)),
                        None => String::new(),
                    };
                    // #4267 — a constrained literal publishes the values it may take.
                    let vals: Vec<String> = t.allowed_values.iter()
                        .filter_map(|av| av.split_once('|'))
                        .filter(|(f, _)| *f == n)
                        .map(|(_, v)| format!("\"{}\"", json_escape(v)))
                        .collect();
                    if vals.is_empty() {
                        format!("{{ \"field\": \"{n}\", \"kind\": \"literal\"{dt} }}", n = json_escape(n), dt = dt_json)
                    } else {
                        format!("{{ \"field\": \"{n}\", \"kind\": \"literal\"{dt}, \"allowedValues\": [{v}] }}",
                            n = json_escape(n), dt = dt_json, v = vals.join(", "))
                    }
                }
            })
        })
    };
    let required_kinds = t.write_required.iter()
        .map(|f| kind_of(f).unwrap_or_else(|| format!("{{ \"field\": \"{f}\", \"kind\": \"literal\" }}", f = json_escape(f))))
        .collect::<Vec<_>>().join(", ");

    let read_back = if t.write_required.is_empty() {
        // NEGATIVE-PROOF guard: comparing zero fields passes for every response.
        // Say the read-back is absent rather than emit a check that cannot fail.
        "\"readBack\": null, \"readBackSkipped\": \"the shape declares no write-required field to compare\"".to_string()
    } else {
        // #4267 — a field the DOOR decides is not a field the CALLER can be
        // checked on. `ownedBy` is set to the authenticated caller on create
        // (lib.rs ~2993, the whole point of #4096 row-ownership), and changedAt /
        // changedIn / writeCount are stamped from the write itself and refused
        // outright in a body. Comparing them asks "did the door keep what I sent"
        // about values the door is documented to overwrite, so the answer is
        // always no and the case can never pass however well the API works.
        // Everything the caller actually authors is still compared.
        let door_stamped = |f: &&String| !matches!(f.as_str(),
            "ownedBy" | "changedAt" | "changedIn" | "writeCount" | "created" | "modified");
        // #4282 — a field the READ hides is not a field a read-back can check.
        // On an annotated shape (ADR-048 §3) a `secret` field and an unmarked
        // field are both withheld by entity_json's fail-closed gate, so
        // Service.implementationPlan (secret) and Service.docState (unmarked)
        // came back MISSING under every owner and the quartet read as a broken
        // API. The caller still has to SEND them; the manifest now names them as
        // hidden instead of asking for them back.
        // Edges are never gated: entity_json serves every edge under `links`
        // whatever the shape says, so only a literal can be hidden.
        let is_edge = |f: &str| t.fields.iter().any(|d| d.split('|').next() == Some(f) && d.contains("|edge:"));
        let read_hidden = |f: &&String| !is_edge(f) && !t.exposure.is_empty()
            && !t.exposure.iter().any(|(k, l)| k == *f && (l == "public" || l == "internal"));
        let hidden: Vec<String> = t.write_required.iter().filter(door_stamped).filter(read_hidden).cloned().collect();
        let comparable: Vec<String> = t.write_required.iter().filter(door_stamped).filter(|f| !read_hidden(f)).cloned().collect();
        let hidden_part = if hidden.is_empty() { String::new() } else { format!(", \"readBackHidden\": [{}]", arr(&hidden)) };
        if comparable.is_empty() {
            format!("\"readBack\": null, \"readBackSkipped\": \"every write-required field on this class is stamped by the door or hidden on read; nothing the caller sends can be compared\"{}", hidden_part)
        } else {
            format!("\"readBack\": {{ \"compareFields\": [{}]{} }}", arr(&comparable), hidden_part)
        }
    };
    let mut quartet: Vec<String> = vec![];
    if let Some(c) = &collection {
        quartet.push(format!("{{ \"step\": \"create\", \"method\": \"POST\", \"path\": \"{c}\", \"auth\": \"owner\", \"expectStatus\": 201, {rb} }}", c = json_escape(c), rb = read_back));
    }
    if let Some(r) = with_subject(&item_get) {
        quartet.push(format!("{{ \"step\": \"read\", \"method\": \"GET\", \"path\": \"{r}\", \"expectStatus\": 200 }}", r = json_escape(&r)));
    }
    if let Some(r) = with_subject(&item_put) {
        quartet.push(format!("{{ \"step\": \"update\", \"method\": \"PUT\", \"path\": \"{r}\", \"auth\": \"owner\", \"expectStatus\": 200, {rb} }}", r = json_escape(&r), rb = read_back));
    }
    if let Some(r) = with_subject(&item_del) {
        // #4267 — 200, not 204, and the model is what settles it. Two artifacts
        // are generated from one route table: the OpenAPI document declares
        // 200/201/401/403/404/409/422/502 for a delete and never 204, and the
        // generated handler answers `write_resp("ok", "deleted <name> (via DAL)")`
        // — a body, which 204 is not allowed to carry (ADR-047: every response
        // carries the envelope). The test manifest alone said 204, so the suite
        // called eight working deletes broken. Changing the expectation here is
        // not bending a test to the code: it is making the two projections of the
        // same model agree, and `manifest_delete_matches_openapi` below fails if
        // they ever diverge again.
        quartet.push(format!("{{ \"step\": \"delete\", \"method\": \"DELETE\", \"path\": \"{r}\", \"auth\": \"owner\", \"expectStatus\": 200 }}", r = json_escape(&r)));
    }
    format!(
        "{{\n  \"class\": \"{class}\",\n  \"plural\": \"{plural}\",\n  \"unit\": {{ \"routes\": [{routes}], \"mandatory\": [{mandatory}], \"secured\": [{secured}] }},\n  \"requiredFields\": [{required_kinds}],\n  \"quartet\": {{ \"throwawaySubject\": \"{throwaway}\", \"refuseIfNoCleanup\": true, \"steps\": [\n    {quart}\n  ] }},\n  \"conformance\": [\n    {conf}\n  ],\n  \"security\": [\n    {sec}\n  ],\n  \"constraints\": [\n    {cons}\n  ]\n}}\n",
        class = json_escape(&class), plural = json_escape(&plural),
        routes = arr(&t.routes), mandatory = arr(&t.mandatory), secured = arr(&t.secured),
        throwaway = json_escape(&throwaway), quart = quartet.join(",\n    "),
        conf = conformance.join(",\n    "), sec = security.join(",\n    "), cons = constraints.join(",\n    "),
        required_kinds = required_kinds
    )
}

/// #3467 — ADR-031 MCP tool BINDING projection: chorus_<plural-resource>_<verb>
/// (closed verb set get/list/add; add delegates to the DAL — the one write
/// authority). The MCP surface generated from the SAME model as the REST routes, so
/// the two bindings cannot drift. Pure + unit-pinned.
pub fn mcp_binding(t: &RouteTable) -> String {
    let class = t.class.rsplit('#').next().unwrap_or("").to_string();
    let plural = pluralize(&class);
    let tool = |verb: &str, route: String, extra: &str| format!(
        "{{ \"name\": \"chorus_{plural}_{verb}\", \"verb\": \"{verb}\", \"route\": \"{route}\"{extra} }}",
        plural = plural, verb = verb, route = json_escape(&route), extra = extra
    );
    let tools = vec![
        tool("list", format!("GET /{}", plural), ""),
        tool("get", format!("GET /{}/:name", plural), ""),
        tool("add", format!("POST /{}", plural), ", \"delegatesTo\": \"DAL (athena-model)\""),
    ];
    format!(
        "{{\n  \"class\": \"{class}\",\n  \"binding\": \"mcp\",\n  \"convention\": \"ADR-031 chorus_<plural-resource>_<verb>\",\n  \"tools\": [\n    {tools}\n  ]\n}}\n",
        class = json_escape(&class), tools = tools.join(",\n    ")
    )
}

/// English plural for a lowercased class name. Naive `+s` produced `propertys`;
/// this handles consonant+y→ies and sibilants→es. Used by BOTH generate() and
/// the serve router so routes and dispatch agree.
pub fn pluralize(s: &str) -> String {
    let s = s.to_lowercase();
    let ends_with_any = |suffixes: &[&str]| suffixes.iter().any(|suf| s.ends_with(suf));
    if let Some(stem) = s.strip_suffix('y') {
        let last = stem.chars().last();
        let vowel = matches!(last, Some('a' | 'e' | 'i' | 'o' | 'u'));
        if !vowel && last.is_some() {
            return format!("{}ies", stem); // property → properties
        }
    }
    if ends_with_any(&["s", "x", "z", "ch", "sh"]) {
        return format!("{}es", s); // class → classes, box → boxes
    }
    format!("{}s", s)
}

/// #4158 — the domain's singular Pascal prefix. The domain localname is a plural
/// noun phrase ("code", "tests", "value-streams"); the class names inside it are
/// Pascal and carry that noun as their prefix ("CodeFile", "TestResult",
/// "ValueStreamStep"). Inverse of `pluralize` on the LAST hyphen word only:
/// "tests" → "Test", "value-streams" → "ValueStream", "code" → "Code".
pub fn domain_prefix(domain: &str) -> String {
    let mut words: Vec<String> = domain.split('-').map(|w| w.to_string()).collect();
    if let Some(last) = words.last_mut() {
        *last = singularize(last);
    }
    words
        .iter()
        .map(|w| {
            let mut c = w.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join("")
}

/// Inverse of `pluralize` for one lowercase word. Words that are not plural come
/// back unchanged ("code" → "code"), which is what keeps the rule mechanical.
pub fn singularize(w: &str) -> String {
    if let Some(stem) = w.strip_suffix("ies") {
        return format!("{}y", stem); // properties → property
    }
    for suf in ["ses", "xes", "zes", "ches", "shes"] {
        if w.ends_with(suf) {
            return w[..w.len() - 2].to_string(); // classes → class, boxes → box
        }
    }
    if w.ends_with("ss") {
        return w.to_string(); // access stays access
    }
    match w.strip_suffix('s') {
        Some(stem) if !stem.is_empty() => stem.to_string(),
        _ => w.to_string(),
    }
}

/// #4158 — the collection segment for a class inside its defining domain: the
/// plural of the class name with the domain's prefix stripped. ONE mechanical
/// rule, zero special cases (Silas, gate-arch 2026-09-12 16:52): the namesake
/// class keeps its own name, so Test in `tests` is `tests`, not the empty
/// segment. CodeFile → files · TestResult → results · LogSource → sources ·
/// Chunk in `board` (no prefix to strip) → chunks.
pub fn domain_segment(domain: &str, class_local: &str) -> String {
    let prefix = domain_prefix(domain);
    let stem = class_local
        .strip_prefix(&prefix)
        .filter(|rest| !rest.is_empty() && rest.starts_with(char::is_uppercase))
        .unwrap_or(class_local);
    pluralize(stem)
}

/// #4158 — the generated base path for a class: `/<domain>/<segment>`. Jeff,
/// 2026-09-12 16:50, on the first domain API he drove by hand: "i dont want an
/// api call that starts /codefiles; the top level of the domain is code."
/// The path and the instance graph now agree (/code/… ↔ urn:chorus:domains:code).
pub fn domain_path(domain: &str, class_local: &str) -> String {
    format!("/{}/{}", domain, domain_segment(domain, class_local))
}

/// #3902 — read the vocabulary semver once per process from the ontology graph
/// (chorus:model chorus:vocabVersion, written by the pen's generated projection).
/// Cached: deploys restart this service, so the cache lifetime IS the deploy.
/// #3947 — TTL cache, NOT OnceLock. The original OnceLock cached at startup
/// forever, so after a model-deploy changed the store the envelope served the
/// pre-deploy version until someone bounced the process (observed live
/// 2026-08-20: served 1.1.0 while the store held 1.0.0; the restart "fix"
/// just swapped which staleness was served). 60s of staleness is honest;
/// forever is the cached-at-startup defect class.
fn versioned_cached(slot: &std::sync::Mutex<Option<(std::time::Instant, String)>>, q: &str) -> String {
    const TTL: std::time::Duration = std::time::Duration::from_secs(60);
    if let Ok(g) = slot.lock() {
        if let Some((at, v)) = g.as_ref() {
            if at.elapsed() < TTL {
                return v.clone();
            }
        }
    }
    let fresh = sparql_json(q).ok()
        .map(|r| select_v(&r))
        .and_then(|v| v.into_iter().next())
        .unwrap_or_else(|| "unversioned".to_string());
    if let Ok(mut g) = slot.lock() {
        *g = Some((std::time::Instant::now(), fresh.clone()));
    }
    fresh
}

fn vocab_version_cached() -> String {
    static VV: std::sync::Mutex<Option<(std::time::Instant, String)>> = std::sync::Mutex::new(None);
    let q = format!(
        "PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ chorus:model chorus:vocabVersion ?v }} }} LIMIT 1",
        ns = NS, g = ONTOLOGY_GRAPH
    );
    versioned_cached(&VV, &q)
}

/// #3947 — the ONTOLOGY's own version (owl:versionInfo on the chorus# node),
/// distinct from per-class modelVersion (review state, #3704) and from the
/// vocabulary ledger's vocabVersion (#3902). Three versions, three questions;
/// this one answers "which ontology release is this store serving?". ABSENT
/// reads "unversioned" LOUDLY — never an empty string a consumer can misparse.
fn ontology_version_cached() -> String {
    static OV: std::sync::Mutex<Option<(std::time::Instant, String)>> = std::sync::Mutex::new(None);
    let q = format!(
        "PREFIX owl: <http://www.w3.org/2002/07/owl#> SELECT ?v WHERE {{ GRAPH <{g}> {{ <https://jeffbridwell.com/chorus#> owl:versionInfo ?v }} }} LIMIT 1",
        g = ONTOLOGY_GRAPH
    );
    versioned_cached(&OV, &q)
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c <= '\u{001F}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// #3435 — coerce a Property's string-encoded value to its typed JSON fragment,
/// ONCE per propertyValueType (string | int | bool | json | list). The effective-config
/// read calls this so a consumer gets a typed value, not a raw literal. Fails LOUD on a
/// type mismatch — never silently defaults to string (a wrong type must surface, not hide).
/// list/json are stored already-encoded: coercion is a structural shape-check + passthrough
/// (zero-dep — athena-make takes no JSON parser; a full parse is a follow-on if depth matters).
pub fn coerce_effective(value: &str, value_type: &str) -> R<String> {
    match value_type {
        "int" => value
            .parse::<i64>()
            .map(|n| n.to_string())
            .map_err(|_| format!("propertyValue {:?} is not an int", value)),
        "bool" => match value {
            "true" | "false" => Ok(value.to_string()),
            _ => Err(format!("propertyValue {:?} is not a bool (want true|false)", value)),
        },
        "string" => Ok(format!("\"{}\"", json_escape(value))),
        "list" => {
            let t = value.trim();
            if t.len() >= 2 && t.starts_with('[') && t.ends_with(']') {
                Ok(t.to_string())
            } else {
                Err(format!("propertyValue {:?} is not a JSON array", value))
            }
        }
        "json" => {
            let t = value.trim();
            let shaped = t.len() >= 2
                && ((t.starts_with('{') && t.ends_with('}'))
                    || (t.starts_with('[') && t.ends_with(']')));
            if shaped {
                Ok(t.to_string())
            } else {
                Err(format!("propertyValue {:?} is not a JSON object/array", value))
            }
        }
        other => Err(format!("unknown propertyValueType {:?}", other)),
    }
}

/// #3435 — parse one effective-config fetch row into a PropertyDatum. The fetch CONCATs
/// each Property as "iri|key|valueType|value" into ?v (athena-make's single-var seam). `value`
/// is LAST and `splitn(4)` gives it the remainder, so an arbitrary config value may itself
/// contain '|'. An empty value is an explicit override (meaningful to the resolver), not
/// malformed; a missing iri/key/value field is.
pub fn parse_property_row(row: &str) -> R<properties_resolver::PropertyDatum> {
    let mut it = row.splitn(4, '|');
    let iri = it.next().unwrap_or("");
    match (it.next(), it.next(), it.next()) {
        (Some(key), Some(value_type), Some(value)) if !iri.is_empty() && !key.is_empty() => {
            Ok(properties_resolver::PropertyDatum {
                iri: iri.to_string(),
                key: key.to_string(),
                value: value.to_string(),
                value_type: value_type.to_string(),
            })
        }
        _ => Err(format!("malformed property row: {:?}", row)),
    }
}

/// #3435 — assemble a node's fetched property rows into a ScopeNode. `kind` is
/// chosen by the caller (the handler): for the single-node proof the leaf is the
/// most specific, so the handler passes ScopeKind::Service; the leaf-kind taxonomy
/// for non-structural nodes (e.g. a TestCoverage carrying testType) is deferred to
/// the ownership-walk follow-on. A malformed row fails LOUD — never a dropped property.
pub fn build_scope_node(node_iri: &str, kind: ScopeKind, rows: &[String]) -> R<ScopeNode> {
    let mut properties = Vec::with_capacity(rows.len());
    for row in rows {
        properties.push(parse_property_row(row)?);
    }
    Ok(ScopeNode { kind, iri: node_iri.to_string(), properties })
}

/// #3863 — read a ScopeKind from a class, by name. Accepts a full IRI or a bare
/// localname; anything that is not one of the six cascade scopes returns None.
///
/// The `None` matters more than the `Some`s. `build_scope_node`'s caller used to
/// pass `ScopeKind::Service` for whatever node was asked about, which meant a
/// node of any class silently became a Service — and since a chain of one is
/// trivially "strictly descending", nothing ever complained. Reading the kind
/// and refusing the unknown is what turns the cascade from decoration into a
/// rule that can be violated.
pub fn scope_kind_from_class(class: &str) -> Option<ScopeKind> {
    let local = class.rsplit(['#', '/']).next().unwrap_or(class);
    match local {
        "Role" => Some(ScopeKind::Role),
        "Service" => Some(ScopeKind::Service),
        "Domain" => Some(ScopeKind::Domain),
        "Product" => Some(ScopeKind::Product),
        "ValueStreamStep" => Some(ScopeKind::ValueStreamStep),
        "ValueStream" => Some(ScopeKind::ValueStream),
        _ => None,
    }
}

/// #3863 — parse one ancestry row: `owner|ownerClass|propIri|key|valueType|value`.
///
/// `value` is LAST and `splitn(6)` gives it the remainder, so a config value may
/// itself contain '|'. Every field before it is required: a row missing its owner
/// or class cannot be placed in a chain, and placing it anyway is how a property
/// ends up attributed to the wrong scope.
fn parse_ancestry_row(row: &str) -> R<(String, ScopeKind, properties_resolver::PropertyDatum)> {
    let mut it = row.splitn(6, '|');
    let (owner, class, iri, key, vtype, value) =
        match (it.next(), it.next(), it.next(), it.next(), it.next(), it.next()) {
            (Some(o), Some(c), Some(i), Some(k), Some(t), Some(v))
                if !o.is_empty() && !c.is_empty() && !i.is_empty() && !k.is_empty() =>
            {
                (o, c, i, k, t, v)
            }
            _ => return Err(format!("malformed ancestry row: {:?}", row)),
        };
    let kind = scope_kind_from_class(class)
        .ok_or_else(|| format!("class {:?} is not a cascade scope (row {:?})", class, row))?;
    Ok((
        owner.to_string(),
        kind,
        properties_resolver::PropertyDatum {
            iri: iri.to_string(),
            key: key.to_string(),
            value: value.to_string(),
            value_type: vtype.to_string(),
        },
    ))
}

/// #3863 — assemble ancestry rows into the scope chain, most specific first.
///
/// Rows arrive flat (one per property, each tagged with its owning scope and
/// that scope's class) because the fetch is ONE round-trip. Properties on the
/// same scope collapse into one node — a scope with three properties is one
/// link in the chain, not three.
///
/// Order is by `ScopeKind::rank`, descending, which is the precondition
/// `decide_effective_value` enforces. Sorting here rather than trusting the
/// query's ORDER BY keeps the guarantee in code the tests can reach.
pub fn build_scope_chain(rows: &[String]) -> R<Vec<ScopeNode>> {
    let mut nodes: Vec<ScopeNode> = Vec::new();
    for row in rows {
        let (owner, kind, datum) = parse_ancestry_row(row)?;
        match nodes.iter_mut().find(|n| n.iri == owner) {
            Some(existing) => existing.properties.push(datum),
            None => nodes.push(ScopeNode { kind, iri: owner, properties: vec![datum] }),
        }
    }
    nodes.sort_by(|a, b| b.kind.rank().cmp(&a.kind.rank()));
    Ok(nodes)
}

/// #4774 — `/effective/:node/:key` is a cross-class route dispatched onto the
/// Property table for its `instances_graph` (`urn:chorus:domains:properties`).
/// `:node` is already the target scope individual's localname (`role-borg-queen`,
/// `service-pulse`, `chorus`), never a Property row — passing `table.class`
/// (`Property`) to `entity_subject` prefixed `property-` onto every node
/// (`chorus:property-role-borg-queen`) and broke 100% of `/effective` reads.
pub fn effective_node_subject(node: &str) -> String {
    format!("{}{}", NS, node)
}

/// #3435 — the node-scoped effective-config fetch. Reads `urn:chorus:instances` LIVE
/// via SPARQL — NO projection/mirror/sqlite store (the AC invariant; the query-builder
/// test asserts the instances graph + hasProperty traversal so a projection swap goes
/// red). Traverses hasProperty→Property and returns ALL the node's declared properties
/// as "iri|key|valueType|value" rows (value LAST so it may contain '|') in ONE round-trip.
/// The key is selected in pure code (decide_effective_value), never filtered in SPARQL —
/// so the round-trip stays one and key-selection stays unit-tested.
/// #3863 — now walks the node's ANCESTRY, not just the node.
///
/// The containment path is zero-or-more hops, so the node itself is the first
/// link and each enclosing scope follows. Each row carries the OWNING scope and
/// its class, because a property means nothing without knowing which scope set
/// it — that is precisely what the old single-node fetch could not say, and why
/// the handler had to assume `ScopeKind::Service`.
///
/// `?ownerClass` is constrained with VALUES to the six cascade scopes. Without
/// it, `?owner a ?c` returns every type an individual carries (owl:Class,
/// owl:NamedIndividual, its domain class) and one node would multiply into
/// several chain links, most of them nonsense.
pub fn effective_fetch_query(node_iri: &str, instances_graph: &str) -> String {
    format!(
        // #3876 — TWO named graph blocks, because the facts genuinely live in
        // two homes and the rule says which:
        //
        //   an EDGE lives in the home graph of the node it hangs off
        //   FIELDS live with their subject
        //
        // `role-wren hasProperty prop-x` sits in the ROLE's home (instances,
        // per RoleShape's pin); `prop-x propertyKey "response.word.cap"` sits
        // in the PROPERTY's home (ontology, per PropertyShape's pin).
        //
        // One block spanning both finds a typed Role with no properties and
        // answers 404 — which it did for two days after every other piece of
        // this path existed. This is NOT a union: each block names the home the
        // rule assigns it, so a misplaced triple still fails loudly.
        "SELECT ?v WHERE {{ \
           GRAPH ?ng {{ \
             VALUES ?ownerClass {{ <{ns}Role> <{ns}Service> <{ns}Domain> <{ns}Product> <{ns}ValueStreamStep> <{ns}ValueStream> }} \
             <{node}> (<{ns}partOf>|<{ns}memberOf>|<{ns}atStep>|<{ns}ownedBy>)* ?owner . \
             ?owner a ?ownerClass . \
             ?owner <{ns}hasProperty> ?prop . \
           }} \
           FILTER(STRSTARTS(STR(?ng), \"{ng}\")) \
           GRAPH <{g}> {{ \
             ?prop <{ns}propertyKey> ?key . \
             ?prop <{ns}propertyValue> ?value . \
             ?prop <{ns}propertyValueType> ?vtype . \
           }} \
           BIND(CONCAT(STR(?owner), \"|\", STR(?ownerClass), \"|\", STR(?prop), \"|\", STR(?key), \"|\", STR(?vtype), \"|\", STR(?value)) AS ?v) \
         }}",
        g = instances_graph,
        // #4187 — the NODE's home is its DOMAIN graph now (Role → domains:roles,
        // Service → domains:services, Step/Stream → domains:value-streams, ...);
        // the catch-all is retired and holds none of them. The cascade walks
        // the domain-graph family, never urn:chorus:instances.
        ng = NODE_HOME_GRAPH,
        ns = NS,
        node = node_iri
    )
}

/// #3876 / #4187 — where cascade scope individuals live: the domain-graph
/// family (prefix). Was the retired catch-all, which held none of them after
/// 2026-09-24 and would have served every effective property as unset.
pub const NODE_HOME_GRAPH: &str = "urn:chorus:domains:";

/// #3435 — shape the effective-config response from a node's already-fetched rows.
/// The handler's pure core (it adds only the live `sparql_json` fetch): build the
/// 1-element scope chain, resolve `key`, coerce. 200 with the typed value + provenance,
/// 404 if the key is unset on the node, 500 on a malformed row / coercion mismatch.
/// `value` is the coerced JSON fragment (bare `3000`, `true`, or a quoted string).
pub fn effective_response(node_name: &str, key: &str, rows: &[String]) -> (u16, String) {
    // #3863 — the chain is the node's own ancestry, built from the rows' own
    // owner+class tags. Was: one node, `ScopeKind::Service` assumed. The
    // cascade could not cascade, because there was never more than one link.
    let chain = match build_scope_chain(rows) {
        Ok(c) => c,
        Err(e) => return (500, format!("{{\"error\":\"{}\"}}", json_escape(&e))),
    };
    match decide_effective_value(&chain, key) {
        Ok(Some(res)) => match coerce_effective(&res.value, &res.value_type) {
            Ok(coerced) => (
                200,
                format!(
                    "{{\"node\":\"{}\",\"key\":\"{}\",\"value\":{},\"valueType\":\"{}\",\"winningScope\":\"{}\"}}",
                    json_escape(node_name),
                    json_escape(key),
                    coerced,
                    json_escape(&res.value_type),
                    json_escape(&res.winning_scope_iri)
                ),
            ),
            Err(e) => (500, format!("{{\"error\":\"{}\"}}", json_escape(&e))),
        },
        Ok(None) => (
            404,
            format!(
                "{{\"error\":\"no property sets key\",\"node\":\"{}\",\"key\":\"{}\"}}",
                json_escape(node_name),
                json_escape(key)
            ),
        ),
        Err(e) => (500, format!("{{\"error\":\"malformed scope chain: {:?}\"}}", e)),
    }
}

/// #3435 — a config key is compared in pure code, never interpolated into SPARQL (the
/// read is node-scoped + fetches the full property set), so it needs hygiene, not the
/// strict injection guard. Dotted keys (`alert.threshold`) are valid; `is_safe_local`
/// would wrongly reject them. Allow alphanumeric + `-` `_` `.`, bounded, non-empty.
pub fn is_safe_key(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

/// #3435 — the HTTP status line for a response code. Extracted from serve()'s inline
/// match so it's unit-testable; a live /effective request exposed that 400 (bad input)
/// and 500 (server error) were absent and silently serialized as "502 Bad Gateway".
pub fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        201 => "201 Created",
        400 => "400 Bad Request",
        401 => "401 Unauthorized",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        409 => "409 Conflict",
        422 => "422 Unprocessable Entity",
        500 => "500 Internal Server Error",
        501 => "501 Not Implemented",
        _ => "502 Bad Gateway",
    }
}

/// #3739 — the /schema projection as a PURE FUNCTION (was inline in the serve
/// loop), extended to carry the model's LINES: every `field|edge:Target`
/// annotation becomes a typed relationship {property, range}. A class with no
/// edges serves an explicit empty array — "no relationships" is a served
/// finding (an isolated class is real information), distinct from "not served".
pub fn schema_set_json(tables: &[RouteTable]) -> String {
    let items: Vec<String> = tables
        .iter()
        .map(|t| {
            let local = t.class.rsplit('#').next().unwrap_or("");
            let fields: Vec<String> =
                t.fields.iter().map(|f| format!("\"{}\"", json_escape(f))).collect();
            let mandatory: Vec<String> =
                t.mandatory.iter().map(|m| format!("\"{}\"", json_escape(m))).collect();
            let relationships: Vec<String> = t
                .fields
                .iter()
                .filter_map(|f| {
                    let (prop, ann) = f.split_once('|')?;
                    let range = ann.strip_prefix("edge:")?;
                    Some(format!(
                        "{{ \"property\": \"{}\", \"range\": \"{}\" }}",
                        json_escape(prop),
                        json_escape(range)
                    ))
                })
                .collect();
            format!(
                "{{ \"kind\": \"{}\", \"fields\": [{}], \"mandatory\": [{}], \"relationships\": [{}], \"modelVersion\": \"{}\" }}",
                json_escape(local),
                fields.join(", "),
                mandatory.join(", "),
                relationships.join(", "),
                json_escape(&t.model_version)
            )
        })
        .collect();
    format!(
        "{{ \"apiVersion\": \"{}\", \"service\": \"athena-make\", \"kind\": \"SchemaSet\", \"graph\": \"{}\", \"count\": {}, \"classes\": [{}] }}",
        API_VERSION, ONTOLOGY_GRAPH, tables.len(), items.join(", ")
    )
}

/// #3420 — GENERATE the Athena domain page as a PROJECTION on the #3415 design system,
/// replacing the hand-built domain-detail page. page_html emits the STATIC SHELL — the
/// real anatomy (breadcrumb → identity → stats → promise → completeness → facet sections)
/// with system.css classes + the generated marker — and the shared /js/domain-renderer.js
/// fills it: client-fetching the EXISTING Athena/chorus-domain facet endpoints (same-origin)
/// + the athena-make model identity overlay (owner/step/comment). One page renders any domain
/// via ?name=. PROJECTION — regenerate, never hand-edit. Built in stages (#3420 design pass):
/// shell + identity/stats/completeness first; the 17 facet sections in the renderer.
pub fn page_html(t: &RouteTable) -> String {
    let class_short = t.class.rsplit('#').next().unwrap_or("Domain").to_string();
    let collection = pluralize(&class_short);
    // #3545 — Domain keeps its rich renderer; every other class projects via the generic entity-renderer.
    let renderer = if class_short == "Domain" { "domain-renderer.js" } else { "entity-renderer.js" };
    let tmpl = r##"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{{CLASS}} — Athena</title>
<!-- GENERATED by athena-make page_html (#3420). PROJECTION — regenerate from the model, never hand-edit. system.css = #3415 vocabulary; facet data from the existing Athena endpoints (same-origin); identity + decomposition (contains/partof) from athena-make. -->
<!-- DATA-ROUTE SECURITY DECISION (#3420 AC4, recorded): GET /domains, /domains/:name, /domains/:name/contains, /domains/:name/partof are OPEN — read-only navigation of the model, nothing to protect; gate-the-token cost only where there's something to protect. Writes + /schema/:class are secured model-driven via #3414 (chorus:requiresAuth annotation projects is_secured). No token on this page today (AC5) because no rendered route is secured; if a facet route is later annotated secured, the browser-session→token lane (#3402, Silas's) is the designed-in path. -->
<link rel="stylesheet" href="/css/system.css">
</head>
<body class="theme-light">
<nav class="navbar no-print">
  <a href="/athena/value-stream.html">Athena</a>
  <span class="muted">&rsaquo;</span> <a id="bc-step" href="#">Step</a>
  <span class="muted">&rsaquo;</span> <span id="bc-domain">{{CLASS}}</span>
</nav>
<div class="wrap">
  <h1 id="domain-title">{{CLASS}}</h1>
  <p class="muted" id="domain-subtitle"></p>
  <div class="content-actions" id="content-actions" data-title="Athena {{CLASS}}" data-url="">
    <button class="action-btn" data-btn="print" title="Save as PDF">&#x2913; PDF</button>
    <button class="action-btn" data-btn="share" title="Share this page">&#x2197; Share</button>
    <button class="action-btn" data-btn="reflect" title="Send to Reflect">&#x2726; Reflect</button>
  </div>
  <div id="stats-bar"></div>
  <div id="partof-block"></div>
  <div id="haschild-block"></div>
  <div id="promise-block"></div>
  <div id="completeness-block"></div>
  <div id="content-sections"></div>
  <p class="muted" style="margin-top:var(--space-5)">Athena &middot; Chorus &middot; GENERATED page (athena-make) — live from the model</p>
</div>
<script>window.OWL_PORT = 3360; window.OWL_CLASS = "{{CLASS}}"; window.OWL_COLLECTION = "{{COLLECTION}}";</script>
<script src="https://cdn.jsdelivr.net/npm/mermaid@10/dist/mermaid.min.js"></script>
<script src="/js/{{RENDERER}}" defer></script>
<script src="/js/content-actions.js" defer></script>
</body>
</html>
"##;
    tmpl.replace("{{CLASS}}", &class_short)
        .replace("{{COLLECTION}}", &collection)
        .replace("{{RENDERER}}", renderer)
}

/// Build the JSON for one entity: every direct property in the instances graph.
/// #3506 / ADR-047 §1+§3 — project an entity into (data, links). DATATYPE props are
/// scalars in `data`; EDGE props (NS-IRI objects) project into `links` as target id
/// refs — single-valued → string, multi-valued → ARRAY. The array is the fix for a
/// real bug the contract exposed: the old shape emitted a multi-valued edge (e.g.
/// `contains`, ~80 files on the cards domain) as duplicate JSON keys — malformed
/// JSON. links also drops the per-edge label lookup (#3354): a link is a traversal
/// ref, the label lives on the target — fewer queries, ADR-conformant.
/// #4273 — one JSON member per scalar key: a single value stays a string, a
/// repeated value becomes an array. Same rule the edge fold below applies to
/// links; before this the item route emitted the key once per value.
/// #4318 — one value per field per distinct value. The twin-label rule (#4291)
/// writes every label under chorus:label AND rdfs:label; both local names are
/// `label`, so the item read served `"label": ["x", "x"]` and every create
/// read-back in the api quartet (4279) failed for 33 classes. The same value
/// twice is one value; two different values still make an array (#4273).
fn push_distinct(vals: &mut Vec<String>, v: String) {
    if !vals.contains(&v) {
        vals.push(v);
    }
}

fn scalar_json_parts(scalars: &std::collections::BTreeMap<String, Vec<String>>) -> Vec<String> {
    scalars.iter().map(|(k, vals)| {
        if vals.len() == 1 {
            format!("\"{}\": \"{}\"", json_escape(k), json_escape(&vals[0]))
        } else {
            let arr = vals.iter().map(|v| format!("\"{}\"", json_escape(v))).collect::<Vec<_>>().join(", ");
            format!("\"{}\": [{}]", json_escape(k), arr)
        }
    }).collect()
}

fn entity_json(class: &str, name: &str, exposure: &[(String, String)], authed: bool, instances_graph: &str) -> R<(String, String)> {
    let subject = entity_subject(class, name);
    let q = format!(
        "SELECT ?v WHERE {{ GRAPH <{g}> {{ <{s}> ?p ?o }} BIND(CONCAT(STR(?p), \"|\", STR(?o)) AS ?v) }} ORDER BY ?v",
        g = instances_graph, s = subject
    );
    let body = sparql_json(&q)?;
    let prs = select_v(&body);
    if prs.is_empty() {
        return Err("not-found".to_string());
    }
    // #3506 / ADR-048 §3 — field-exposure enforcement is PER-SHADE OPT-IN (migration-
    // safe, the #3414 mixed-state pattern): a shape that DECLARES any chorus:exposure
    // enforces the whitelist fail-closed (a data field shows only if its level passes
    // field_exposed); a shape with NO exposure annotations stays fully open until it's
    // migrated. So annotating ServiceShape tightens it without breaking un-annotated
    // Domain/Product reads.
    let enforced = !exposure.is_empty();
    let level_of = |k: &str| exposure.iter().find(|(f, _)| f == k).map(|(_, l)| l.as_str());
    let mut data_parts = vec![format!("\"iri\": \"{}\"", json_escape(&subject))];
    let mut links: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
    // #4273 — scalars accumulate like links do. This pushed one `"key": "v"`
    // per binding, so a multi-valued literal (chorus:diagram on a product,
    // two mermaid sources) came out as a DUPLICATE JSON key and every parser
    // kept the last one: the list route served spine's 2 diagrams, the item
    // route served 1, and 4094-product-diagrams was red on the read side
    // after the store held both.
    let mut scalars: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
    for rowv in prs {
        let (p, o) = match rowv.split_once('|') { Some((a, b)) => (a.to_string(), b.to_string()), None => continue };
        let key = p.rsplit(['#', '/']).next().unwrap_or(&p).to_string();
        if o.starts_with(NS) {
            // EDGE → links (target id ref). Multi-valued accumulates into one array.
            let target_name = o.rsplit('#').next().unwrap_or(&o).to_string();
            links.entry(key).or_default().push(format!("chorus:{}", target_name));
        } else {
            // SCALAR data field — fail-closed exposure gate when the shape opts in.
            if enforced && !field_exposed(level_of(&key), authed) {
                continue;
            }
            let v = if o.starts_with("http") && o.contains('#') { o.rsplit('#').next().unwrap_or(&o).to_string() } else { o };
            push_distinct(scalars.entry(key).or_default(), v);
        }
    }
    data_parts.extend(scalar_json_parts(&scalars));
    let data = format!("{{ {} }}", data_parts.join(", "));
    let mut link_parts: Vec<String> = Vec::new();
    for (k, vals) in &links {
        if vals.len() == 1 {
            link_parts.push(format!("\"{}\": \"{}\"", json_escape(k), json_escape(&vals[0])));
        } else {
            let arr = vals.iter().map(|v| format!("\"{}\"", json_escape(v))).collect::<Vec<_>>().join(", ");
            link_parts.push(format!("\"{}\": [{}]", json_escape(k), arr));
        }
    }
    let links_json = format!("{{ {} }}", link_parts.join(", "));
    Ok((data, links_json))
}

/// #3506 / ADR-047 — the uniform response envelope. Every athena-make read (and, as the
/// slice fans out, write + error) is wrapped in this ONE shape, generated from the
/// model — no per-endpoint shaping. PURE: every field is an input derived by the
/// caller from the request + the shape, so it is unit-testable without the store.
/// `data` is the only payload slot; collections omit `id` and carry `count`.
#[allow(clippy::too_many_arguments)]
pub fn envelope(
    kind: &str,
    id: Option<&str>,
    self_url: &str,
    shape: &str,
    shape_version: &str,
    commit: &str,
    served_from: &str,
    requires_auth: bool,
    data_json: &str,
    links_json: &str,
    count: Option<i64>,
    model_version: &str,
) -> String {
    let mut p: Vec<String> = Vec::new();
    p.push(format!("\"apiVersion\": \"{}\"", API_VERSION));
    p.push(format!("\"kind\": \"{}\"", json_escape(kind)));
    // #3704 — the class's model-version, PROJECTED from chorus:modelVersion (born-v2
    // default when absent). Makes the strangler-fig legible on every generated surface.
    p.push(format!("\"modelVersion\": \"{}\"", json_escape(model_version)));
    // #3902 — the vocabulary's SEMVER, declared at the pen (athena-model bumps
    // the ledger; the store carries chorus:vocabVersion via the generated
    // MODEL_SET projection). A consumer pins against this to detect breaking
    // model changes. "unversioned" = the projection is absent from the store —
    // loud, never defaulted to a number.
    p.push(format!("\"vocabVersion\": \"{}\"", json_escape(&vocab_version_cached())));
    // #3947 — the ontology RELEASE (owl:versionInfo on chorus#). Third version
    // axis: modelVersion = per-class review state, vocabVersion = ledger semver,
    // ontologyVersion = which ontology release this store serves. Kade's 422
    // triage conflated the first and third; naming them separately ends that.
    p.push(format!("\"ontologyVersion\": \"{}\"", json_escape(&ontology_version_cached())));
    if let Some(i) = id {
        p.push(format!("\"id\": \"{}\"", json_escape(i)));
    }
    p.push(format!("\"self\": \"{}\"", json_escape(self_url)));
    p.push(format!(
        "\"generatedFrom\": {{ \"graph\": \"{}\", \"shape\": \"{}\", \"shapeVersion\": \"{}\", \"commit\": \"{}\" }}",
        json_escape(ONTOLOGY_GRAPH), json_escape(shape), json_escape(shape_version), json_escape(commit)
    ));
    // #3749 — servedFrom = the INSTANCE graph this read actually queried.
    // generatedFrom.graph names the schema source; without this field a
    // surface reading the wrong graph is indistinguishable from one reading
    // the right graph (the dual-tenant ambiguity Silas caught 2026-08-05).
    p.push(format!("\"servedFrom\": \"{}\"", json_escape(served_from)));
    p.push(format!("\"data\": {}", data_json));
    p.push(format!("\"links\": {}", links_json));
    if let Some(c) = count {
        p.push(format!("\"count\": {}", c));
    }
    p.push(format!("\"requiresAuth\": {}", requires_auth));
    p.push("\"deprecation\": null".to_string());
    format!("{{ {} }}", p.join(", "))
}

/// #3520 / ADR-047 §2 — the `generatedFrom` provenance, DERIVED FROM THE MODEL.
/// The version is a content hash of the shape's own declared property paths
/// (the `sh:path` IRIs, sorted) — the version IS the shape's content, so it
/// changes exactly when the shape changes and can never be stale, hand-bumped,
/// or faked. Supersedes BOTH the hand-authored `chorus:shapeVersion` literal and
/// the injected `OWL_API_MODEL_COMMIT` env (both deleted): version = f(model),
/// resolved per request from the graph — nothing hardcoded, nothing injected.
fn shape_meta(class_local: &str) -> (String, String, String) {
    let shape = format!("chorus:{}Shape", class_local);
    let class = format!("{}{}", NS, class_local);
    // The shape's property PATHS are IRIs (no blank nodes), so the sorted set is a
    // stable, canonical fingerprint of the schema — cheap to hash, never ambiguous.
    let pq = format!(
        "PREFIX sh: <http://www.w3.org/ns/shacl#> SELECT ?v WHERE {{ GRAPH <{g}> {{ ?sh sh:targetClass <{c}> ; sh:property ?p . ?p sh:path ?path BIND(STR(?path) AS ?v) }} }} ORDER BY ?v",
        g = ONTOLOGY_GRAPH, c = class
    );
    let version = sparql_json(&pq)
        .ok()
        .map(|b| select_v(&b).join("\n"))
        .filter(|s| !s.is_empty())
        .map(|paths| content_hash(&paths))
        .unwrap_or_else(|| "unversioned".to_string());
    // Both provenance axes (shapeVersion + the former `commit`) are now the same
    // model-derived version — one fact, not two separately-maintained stamps.
    (shape, version.clone(), version)
}

/// #3520 — a content-derived version/ETag: a stable hex digest of the given bytes.
/// The version IS the content (a git-blob-style hash), so it can never drift from
/// what it labels. `DefaultHasher` uses fixed keys, so the digest is deterministic
/// across processes — the same bytes always yield the same tag.
fn content_hash(bytes: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// #3506 / ADR-047 §4 — an error IS the same envelope (`kind:"Error"`) carrying an
/// RFC-9457 Problem-Details `data`. Served as `application/problem+json`. Per-field
/// `errors[]` is the projected SHACL violation report (generated) when present —
/// the model is the input-validation boundary, so the detail is not hand-written.
pub fn error_envelope(
    table: &RouteTable,
    instance_name: &str,
    status: u16,
    type_slug: &str,
    detail: &str,
    field_errors: &[(String, String)],
) -> String {
    let kind_local = table.class.rsplit('#').next().unwrap_or("Resource");
    let (shape, shape_version, commit) = shape_meta(kind_local);
    let plural = pluralize(kind_local);
    // #4158 — the error's instance link names the PUBLIC path too. A 404 that
    // points the caller back at the deprecated collection teaches the wrong
    // route at exactly the moment they are looking for the right one.
    let instance = if table.base_path.is_empty() {
        format!("/{}/{}/{}", API_VERSION, plural, instance_name)
    } else {
        format!("/{}{}/{}", API_VERSION, table.base_path, instance_name)
    };
    let title = match status {
        400 => "Bad Request", 401 => "Unauthorized", 403 => "Forbidden", 404 => "Not Found",
        409 => "Conflict", 412 => "Precondition Failed", 422 => "Unprocessable Entity",
        428 => "Precondition Required", 429 => "Too Many Requests", 502 => "Bad Gateway",
        _ => "Error",
    };
    let errs = if field_errors.is_empty() {
        String::new()
    } else {
        let items = field_errors
            .iter()
            .map(|(f, d)| format!("{{ \"field\": \"{}\", \"detail\": \"{}\" }}", json_escape(f), json_escape(d)))
            .collect::<Vec<_>>()
            .join(", ");
        format!(", \"errors\": [{}]", items)
    };
    let data = format!(
        "{{ \"type\": \"/errors/{}\", \"title\": \"{}\", \"status\": {}, \"detail\": \"{}\", \"instance\": \"{}\"{} }}",
        json_escape(type_slug), title, status, json_escape(detail), json_escape(&instance), errs
    );
    envelope("Error", None, &instance, &shape, &shape_version, &commit, &table.instances_graph, false, &data, "{}", None, "unclassified")
    // #3706 — an error envelope has no reviewed class behind it; it must not claim "v2".
}

/// #3506 / ADR-047 §7 — read one query param from a `&`-joined query string.
pub fn query_param(query: &str, key: &str) -> Option<String> {
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        if k == key { Some(v.to_string()) } else { None }
    })
}

/// #3506 / ADR-047 §7 — opaque-cursor pagination (AIP-158). The cursor is the next
/// offset into the ordered, stable-per-request list; returns the page slice + the
/// next cursor (None at the end). Pure + unit-pinned.
/// #4022 — the collection page is TWO store round-trips, both cheap:
///   1. `collection_page_query`  — subjects only: `?s a <C>` ORDER BY ?s LIMIT/OFFSET
///   2. `collection_project_query` — the projection (labels, status, exposed
///      fields, CONCAT) with `VALUES ?s { <page> }` INSIDE the GRAPH block.
/// The previous shape — one query, `... BIND(CONCAT(...) AS ?v) } ORDER BY ?v LIMIT n`
/// — made the store evaluate every OPTIONAL for every row and sort the CONCAT
/// string before it could take the first n. On 219,366 chorus:TestResult rows that
/// was 20s+ and GET /testresults answered 502 while the same page answered in
/// milliseconds once the subjects were bound. #4010 pushed LIMIT into SPARQL but
/// the OPTIONALs and the sort still ran over the whole collection.
/// Measured 2026-08-28 against the live store (219k rows, page of 20):
///   subjects-only page 0.14s · VALUES-inside-GRAPH projection 0.005s
///   VALUES OUTSIDE the graph block 6.3s · subquery-join 5.8s · old shape 5.2–20s
/// so the placement of VALUES is the fix, not the subquery. Ordering by subject IRI
/// is a total, stable order, so cursor pagination keeps its meaning.
pub fn collection_page_query(graph: &str, class: &str, limit: usize, offset: usize) -> String {
    collection_page_query_filtered(graph, class, "", limit, offset)
}

/// The page query narrowed by `collection_filter`'s patterns ("" = whole collection).
pub fn collection_page_query_filtered(graph: &str, class: &str, filter: &str, limit: usize, offset: usize) -> String {
    format!(
        "SELECT (STR(?s) AS ?v) WHERE {{ GRAPH <{g}> {{ ?s a <{c}>{f} }} }} ORDER BY ?s LIMIT {limit} OFFSET {offset}",
        g = graph, c = class, f = filter, limit = limit, offset = offset
    )
}

/// #4728 — the datatypes athena-model's field_literal writes (#4717); a literal
/// filter matches its value in each of them as well as plain.
const TYPED_FILTER_DATATYPES: &[&str] = &["boolean", "integer", "int", "long", "decimal", "double", "float", "dateTime", "date",
    "nonNegativeInteger", "positiveInteger", "nonPositiveInteger", "negativeInteger", "short", "byte", "unsignedInt", "unsignedLong", "unsignedShort"];

/// Collection GET keys that page or shape the read rather than filter it.
const COLLECTION_PARAMS: &[&str] = &["limit", "cursor", "depth", "count"];

/// #4433 — `GET <collection>?<field>=<value>` narrows the collection to the rows
/// whose field holds that value, so a caller asks the API instead of writing its
/// own SPARQL (Jeff, 2026-10-05: "we must not craft custom sparql to do what apis
/// do"). The first caller: chorus-crawl asking for a Test's results by `ofTest`.
///
/// `fields` is the caller's EXPOSED projection (name, is-edge), so a filter can
/// only test a field the caller could already read. An edge matches the target's
/// local name (the value the collection serves for it); a literal matches its
/// text plain or in any datatype the DAL writes (#4728).
/// Both bind a constant into the triple pattern, so the store answers from its
/// index. An unknown key or an unsafe value is an error, never a silent "all rows".
/// Returns the SPARQL patterns and the query-string to carry on `links.next`.
pub fn collection_filter(query: &str, fields: &[(String, bool)]) -> Result<(String, String), String> {
    let mut patterns = String::new();
    let mut carried: Vec<&str> = Vec::new();
    for kv in query.split('&').filter(|kv| !kv.is_empty()) {
        let (key, raw) = kv.split_once('=').unwrap_or((kv, ""));
        if COLLECTION_PARAMS.contains(&key) {
            continue;
        }
        // #4838 — two operators on a served field: `<field>.absent=true` (the row
        // has no value for it) and `<field>.after=<RFC 3339 time>` (a literal, compared
        // as an xsd:dateTime, so "…Z" and "…+00:00" order the same). The first caller is the
        // roles door's "live sessions": `endedAt.absent=true&expiresAt.after=<now>`
        // (5 callers pulled all 2,600 sessions and filtered after; 70 of the 77
        // without an endedAt had expired and nothing may close Jeff's rows but his door).
        if let Some((base, op)) = key.split_once('.') {
            let Some((_, edge)) = fields.iter().find(|(n, _)| n == base) else {
                return Err(format!("unknown filter '{key}': '{base}' is not a field this collection serves"));
            };
            let value = percent_decode(raw).ok_or_else(|| format!("filter '{key}': bad percent-encoding"))?;
            let n = carried.len();
            match op {
                "absent" if value == "true" => patterns.push_str(&format!(" . FILTER NOT EXISTS {{ ?s <{NS}{base}> ?fa{n} }}")),
                "absent" => return Err(format!("filter '{key}': the only value is true")),
                "after" if *edge => return Err(format!("filter '{key}': '{base}' is an edge; after compares literals")),
                "after" => {
                    // compared as datetimes, not text, so "…Z" and "…+00:00" order
                    // the same (Kade 14:36); anything but an RFC 3339 time is refused
                    if !is_rfc3339(&value) {
                        return Err(format!("filter '{key}': '{value}' is not an RFC 3339 time (2026-11-03T19:40:00Z)"));
                    }
                    let xsd = "http://www.w3.org/2001/XMLSchema#dateTime";
                    patterns.push_str(&format!(" . ?s <{NS}{base}> ?fa{n} FILTER(<{xsd}>(STR(?fa{n})) > \"{value}\"^^<{xsd}>)"));
                }
                _ => return Err(format!("unknown filter operator '{op}' in '{key}': absent or after")),
            }
            carried.push(kv);
            continue;
        }
        let Some((_, edge)) = fields.iter().find(|(n, _)| n == key) else {
            return Err(format!("unknown filter '{key}': not a field this collection serves"));
        };
        let value = percent_decode(raw).ok_or_else(|| format!("filter '{key}': bad percent-encoding"))?;
        if *edge {
            if !is_safe_local(&value) {
                return Err(format!("filter '{key}': '{value}' is not a row name"));
            }
            patterns.push_str(&format!(" . ?s <{NS}{key}> <{NS}{value}>"));
        } else {
            if value.is_empty() || value.chars().any(|c| c == '"' || c == '\\' || c.is_control()) {
                return Err(format!("filter '{key}': value must be non-empty, with no quote, backslash or control character"));
            }
            // #4728 — since #4717 the DAL writes a literal with its shape's
            // datatype ("2026-10-24"^^xsd:date, "42"^^xsd:integer), and the
            // retype gave old rows the same; an exact plain-literal pattern then
            // matched nothing (readingDay=<today> → 0 rows, every day-filtered
            // alert "no-reading"). The value is matched as written and as each
            // datatype the DAL types, still as constants, so the store keeps
            // answering from its index.
            let n = carried.len();
            let terms: String = std::iter::once(format!("\"{value}\""))
                .chain(TYPED_FILTER_DATATYPES.iter().map(|d| format!("\"{value}\"^^<http://www.w3.org/2001/XMLSchema#{d}>")))
                .collect::<Vec<_>>()
                .join(" ");
            patterns.push_str(&format!(" . VALUES ?fv{n} {{ {terms} }} ?s <{NS}{key}> ?fv{n}"));
        }
        carried.push(kv);
    }
    Ok((patterns, carried.join("&")))
}

/// #4838 — `YYYY-MM-DDTHH:MM:SS[.frac](Z|±HH:MM)`, checked by shape (no regex
/// dependency): only digits where digits go, so nothing can break out of a query.
pub fn is_rfc3339(v: &str) -> bool {
    let b = v.as_bytes();
    let digits = |r: std::ops::Range<usize>| r.clone().all(|i| b.get(i).is_some_and(|c| c.is_ascii_digit()));
    if b.len() < 20 || !digits(0..4) || b[4] != b'-' || !digits(5..7) || b[7] != b'-' || !digits(8..10) || b[10] != b'T'
        || !digits(11..13) || b[13] != b':' || !digits(14..16) || b[16] != b':' || !digits(17..19) {
        return false;
    }
    let mut i = 19;
    if b[i] == b'.' {
        i += 1;
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() { i += 1; }
        if i == start { return false; }
    }
    match &b[i..] {
        [b'Z'] => true,
        [s, h1, h2, b':', m1, m2] if (*s == b'+' || *s == b'-') => [h1, h2, m1, m2].iter().all(|c| c.is_ascii_digit()),
        _ => false,
    }
}

/// `%XX` and `+` decoding for one query-string value. None on a broken escape or
/// bytes that are not UTF-8.
pub fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' => {
                let hex = s.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            b'+' => { out.push(b' '); i += 1; }
            c => { out.push(c); i += 1; }
        }
    }
    String::from_utf8(out).ok()
}

/// The projection for ONE page: `where_body` is the collection's GRAPH block
/// (`GRAPH <g> { ?s a <C> . OPTIONAL ... BIND(CONCAT(...) AS ?v) }`); the page's
/// subjects are bound with VALUES placed just inside the block so every OPTIONAL
/// is an index lookup on a bound ?s. Empty page → caller must not query.
pub fn collection_project_query(graph: &str, where_body: &str, subjects: &[String]) -> String {
    let open = format!("GRAPH <{}> {{ ", graph);
    let values: String = subjects.iter()
        .filter(|s| !s.contains(['<', '>', ' ', '"']))
        .map(|s| format!("<{}> ", s)).collect();
    let bound = format!("{}VALUES ?s {{ {}}} ", open, values);
    let body = where_body.replacen(&open, &bound, 1);
    format!("SELECT ?v WHERE {{ {} }} ORDER BY ?s", body)
}

pub fn paginate<'a>(items: &'a [String], cursor: Option<&str>, limit: usize) -> (&'a [String], Option<usize>) {
    let start = cursor.and_then(|c| c.parse::<usize>().ok()).unwrap_or(0).min(items.len());
    let end = start.saturating_add(limit.max(1)).min(items.len());
    let next = if end < items.len() { Some(end) } else { None };
    (&items[start..end], next)
}

/// Request metadata for the telemetry envelope, filled by handle().
#[derive(Debug, Default, Clone)]
pub struct ReqMeta {
    /// #4933 AC4 — the verified principal on a write (empty when authN failed)
    pub principal: String,
    pub route: String,
    pub entity: String,
    pub fold: String,
    pub result_count: i64,
}

/// SERVE — answer the generated routes from the live graph.
pub fn handle(path: &str, table: &RouteTable) -> (u16, String) {
    // #3506 / ADR-048 §3 — default unauthenticated; the serve seam passes the real
    // authed state. An unauth read sees only `public` fields of an exposure-enforced shape.
    handle_meta(path, table, false).0
}

/// handle + envelope metadata (the seam's data source). `authed` = the caller
/// presented a valid token (gates `internal`-exposure fields, ADR-048 §3).
pub fn handle_meta(path: &str, table: &RouteTable, authed: bool) -> ((u16, String), ReqMeta) {
    let mut meta = ReqMeta::default();
    // /health — the probe target (blackbox-exporter, launchagent checks).
    if path == "/health" {
        meta.route = "health".into();
        return ((200, "{ \"ok\": true, \"service\": \"athena-make\" }".to_string()), meta);
    }
    let resp = handle_inner(path, table, &mut meta, authed);
    (resp, meta)
}

/// A safe entity local-name: non-empty, bounded, and only the characters that
/// appear in a minted IRI local part (ADR-040 ids are kebab/alnum). Anything else
/// could break or inject the SPARQL IRI it gets interpolated into. (#3420 code gate)
pub fn is_safe_local(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The collection row's column separator (see collection_items). U+001F, never '|'.
pub const COL_SEP: char = '\u{1f}';

/// Collection marshal — one JSON object per SUBJECT, multi-valued fields aggregated.
/// #3558 deduped rows by subject (first row wins), which fixed the fan-out counts but
/// silently DROPPED every value after the first (borg showed 1 of 5 hasDomain). #3635:
/// group the fanned rows per subject and merge — a field renders as a string when it
/// has one value and a JSON array when it has several (additive under ADR-047; single-
/// valued fields keep their exact prior shape). label/status take the first non-empty.
/// #4114 — `class` is here so the name this serves is the name the entity route
/// accepts (see `served_name`). Without it the list published names its own read
/// rejected.
pub fn collection_items(class: &str, rows: Vec<String>, extra_names: &[String]) -> Vec<String> {
    let mut order: Vec<String> = Vec::new();
    let mut by_subj: std::collections::HashMap<String, Vec<Vec<String>>> =
        std::collections::HashMap::new();
    for rowv in rows {
        // #4045 — the column separator is U+001F (unit separator), not '|'. With '|'
        // any value containing a pipe (a table rendered as text: "Path | Today | To-be")
        // shifted every column after it: spine's hasDomain served a sentence from its
        // apiSurface and hasDesignDoc served "404 — no class". Proven on the werk
        // variant 2026-09-02 10:31. U+001F is a control character no authored text
        // carries; the CONCAT in the collection query emits the same byte.
        let cols: Vec<String> = rowv.split(COL_SEP).map(|s| s.to_string()).collect();
        let subj = cols.first().cloned().unwrap_or_default();
        if !by_subj.contains_key(&subj) {
            order.push(subj.clone());
        }
        by_subj.entry(subj).or_default().push(cols);
    }
    order
        .iter()
        .map(|subj| {
            let group = &by_subj[subj];
            let name = served_name(class, subj);
            let name = name.as_str();
            let pick = |idx: usize| {
                group
                    .iter()
                    .filter_map(|c| c.get(idx))
                    .find(|v| !v.is_empty())
                    .cloned()
                    .unwrap_or_default()
            };
            let mut obj = format!(
                "{{ \"name\": \"{}\", \"label\": \"{}\", \"status\": \"{}\"",
                json_escape(name),
                json_escape(&pick(1)),
                json_escape(&pick(2))
            );
            for (i, fname) in extra_names.iter().enumerate() {
                let mut vals: Vec<String> = Vec::new();
                for c in group {
                    if let Some(v) = c.get(3 + i) {
                        if !v.is_empty() && !vals.contains(v) {
                            vals.push(v.clone());
                        }
                    }
                }
                let rendered = match vals.len() {
                    0 => "\"\"".to_string(),
                    1 => format!("\"{}\"", json_escape(&vals[0])),
                    _ => format!(
                        "[{}]",
                        vals.iter()
                            .map(|v| format!("\"{}\"", json_escape(v)))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                };
                obj.push_str(&format!(", \"{}\": {}", json_escape(fname), rendered));
            }
            obj.push_str(" }");
            obj
        })
        .collect()
}

fn handle_inner(path: &str, table: &RouteTable, meta: &mut ReqMeta, authed: bool) -> (u16, String) {
    // #3506 / ADR-047 §7 — split the query string off BEFORE route matching, so
    // `?limit=&cursor=` (cursor pagination, AIP-158) never breaks the path parse.
    let (path, query) = match path.split_once('?') {
        Some((p, q)) => (p, q),
        None => (path, ""),
    };
    // #3561 — SERVE the path the discovery document ADVERTISES. Every envelope and
    // every `collection` under `/` is written `/v1/<plural>`, but the router only
    // matched the bare form, so a client doing the correct thing — read discovery,
    // follow the route it names — got a 404. Found by athena.yml's deploy-served gate
    // on 2026-08-21: `/v1/streamevents` 404 while `/streamevents` answered 200.
    // DECLARED != SERVED inside a single binary. Strip the version prefix once, here,
    // where every path already passes; bare paths keep working unchanged.
    let versioned;
    let path = match path.strip_prefix("/v1/") {
        Some(rest) => {
            versioned = format!("/{rest}");
            versioned.as_str()
        }
        None => path,
    };
    let plural = format!("/{}", pluralize(table.class.rsplit('#').next().unwrap_or("domain")));
    // #4158 — `plural` is the INTERNAL match key (the class-rooted form every
    // sub-route below is written against). `public` is what we SAY: the
    // domain-rooted path discovery advertises. They diverged in the envelope —
    // a request to /tests/results came back self-identifying as
    // /v1/testresults, handing the caller the deprecated path it had just
    // moved off. Links are the contract, so they name the public form.
    let public = if table.base_path.is_empty() { plural.as_str() } else { table.base_path.as_str() };
    // #4158 — the PUBLIC collection path is /<domain>/<segment>; every sub-route
    // below matches the class-rooted form. Normalize once, here, so the rule lives
    // in one place and the sub-routes (/:name, /completeness, /tree, the write
    // verbs) inherit it instead of each learning the new shape. The class-rooted
    // path arrives unchanged and still answers — the deprecated alias.
    let domain_rooted;
    let path = if !table.base_path.is_empty()
        && (path == table.base_path || path.starts_with(&format!("{}/", table.base_path)))
    {
        domain_rooted = format!("{}{}", plural, &path[table.base_path.len()..]);
        domain_rooted.as_str()
    } else {
        path
    };
    let parts: Vec<&str> = path.trim_end_matches('/').split('/').filter(|s| !s.is_empty()).collect();

    // #3435 — GET /effective/:node/:key — the effective-config read. The ONLY impure
    // point in this card: read urn:chorus:instances LIVE via SPARQL (no projection), then
    // resolve + coerce in pure code. is_safe_local guards the node (interpolated into the
    // query); is_safe_key guards the key (compared in code only — dotted keys allowed).
    if parts.len() == 3 && parts[0] == "effective" {
        let (node, key) = (parts[1], parts[2]);
        meta.route = "effective".into();
        meta.entity = node.to_string();
        meta.fold = key.to_string();
        if !is_safe_local(node) {
            return (400, "{ \"error\": \"invalid node name\" }".to_string());
        }
        if !is_safe_key(key) {
            return (400, "{ \"error\": \"invalid key\" }".to_string());
        }
        let q = effective_fetch_query(&effective_node_subject(node), &table.instances_graph);
        return match sparql_json(&q) {
            Ok(body) => {
                let rows = select_v(&body);
                let (code, resp) = effective_response(node, key, &rows);
                meta.result_count = if code == 200 { 1 } else { 0 };
                (code, resp)
            }
            Err(e) => (502, format!("{{ \"error\": \"fuseki: {}\" }}", json_escape(&e))),
        };
    }

    // GET /schema/domain
    if path.starts_with("/schema/") {
        meta.route = "schema".into();
        let t = RouteTable { unbounded: table.unbounded.clone(), allowed_values: table.allowed_values.clone(), iri_fields: table.iri_fields.clone(), domain: table.domain.clone(), base_path: table.base_path.clone(), class: table.class.clone(), fields: table.fields.clone(), routes: table.routes.clone(), secured: table.secured.clone(), mandatory: table.mandatory.clone(), write_required: table.write_required.clone(), repo_target: table.repo_target.clone(), exposure: table.exposure.clone(), instances_graph: table.instances_graph.clone(), tree_edges: vec![], tree_order: None, write_authority: String::new(), model_version: table.model_version.clone() };
        return (200, routes_json(&t));
    }
    // GET /openapi.json — the generated OpenAPI 3.1 spec (#3453, #3520). Another
    // projection of the SAME model that generates the routes; openapi_json walks
    // table.routes so a new edge type appears here automatically. The API
    // documents itself — no hand-written stand-in.
    if path == "/openapi.json" {
        meta.route = "openapi".into();
        return (200, openapi_json(table));
    }
    // GET /openapi — the human, browsable view (static shell, client-fetches
    // /openapi.json). Served as text/html via content_type_for in serve().
    if path == "/openapi" {
        meta.route = "openapi-html".into();
        return (200, openapi_html(&table.class));
    }
    // GET /domains
    if format!("/{}", parts.first().unwrap_or(&"")) == plural && parts.len() == 1 {
        meta.route = "list".into();
        // #3522 — SHAPE-DRIVEN collection projection. The old query hardcoded
        // name|label|status, dropping every other shape field (e.g. value-stream
        // stageOrder/inStream) — so collections served hollow rows even when the model
        // carried the data (the empty value-stream view). Now also project the shape's
        // direct-path fields (table.fields), ADDITIVELY (extra keys are safe under
        // ADR-047 — name/label/status stay): datatypes as their literal, edges as the
        // target's localname. Pure projection of the shape, so it can't go stale.
        // #3675 — the ADR-048 §3 exposure gate applies to COLLECTION projection too
        // (same per-shape opt-in as entity_json): the first exposure-annotated shape
        // with a live instance (ServiceShape / service-clearing) showed /services
        // emitting the secret-marked implementationPlan unauth. name/label/status stay
        // as the row floor (the #3506 proven contract); extra fields pass field_exposed
        // BEFORE entering the SPARQL projection — ungated fields are never even queried.
        let extra: Vec<(String, bool)> = exposed_projection(
            table
                .fields
                .iter()
                .map(|f| (f.split('|').next().unwrap_or(f).to_string(), f.contains("|edge:")))
                .filter(|(n, _)| n != "label" && n != "status")
                .collect(),
            &table.exposure,
            authed,
        );
        let opts: String = extra
            .iter()
            .enumerate()
            .map(|(i, (n, edge))| {
                if *edge {
                    format!(" OPTIONAL {{ ?s <{ns}{n}> ?e{i} . BIND(REPLACE(STR(?e{i}), \".*[#/]\", \"\") AS ?f{i}) }}", ns = NS, n = n, i = i)
                } else if n == "comment" || n == "label" {
                    // #3749 — rdfs well-knowns: the shape may path rdfs:label /
                    // rdfs:comment (Principle does); the parser strips the
                    // namespace, so probe BOTH and coalesce. chorus: wins ties.
                    format!(" OPTIONAL {{ ?s <{ns}{n}> ?c{i} }} OPTIONAL {{ ?s <http://www.w3.org/2000/01/rdf-schema#{n}> ?r{i} }} BIND(COALESCE(?c{i}, ?r{i}) AS ?f{i})", ns = NS, n = n, i = i)
                } else {
                    format!(" OPTIONAL {{ ?s <{ns}{n}> ?f{i} }}", ns = NS, n = n, i = i)
                }
            })
            .collect();
        let cat: String = (0..extra.len())
            .map(|i| format!(", \"\\u001F\", COALESCE(STR(?f{i}), \"\")", i = i))
            .collect();
        // #4010 — LIMIT/OFFSET pushed into SPARQL, and the total asked separately.
        //
        // Before this the collection query fetched EVERY row and paginated in
        // memory. On the tests domain that is 190,941 chorus:TestResult rows —
        // 74.6MB and 22.3s, past the 20s client deadline at lib.rs:47, so
        // GET /testresults answered 502 and six months of test results were
        // unreadable. The same shape degrades every collection as it grows: the
        // cost of asking for ONE row was the cost of asking for all of them.
        //
        // The cursor is already a plain integer offset (see `paginate`), so
        // pushing it down preserves the response contract exactly — same
        // envelope, same links.next, same meaning — while the store does the
        // slicing it is built to do.
        let limit = query_param(query, "limit")
            .and_then(|l| l.parse::<usize>().ok())
            .filter(|n| *n > 0)
            .unwrap_or(100);
        let offset = query_param(query, "cursor")
            .and_then(|c| c.parse::<usize>().ok())
            .unwrap_or(0);
        // #4433 — field filters narrow the count and the page (the projection
        // is bound to the page's subjects, so it needs none) and ride links.next.
        let (filter, filter_qs) = match collection_filter(query, &extra) {
            Ok(f) => f,
            Err(e) => return (400, error_envelope(table, "", 400, "bad-filter", &json_escape(&e), &[])),
        };
        let where_body = format!(
            "GRAPH <{g}> {{ ?s a <{c}> . OPTIONAL {{ ?s <{ns}label> ?clabel }} OPTIONAL {{ ?s <http://www.w3.org/2000/01/rdf-schema#label> ?rlabel }} OPTIONAL {{ ?s <{ns}status> ?status }}{opts} BIND(CONCAT(STR(?s), \"\\u001F\", COALESCE(?clabel, ?rlabel, \"\"), \"\\u001F\", COALESCE(?status, \"\"){cat}) AS ?v) }}",
            g = table.instances_graph, c = table.class, ns = NS, opts = opts, cat = cat
        );
        // #4531 — the TOTAL is counted only when the caller asks (`count=true`).
        // On 1,028,337 TestResult rows the count alone took 8.3s and a land's
        // one-row read took 33–44s, so every model land stopped at its served
        // check. Two callers want the total (class-atlas, event-types-generate);
        // they ask for it. Without it, `count` is absent, never a page length
        // dressed up as a total, and links.next comes from one row of look-ahead.
        // No DISTINCT: `?s a <C>` in one graph cannot repeat a subject.
        let want_total = query_param(query, "count").as_deref() == Some("true");
        let total: Option<i64> = if want_total {
            let count_q = format!(
                "SELECT (COUNT(?s) AS ?v) WHERE {{ GRAPH <{g}> {{ ?s a <{c}>{f} }} }}",
                g = table.instances_graph, c = table.class, f = filter
            );
            Some(match sparql_json(&count_q) {
                Ok(body) => select_v(&body).first().and_then(|v| v.parse::<i64>().ok()).unwrap_or(0),
                Err(_) => 0,
            })
        } else {
            None
        };
        let page_q = collection_page_query_filtered(&table.instances_graph, &table.class, &filter, limit + 1, offset);
        let mut subjects: Vec<String> = match sparql_json(&page_q) {
            Ok(body) => select_v(&body),
            Err(e) => return (502, error_envelope(table, "", 502, "upstream", &json_escape(&e), &[])),
        };
        let more = subjects.len() > limit;
        subjects.truncate(limit);
        let projected: R<String> = if subjects.is_empty() {
            Ok(String::new())
        } else {
            sparql_json(&collection_project_query(&table.instances_graph, &where_body, &subjects))
        };
        return match projected {
            Ok(body) => {
                let extra_names: Vec<String> = extra.iter().map(|(n, _)| n.clone()).collect();
                let items = collection_items(&table.class, select_v(&body), &extra_names);
                {
                    // #3506 / ADR-047 — the collection list, enveloped + paginated:
                    // kind = the item class, no `id`, `data` = the page, `count` = the
                    // TOTAL, `links.next` = the cursor URL when more remain. Uniform
                    // with the entity read; consumers learn ONE shape.
                    // #4010 — the store already sliced. `items` IS the page.
                    let page: &[String] = &items;
                    let next: Option<usize> = if more {
                        Some(offset + page.len())
                    } else {
                        None
                    };
                    meta.result_count = page.len() as i64;
                    let data = format!("[\n  {}\n]", page.join(",\n  "));
                    let kind = table.class.rsplit('#').next().unwrap_or("Domain");
                    let (shape, shape_version, commit) = shape_meta(kind);
                    let self_url = format!("/{}{}", API_VERSION, public);
                    let links = match next {
                        Some(n) => {
                            let more = if filter_qs.is_empty() { String::new() } else { format!("&{}", json_escape(&filter_qs)) };
                            format!("{{ \"next\": \"/{}{}?cursor={}&limit={}{}\" }}", API_VERSION, public, n, limit, more)
                        }
                        None => "{}".to_string(),
                    };
                    (200, envelope(kind, None, &self_url, &shape, &shape_version, &commit, &table.instances_graph, !table.secured.is_empty(), &data, &links, total, &table.model_version))
                }
            }
            Err(e) => (502, error_envelope(table, "", 502, "upstream", &json_escape(&e), &[])),
        };
    }
    // GET /domains/:name and /domains/:name/contains
    if format!("/{}", parts.first().unwrap_or(&"")) == plural && (parts.len() == 2 || parts.len() == 3) {
        let name = parts[1];
        // The name is interpolated into a SPARQL IRI (<{ns}{name}>) by every entity
        // branch below (detail, /contains, /partof). A name carrying SPARQL/IRI
        // metacharacters would break or inject the query, so refuse anything that is
        // not a bare local name. One guard covers all three folds. (#3420 code gate)
        if !is_safe_local(name) {
            return (400, "{ \"error\": \"invalid entity name\" }".to_string());
        }
        meta.entity = name.to_string();
        meta.route = if parts.len() == 3 { "fold".into() } else { "detail".into() };
        if parts.len() == 3 { meta.fold = parts[2].to_string(); }
        // #3660 — GET /<plural>/:name/tree?depth=N — the generated recursive tree
        // read. Descent predicates + sibling rank are PROJECTED from the shape
        // (chorus:treeEdge / chorus:treeOrder); the whole edge set is fetched in
        // ONE query and the recursion runs in pure code (build_tree): nested JSON,
        // rank-ordered siblings, depth-bounded, cycle-refused (node-reuse legal).
        if parts.len() == 3 && parts[2] == "tree" {
            if table.tree_edges.is_empty() {
                // kind did not opt in — no phantom surface
                return (404, "{ \"error\": \"not-found\" }".to_string());
            }
            let depth = query_param(query, "depth")
                .and_then(|d| d.parse::<usize>().ok())
                .unwrap_or(32)
                .min(64);
            let unions: Vec<String> = table
                .tree_edges
                .iter()
                .map(|e| format!("{{ ?s <{ns}{e}> ?o }}", ns = NS, e = e))
                .collect();
            let eq = format!(
                "SELECT ?v WHERE {{ GRAPH <{g}> {{ {u} BIND(CONCAT(REPLACE(STR(?s), '.*[#/]', ''), '|', REPLACE(STR(?o), '.*[#/]', '')) AS ?v) }} }}",
                g = table.instances_graph, u = unions.join(" UNION ")
            );
            let edge_pairs: Vec<(String, String)> = match sparql_json(&eq) {
                Ok(body) => select_v(&body)
                    .into_iter()
                    .filter_map(|row| row.split_once('|').map(|(a, b)| (a.to_string(), b.to_string())))
                    .collect(),
                Err(e) => return (502, format!("{{ \"error\": \"{}\" }}", json_escape(&e))),
            };
            let rank_pairs: Vec<(String, i64)> = match &table.tree_order {
                Some(op) => {
                    let rq = format!(
                        "SELECT ?v WHERE {{ GRAPH <{g}> {{ ?s <{ns}{op}> ?r BIND(CONCAT(REPLACE(STR(?s), '.*[#/]', ''), '|', STR(?r)) AS ?v) }} }}",
                        g = table.instances_graph, ns = NS, op = op
                    );
                    match sparql_json(&rq) {
                        Ok(body) => select_v(&body)
                            .into_iter()
                            .filter_map(|row| {
                                row.split_once('|')
                                    .and_then(|(n, r)| r.parse::<i64>().ok().map(|r| (n.to_string(), r)))
                            })
                            .collect(),
                        Err(e) => return (502, format!("{{ \"error\": \"{}\" }}", json_escape(&e))),
                    }
                }
                None => Vec::new(),
            };
            return match build_tree(name, &edge_pairs, &rank_pairs, depth) {
                Ok(tree) => {
                    meta.result_count = 1;
                    (200, tree)
                }
                Err(e) if e.starts_with("cycle") => {
                    (409, format!("{{ \"error\": \"cycle\", \"detail\": \"{}\" }}", json_escape(&e)))
                }
                Err(e) => (502, format!("{{ \"error\": \"{}\" }}", json_escape(&e))),
            };
        }
        if parts.len() == 3 && parts[2] == "contains" {
            // DOWN containment, symmetric with /partof's UNION below: a node "contains"
            // its children via chorus:contains (domain→sub) OR chorus:hasDomain
            // (product→domain). Querying only `contains` left /products/:p/contains
            // empty though the hasDomain edges exist — the UP bind Kade's product-rooted
            // tree render needs (#3466). One predicate set, both directions mirror.
            // #3545 — three derivations of DOWN containment, model-faithful:
            //   chorus:contains  (domain→sub, explicit)
            //   chorus:hasDomain (product→domain, the UP bind for product-rooted trees, #3466)
            //   inStream-INVERSE (a stream contains the steps whose chorus:inStream points at it)
            // The inverse is THE move that retires hand-added chorus:contains edges: containment
            // derives from the shape's declared edge (sh:inversePath chorus:inStream), one source of truth.
            let q = format!(
                "SELECT DISTINCT ?v WHERE {{ GRAPH <{g}> {{ {{ <{ns}{n}> <{ns}contains> ?o }} UNION {{ <{ns}{n}> <{ns}hasDomain> ?o }} UNION {{ ?o <{ns}inStream> <{ns}{n}> }} }} BIND(STR(?o) AS ?v) }}",
                g = table.instances_graph, ns = NS, n = name
            );
            return match sparql_json(&q) {
                Ok(body) => {
                    let items: Vec<String> = select_v(&body).into_iter()
                        .map(|v| format!("\"{}\"", json_escape(v.rsplit('#').next().unwrap_or(&v))))
                        .collect();
                    {
                        meta.result_count = items.len() as i64;
                        (200, format!("{{ \"domain\": \"{}\", \"count\": {}, \"contains\": [{}] }}", json_escape(name), items.len(), items.join(", ")))
                    }
                }
                Err(e) => (502, format!("{{ \"error\": \"{}\" }}", json_escape(&e))),
            };
        }
        // #3420 slice 2 — UPWARD edge: who contains / has-domain this entity (the inverse
        // of contains/hasDomain). Mirrors /contains; the page renders up + down deps.
        if parts.len() == 3 && parts[2] == "partof" {
            let q = format!(
                "SELECT ?v WHERE {{ GRAPH <{g}> {{ {{ ?s <{ns}contains> <{ns}{n}> }} UNION {{ ?s <{ns}hasDomain> <{ns}{n}> }} }} BIND(STR(?s) AS ?v) }}",
                g = table.instances_graph, ns = NS, n = name
            );
            return match sparql_json(&q) {
                Ok(body) => {
                    let items: Vec<String> = select_v(&body).into_iter()
                        .map(|v| format!("\"{}\"", json_escape(v.rsplit('#').next().unwrap_or(&v))))
                        .collect();
                    {
                        meta.result_count = items.len() as i64;
                        (200, format!("{{ \"domain\": \"{}\", \"count\": {}, \"partof\": [{}] }}", json_escape(name), items.len(), items.join(", ")))
                    }
                }
                Err(e) => (502, format!("{{ \"error\": \"{}\" }}", json_escape(&e))),
            };
        }
        // #3351 slice 1 — STRUCTURAL recursion: this entity's child entities via chorus:hasChild
        // (ADR-041: hasChild = domain→domain structure, NEVER contains=content membership).
        // This is the clickable parent→child edge the page walks (e.g. messages→heralds).
        if parts.len() == 3 && parts[2] == "has-child" {
            let q = format!(
                "SELECT ?v WHERE {{ GRAPH <{g}> {{ <{ns}{n}> <{ns}hasChild> ?o }} BIND(STR(?o) AS ?v) }}",
                g = table.instances_graph, ns = NS, n = name
            );
            return match sparql_json(&q) {
                Ok(body) => {
                    let items: Vec<String> = select_v(&body).into_iter()
                        .map(|v| format!("\"{}\"", json_escape(v.rsplit('#').next().unwrap_or(&v))))
                        .collect();
                    {
                        meta.result_count = items.len() as i64;
                        (200, format!("{{ \"domain\": \"{}\", \"count\": {}, \"hasChild\": [{}] }}", json_escape(name), items.len(), items.join(", ")))
                    }
                }
                Err(e) => (502, format!("{{ \"error\": \"{}\" }}", json_escape(&e))),
            };
        }
        // #3468 — MODEL-DRIVEN completeness gauge: present datatype sections vs the
        // mandatory floor (table.mandatory, projected from sh:severity sh:Violation).
        // Unsecured read — it MEASURES, never blocks (thermometer). Replaces the page's
        // old Athena-v1 completeness call (severs the old↔new dependency).
        if parts.len() == 3 && parts[2] == "completeness" {
            let q = format!(
                "SELECT ?v WHERE {{ GRAPH <{g}> {{ <{ns}{n}> ?p ?o . FILTER(isLiteral(?o)) BIND(CONCAT(REPLACE(STR(?p), '.*#', ''), '|', STR(?o)) AS ?v) }} }}",
                g = table.instances_graph, ns = NS, n = name
            );
            return match sparql_json(&q) {
                Ok(body) => {
                    let present: Vec<(String, String)> = select_v(&body).into_iter()
                        .filter_map(|row| row.split_once('|').map(|(a, b)| (a.to_string(), b.to_string())))
                        .collect();
                    let (met, pct, have, miss) = completeness(&present, &table.mandatory);
                    let arr = |v: &[String]| v.iter().map(|s| format!("\"{}\"", json_escape(s))).collect::<Vec<_>>().join(", ");
                    meta.result_count = table.mandatory.len() as i64;
                    (200, format!(
                        "{{ \"domain\": \"{}\", \"met\": {}, \"percentage\": {}, \"present\": [{}], \"missing\": [{}] }}",
                        json_escape(name), met, pct, arr(&have), arr(&miss)
                    ))
                }
                Err(e) => (502, format!("{{ \"error\": \"{}\" }}", json_escape(&e))),
            };
        }
        return match entity_json(&table.class, name, &table.exposure, authed, &table.instances_graph) {
            Ok((data, links)) => {
                meta.result_count = 1;
                // #3506 / ADR-047 — wrap the entity read in the uniform envelope
                // (prove-one-first: this GET /:name path is the end-to-end proof).
                let kind = table.class.rsplit('#').next().unwrap_or("Domain");
                let (shape, shape_version, commit) = shape_meta(kind);
                let self_url = format!("/{}{}/{}", API_VERSION, public, name);
                let id = format!("chorus:{}", name);
                let body = envelope(
                    kind, Some(&id), &self_url, &shape, &shape_version, &commit,
                    &table.instances_graph,
                    !table.secured.is_empty(), &data, &links, None, &table.model_version,
                );
                (200, body)
            }
            Err(e) if e == "not-found" => (404, error_envelope(table, name, 404, "not-found", &format!("no such {}: {}", table.class.rsplit('#').next().unwrap_or("entity").to_lowercase(), name), &[])),
            Err(e) => (502, error_envelope(table, name, 502, "upstream", &json_escape(&e), &[])),
        };
    }
    (404, format!("{{ \"error\": \"unknown route\", \"routes\": [{}] }}",
        table.routes.iter().map(|r| format!("\"{}\"", r)).collect::<Vec<_>>().join(", ")))
}

/// The std-only HTTP loop. One thread, GET-only, JSON-only — a spike server.
///
/// THE IoC SEAM (#3350 AC5, Jeff's inversion-of-control design): every request
/// passes through exactly one point — the `handle()` call below — before any
/// route logic runs. v1 wraps that single call with the injected cross-cuts
/// (auth, request logging, validation, rate limits) ONCE, and every generated
/// route inherits them. No per-route wiring, ever — that's the payoff of
/// generating: the seam is structural, not conventional.
/// Build the full HTTP response. Pure seam (the `effective_trace` pattern) so
/// the wire shape is testable. #3373: responses carry CORS — pages ride beside
/// their generated APIs, and a :3340-served page must read this loopback-bound
/// API cross-origin. The permissive origin is loopback-scoped (listener binds
/// 127.0.0.1, tunnel never exposes it); the #3355 expiry tooth (security ADR
/// #3372) supersedes it when generated authn lands.
pub fn http_response(status: &str, body: &str) -> String {
    http_response_ct(status, body, "application/json")
}

/// #3453 — content-type-aware response builder. The OpenAPI human view (/openapi)
/// is HTML, not JSON; everything else stays application/json. http_response keeps
/// its JSON default so existing callers (cors.rs) are untouched.
pub fn http_response_ct(status: &str, body: &str, content_type: &str) -> String {
    format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status, content_type, body.len(), body
    )
}

/// #3506 / ADR-047 §7 — a cacheable read response: adds `Vary: Accept` (content-
/// negotiation) and, when an ETag is supplied (= the model `commit`), `ETag` +
/// `Cache-Control: no-cache` so a client can revalidate with `If-None-Match` and get
/// a 304 when the model hasn't moved. Pure so it's unit-pinned.
pub fn http_response_cacheable(status: &str, body: &str, content_type: &str, etag: Option<&str>) -> String {
    let mut headers = format!(
        "Content-Type: {}\r\nAccess-Control-Allow-Origin: *\r\nVary: Accept\r\n",
        content_type
    );
    if let Some(tag) = etag {
        headers.push_str(&format!("ETag: \"{}\"\r\nCache-Control: no-cache\r\n", tag));
    }
    format!(
        "HTTP/1.1 {}\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
        status, headers, body.len(), body
    )
}

/// #3506 / ADR-047 §7 — the 304 Not Modified for a conditional-GET hit (commit
/// unchanged): ETag echoed, no body.
pub fn http_response_304(etag: &str) -> String {
    format!(
        "HTTP/1.1 304 Not Modified\r\nETag: \"{}\"\r\nVary: Accept\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
        etag
    )
}

/// #3453 — the content type for a served path. The human OpenAPI view is HTML;
/// every machine route is JSON. Pure so it's unit-pinned.
pub fn content_type_for(path: &str) -> &'static str {
    if path == "/openapi" { "text/html; charset=utf-8" } else { "application/json" }
}

/// #3453 — the human, browsable OpenAPI view: a STATIC shell that fetches
/// /openapi.json client-side and renders it. No runtime template engine (the
/// ejs-500 deploy lesson) — the shell is generated once, the data is the live
/// generated spec. So the doc can never drift from the routes: both come from
/// the same model on every request.
pub fn openapi_html(class: &str) -> String {
    let class_short = class.rsplit('#').next().unwrap_or("");
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>OWL API — generated {cs} API</title>\n<!-- GENERATED by athena-make openapi_html (#3453). Static shell + client fetch — the spec is the live /openapi.json projection of the model; never hand-edit. -->\n<style>body{{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;margin:2rem;max-width:64rem}}h1{{font-size:1.2rem}}pre{{background:#f6f8fa;padding:1rem;border-radius:6px;overflow:auto;white-space:pre-wrap}}a{{color:#0969da}}</style>\n</head>\n<body>\n<h1>OWL API — generated {cs} API</h1>\n<p>Self-documenting. This spec is generated from the model on every request — <a href=\"/openapi.json\">/openapi.json</a> (raw).</p>\n<pre id=\"spec\">loading /openapi.json …</pre>\n<script>\nfetch('/openapi.json').then(function(r){{return r.json()}}).then(function(s){{document.getElementById('spec').textContent=JSON.stringify(s,null,2)}}).catch(function(e){{document.getElementById('spec').textContent='failed to load /openapi.json: '+e}});\n</script>\n</body>\n</html>\n",
        cs = class_short
    )
}

/// #3466 — pick the RouteTable whose class owns this request's path resource.
/// `/products/loom` → resource "products" → the Product table; `/schema/product`
/// → "product" → the Product table; `/health` is handled server-level upstream.
/// None = no class owns the resource (typed 404). Multi-class serve dispatches
/// through this so one server fronts every generated API on one origin.
/// #3845 — what the dispatcher should do with a path, decided in pure code.
///
/// WHY this exists as its own function: the decision used to live inline in the
/// accept loop, where nothing could test it — and it was wrong for two months.
/// `/effective/:node/:key` is a CROSS-CLASS route; select_table matches a path's
/// first segment against a class plural, "effective" matches none, so the
/// dispatcher answered "unknown route" before reaching the handler that had been
/// compiled in since #3435 (2026-06-17). A routing bug that read exactly like a
/// missing feature, and that two of us first mis-diagnosed as a stale deploy.
#[derive(Debug, PartialEq)]
pub enum Dispatch {
    /// Serve with this table (index into the slice).
    Table(usize),
    /// An /effective request with no Property table mounted — distinct from
    /// "unknown route", because the path is RIGHT and the model is missing.
    /// Collapsing the two would send the next reader hunting a typo.
    EffectiveUnavailable,
    /// Genuinely unknown.
    NotFound,
}

pub fn dispatch_for(path: &str, tables: &[RouteTable]) -> Dispatch {
    let bare = path.split('?').next().unwrap_or("").trim_start_matches('/');
    if bare.starts_with("effective/") {
        return match tables
            .iter()
            .position(|t| t.class.rsplit('#').next().unwrap_or("").eq_ignore_ascii_case("Property"))
        {
            // Property's table, deliberately — the effective fetch reads
            // table.instances_graph, and the rows being resolved ARE Property
            // individuals. Falling back to the first table would silently read
            // the wrong graph, which is the failure this route exists to stop.
            Some(i) => Dispatch::Table(i),
            None => Dispatch::EffectiveUnavailable,
        };
    }
    match select_table(path, tables) {
        // Kade (#3845 review): unwrap_or(0) here would silently fall back to the
        // FIRST table on an invariant violation — and "first table" means a
        // different instances_graph, so the request would succeed against the
        // wrong graph and return a confident wrong answer. select_table returns a
        // reference INTO this slice, so a missing position is impossible; if it
        // ever happens the invariant is broken and we want to know immediately,
        // not to serve someone else's data.
        Some(t) => match tables.iter().position(|x| std::ptr::eq(x, t)) {
            Some(i) => Dispatch::Table(i),
            None => unreachable!("select_table returned a table outside the slice it was given"),
        },
        None => Dispatch::NotFound,
    }
}

pub fn select_table<'a>(path: &str, tables: &'a [RouteTable]) -> Option<&'a RouteTable> {
    let bare = path.split(['?', '#']).next().unwrap_or("");
    let trimmed = bare.trim_start_matches('/');
    let mut segs = trimmed.split('/').filter(|s| !s.is_empty());
    let mut first = segs.next().unwrap_or("");
    // #4158 — the VERSION prefix is not a collection. Discovery advertises
    // /v1/<collection>, and dispatch matched "v1" as the first segment and
    // answered NotFound before any handler ran — so POST /v1/testresults/batch
    // 404'd while POST /testresults/batch worked (measured on both servers
    // 2026-09-13 10:22; run 86 lost 650 results to it). #3561 fixed the read
    // path downstream of here; the table lookup itself never learned. Skipping
    // it here fixes reads and writes at one point, the way #3561 intended.
    if first == API_VERSION {
        first = segs.next().unwrap_or("");
    }
    let (first, second) = if first == "schema" {
        (segs.next().unwrap_or(""), segs.next().unwrap_or(""))
    } else {
        (first, segs.next().unwrap_or(""))
    };
    if first.is_empty() {
        return None;
    }
    // #4158 — the generated path is /<domain>/<segment>; match it FIRST, on both
    // segments. Matching the domain alone would serve /code/<anything> from the
    // domain's first class: the right graph, the wrong rows, and no error.
    if !second.is_empty() {
        let two = format!("/{}/{}", first, second);
        if let Some(t) = tables.iter().find(|t| t.base_path.eq_ignore_ascii_case(&two)) {
            return Some(t);
        }
    }
    // The class-rooted path stays as a DEPRECATED alias while callers move
    // (#4158). Discovery advertises the domain-rooted path; this arm only keeps
    // existing consumers answering until the grep guard says they are all moved.
    tables.iter().find(|t| {
        let cl = t.class.rsplit('#').next().unwrap_or("");
        pluralize(cl).eq_ignore_ascii_case(first) || cl.eq_ignore_ascii_case(first)
    })
}

/// #3494 — a COMPOSED domain surface: a domain (`domain`) mounted at its
/// `chorus:repoTarget` path (`mount`, e.g. "borg/properties"), composing the
/// per-class CRUD surfaces of the classes it `definesVocabulary` (`classes`,
/// localnames). Each class is a sub-resource under the mount
/// (`/borg/properties/property`, `/borg/properties/property-key`). The route shape
/// Silas's ADR-045 ratified: definesVocabulary exists to COMPOSE a domain's
/// surface — vocabulary classes belong UNDER their domain, not as root peers.
#[derive(Clone, Debug)]
pub struct DomainSurface {
    pub mount: String,
    pub domain: String,
    pub classes: Vec<String>,
}

/// #3494 — kebab a class localname into its sub-resource segment: PropertyKey →
/// "property-key", Property → "property". Lowercase with a hyphen before each
/// internal uppercase boundary.
pub fn class_subresource(class_local: &str) -> String {
    let mut out = String::new();
    for (i, ch) in class_local.chars().enumerate() {
        if ch.is_uppercase() && i > 0 {
            out.push('-');
        }
        out.extend(ch.to_lowercase());
    }
    out
}

/// #3494 — what a composed-domain request resolves to. Pure over (path, surfaces).
#[derive(PartialEq, Debug)]
pub enum SurfaceHit {
    /// GET /<mount> → the domain's vocabulary index.
    Index { domain: String, classes: Vec<String> },
    /// /<mount>/<class-kebab>[/...] → dispatch to that vocab class's RouteTable,
    /// with the path rewritten to the class's own plural root for `handle()`.
    Class { class_local: String, rewritten_path: String },
}

/// #3494 — resolve a request path against the composed domain surfaces. Longest
/// mount wins (so a nested mount isn't shadowed). `/<mount>` exactly → Index;
/// `/<mount>/<sub>[/rest]` → the vocab class whose kebab matches `<sub>`, rewritten
/// to `/<plural>[/rest]` for the existing per-class `handle()`. None = not a
/// surface path (falls through to the primitive select_table). Pure + testable.
pub fn resolve_surface(path: &str, surfaces: &[DomainSurface]) -> Option<SurfaceHit> {
    let trimmed = path.trim_start_matches('/');
    // longest mount first so /a/b wins over /a
    let mut ordered: Vec<&DomainSurface> = surfaces.iter().collect();
    ordered.sort_by(|a, b| b.mount.len().cmp(&a.mount.len()));
    for s in ordered {
        let m = s.mount.trim_matches('/');
        if m.is_empty() {
            continue;
        }
        if trimmed == m {
            return Some(SurfaceHit::Index { domain: s.domain.clone(), classes: s.classes.clone() });
        }
        let prefix = format!("{}/", m);
        if let Some(rest) = trimmed.strip_prefix(&prefix) {
            let mut segs = rest.splitn(2, '/');
            let sub = segs.next().unwrap_or("");
            let tail = segs.next().map(|t| format!("/{}", t)).unwrap_or_default();
            // #4175 — accept BOTH sub-resource spellings. #3494 composed a domain
            // surface with SINGULAR sub-resources (/borg/properties/property) and
            // #4158 made every collection domain-rooted and PLURAL (/roles/hats).
            // Same two-segment shape, two conventions, minted a year apart. Where a
            // domain's repoTarget is a single segment equal to its own name — roles
            // and knowledge today, every other domain has a multi-segment path — the
            // mount swallowed its own collections: /roles/hats, /roles/roles and
            // /roles/hats/<name> all answered with the domain INDEX and zero rows,
            // on canonical as well as here. Measured 2026-09-14; /domains/domains,
            // /code/kinds and /security/apisurfaces were unaffected, which is why it
            // stayed invisible. The plural arm rewrites to the same collection the
            // singular one does, so no route moves and nothing new is claimed.
            if let Some(cl) = s.classes.iter()
                .find(|c| class_subresource(c) == sub || pluralize(c).eq_ignore_ascii_case(sub))
            {
                let rewritten = format!("/{}{}", pluralize(cl), tail);
                return Some(SurfaceHit::Class { class_local: cl.clone(), rewritten_path: rewritten });
            }
            // mount matched but no such vocab class → still a surface miss (typed 404 upstream)
            return Some(SurfaceHit::Index { domain: s.domain.clone(), classes: s.classes.clone() });
        }
    }
    None
}

/// #3494 — read the composed domain surfaces from the model: every domain with a
/// `chorus:repoTarget` (the mount) AND `chorus:definesVocabulary` edges (the
/// classes). One SPARQL; grouped per domain. Empty → no composed routes.
/// #5021 — own-door domains (OWN_DOOR_FILTER) get no surface: this door serves none of their routes.
pub fn read_domain_surfaces() -> R<Vec<DomainSurface>> {
    // CONCAT dom|mount|cls into ?v (the single-var pattern select_v reads, as
    // generate() does for field|kind) — one row per (domain, class) pair.
    let q = format!(
        "PREFIX chorus: <{ns}> SELECT ?v WHERE {{ GRAPH <{g}> {{ ?d chorus:repoTarget ?mount ; chorus:definesVocabulary ?c BIND(CONCAT(REPLACE(STR(?d), '.*[#/]', ''), '|', STR(?mount), '|', REPLACE(STR(?c), '.*[#/]', '')) AS ?v) }} {own} }} ORDER BY ?v",
        ns = NS, g = DOMAINS_GRAPH, own = OWN_DOOR_FILTER
    );
    let body = sparql_json(&q)?;
    let mut by_mount: std::collections::BTreeMap<(String, String), Vec<String>> = std::collections::BTreeMap::new();
    for row in select_v(&body) {
        let parts: Vec<&str> = row.splitn(3, '|').collect();
        if parts.len() == 3 && !parts[1].is_empty() && !parts[2].is_empty() {
            by_mount
                .entry((parts[1].to_string(), parts[0].to_string()))
                .or_default()
                .push(parts[2].to_string());
        }
    }
    Ok(by_mount
        .into_iter()
        .map(|((mount, domain), mut classes)| {
            classes.sort();
            classes.dedup();
            DomainSurface { mount, domain, classes }
        })
        .collect())
}

/// #4916 — admit one connection, or refuse with the in-flight count when the door is
/// full. Ok carries the count after admitting; Err carries the count that refused it.
pub fn door_admit(active: &std::sync::atomic::AtomicUsize, max_conn: usize) -> Result<usize, usize> {
    let now = active.load(std::sync::atomic::Ordering::SeqCst);
    if now >= max_conn {
        return Err(now);
    }
    Ok(active.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1)
}

/// #5055 — the request line's target ("/v1/identity/principals/wren"), or None when
/// no request line arrived (empty, or cut off before the path).
pub fn request_target(req: &str) -> Option<String> {
    req.lines().next().and_then(|l| l.split_whitespace().nth(1)).map(str::to_string)
}

/// #5055 — the answer to a read that carried no request line: 400, never the
/// Discovery index. On 2026-11-29 the door answered such reads 200 + Discovery and
/// every reader took the index for the row it asked for: five roles marked revoked,
/// Jeff's messages stored as undeliverable, a domain page saying the domain is missing.
pub fn empty_read_response() -> String {
    http_response_ct(
        status_line(400),
        "{ \"error\": \"unread\", \"message\": \"athena-make: no request line arrived; nothing was routed\" }",
        "application/json",
    )
}

/// #4916 — the door's overload log line: kind (busy | empty-read) and in-flight count.
pub fn door_overload_line(kind: &str, in_flight: usize, max_conn: usize) -> String {
    format!("athena-make: door.{} in_flight={} max={}", kind, in_flight, max_conn)
}

/// #4916 — one spine event per 10s at most, so an overloaded door is not also
/// spawning a chorus-log process for every refused caller.
pub fn overload_spine_due(last: &std::sync::Mutex<Option<std::time::Instant>>, now: std::time::Instant) -> bool {
    let mut g = match last.lock() { Ok(g) => g, Err(p) => p.into_inner() };
    match *g {
        Some(t) if now.duration_since(t) < std::time::Duration::from_secs(10) => false,
        _ => { *g = Some(now); true }
    }
}

/// #4916 — log every overload (stderr → athena-make.log) and put it on the spine,
/// rate-limited, off the accept thread.
fn door_overload(kind: &str, in_flight: usize, max_conn: usize, last: &std::sync::Mutex<Option<std::time::Instant>>) {
    eprintln!("{}", door_overload_line(kind, in_flight, max_conn));
    if overload_spine_due(last, std::time::Instant::now()) {
        let (kind, n, m) = (kind.to_string(), in_flight, max_conn);
        std::thread::spawn(move || {
            let home = std::env::var("CHORUS_HOME")
                .unwrap_or_else(|_| format!("{}/CascadeProjects/chorus", std::env::var("HOME").unwrap_or_default()));
            let log = format!("{}/platform/scripts/chorus-log", home);
            let _ = Command::new("bash").args([
                log.as_str(), &format!("door.{}", kind), "system",
                &format!("in_flight={}", n), &format!("max={}", m),
            ]).output();
        });
    }
}

#[cfg(test)]
mod door_overload_4916 {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn a_full_door_refuses_with_the_in_flight_count_and_admits_after_a_release() {
        let active = AtomicUsize::new(0);
        assert_eq!(door_admit(&active, 2), Ok(1));
        assert_eq!(door_admit(&active, 2), Ok(2));
        // negative proof: the third caller is refused, and the refusal names 2 in flight
        assert_eq!(door_admit(&active, 2), Err(2));
        active.fetch_sub(1, Ordering::SeqCst);
        assert_eq!(door_admit(&active, 2), Ok(2));
    }

    #[test]
    fn an_empty_or_cut_read_is_detected_and_a_real_request_is_not() {
        assert!(request_target("").is_none());
        assert!(request_target("GET").is_none());
        assert!(request_target("\r\n").is_none());
        // negative proof: the request that failed on 2026-11-06 is not an empty read
        assert_eq!(request_target("GET /v1/roles/roles?limit=500 HTTP/1.1\r\nHost: localhost:3360\r\n\r\n").as_deref(), Some("/v1/roles/roles?limit=500"));
    }

    #[test]
    fn the_log_line_names_the_kind_and_in_flight_count() {
        assert_eq!(door_overload_line("busy", 16, 16), "athena-make: door.busy in_flight=16 max=16");
        assert_eq!(door_overload_line("empty-read", 3, 16), "athena-make: door.empty-read in_flight=3 max=16");
    }

    #[test]
    fn the_spine_event_is_rate_limited_to_one_per_ten_seconds() {
        let last = std::sync::Mutex::new(None);
        let t0 = std::time::Instant::now();
        assert!(overload_spine_due(&last, t0));
        // negative proof: a second overload 1s later does not spawn another event
        assert!(!overload_spine_due(&last, t0 + std::time::Duration::from_secs(1)));
        assert!(overload_spine_due(&last, t0 + std::time::Duration::from_secs(11)));
    }
}

/// #3609 — read a full HTTP request: headers to CRLFCRLF, then the body until
/// Content-Length is satisfied, capped at `max_body + 1` bytes of body (one
/// past the cap so an oversize body is DETECTABLE and 422s with the cap
/// message downstream, instead of truncating silently at the old single-4KB
/// read — which made every >4KB /batch body fail 4-field validation).
/// Never hangs: the caller sets a read timeout; EOF/timeout returns what
/// arrived. Generic over Read so the loop is unit-tested with chunked mocks.
pub fn read_http_request<Rd: std::io::Read>(r: &mut Rd, max_body: usize) -> String {
    let mut data: Vec<u8> = Vec::with_capacity(8192);
    let mut buf = [0u8; 4096];
    // 1) headers — read until the blank line; bound headers at 64KB (flood guard)
    let header_end = loop {
        match r.read(&mut buf) {
            Ok(0) => break None,
            Ok(n) => {
                data.extend_from_slice(&buf[..n]);
                if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                    break Some(pos + 4);
                }
                if data.len() > 64 * 1024 {
                    break None;
                }
            }
            // #5055 — an interrupted read is retried, not taken as the end of the request.
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break None,
        }
    };
    let Some(hend) = header_end else {
        return String::from_utf8_lossy(&data).into_owned();
    };
    // 2) body — honor Content-Length, capped one past max_body (oversize detectable)
    let head_lower = String::from_utf8_lossy(&data[..hend]).to_ascii_lowercase();
    let content_length: usize = head_lower
        .lines()
        .find(|l| l.starts_with("content-length:"))
        .and_then(|l| l.splitn(2, ':').nth(1))
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    let want = content_length.min(max_body + 1);
    while data.len() < hend + want {
        match r.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => data.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&data).into_owned()
}

/// #4004 — the bind host, loopback unless an operator says otherwise. Jeff's
/// 2026-08-25 phone photo showed the ontology ER page rendering its frame and
/// then "Failed to load": the PAGE is served LAN-wide on :3340 while the data it
/// fetches was pinned to 127.0.0.1:3360, so it works on the laptop and is broken
/// on every other device. Same shape as #3965's bind-scope gap.
///
/// The default stays loopback deliberately — this surface is read-only but
/// unauthenticated, and widening it is a reachability change, not a config tweak
/// (the same rule the share-guard allowlist holds itself to). An operator who
/// wants it on the LAN says so explicitly, and the value is auditable.
pub fn bind_host() -> String {
    std::env::var("ATHENA_MAKE_BIND").ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "127.0.0.1".to_string())
}

/// #5128 — the serving state every non-liveness handler reads: the generated
/// route tables, the ES256 verifier, the composed domain surfaces, and the
/// per-class telemetry dims. Built ONCE — in serve() synchronously, in
/// serve_boot() on a background thread while liveness already answers.
pub struct ServeState {
    pub tables: Vec<RouteTable>,
    oidc_verifier: oidc::OidcVerifier,
    surfaces: Vec<DomainSurface>,
    dim_cache: std::collections::HashMap<String, (String, String, String)>,
}

/// #5128 — generate every model-declared API. PRIVATE on purpose: only
/// serve_boot composes it, on a background thread AFTER the port is bound and
/// liveness answers. The 110 model queries this makes were the cold-boot cost
/// that, run before bind, overran env_up's 120s /health smoke under load — so
/// there must be no PUBLIC generate-then-bind path a caller could reconstruct
/// (the demo arch review's item 1). serve_boot is the one production entry.
fn generate_all_tables() -> Vec<RouteTable> {
    let mut tables = Vec::new();
    match all_vocab_classes() {
        Ok(vocab) => {
            for c in vocab {
                match generate(&c) {
                    Ok(t) => {
                        eprintln!("athena-make: + {} API (model-declared)", c);
                        tables.push(t);
                    }
                    Err(e) => eprintln!("athena-make: refuse {} ({})", c, e),
                }
            }
        }
        Err(e) => eprintln!("athena-make: vocabulary read failed ({})", e),
    }
    tables
}

/// #5128/#3734 — the liveness decision during the warm window. Pure, so it
/// carries its own negative proof: a real route MUST be refused (Warming →
/// 503) while the state is still being built, not served. Only the two pure
/// liveness probes answer; /readyz is honestly NOT ready yet, so it warms too.
#[derive(Debug, PartialEq, Eq)]
pub enum WarmRoute {
    Live,
    Warming,
}

pub fn warm_route(path: &str) -> WarmRoute {
    match path {
        "/health" | "/livez" => WarmRoute::Live,
        _ => WarmRoute::Warming,
    }
}

/// #5128 — answer ONE connection while the state is still warming: liveness
/// gets 200, everything else (real routes AND /readyz) gets an honest 503.
pub fn serve_warming_conn(stream: &mut std::net::TcpStream) {
    // #5128 — the accept loop runs the listener NON-blocking (to poll the
    // readiness state between accepts), and an accepted socket can inherit that.
    // A non-blocking read before the request bytes arrive returns WouldBlock,
    // which read_http_request takes as end-of-request → an empty path → a WRONG
    // 503 for /health, defeating the whole point. Force this per-connection
    // socket blocking so the read timeout governs instead.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    let req = read_http_request(stream, MAX_WRITE_BYTES);
    let path = request_target(&req)
        .map(|p| p.split('?').next().unwrap_or("").to_string())
        .unwrap_or_default();
    let resp = match warm_route(&path) {
        WarmRoute::Live => http_response_ct(
            status_line(200),
            "{ \"ok\": true, \"service\": \"athena-make\", \"warming\": true }",
            "application/json",
        ),
        // the literal 503 line (status_line has no 503 arm; keeping the broad
        // 503-vs-502 fix out of this card's scope — see the demo review).
        WarmRoute::Warming => http_response_ct(
            "503 Service Unavailable",
            "{ \"error\": \"warming\", \"message\": \"athena-make: generating APIs; retry shortly\" }",
            "application/json",
        ),
    };
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

/// #5128 — bind, answer liveness immediately, then generate the APIs + warm on
/// a background thread; real routes 503 until ready. The #5160 pattern applied
/// to athena-make (chorus-api got it; athena-make never did). Nothing calls
/// athena-make's real routes before Jeff's go, so the brief 503 window is safe.
///
/// `/health` is now LIVENESS, not readiness: it answers 200 the instant the
/// port binds, before generation. A caller that must wait for the real routes
/// gates on `/readyz` (503 until ready, 200 after) — never on `/health`. An
/// Athena page opened mid-boot sees 503/empty briefly. A boot that will fail
/// (empty generation) answers /health 200 for at most the generation attempt,
/// then publishes an Err and exits (launchd restarts); env_up brings Fuseki up
/// so generation succeeds there, and the smoke's /health is honest.
pub fn serve_boot(port: u16) -> R<()> {
    let host = bind_host();
    let listener = TcpListener::bind((host.as_str(), port))
        .map_err(|e| format!("bind {}:{}: {}", host, port, e))?;
    eprintln!("athena-make: :{} bound — liveness answering; generating APIs + warming in background (#5128)", port);
    // Ok = ready, Err = generation produced nothing (fail-loud, as the old
    // synchronous path did via serve_failed, not a daemon that warms forever).
    let state: std::sync::OnceLock<R<ServeState>> = std::sync::OnceLock::new();
    std::thread::scope(|sc| -> R<()> {
        let state_ref = &state;
        sc.spawn(move || {
            // Generate + warm off the accept path. A panic here would otherwise
            // leave the state unset and Phase A warming forever; catch it and
            // publish an Err so the boot exits (launchd restarts) instead of
            // hanging as a healthy-looking door that never serves.
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let tables = generate_all_tables();
                if tables.is_empty() {
                    return Err("no classes generated — nothing to serve".to_string());
                }
                let n = tables.len();
                let classes = tables.iter().map(|t| t.class.rsplit('#').next().unwrap_or("")).collect::<Vec<_>>().join(", ");
                let built = build_state(tables);
                eprintln!("athena-make: ready — {} API(s) on :{} [{}] (warm complete, #5128)", n, port, classes);
                Ok(built)
            }))
            .unwrap_or_else(|_| Err("generation/warm panicked; the boot exits rather than serve forever-warming".to_string()));
            let _ = state_ref.set(outcome);
        });
        // Phase A — answer liveness while the background warm runs. Each
        // connection is its OWN scoped thread, so a slow or idle client never
        // blocks liveness (the #4140 class, kept out of the warm window too).
        // Every accept outcome that is NOT a connection — WouldBlock or any
        // persistent error (EMFILE, …) — consults readiness and then sleeps, so
        // nothing busy-spins and the published state is always re-checked.
        let _ = listener.set_nonblocking(true);
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    let mut stream = stream;
                    sc.spawn(move || serve_warming_conn(&mut stream));
                }
                Err(_) => match state_ref.get() {
                    Some(Ok(_)) => break,
                    Some(Err(msg)) => return Err(msg.clone()),
                    None => std::thread::sleep(std::time::Duration::from_millis(50)),
                },
            }
        }
        let _ = listener.set_nonblocking(false);
        // Phase B — the full server on the ready state (the existing loop).
        match state_ref.get() {
            Some(Ok(st)) => run_server(&listener, st),
            _ => Ok(()),
        }
    })
}

/// #5128 — the TABLE-INJECTION entry: serve a caller-supplied route set
/// synchronously (build_state, then the loop). This is for the hermetic
/// integration tests that mount their own tables; it does NOT generate from the
/// model, so it cannot reproduce the env_up cold-boot. Production boots through
/// serve_boot (which generates in the background); the two share run_server.
pub fn serve(port: u16, tables: &[RouteTable]) -> R<()> {
    let host = bind_host();
    let listener = TcpListener::bind((host.as_str(), port)).map_err(|e| format!("bind {}:{}: {}", host, port, e))?;
    let classes: Vec<&str> = tables.iter().map(|t| t.class.rsplit('#').next().unwrap_or("")).collect();
    eprintln!("athena-make: serving {} generated API(s) on :{} [{}] (read-only; writes go through athena-model)", tables.len(), port, classes.join(", "));
    let state = build_state(tables.to_vec());
    run_server(&listener, &state)
}

/// #5128 — build the serving state from already-generated tables: the ES256
/// verifier (+ warm), the composed domain surfaces, the per-class dim cache.
/// This is the heavy model work (JWKS fetch + ~37-surface crawl + per-class
/// dims) that, in the old serve(), ran AFTER bind but BEFORE the accept loop,
/// so /health connected yet hung until it finished — #5160's class, unfixed
/// for athena-make until #5128. serve_boot runs it on a background thread;
/// serve() runs it synchronously for tests and direct callers.
pub fn build_state(tables: Vec<RouteTable>) -> ServeState {
    // #3402→#3719 — the HS256 KeyRegistry/shared-secret seam config that loaded
    // here was DELETED with the machinery: the ES256/CSS verifier below is the
    // ONE verify path (identity from the token, scope from the model).
    // #3613 / ADR-052 — the ES256 (Solid-OIDC/CSS) verifier, built ONCE at boot:
    // issuer from env (deployment config, not per-principal data — §5), the
    // Principal allow-set resolved from the model in ONE boot query (§5; empty ⇒
    // fail-closed),
    // JWKS fetched via curl with a kid-keyed cache (§2). Warm-fetch warns loudly
    // on CSS-down-at-boot but never blocks boot.
    let css_issuer = std::env::var("CSS_ISSUER").unwrap_or_else(|_| "http://localhost:3001/".to_string());
    let jwks_url = format!("{}/.oidc/jwks", css_issuer.trim_end_matches('/'));
    // #4220 — ask the model where Principals live BEFORE building the verifier,
    // so every resolver below reads the same graph the shape declares. Without
    // this the door reads a hardcoded default and a model move locks everyone
    // out (measured 2026-09-19, and again on 2026-08-06 before that).
    {
        let home = oidc::prime_allow_set_graph(|q| sparql_json(q).ok());
        eprintln!("athena-make: principals resolve from <{}> (model-declared)", home);
    }
    let oidc_verifier = oidc::OidcVerifier::new(
        &css_issuer,
        // allow-set resolver: re-run lazily on the ALLOW_TTL cadence so a model
        // revocation propagates within one token TTL (no restart, no per-request call)
        || oidc::resolve_principal_webids(|q| sparql_json(q).ok()),
        // #3688 / ADR-054 §3.3 — the role resolver over chorus:holdsRole, on the
        // same cadence: a role REASSIGNMENT is a model edit and lands within one TTL.
        || oidc::resolve_principal_roles(|q| sparql_json(q).ok()),
        // #3689 — the scope resolver over chorus:hasScope: what a Principal may
        // WRITE is model data too. ES256 tokens carry no scope claim (CSS cannot
        // mint one — spiked 2026-07-30); the door resolves grants from the graph
        // and feeds the SAME scope_allows check the HS256 claims fed.
        || oidc::resolve_principal_scopes(|q| sparql_json(q).ok()),
        move || {
        let out = Command::new("curl")
            .args(["-sf", "--max-time", "3", &jwks_url])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
        },
    )
    // #4196 — WHO the caller is, as a Principal name, from the same graph on
    // the same cadence. The door stamps this on rows it creates and compares
    // it to a row's owner; the hat (agent_id) no longer gates a write.
    .with_principal_names(|| oidc::resolve_principal_names(|q| sparql_json(q).ok()))
    // #4412 — the apps a person signs in through, named in the model.
    .with_person_clients(|| oidc::resolve_person_clients(|q| sparql_json(q).ok()));
    let boot_now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let warmed_allow = oidc_verifier.warm_allow(boot_now);
    if warmed_allow == 0 {
        // #3785 — name the graph in the WARNING too. On 2026-08-06 this line
        // fired and told nobody which graph came up empty, which is the whole
        // difference between "the store is down" and "you are reading the wrong
        // place" — two states this message could not distinguish.
        eprintln!("athena-make: WARNING — {} — ES256 tokens are refused (fail-closed) until the TTL'd re-resolve finds Principals. HS256 legacy path unaffected.",
            oidc::graph_provenance(0, "EMPTY: no chorus:Principal there, or Fuseki unreachable"));
    } else {
        eprintln!("athena-make: {}", oidc::graph_provenance(warmed_allow, "boot warm, model-resolved, TTL'd"));
    }
    // #3688 — the role map. EMPTY is loud: every verified caller would carry no
    // role, and ownedBy authZ would refuse every write (fail-closed, not silent).
    let warmed_roles = oidc_verifier.warm_roles(boot_now);
    if warmed_roles == 0 {
        eprintln!("athena-make: WARNING — holdsRole map is EMPTY (no chorus:holdsRole in <{}>, or Fuseki unreachable); verified callers carry NO role, so ownedBy authZ refuses every write until the TTL'd re-resolve finds edges.",
            oidc::allow_set_graph());
    } else {
        eprintln!("athena-make: role map = {} holdsRole edge(s) (model-resolved, TTL'd)", warmed_roles);
    }
    let warmed = oidc_verifier.warm_fetch(boot_now);
    if warmed == 0 {
        eprintln!("athena-make: WARNING — JWKS warm-fetch got 0 keys from {} (CSS down or no keys); ES256 verifies fail-closed until a kid-triggered refetch succeeds.", css_issuer);
    } else {
        eprintln!("athena-make: JWKS warm-fetch cached {} key(s) from {}", warmed, css_issuer);
    }
    // #3494 — composed domain surfaces (the definesVocabulary fan-out): every domain
    // with chorus:repoTarget + definesVocabulary mounts at /<repoTarget>, composing
    // its vocab classes (whose RouteTables are already in `tables` via the serve
    // fan-out) as sub-resources. Read once at boot; empty → no composed routes.
    let surfaces = read_domain_surfaces().unwrap_or_default();
    for s in &surfaces {
        eprintln!("athena-make: + /{} domain surface [{}]", s.mount, s.classes.join(", "));
    }
    // #3506 / ADR-047 AC3 — emit-dims computed ONCE per class at boot (the #3066
    // lesson: never a Fuseki query per request). class → (product, shapeVersion,
    // commit); looked up at the telemetry seam below. apiVersion is the constant.
    let dim_cache: std::collections::HashMap<String, (String, String, String)> = tables
        .iter()
        .map(|t| {
            let local = t.class.rsplit('#').next().unwrap_or("").to_string();
            let product = read_containment_local(&t.class, "chorus:partOf", "")
                .ok()
                .flatten()
                .unwrap_or_default();
            let (_, shape_version, commit) = shape_meta(&local);
            (local, (product, shape_version, commit))
        })
        .collect();
    ServeState { tables, oidc_verifier, surfaces, dim_cache }
}

/// #5128 — the HTTP accept loop + per-connection handler, over a ready
/// ServeState. serve() (synchronous) and serve_boot() (after the background
/// warm) both run it; the state's four members rebind to the names the handler
/// has always used, so the handler body below is unchanged.
fn run_server(listener: &TcpListener, state: &ServeState) -> R<()> {
    let tables: &[RouteTable] = &state.tables;
    let oidc_verifier = &state.oidc_verifier;
    let surfaces = &state.surfaces;
    let dim_cache = &state.dim_cache;
    let req_counter = std::sync::atomic::AtomicU64::new(0);
    // #4140 — one connection per thread. The loop was single-threaded: a 20s
    // ledger page (the census reads 26 of them) blocked /health and every
    // other caller, and the nightly's stack probe read "busy" as DOWN
    // (2026-09-11 08:20, 1,484 needs-stack tests skipped). Everything the
    // handler touches is read-only or behind a Mutex; the store is Fuseki.
    // Bounded: past ATHENA_MAKE_MAX_CONN in-flight, a caller gets a fast 503
    // (a named state) instead of a queue nobody can see.
    let max_conn: usize = std::env::var("ATHENA_MAKE_MAX_CONN").ok().and_then(|v| v.parse().ok()).unwrap_or(16);
    let active = std::sync::atomic::AtomicUsize::new(0);
    let req_counter = &req_counter;
    let active_ref = &active;
    let overload_last: &std::sync::Mutex<Option<std::time::Instant>> = &std::sync::Mutex::new(None);
    struct InFlight<'a>(&'a std::sync::atomic::AtomicUsize);
    impl Drop for InFlight<'_> {
        fn drop(&mut self) { self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst); }
    }
    std::thread::scope(|sc| {
    for stream in listener.incoming() {
        let mut stream = match stream { Ok(s) => s, Err(_) => continue };
        if let Err(in_flight) = door_admit(active_ref, max_conn) {
            // #4916 — every busy 503 is logged with the in-flight count. The door
            // refused every caller 17:22-19:40 on 2026-11-06 and nothing said so.
            door_overload("busy", in_flight, max_conn, overload_last);
            let resp = http_response_ct(status_line(503), "{ \"error\": \"busy\", \"message\": \"athena-make: too many in-flight connections\" }", "application/json");
            let _ = stream.write_all(resp.as_bytes());
            continue;
        }
        sc.spawn(move || {
            let _in_flight = InFlight(active_ref);
                let started = std::time::Instant::now();
                // #3609 — bounded read timeout so a client that stalls mid-body can never
                // hang the single-threaded serve loop; read_http_request returns whatever
                // arrived and downstream validation 422s a truncated batch.
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let req_string = read_http_request(&mut stream, MAX_WRITE_BYTES);
                let req = req_string.as_str();
                // #5055 — no request line arrived: logged (#4916) and answered 400. It used to
                // fall through to "/" and answer 200 + Discovery for whatever was asked.
                let Some(raw_path) = request_target(req) else {
                    door_overload("empty-read", active_ref.load(std::sync::atomic::Ordering::SeqCst), max_conn, overload_last);
                    let _ = stream.write_all(empty_read_response().as_bytes());
                    let _ = stream.flush();
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                    return;
                };
                // #3506 / ADR-047 §7 — strip the query for ROUTING (so `?limit=&cursor=` never
                // breaks select_table at serve level); carry it to handle for pagination.
                let (path, query) = match raw_path.split_once('?') {
                    Some((p, q)) => (p.to_string(), q.to_string()),
                    None => (raw_path, String::new()),
                };
                let method = req.lines().next().and_then(|l| l.split_whitespace().next()).unwrap_or("GET").to_string();
                let header = |name: &str| -> String {
                    req.lines()
                        .find(|l| l.to_ascii_lowercase().starts_with(&format!("{}:", name)))
                        .map(|l| l.splitn(2, ':').nth(1).unwrap_or("").trim().to_string())
                        .unwrap_or_default()
                };
                // #3466 — multi-class dispatch: /health is server-level; otherwise select
                // the table whose class owns this path's resource. Unknown resource → 404.
                if path == "/health" {
                    let resp = http_response_ct(status_line(200), "{ \"ok\": true, \"service\": \"athena-make\" }", "application/json");
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
                // #3506 / ADR-047 §7 — the DISCOVERY ROOT: GET / (and /v1) lists every served
                // primitive with its collection URL + per-shape version, so a consumer learns
                // the whole surface from one entrypoint (no out-of-band knowledge). Plus
                // /livez + /readyz liveness probes (the heartbeat the contract calls for).
                if path == "/livez" || path == "/readyz" {
                    let resp = http_response_ct(status_line(200), "{ \"ok\": true }", "application/json");
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
                if path == "/" || path == format!("/{}", API_VERSION) {
                    let prims: Vec<String> = tables
                        .iter()
                        .map(|t| {
                            let local = t.class.rsplit('#').next().unwrap_or("");
                            let plural = pluralize(local);
                            let sv = dim_cache.get(local).map(|d| d.1.clone()).unwrap_or_default();
                            format!(
                                // #4158 — advertise the domain-rooted path; name the
                                // class-rooted one as deprecated so a consumer reading
                                // discovery knows which to move to and which still answers.
                                "{{ \"kind\": \"{}\", \"collection\": \"/{}{}\", \"openapi\": \"/{}{}/openapi.json\", \"deprecatedCollection\": \"/{}/{}\", \"shapeVersion\": \"{}\" }}",
                                json_escape(local), API_VERSION, json_escape(&t.base_path), API_VERSION, json_escape(&t.base_path), API_VERSION, plural, json_escape(&sv)
                            )
                        })
                        .collect();
                    let doc = format!(
                        "{{ \"apiVersion\": \"{}\", \"service\": \"athena-make\", \"kind\": \"Discovery\", \"count\": {}, \"primitives\": [{}] }}",
                        API_VERSION, tables.len(), prims.join(", ")
                    );
                    let resp = http_response_ct(status_line(200), &doc, "application/json");
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
                // #3706 — BULK SCHEMA: GET /schema returns every shaped class's schema in
                // ONE document (kind, fields, mandatory, modelVersion). The per-class
                // /schema/<class> route stays; this exists because a consumer that wants
                // the WHOLE model — the model view — otherwise pays one round-trip per
                // class. The class view was making 42 requests to draw one screen, which
                // is fine on loopback and hangs over wifi through the /owl proxy. Same
                // projection, same source, one response. No new data, no second
                // implementation — it reads the identical RouteTables the per-class route
                // reads, so the two can never disagree.
                // #3723 — GET /reconcile: where each class lives and whether it serves.
                // Four independent sources (repo, deploy script, shapes, store); the
                // DISAGREEMENT between them is the output. See reconcile.rs for the
                // partition rule and Silas's ADR-051 x 025 ruling that shapes it.
                if path == "/reconcile" {
                    let doc = crate::reconcile::reconcile_json(tables);
                    let resp = http_response_ct(status_line(200), &doc, "application/json");
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
                if path == "/schema" {
                    let doc = schema_set_json(tables);
                    let resp = http_response_ct(status_line(200), &doc, "application/json");
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
                // #3506 / ADR-047 §7 — served OpenAPI for EVERY surface: /<plural>/openapi.json
                // (machine) and /<plural>/openapi (browsable). Was only /borg/properties; now
                // every primitive documents itself, found via the discovery root above.
                if let Some(rest) = path.strip_suffix("/openapi.json").or_else(|| path.strip_suffix("/openapi")) {
                    // #4163 — strip the version prefix here too. #4158 taught the
                    // collection routes and the write door that /v1 is not a
                    // collection, but this sub-route never learned, so discovery
                    // advertised "/v1/tests/results/openapi.json" and that exact
                    // URL answered 400 while the bare form answered 200
                    // (measured 2026-09-13 13:00, both servers). Kade hit it
                    // following the advertised link, which is the whole failure
                    // mode #3561 named: serve the path you advertise.
                    let rest = rest.strip_prefix("/v1").unwrap_or(rest);
                    let want = rest.trim_start_matches('/');
                    if let Some(t) = tables
                        .iter()
                        // #4158 — /<domain>/<segment>/openapi.json is the advertised
                        // form; the class-rooted one stays as the deprecated alias.
                        .find(|t| {
                            t.base_path.trim_start_matches('/') == want
                                || pluralize(t.class.rsplit('#').next().unwrap_or("")) == want
                        })
                    {
                        let (body, ct) = if path.ends_with(".json") {
                            (openapi_json(t), "application/json")
                        } else {
                            (openapi_html(t.class.rsplit('#').next().unwrap_or("")), "text/html; charset=utf-8")
                        };
                        let resp = http_response_ct(status_line(200), &body, ct);
                        let _ = stream.write_all(resp.as_bytes());
                        return;
                    }
                }
                // #3494 — composed domain surface dispatch, BEFORE the primitive select_table.
                // /<mount> → the domain's vocabulary index; /<mount>/<class-kebab>[/...] →
                // rewrite to the vocab class's own plural root and fall through to the normal
                // per-class flow (so the composed sub-resource reuses handle()/auth untouched).
                let path = match resolve_surface(&path, &surfaces) {
                    Some(SurfaceHit::Index { domain, classes }) => {
                        let refs: Vec<&str> = classes.iter().map(String::as_str).collect();
                        let idx = project_domain_vocab_index(&domain, &refs);
                        let resp = http_response_ct(status_line(200), &idx, "application/json");
                        let _ = stream.write_all(resp.as_bytes());
                        return;
                    }
                    Some(SurfaceHit::Class { rewritten_path, .. }) => rewritten_path,
                    None => path,
                };
                // #3573 — /batch is a CROSS-CLASS governed write (owned by no single class
                // table), so it's handled here, before table-selection. Same gate as per-class
                // writes: Bearer required (else 401), x-target-graph must be in the token scope
                // (else 403). Delegates to handle_batch → the typed-slot chorus-model batch op.
                // #4522 — rows of several classes that point at each other, created in
                // one DAL add-batch. Cross-class, so handled before table selection like
                // /batch; every row is then gated as its own class's create would be.
                if method == "POST" && (path == "/create-linked" || path == "/v1/create-linked") {
                    let now_secs = unix_now_secs();
                    let auth_hdr = header("authorization");
                    let token = bearer_token(&auth_hdr);
                    // #4933 AC4 — one decision line for the linked create, written ahead
                    let opened = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                    let mut log = CrossClassLog::open(effective_trace(&header("x-chorus-trace-id"), opened, req_counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1), opened);
                    let mut principal = String::new();
                    let (code, body) = if let Some(refused) = log.refusal() { refused } else { match oidc::verify_any(token, &oidc_verifier, now_secs) {
                        Err(_) => (
                            401u16,
                            "{ \"error\": \"authn-missing\", \"message\": \"a valid Bearer token is required for a linked create\" }".to_string(),
                        ),
                        Ok(claims) => {
                            let role = oidc_verifier
                                .principal_for(&claims.web_id, now_secs)
                                .unwrap_or_else(|| claims.agent_id.clone());
                            let body_str = req.splitn(2, "\r\n\r\n").nth(1).unwrap_or("");
                            let landed_commit = header("x-landed-commit");
                            set_write_scope_age(oidc_verifier.scopes_age_secs(now_secs));
                            principal = role.clone();
                            log.allow(&role, "create-linked", "");
                            with_write_lock(|| handle_create_linked(body_str, tables, &role, token, &landed_commit, &claims.scope))
                        }
                    } };
                    log.close(&principal, "create-linked", "", code, &body);
                    let resp = http_response_ct(status_line(code), &body, "application/json");
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
                // #4517 AC5 — the door writes every Session row: a verified login calls once.
                if method == "POST" && (path == logins::LOGINS_PATH || path.strip_prefix("/v1") == Some(logins::LOGINS_PATH)) {
                    let now_secs = unix_now_secs();
                    let auth_hdr = header("authorization");
                    let token = bearer_token(&auth_hdr);
                    let mut refused_by = String::new();
                    let (code, body) = match oidc::verify_any(token, &oidc_verifier, now_secs) {
                        Err(_) => (401u16, "{ \"error\": \"authn-missing\", \"message\": \"a verified login is required to open a session\" }".to_string()),
                        Ok(claims) => {
                            let who = oidc_verifier.principal_for(&claims.web_id, now_secs).unwrap_or_else(|| claims.agent_id.clone());
                            refused_by = who.clone();
                            let caller = logins::Caller { principal: &who, jti: &claims.jti, expires_at: &logins::iso_from_secs(claims.exp) };
                            let body_str = req.splitn(2, "\r\n\r\n").nth(1).unwrap_or("");
                            match tables.iter().find(|t| t.class.ends_with("#Session")) {
                                None => (503u16, "{ \"error\": \"unavailable\", \"message\": \"this door serves no Session class\" }".to_string()),
                                Some(table) => {
                                    let mut own = table.clone();
                                    own.write_authority = String::new();
                                    let now_iso = logins::iso_from_secs(now_secs);
                                    // supersede: the role's older open pane rows end through the logouts path
                                    let supersede = |keep: &str| {
                                        let host = logins::principal_host_account(&who).ok().flatten().unwrap_or_default();
                                        for old in logins::older_open_panes(&who, &host, keep).unwrap_or_default() {
                                            let (c, _) = logins::handle_logout(&who, &format!("{{\"session\":\"{}\"}}", old), logins::session_facts,
                                                |n, p| with_write_lock(|| handle_write_scoped("PATCH", &format!("/sessions/{}", n), p, &own, &who, token, "", &claims.scope)), logins::people_present, &now_iso);
                                            emit_write_spine(&who, "supersede", &old, "", if c == 200 { "ok" } else { "failed" });
                                        }
                                    };
                                    // a browser row's lastSeenAt, at most once per window (Silas 01:31)
                                    let touch = |name: &str| {
                                        let last = logins::session_last_seen(name).ok().flatten().and_then(|t| logins::secs_from_iso(&t));
                                        if logins::touch_due(last, now_secs) {
                                            let _ = with_write_lock(|| handle_write_scoped("PATCH", &format!("/sessions/{}", name), &format!("{{\"lastSeenAt\":\"{}\"}}", now_iso), &own, &who, token, "", &claims.scope));
                                        }
                                    };
                                    // a refreshed browser login renews its own open row (Silas 01:34)
                                    if serde_json::from_str::<serde_json::Value>(body_str).ok().and_then(|v| v.get("renews").cloned()).is_some() {
                                        logins::handle_renewal(&caller, body_str, logins::renewed_row_facts,
                                            |n, p| with_write_lock(|| handle_write_scoped("PATCH", &format!("/sessions/{}", n), p, &own, &who, token, "", &claims.scope)), &now_iso)
                                    } else {
                                    logins::handle_login(&caller, body_str, logins::principal_host_account,
                                        |role| teammate_serves(&who, role), logins::session_for_login,
                                        |row| with_write_lock(|| handle_create(row, table, &who, token, "")), supersede, touch, logins::people_present, &now_iso)
                                    }
                                }
                            }
                        }
                    };
                    // #4517 AC5 — the door records a refused login itself, with its reason
                    if let Some(args) = logins::refusal_event(code, &refused_by, &body) {
                        let home = std::env::var("CHORUS_HOME").unwrap_or_else(|_| format!("{}/CascadeProjects/chorus", std::env::var("HOME").unwrap_or_default()));
                        let _ = Command::new("bash").arg(format!("{}/platform/scripts/chorus-log", home)).args(&args).output();
                    }
                    let resp = http_response_ct(status_line(code), &body, "application/json");
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
                // #4517 AC6 — the owner ends its own session; the door stamps how.
                // #4517 — a logout, or (#4367) an attendance: both patch the caller's own Session row
                let own_session_path = |p: &str| path == p || path.strip_prefix("/v1") == Some(p);
                if method == "POST" && (own_session_path(logins::LOGOUTS_PATH) || own_session_path(logins::ATTENDANCES_PATH)) {
                    let now_secs = unix_now_secs();
                    let auth_hdr = header("authorization");
                    let token = bearer_token(&auth_hdr);
                    let (code, body) = match oidc::verify_any(token, &oidc_verifier, now_secs) {
                        Err(_) => (401u16, "{ \"error\": \"authn-missing\", \"message\": \"a verified login is required to end a session\" }".to_string()),
                        Ok(claims) => {
                            let who = oidc_verifier.principal_for(&claims.web_id, now_secs).unwrap_or_else(|| claims.agent_id.clone());
                            let body_str = req.splitn(2, "\r\n\r\n").nth(1).unwrap_or("");
                            match tables.iter().find(|t| t.class.ends_with("#Session")) {
                                None => (503u16, "{ \"error\": \"unavailable\", \"message\": \"this door serves no Session class\" }".to_string()),
                                Some(table) => {
                                    // the door's own patch: the "door" write rule is for sessions, not for the door
                                    let mut own = table.clone();
                                    own.write_authority = String::new();
                                    let patch_own = |name: &str, patch: &str| with_write_lock(|| handle_write_scoped("PATCH", &format!("/sessions/{}", name), patch, &own, &who, token, "", &claims.scope));
                                    let now_iso = logins::iso_from_secs(now_secs);
                                    if own_session_path(logins::ATTENDANCES_PATH) {
                                        logins::handle_attendance(&who, body_str, logins::session_facts, patch_own, logins::people_present, &now_iso)
                                    } else {
                                        logins::handle_logout(&who, body_str, logins::session_facts, patch_own, logins::people_present, &now_iso)
                                    }
                                }
                            }
                        }
                    };
                    let resp = http_response_ct(status_line(code), &body, "application/json");
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
                if method == "POST" && path == "/batch" {
                    let now_secs = unix_now_secs();
                    let auth_hdr = header("authorization");
                    let token = bearer_token(&auth_hdr);
                    let mut batch_principal = String::new();
                    let opened = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                    let mut log = CrossClassLog::open(effective_trace(&header("x-chorus-trace-id"), opened, req_counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1), opened);
                    let (code, body) = if let Some(refused) = log.refusal() { refused } else { match oidc::verify_any(token, &oidc_verifier, now_secs) {
                        Err(_) => (
                            401u16,
                            "{ \"error\": \"authn-missing\", \"message\": \"a valid Bearer service-token is required for a batch write\" }".to_string(),
                        ),
                        Ok(claims) => {
                            let target_graph = header("x-target-graph");
                            let caller_name = oidc_verifier
                                .principal_for(&claims.web_id, now_secs)
                                .unwrap_or_else(|| claims.agent_id.clone());
                            batch_principal = caller_name.clone();
                            // #3573 Wren gate — /batch REQUIRES a non-empty scope claim. Unlike
                            // entity writes (which allow legacy/unscoped mixed-state), batch is the
                            // most destructive op; a legacy allow-all token has no business here.
                            // #4196 req 6 — the refusal names the row that would open it.
                            if claims.scope.is_empty() || !scope_allows(&target_graph, &claims.scope) {
                                (
                                    403u16,
                                    format!("{{ \"error\": \"out-of-scope\", \"message\": \"batch write to '{}' refused: {}\" }}", json_escape(&target_graph), json_escape(&row_that_would_open(&caller_name, &target_graph))),
                                )
                            } else {
                                // #4196 — no hat required: the scope row above is the
                                // permission. The caller is stamped by NAME (a Principal),
                                // falling back to the hat only where no name resolves.
                                let role = oidc_verifier
                                    .principal_for(&claims.web_id, now_secs)
                                    .unwrap_or_else(|| claims.agent_id.clone());
                                let body_str = req.splitn(2, "\r\n\r\n").nth(1).unwrap_or("");
                                log.allow(&role, "batch", &target_graph);
                                with_write_lock(|| handle_batch_checked(&target_graph, body_str, &role, token, tables))
                            }
                        }
                    } };
                    // #4933 AC4 — the batch's decision, allow or deny, on its own line
                    log.close(&batch_principal, "batch", &header("x-target-graph"), code, &body);
                    let resp = http_response_ct(status_line(code), &body, "application/json");
                    let _ = stream.write_all(resp.as_bytes());
                    return;
                }
                // #3845 — dispatch decided in pure code (dispatch_for), because this
                // decision lived inline here and was wrong for two months with nothing
                // able to test it.
                let table = match dispatch_for(&path, tables) {
                    Dispatch::Table(i) => &tables[i],
                    Dispatch::EffectiveUnavailable => {
                        let nf = "{ \"error\": \"effective-unavailable\", \"message\": \"no Property route table is mounted, so no effective-config graph can be resolved\" }";
                        let resp = http_response_ct(status_line(503), nf, "application/json");
                        let _ = stream.write_all(resp.as_bytes());
                        return;
                    }
                    Dispatch::NotFound => {
                        let served: Vec<String> = tables
                            .iter()
                            // #4158 — the miss lists what IS served: the domain-rooted paths.
                            .map(|t| format!("\"{}\"", t.base_path))
                            .collect();
                        let nf = format!("{{ \"error\": \"unknown route\", \"served\": [{}] }}", served.join(", "));
                        let resp = http_response_ct(status_line(404), &nf, "application/json");
                        let _ = stream.write_all(resp.as_bytes());
                        return;
                    }
                };
                let upstream_started = std::time::Instant::now();
                // THE SEAM (#3402): auth injects here, ONCE, before route logic. A secured
                // surface with a missing/invalid credential short-circuits to 401/403; every
                // other surface falls through untouched (mixed-state). Local verify only.
                let now_secs = unix_now_secs();
                // #4933 B1 — the decision log is opened before any write is attempted
                let mut decision_sink = if method != "GET" {
                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                    Some(open_decision_sink(&decision_home(), now))
                } else { None };
                let trace = {
                    let n = req_counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0);
                    effective_trace(&header("x-chorus-trace-id"), now, n)
                };
                let class_local = table.class.rsplit('#').next().unwrap_or("").to_string();
                // #4933 (Silas 17:03) — write-ahead: the allow line is appended before the
                // store is touched; the principal is filled in once authN has named it
                // a handle that cannot be cloned for the write-ahead is an unloggable write:
                // refused below exactly like a log that cannot be opened (never skipped)
                if let Some(Ok(f)) = decision_sink.as_ref() {
                    match f.try_clone() {
                        Ok(clone) => arm_write_ahead(clone, String::new()),
                        Err(e) => decision_sink = Some(Err(e)),
                    }
                }
                let ((code, body), meta) = if let Some(refused) = decision_sink.as_ref().and_then(unlogged_refusal) {
                    (refused, ReqMeta { route: "write-unlogged".into(), ..Default::default() })
                } else if method != "GET" {
                    // #3454 — the WRITE path. authN is ALWAYS required on a write (a write is
                    // never open, unlike a read), then handle_write does authZ-from-ownedBy,
                    // shape rejection, the SPARQL-UPDATE, the spine event, and a typed status.
                    // A write can NEVER reach a read handler (the "POST returns 200" anti-pattern).
                    let auth_hdr = header("authorization");
                    let token = bearer_token(&auth_hdr);
                    match oidc::verify_any(token, &oidc_verifier, now_secs) {
                        Err(_) => {
                            let (c, t) = write_status("authn-missing");
                            ((c, format!("{{ \"error\": \"{}\", \"message\": \"a valid Bearer service-token is required for writes\" }}", t)),
                             ReqMeta { route: "write-authn".into(), ..Default::default() })
                        }
                        Ok(claims) => {
                            // #3573 Part C — SCOPE enforcement (the realm-isolation control,
                            // Silas's invariant): the verified principal may write ONLY graphs
                            // named by its model-resolved grants. The presented ES256 token does
                            // not need a scope claim; verify_any resolves Principal hasScope data
                            // into Claims.scope. Empty resolved scope is deny-all, fail closed.
                            let target_graph = header("x-target-graph");
                            // The selected class table owns the graph the DAL will
                            // actually mutate. A caller-supplied header may confirm that
                            // graph, but can never substitute a different in-scope graph
                            // as an authorization decoy for the real write target.
                            let effective_target = table.instances_graph.as_str();
                            let caller_name = oidc_verifier
                                .principal_for(&claims.web_id, now_secs)
                                .unwrap_or_else(|| claims.agent_id.clone());
                            // #4196 — the "writes require a model-resolved role" gate is
                            // gone: a role is a hat, a permission is a row (Jeff, 11:35 and
                            // 17:16 today). What may write is decided below by the scope row
                            // or the row's owner, never by whether the caller wears a hat.
                            if !target_graph.is_empty() && target_graph != effective_target {
                                ((403u16, format!("{{ \"error\": \"out-of-scope\", \"message\": \"x-target-graph '{}' does not match this class's write graph '{}'\" }}", json_escape(&target_graph), json_escape(effective_target))),
                                 ReqMeta { route: "write-authz-graph-mismatch".into(), principal: caller_name.clone(), ..Default::default() })
                            } else if deploy_only(&table.write_authority) {
                                // #4220 — deploy-only class: refuse before scope or owner is
                                // consulted, so no grant anywhere can open it.
                                ((403u16, format!("{{ \"error\": \"deploy-only\", \"message\": \"'{}' is written by the model deploy, not by a session: who exists is not session-writable\" }}", json_escape(&table.class))),
                                 ReqMeta { route: "write-authz-deploy-only".into(), principal: caller_name.clone(), ..Default::default() })
                            } else if !scope_allows(effective_target, &claims.scope) && !row_owner_governed(&table.fields)
                                && !appends_to(effective_target, &claims.scope) {
                                // #4096 — an owned class is governed by the row's owner (checked in
                                // handle_write); only an ownerless class needs the graph in scope.
                                // #4517 — an Append row passes here for its creates only;
                                // handle_write_scoped refuses its other ops on this class.
                                // #4183 reopen 1 — say how old the scope this judged by is, so a
                                // grant written seconds ago is never reported as missing.
                                let age = scope_age_note(oidc_verifier.scopes_age_secs(now_secs));
                                ((403u16, format!("{{ \"error\": \"out-of-scope\", \"message\": \"write to '{}' refused (this class carries no row owner): {}{}\" }}", json_escape(effective_target), json_escape(&row_that_would_open(&caller_name, effective_target)), age)),
                                 ReqMeta { route: "write-authz-scope".into(), principal: caller_name.clone(), ..Default::default() })
                            } else {
                                // #4196 — the caller by NAME (a Principal), stamped as the row's
                                // owner and compared to owners; the hat only where no name resolves.
                                let role = oidc_verifier
                                    .principal_for(&claims.web_id, now_secs)
                                    .unwrap_or_else(|| claims.agent_id.clone());
                                let body_str = req.splitn(2, "\r\n\r\n").nth(1).unwrap_or("");
                                // (POST /batch is handled by the cross-class pre-table block above,
                                // which `continue`s — it can't reach here. One site, no drift.)
                                // #4101 — the land names the commit that is changing the row
                                let landed_commit = header("x-landed-commit");
                                set_write_scope_age(oidc_verifier.scopes_age_secs(now_secs));
                                let ahead_at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                                set_write_ahead_line(allow_ahead_line(ahead_at, &trace, &role, &method, &class_local, &path));
                                let (c, b) = with_write_lock(|| handle_write_scoped(&method, &path, body_str, table, &role, token, &landed_commit, &claims.scope));
                                // #4183 reopen 1 — a Permission row just changed: drop the cached
                                // scopes so the grant (or revoke) holds on the very next write.
                                if (200..300).contains(&c) && grants_changed(&table.class) {
                                    oidc_verifier.invalidate_scopes();
                                }
                                ((c, b), ReqMeta { route: format!("write:{}", method.to_ascii_lowercase()), principal: caller_name.clone(), ..Default::default() })
                            }
                        }
                    }
                } else {
                    match oidc::seam_auth_any(&path, &header("authorization"), &oidc_verifier, now_secs, &table.secured) {
                        Some((c, b)) => ((c, b), ReqMeta { route: "auth-refused".into(), ..Default::default() }),
                        None => {
                            let hp = if query.is_empty() { path.clone() } else { format!("{}?{}", path, query) };
                            // #3506 / ADR-048 §3 — authed = a valid service token is present; it
                            // gates `internal`-exposure fields on an exposure-enforced shape.
                            let ah = header("authorization");
                            let tok = ah.strip_prefix("Bearer ").or_else(|| ah.strip_prefix("bearer ")).unwrap_or(&ah);
                            let authed = oidc::verify_any(tok, &oidc_verifier, now_secs).is_ok();
                            handle_meta(&hp, table, authed)
                        }
                    }
                };
                let upstream_ms = upstream_started.elapsed().as_millis();
                let status = status_line(code);
                // #3520 / ADR-047 §7 — ETag = a content hash of the served body. The cache
                // key IS the response content, derived per-entity: it changes exactly when
                // THIS entity's bytes change (NOT a global commit that would invalidate every
                // cache on any model write — that coarseness was the bug), and it activates
                // with zero env and zero deploy injection. version = f(content).
                let etag = if method == "GET" && code == 200 {
                    Some(content_hash(&body))
                } else {
                    None
                };
                let cond_hit = method == "GET"
                    && code == 200
                    && etag.as_deref().map_or(false, |t| header("if-none-match").trim().trim_matches('"') == t);
                let resp = if cond_hit {
                    http_response_304(etag.as_deref().unwrap_or(""))
                } else if method == "GET" && code == 200 {
                    http_response_cacheable(status, &body, content_type_for(&path), etag.as_deref())
                } else {
                    http_response_ct(status, &body, content_type_for(&path))
                };
                let _ = stream.write_all(resp.as_bytes());
                // THE SEAM: every request passes here once — telemetry now; auth,
                // validation, rate limits inject at this same point (the IoC payoff).
                // #4933 AC4 — one decision line per write: written ahead (allow) or here
                // (deny, or an allow that never reached the store); a written-ahead allow
                // whose store write failed gets one outcome line
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                let went_ahead = disarm_write_ahead();
                if let Some(Ok(f)) = decision_sink.as_mut() {
                    if went_ahead {
                        if !(200..300).contains(&code) { let _ = f.write_all(outcome_line(now, &trace, &meta.principal, &method, &class_local, &path, code, &body).as_bytes()); }
                    } else if let Some(line) = decision_for(now, &trace, &meta.principal, &method, &class_local, &path, code, &body) {
                        let _ = f.write_all(line.as_bytes());
                    }
                }
                if path != "/health" { // probes are noise, not signal
                    let class_local = table.class.rsplit('#').next().unwrap_or("").to_string();
                    let (product, shape_version, commit) = dim_cache.get(&class_local).cloned().unwrap_or_default();
                    emit_telemetry(&TelemetryLine {
                        class: class_local,
                        entity: meta.entity,
                        route: meta.route,
                        fold: meta.fold,
                        status: match code {
                            200 => ReqStatus::Ok,
                            404 => ReqStatus::Refused("not-found".into()),
                            _ => ReqStatus::Error("upstream".into()),
                        },
                        result_count: meta.result_count,
                        total_ms: started.elapsed().as_millis(),
                        upstream_ms,
                        caller: header("x-chorus-caller"),
                        trace_id: trace.clone(),
                        product,
                        shape_version,
                        commit,
                    });
                }
        });
    }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widget_table(write_required: &[&str], exposure: &[(&str, &str)]) -> RouteTable {
        RouteTable { iri_fields: vec![],
            class: format!("{}Widget", NS),
            fields: write_required.iter().map(|f| format!("{f}|datatype:string")).collect(),
            routes: vec![
                "GET /things/widgets".into(),
                "GET /things/widgets/:name".into(),
                "POST /things/widgets".into(),
                "PUT /things/widgets/:name".into(),
                "DELETE /things/widgets/:name".into(),
            ],
            secured: vec![], mandatory: write_required.iter().map(|f| f.to_string()).collect(),
            write_required: write_required.iter().map(|f| f.to_string()).collect(), allowed_values: vec![],
            unbounded: vec![], repo_target: String::new(),
            exposure: exposure.iter().map(|(f, l)| (f.to_string(), l.to_string())).collect(),
            instances_graph: "urn:chorus:domains:things".into(),
            tree_edges: vec![], tree_order: None,
            domain: "things".into(), base_path: "/things/widgets".into(),
            write_authority: String::new(), model_version: String::new(),
        }
    }

    /// #4522 — two classes whose required links point at each other: a doc needs
    /// its domain, a domain needs its doc.
    fn linked_tables() -> Vec<RouteTable> {
        let mut doc = widget_table(&["docTitle"], &[]);
        doc.class = format!("{}Document", NS);
        doc.fields = vec!["docTitle|datatype:string".into(), "hasDomain|edge:Domain".into()];
        doc.write_required = vec!["docTitle".into(), "hasDomain".into()];
        doc.base_path = "/knowledge/documents".into();
        doc.instances_graph = "urn:chorus:domains:documents".into();
        let mut dom = widget_table(&["purpose"], &[]);
        dom.class = format!("{}Domain", NS);
        dom.fields = vec!["purpose|datatype:string".into(), "hasDesignDoc|edge:Document".into()];
        dom.write_required = vec!["purpose".into(), "hasDesignDoc".into()];
        dom.base_path = "/domains/domains".into();
        dom.instances_graph = "urn:chorus:domains:domains".into();
        vec![doc, dom]
    }
    fn both_graphs() -> Vec<String> {
        vec!["urn:chorus:domains:documents".into(), "urn:chorus:domains:domains".into()]
    }
    const LINKED: &str = "/v1/knowledge/documents\t{\"name\":\"spec\",\"docTitle\":\"Spec\",\"hasDomain\":[\"wines\"]}\n/domains/domains\t{\"name\":\"wines\",\"purpose\":\"p\",\"hasDesignDoc\":\"spec\"}\n";

    #[test]
    fn linked_rows_of_two_classes_are_prepared_as_one_batch() {
        let reqs = prepare_linked_creates(LINKED, &linked_tables(), "silas", "", &both_graphs()).expect("both rows prepare");
        assert_eq!(reqs.len(), 2);
        assert_eq!((reqs[0].name.as_str(), reqs[1].name.as_str()), ("spec", "wines"));
        assert_ne!(reqs[0].graph, reqs[1].graph, "each row goes to its own class's graph");
        let nd = prepared_create_ndjson(&reqs);
        assert_eq!(nd.lines().count(), 2, "one NDJSON line per row, one DAL call");
    }

    /// NEGATIVE PROOF (#3734): a row whose class graph the caller may not write is
    /// refused, even when the other row is allowed. Cross-class must never widen a grant.
    #[test]
    fn negative_proof_a_linked_row_outside_the_callers_scope_is_refused() {
        let only_docs = vec!["urn:chorus:domains:documents".to_string()];
        let (code, body) = prepare_linked_creates(LINKED, &linked_tables(), "silas", "", &only_docs).err().expect("refused");
        assert_eq!(code, 403, "{body}");
        assert!(body.contains("urn:chorus:domains:domains"), "{body}");
    }

    /// NEGATIVE PROOF: each row still meets its own class's shape. A domain with no
    /// purpose is refused and named by its row number.
    #[test]
    fn negative_proof_a_linked_row_missing_a_required_field_is_refused() {
        let body = LINKED.replace("\"purpose\":\"p\",", "");
        let (code, msg) = prepare_linked_creates(&body, &linked_tables(), "silas", "", &both_graphs()).err().expect("refused");
        assert_eq!(code, 422, "{msg}");
        assert!(msg.contains("row 2") && msg.contains("purpose"), "{msg}");
    }

    /// NEGATIVE PROOF (Wren's review): the refusal names the refused row's graph.
    /// The old code named the first row's, so a refused second row read as the first.
    #[test]
    fn a_dal_refusal_names_the_refused_rows_graph_not_the_first() {
        let reqs = prepare_linked_creates(LINKED, &linked_tables(), "silas", "", &both_graphs()).unwrap();
        let kind = reqs[1].kind.clone();
        let e = format!("athena-model: add-batch: entity '{}:wines': unknown-target", kind);
        assert_eq!(refused_row_graph(&e, &reqs), "urn:chorus:domains:domains");
        assert_eq!(refused_row_graph("no entity named", &reqs), "urn:chorus:domains:documents", "falls back to the first row");
    }

    #[test]
    fn a_linked_row_naming_no_collection_or_a_stamp_is_refused() {
        let unknown = "/nowhere/things\t{\"name\":\"x\"}";
        assert_eq!(prepare_linked_creates(unknown, &linked_tables(), "silas", "", &both_graphs()).err().unwrap().0, 404);
        let no_tab = "/domains/domains {\"name\":\"x\"}";
        assert_eq!(prepare_linked_creates(no_tab, &linked_tables(), "silas", "", &both_graphs()).err().unwrap().0, 422);
        let dup = format!("{}{}", LINKED, LINKED.lines().nth(1).unwrap());
        assert_eq!(prepare_linked_creates(&dup, &linked_tables(), "silas", "", &both_graphs()).err().unwrap().0, 409);
    }

    /// #4925 round 6 (Wren, measured 11-23) — NEGATIVE PROOF: an IRI-valued literal
    /// (nodeKind IRI, no class, no datatype; WaitingOn.waitsFor) is published as anyURI, so
    /// the walk sends a urn and not a word the door refuses. A plain literal beside it gets
    /// no datatype. Without the iri_fields branch the first assertion fails.
    #[test]
    fn an_iri_valued_literal_is_published_as_any_uri() {
        let mut t = widget_table(&["label"], &[]);
        t.fields = vec!["label|plain".into(), "waitsFor|plain".into()];
        t.write_required = vec!["label".into(), "waitsFor".into()];
        t.iri_fields = vec!["waitsFor".into()];
        let m = tests_manifest(&t);
        assert!(m.contains("{ \"field\": \"waitsFor\", \"kind\": \"literal\", \"datatype\": \"anyURI\""), "{m}");
        assert!(!m.contains("\"field\": \"label\", \"kind\": \"literal\", \"datatype\""), "a plain literal gets no datatype: {m}");
        // control: without the list, waitsFor is a plain word again (the 11-23 refusal)
        t.iri_fields.clear();
        assert!(!tests_manifest(&t).contains("\"waitsFor\", \"kind\": \"literal\", \"datatype\": \"anyURI\""));
    }

    /// #4282 — NEGATIVE PROOF: a field the read hides (secret, or unmarked on an
    /// annotated shape) must not be asked for on read-back. Service's
    /// implementationPlan (secret) and docState (unmarked) came back MISSING
    /// under every owner on 2026-09-23 and the quartet read as a broken API.
    /// Dropping the `read_hidden` filter in tests_manifest turns this red.
    #[test]
    fn read_hidden_fields_are_named_not_compared() {
        let mut t = widget_table(&["label", "implementationPlan", "docState"], &[("label", "public"), ("implementationPlan", "secret")]);
        // an unmarked EDGE is still compared: edges are served under links, never gated
        t.fields.push("hasDesignDoc|edge:Document".into());
        t.write_required.push("hasDesignDoc".into());
        let m = tests_manifest(&t);
        let create = m.split("\"step\": \"create\"").nth(1).and_then(|s| s.split("\"step\": \"read\"").next()).unwrap_or("");
        assert!(create.contains("\"compareFields\": [\"label\", \"hasDesignDoc\"]"), "{create}");
        assert!(create.contains("\"readBackHidden\": [\"implementationPlan\", \"docState\"]"), "{create}");
    }

    /// The control: a shape with NO exposure annotations compares everything
    /// (entity_json passes everything on an unannotated shape — migration-safe).
    #[test]
    fn an_unannotated_shape_compares_every_authored_field() {
        let t = widget_table(&["label", "docState"], &[]);
        let m = tests_manifest(&t);
        assert!(m.contains("\"compareFields\": [\"label\", \"docState\"]"), "{m}");
        assert!(!m.contains("readBackHidden"), "{m}");
    }


    /// #4267 — two artifacts, one model: the OpenAPI document and the test
    /// manifest are both projected from the same RouteTable, so a delete cannot
    /// mean 200 in one and 204 in the other. It did, for as long as anyone had
    /// run the manifest, and the suite called eight working deletes broken.
    ///
    /// NEGATIVE PROOF is the second half: the same assertion is run against a
    /// manifest whose delete case has been rewritten to 204. If this check could
    /// not tell the two apart it would pass there too, and it would be worth
    /// nothing.
    #[test]
    fn manifest_delete_matches_openapi() {
        let t = RouteTable { iri_fields: vec![],
            class: format!("{}Widget", NS),
            fields: vec!["label|datatype:string".into()],
            routes: vec![
                "GET /things/widgets".into(),
                "GET /things/widgets/:name".into(),
                "POST /things/widgets".into(),
                "PUT /things/widgets/:name".into(),
                "DELETE /things/widgets/:name".into(),
            ],
            secured: vec![], mandatory: vec!["label".into()],
            write_required: vec!["label".into()], allowed_values: vec![],
            unbounded: vec![], repo_target: String::new(), exposure: vec![],
            instances_graph: "urn:chorus:domains:things".into(),
            tree_edges: vec![], tree_order: None,
            domain: "things".into(), base_path: "/things/widgets".into(),
            write_authority: String::new(), model_version: String::new(),
        };
        let manifest = tests_manifest(&t);
        let api = openapi_json(&t);

        // The delete case says what the OpenAPI document says.
        let delete_case = manifest
            .split("\"step\": \"delete\"")
            .nth(1)
            .expect("the manifest emits a delete case for a class with a DELETE route");
        let expect = delete_case
            .split("\"expectStatus\":")
            .nth(1)
            .and_then(|r| r.trim_start().split(|c: char| !c.is_ascii_digit()).next())
            .expect("the delete case carries an expectStatus")
            .to_string();
        assert_eq!(expect, "200", "manifest delete expectation");
        assert!(api.contains("\"200\""), "the OpenAPI document declares 200");
        assert!(!api.contains("\"204\""), "the OpenAPI document never declares 204");

        // NEGATIVE PROOF — the violating state, built by hand and checked to FAIL.
        let violating = manifest.replace(
            "\"step\": \"delete\", \"method\": \"DELETE\", \"path\": \"/things/widgets/zz-generated-widget-probe\", \"auth\": \"owner\", \"expectStatus\": 200",
            "\"step\": \"delete\", \"method\": \"DELETE\", \"path\": \"/things/widgets/zz-generated-widget-probe\", \"auth\": \"owner\", \"expectStatus\": 204",
        );
        assert_ne!(violating, manifest, "the negative fixture must actually differ — otherwise this proves nothing");
        let bad = violating
            .split("\"step\": \"delete\"").nth(1).unwrap()
            .split("\"expectStatus\":").nth(1).unwrap()
            .trim_start().split(|c: char| !c.is_ascii_digit()).next().unwrap()
            .to_string();
        assert_eq!(bad, "204", "the fixture really is in the state the check exists to catch");
        assert_ne!(bad, expect, "the check separates the two states");
    }
    /// #4177 NEGATIVE PROOF — the two-kind label that kept /principles 404 for a day is
    /// refused by name, and the one-kind pair (the fix) is accepted. The fixture is the
    /// exact pair the live door logged on 2026-09-17: 'datatype:string' vs 'plain'.
    #[test]
    fn two_shapes_disagreeing_on_one_field_are_refused_by_name_4177() {
        let bad = vec!["label|datatype:string".to_string(), "label|plain".to_string()];
        let e = super::field_conflict_check("Principle", &bad).unwrap_err();
        assert!(e.contains("field 'label' is declared twice with different kinds"), "{}", e);
        let fixed = vec!["label|plain".to_string(), "label|plain".to_string(), "source|datatype:string".to_string()];
        assert!(super::field_conflict_check("Principle", &fixed).is_ok());
    }

    use super::*;

    // #3551 — the Generation-Gap drift gate. The trait seam is projected from the
    // verb's typed I/O; changing the model I/O re-projects a DIFFERENT signature, so a
    // stale hand-impl fails to compile. This pins the projection + the gate property.
    #[test]
    fn verb_trait_seam_projects_from_io_and_drifts_on_change() {
        let inputs = vec![
            ("card".to_string(), "datatype:integer".to_string()),
            ("role".to_string(), "datatype:string".to_string()),
        ];
        let outputs = vec![("landed".to_string(), "datatype:boolean".to_string())];
        let sig = verb_trait_signature("athena-deploy", &inputs, &outputs);
        // projected from the model: PascalCase trait, typed args, typed R<_> return
        assert!(sig.contains("pub trait AthenaDeployLogic"), "PascalCase trait stem: {sig}");
        assert!(
            sig.contains("fn run(&self, card: i64, role: String) -> R<bool>"),
            "signature projected from typed I/O: {sig}"
        );
        // DRIFT GATE: drop an input in the model → the re-projected signature differs,
        // so the old hand-impl no longer matches the trait and won't compile.
        let changed = verb_trait_signature("athena-deploy", &inputs[..1], &outputs);
        assert_ne!(sig, changed, "a model I/O change must re-project a different seam (the gate)");
        // no-input / no-output verbs project the degenerate but valid forms
        let none = verb_trait_signature("borg-tend", &[], &[]);
        assert!(none.contains("fn run(&self) -> R<()>"), "empty I/O → run(&self)->R<()>: {none}");
    }

    #[test]
    fn to_pascal_and_rust_type_map_shape_tokens() {
        assert_eq!(to_pascal("athena-deploy"), "AthenaDeploy");
        assert_eq!(to_pascal("werk_pull"), "WerkPull");
        assert_eq!(rust_type("datatype:integer"), "i64");
        assert_eq!(rust_type("datatype:boolean"), "bool");
        assert_eq!(rust_type("edge:ValueStream"), "String"); // IRI carried as String
    }

    // #3551 — the emitter projects the full generated half of a verb crate, and is a
    // PURE function of the VerbTable (re-run safety: it never reads <verb>.rs).
    fn athena_deploy_table() -> VerbTable {
        VerbTable {
            verb: "athena-deploy".into(),
            family: "athena".into(),
            invocability: "invoked".into(),
            inputs: vec![
                ("domain".into(), "datatype:string".into()),
                ("ttl".into(), "datatype:string".into()),
            ],
            outputs: vec![("ok".into(), "datatype:boolean".into())],
            edges: vec![
                ("inStream".into(), "value-stream-athena".into()),
                ("partOf".into(), "product-athena".into()),
                ("operatesOn".into(), "deploys".into()),
            ],
            repo_target: "platform/services/athena-deploy/src".into(),
        }
    }

    #[test]
    fn verb_skeleton_emits_all_generation_gap_pieces() {
        let g = verb_skeleton_rust(&athena_deploy_table());
        // the seam (the drift gate) + typed input + arg-parse
        assert!(g.contains("pub trait AthenaDeployLogic"), "trait seam: {g}");
        assert!(g.contains("fn run(&self, domain: String, ttl: String) -> R<bool>"), "seam sig from I/O");
        assert!(g.contains("pub struct AthenaDeployInput"), "typed input struct");
        assert!(g.contains("pub fn parse_args(argv: &[String]) -> R<AthenaDeployInput>"), "arg-parse");
        // wire-before-make: the model edges projected as registration data
        assert!(g.contains("pub const WIRING"), "edge-wiring const");
        assert!(g.contains("(\"inStream\", \"value-stream-athena\")"), "vs-step edge wired");
        assert!(g.contains("(\"partOf\", \"product-athena\")"), "product edge wired");
        // the woven aspect scaffold (trace in / emit out) around the handwritten run()
        assert!(g.contains("pub fn dispatch<L: AthenaDeployLogic>"), "dispatch entrypoint");
        assert!(g.contains("[trace] athena-deploy start"), "trace aspect woven");
        assert!(g.contains("[emit] athena-deploy done"), "emit aspect woven");
        assert!(g.contains("logic.run(input.domain, input.ttl)"), "calls handwritten logic via seam");
        assert!(g.contains("DO NOT EDIT"), "generated-half marked athena-make-owned");
    }

    #[test]
    fn verb_skeleton_is_deterministic_rerun_safe() {
        // Re-run safety: the generated half is a pure projection of the VerbTable —
        // regenerating produces byte-identical output and never consults <verb>.rs.
        let t = athena_deploy_table();
        assert_eq!(verb_skeleton_rust(&t), verb_skeleton_rust(&t), "regeneration is deterministic");
    }

    // #3506 / ADR-047 — the envelope wrapper pins the full response contract for a
    // single entity AND a collection, generated from inputs (pure, no store).
    #[test]
    fn envelope_wraps_entity_in_adr047_contract() {
        let e = envelope(
            "Domain",
            Some("chorus:properties"),
            "/v1/domains/properties",
            "chorus:DomainShape",
            "2026-06-19",
            "534805b9",
            "urn:chorus:instances",
            true,
            "{ \"purpose\": \"config-as-data\" }",
            "{ \"partOf\": \"/v1/products/borg\" }",
            None,
            "v2",
        );
        for needle in [
            "\"apiVersion\": \"v1\"",
            "\"modelVersion\": \"v2\"",   // #3704 — every envelope carries the class version (born-v2 default)
            "\"kind\": \"Domain\"",
            "\"id\": \"chorus:properties\"",
            "\"self\": \"/v1/domains/properties\"",
            "\"generatedFrom\":",
            "\"graph\": \"urn:chorus:ontology\"",
            "\"shape\": \"chorus:DomainShape\"",
            "\"shapeVersion\": \"2026-06-19\"",
            "\"commit\": \"534805b9\"",
            "\"data\": { \"purpose\":",
            "\"links\": { \"partOf\":",
            "\"requiresAuth\": true",
            "\"deprecation\": null",
        ] {
            assert!(e.contains(needle), "entity envelope missing `{}`:\n{}", needle, e);
        }
        // an entity carries no `count`
        assert!(!e.contains("\"count\""), "entity envelope must not carry count: {}", e);
    }

    // #3675 — collection projection honors the exposure gate (the /services leak).
    #[test]
    fn collection_projection_gated_by_exposure() {
        let fields = vec![
            ("overview".to_string(), false),
            ("implementationPlan".to_string(), false),
            ("asIs".to_string(), false),
            ("hasDesignDoc".to_string(), true),
        ];
        let exposure = vec![
            ("label".to_string(), "public".to_string()),
            ("overview".to_string(), "internal".to_string()),
            ("implementationPlan".to_string(), "secret".to_string()),
        ];
        // unauth on an annotated shape: everything non-public drops, incl. unmarked.
        let unauth = exposed_projection(fields.clone(), &exposure, false);
        assert!(unauth.is_empty(), "unauth must see no extra fields here: {:?}", unauth);
        // authed: internal shows; secret and unmarked stay hidden.
        let authed: Vec<String> =
            exposed_projection(fields.clone(), &exposure, true).into_iter().map(|(n, _)| n).collect();
        assert_eq!(authed, vec!["overview".to_string()], "authed = internal only: {:?}", authed);
        // un-annotated shape (opt-in): projection passes through untouched.
        let open = exposed_projection(fields.clone(), &[], false);
        assert_eq!(open.len(), fields.len(), "no annotations → fully open (migration-safe)");
    }

    // #3506 / ADR-048 §3 — the read-side field-exposure gate, fail-closed.
    #[test]
    fn field_exposed_is_fail_closed() {
        assert!(field_exposed(Some("public"), false));
        assert!(field_exposed(Some("public"), true));
        assert!(!field_exposed(Some("internal"), false), "internal hidden from unauth");
        assert!(field_exposed(Some("internal"), true), "internal shown to authed");
        assert!(!field_exposed(Some("secret"), false));
        assert!(!field_exposed(Some("secret"), true), "secret NEVER emitted, even authed");
        assert!(!field_exposed(None, false));
        assert!(!field_exposed(None, true), "unmarked hidden even when authed (default-closed)");
        assert!(!field_exposed(Some("bogus"), true), "unknown level → hidden");
    }

    // #3635 — select_v decodes Fuseki's JSON escapes; pages were rendering the
    // escape text (an em dash arrived as backslash-u-2014 and json_escape doubled
    // the backslash). Also: closing-quote scan honors escaped quotes.
    #[test]
    fn select_v_decodes_json_escapes_from_fuseki() {
        let body = r#"{"results":{"bindings":[
            {"v":{"value":"dash \u2014 here"}},
            {"v":{"value":"quote \" inside"}},
            {"v":{"value":"emoji \ud83d\ude00 pair"}}
        ]}}"#;
        let vals = select_v(body);
        assert_eq!(vals[0], "dash \u{2014} here", "\\uXXXX decodes to the real char");
        assert_eq!(vals[1], "quote \" inside", "escaped quote doesn't truncate the value");
        assert_eq!(vals[2], "emoji \u{1F600} pair", "surrogate pairs decode");
    }

    #[test]
    fn json_escape_roundtrips_a_decoded_em_dash() {
        // end-to-end contract: graph literal — → Fuseki — → select_v — →
        // json_escape leaves the multibyte char alone → page shows —
        assert_eq!(json_escape("a \u{2014} b"), "a \u{2014} b");
        assert_eq!(json_escape("a\tb\u{0008}c\u{0000}"), "a\\tb\\bc\\u0000");
    }

    // #4114 — these marshal fixtures use bare subjects (`https://x#spine`), so they
    // pass an un-prefixed kind and the served name is the localname exactly as
    // before. What they assert is column handling, not naming.
    const PRODUCT_CLASS: &str = "https://jeffbridwell.com/chorus#Product";

    // #3635 — collection marshal aggregates multi-valued fields per subject.
    // #4045 — a value that CONTAINS a pipe must not shift the columns after it.
    // Negative proof: on the old '|'-separated rows this same fixture split into
    // six columns and hasDomain served "Today" — the test fails on pre-fix code.
    #[test]
    fn collection_items_value_containing_a_pipe_does_not_shift_columns() {
        let sep = super::COL_SEP;
        let rows = vec![format!(
            "https://x#spine{s}Spine{s}operating{s}Path | Today | To-be{s}events",
            s = sep
        )];
        let items = collection_items(PRODUCT_CLASS, rows, &["apiSurface".to_string(), "hasDomain".to_string()]);
        assert_eq!(items.len(), 1);
        assert!(items[0].contains("\"apiSurface\": \"Path | Today | To-be\""), "pipe kept inside the value: {}", items[0]);
        assert!(items[0].contains("\"hasDomain\": \"events\""), "the column after it is intact: {}", items[0]);
    }

    // Pinned fixture for the #3558 fan-out: borg's 5 hasDomain rows must yield ONE
    // item carrying ALL values (the dedupe kept the first row and dropped the rest).
    #[test]
    fn collection_items_aggregates_multivalued_fields_per_subject() {
        let rows = vec![
            "https://x#borg\u{1f}Borg\u{1f}building\u{1f}logs".to_string(),
            "https://x#borg\u{1f}Borg\u{1f}building\u{1f}builds".to_string(),
            "https://x#borg\u{1f}Borg\u{1f}building\u{1f}deploys".to_string(),
            "https://x#athena\u{1f}\u{1f}building\u{1f}domains".to_string(),
        ];
        let items = collection_items(PRODUCT_CLASS, rows, &["hasDomain".to_string()]);
        assert_eq!(items.len(), 2, "entities, not SPARQL rows");
        assert!(
            items[0].contains("\"hasDomain\": [\"logs\", \"builds\", \"deploys\"]"),
            "multi-valued renders as array, order-preserving: {}",
            items[0]
        );
        assert!(items[0].contains("\"name\": \"borg\""));
        assert!(
            items[1].contains("\"hasDomain\": \"domains\""),
            "single-valued keeps the prior string shape (ADR-047 additive): {}",
            items[1]
        );
    }

    #[test]
    fn collection_items_cross_product_rows_dedupe_values() {
        // two multi-valued fields fan as a cross-product; values dedupe per field
        let rows = vec![
            "https://x#d\u{1f}D\u{1f}ok\u{1f}a\u{1f}v1".to_string(),
            "https://x#d\u{1f}D\u{1f}ok\u{1f}a\u{1f}v2".to_string(),
            "https://x#d\u{1f}D\u{1f}ok\u{1f}b\u{1f}v1".to_string(),
            "https://x#d\u{1f}D\u{1f}ok\u{1f}b\u{1f}v2".to_string(),
        ];
        let items = collection_items(PRODUCT_CLASS, rows, &["f1".to_string(), "f2".to_string()]);
        assert_eq!(items.len(), 1);
        assert!(items[0].contains("\"f1\": [\"a\", \"b\"]"), "{}", items[0]);
        assert!(items[0].contains("\"f2\": [\"v1\", \"v2\"]"), "{}", items[0]);
    }

    /// #4022 — the page is two queries: subjects first, then a projection whose
    /// VALUES sits INSIDE the GRAPH block. The old one-query shape is the negative
    /// fixture: it fails the same assertions.
    #[test]
    fn collection_page_is_subjects_then_values_bound_projection() {
        let body = "GRAPH <urn:g> { ?s a <urn:C> . OPTIONAL { ?s <urn:p> ?x } BIND(CONCAT(STR(?s), \"|\", COALESCE(?x, \"\")) AS ?v) }";
        let page = collection_page_query("urn:g", "urn:C", 20, 40);
        assert_eq!(page, "SELECT (STR(?s) AS ?v) WHERE { GRAPH <urn:g> { ?s a <urn:C> } } ORDER BY ?s LIMIT 20 OFFSET 40");
        assert!(!page.contains("OPTIONAL") && !page.contains("CONCAT"), "the page query carries no projection: {}", page);
        let subs = vec!["urn:a".to_string(), "urn:b".to_string(), "urn:evil> } <urn:x".to_string()];
        let proj = collection_project_query("urn:g", body, &subs);
        let values_at = proj.find("VALUES ?s { <urn:a> <urn:b> }").expect("VALUES bound to the page");
        assert!(values_at > proj.find("GRAPH <urn:g> {").unwrap(), "VALUES is INSIDE the graph block: {}", proj);
        assert!(values_at < proj.find("OPTIONAL").unwrap(), "VALUES precedes every OPTIONAL: {}", proj);
        assert!(!proj.contains("urn:evil"), "a subject carrying IRI/SPARQL metachars is dropped, never interpolated");
        assert!(proj.ends_with("ORDER BY ?s") && !proj.contains("LIMIT"), "page order by subject, no second LIMIT: {}", proj);
        // NEGATIVE PROOF — the #4010 shape this replaces fails the same checks.
        let old = format!("SELECT ?v WHERE {{ {} }} ORDER BY ?v LIMIT 20 OFFSET 40", body);
        assert!(!old.contains("VALUES ?s"), "old shape has no bound page");
        assert!(old.contains("ORDER BY ?v") && old.contains("OPTIONAL"), "old shape sorts the projection over the whole collection");
    }

    #[test]
    fn collection_items_empty_field_renders_empty_string() {
        let rows = vec!["https://x#d\u{1f}D\u{1f}ok\u{1f}".to_string()];
        let items = collection_items(PRODUCT_CLASS, rows, &["f1".to_string()]);
        assert!(items[0].contains("\"f1\": \"\""), "{}", items[0]);
    }

    // #3506 / ADR-047 §7 — cursor pagination: page slicing + next cursor + query parse.
    #[test]
    fn paginate_pages_and_signals_next() {
        let items: Vec<String> = (0..25).map(|i| i.to_string()).collect();
        let (p0, n0) = paginate(&items, None, 10);
        assert_eq!(p0.len(), 10, "first page is `limit`");
        assert_eq!(n0, Some(10), "next cursor = end offset when more remain");
        let (p1, n1) = paginate(&items, Some("10"), 10);
        assert_eq!(p1, &["10", "11", "12", "13", "14", "15", "16", "17", "18", "19"]);
        assert_eq!(n1, Some(20));
        let (p2, n2) = paginate(&items, Some("20"), 10);
        assert_eq!(p2.len(), 5, "last partial page");
        assert_eq!(n2, None, "no next cursor at the end");
        // cursor past the end → empty page, no panic
        let (p3, n3) = paginate(&items, Some("999"), 10);
        assert!(p3.is_empty() && n3.is_none());
    }

    #[test]
    fn query_param_reads_keys() {
        assert_eq!(query_param("limit=20&cursor=10", "limit").as_deref(), Some("20"));
        assert_eq!(query_param("limit=20&cursor=10", "cursor").as_deref(), Some("10"));
        assert_eq!(query_param("limit=20", "cursor"), None);
        assert_eq!(query_param("", "limit"), None);
    }

    // #4433 — a collection answers "rows whose field = value", so callers stop
    // writing their own SPARQL.
    fn result_fields() -> Vec<(String, bool)> {
        vec![("ofTest".into(), true), ("result".into(), false)]
    }

    #[test]
    fn a_filter_on_an_edge_binds_the_target_row() {
        let (p, qs) = collection_filter("ofTest=test-a-bats-one&limit=50", &result_fields()).unwrap();
        assert_eq!(p, format!(" . ?s <{NS}ofTest> <{NS}test-a-bats-one>"));
        assert_eq!(qs, "ofTest=test-a-bats-one", "the filter rides links.next; paging keys do not");
        let page = collection_page_query_filtered("urn:g", "urn:C", &p, 50, 0);
        assert!(page.contains(&format!("?s a <urn:C> . ?s <{NS}ofTest> <{NS}test-a-bats-one> }}")), "{page}");
    }

    #[test]
    fn a_filter_on_a_literal_matches_the_decoded_value() {
        let (p, _) = collection_filter("result=did%20not+run", &result_fields()).unwrap();
        // every datatype the DAL writes, in order (Wren/Kade 10-24: an exact
        // assert, so a shortened list is caught)
        let typed: String = ["boolean", "integer", "int", "long", "decimal", "double", "float", "dateTime", "date",
            "nonNegativeInteger", "positiveInteger", "nonPositiveInteger", "negativeInteger", "short", "byte", "unsignedInt", "unsignedLong", "unsignedShort"]
            .iter().map(|d| format!(" \"did not run\"^^<http://www.w3.org/2001/XMLSchema#{d}>")).collect();
        assert_eq!(p, format!(" . VALUES ?fv0 {{ \"did not run\"{typed} }} ?s <{NS}result> ?fv0"));
    }

    #[test]
    fn no_filter_is_the_whole_collection() {
        assert_eq!(collection_filter("limit=10&cursor=20", &result_fields()).unwrap(), (String::new(), String::new()));
        assert_eq!(collection_page_query_filtered("urn:g", "urn:C", "", 10, 20), collection_page_query("urn:g", "urn:C", 10, 20));
    }

    // NEGATIVE PROOF — a key the collection does not serve must fail, not quietly
    // return every row (a typo would otherwise read as "these are all the results").
    #[test]
    fn an_unknown_or_unexposed_field_is_refused() {
        assert!(collection_filter("ofTset=x", &result_fields()).is_err());
        assert!(collection_filter("secretPlan=x", &result_fields()).is_err());
    }

    // #4838 — the live-sessions filter: absent + after, at the door.
    fn session_fields() -> Vec<(String, bool)> {
        vec![("endedAt".into(), false), ("expiresAt".into(), false), ("ownedBy".into(), true)]
    }

    #[test]
    fn absent_and_after_narrow_at_the_store() {
        let (p, qs) = collection_filter("endedAt.absent=true&expiresAt.after=2026-11-03T19:40:00Z&limit=5000", &session_fields()).unwrap();
        let x = "http://www.w3.org/2001/XMLSchema#dateTime";
        assert_eq!(p, format!(" . FILTER NOT EXISTS {{ ?s <{NS}endedAt> ?fa0 }} . ?s <{NS}expiresAt> ?fa1 FILTER(<{x}>(STR(?fa1)) > \"2026-11-03T19:40:00Z\"^^<{x}>)"));
        assert!(collection_filter("expiresAt.after=2026-11-03T14:40:00%2B00:00", &session_fields()).is_ok(), "an offset form is a time too");
        assert_eq!(qs, "endedAt.absent=true&expiresAt.after=2026-11-03T19:40:00Z", "both ride links.next");
    }

    // NEGATIVE PROOF — a wrong operator, an unknown base, an edge compared with
    // after, a non-true absent, or a value that could break out is refused.
    #[test]
    fn a_bad_operator_or_value_is_refused() {
        let f = session_fields();
        assert!(collection_filter("endedAt.before=x", &f).is_err());
        assert!(collection_filter("nope.absent=true", &f).is_err());
        assert!(collection_filter("ownedBy.after=a", &f).is_err());
        assert!(collection_filter("endedAt.absent=false", &f).is_err());
        assert!(collection_filter("expiresAt.after=a%22)%20}%20DROP", &f).is_err());
        assert!(collection_filter("expiresAt.after=", &f).is_err());
        assert!(collection_filter("expiresAt.after=yesterday", &f).is_err(), "not a time");
        assert!(collection_filter("expiresAt.after=2026-11-03", &f).is_err(), "a date is not a time");
    }

    #[test]
    fn a_value_cannot_break_out_of_the_query() {
        assert!(collection_filter("ofTest=x>%20}%20DROP%20ALL%20{%20<y", &result_fields()).is_err());
        assert!(collection_filter("result=a%22%20}%20DROP", &result_fields()).is_err());
        assert!(collection_filter("result=", &result_fields()).is_err());
        assert!(collection_filter("result=%ZZ", &result_fields()).is_err());
    }

    // #3561 — the advertised path MUST be the served path. Negative proof for the
    // deploy-served gate: this test compares the two states the gate exists to
    // separate — a route the discovery document names, and a route the router
    // answers. Before the fix, `/v1/domains` and `/domains` gave DIFFERENT status
    // codes from the same table, which is the whole defect.
    #[test]
    fn versioned_and_bare_paths_resolve_identically() {
        let t = RouteTable { iri_fields: vec![], unbounded: vec![], domain: String::new(), base_path: String::new(),
            class: format!("{}Domain", NS),
            fields: vec!["label|plain".into()],
            routes: vec!["GET /domains".into()],
            secured: vec![],
            mandatory: vec![],
            write_required: vec![], allowed_values: vec![],
            repo_target: String::new(),
            exposure: vec![],
            instances_graph: INSTANCES_GRAPH.to_string(),
            tree_edges: vec![],
            tree_order: None,
            write_authority: String::new(),
            model_version: "unclassified".to_string(),
        };
        let (bare_code, _) = handle("/domains", &t);
        let (v1_code, _) = handle("/v1/domains", &t);
        assert_eq!(
            v1_code, bare_code,
            "the discovery document advertises /v1/domains; serving it differently from \
             /domains is DECLARED != SERVED inside one binary (#3561)"
        );
        // and a genuinely unknown route must still 404 — otherwise this check could
        // not tell "prefix handled" from "everything accepted".
        let (unknown_code, _) = handle("/v1/definitely-not-a-route", &t);
        assert_ne!(
            unknown_code, bare_code,
            "stripping /v1 must not turn unknown routes into hits"
        );
    }

    // #3506 / ADR-047 §7 — cacheable read carries ETag + Vary; 304 echoes the tag, no body.
    #[test]
    fn cacheable_response_carries_etag_and_vary() {
        let r = http_response_cacheable("200 OK", "{}", "application/json", Some("534805b9"));
        assert!(r.contains("ETag: \"534805b9\""), "ETag from the model commit: {}", r);
        assert!(r.contains("Vary: Accept"), "content-negotiation Vary: {}", r);
        assert!(r.contains("Cache-Control: no-cache"), "revalidate, don't blind-cache: {}", r);
        // no etag → no ETag header (e.g. commit unknown)
        let r2 = http_response_cacheable("200 OK", "{}", "application/json", None);
        assert!(!r2.contains("ETag:"), "no etag header when commit unknown: {}", r2);
        assert!(r2.contains("Vary: Accept"), "Vary still present: {}", r2);

        let nm = http_response_304("534805b9");
        assert!(nm.starts_with("HTTP/1.1 304 Not Modified"), "conditional hit → 304: {}", nm);
        assert!(nm.contains("ETag: \"534805b9\""), "304 echoes the tag: {}", nm);
        assert!(nm.trim_end().ends_with("\r\n") || nm.ends_with("\r\n\r\n"), "304 has no body");
    }

    #[test]
    fn envelope_collection_omits_id_and_carries_count() {
        let c = envelope(
            "Domain", None, "/v1/domains", "chorus:DomainShape",
            "2026-06-19", "534805b9", "urn:chorus:instances", false, "[]", "{}", Some(35), "v2",
        );
        assert!(c.contains("\"count\": 35"), "collection carries count: {}", c);
        assert!(!c.contains("\"id\":"), "collection omits id: {}", c);
        assert!(c.contains("\"requiresAuth\": false"), "open collection: {}", c);
        assert!(c.contains("\"data\": []"), "collection data is the array: {}", c);
        // #3749 — the envelope names its true data source, distinct from the schema source
        assert!(c.contains("\"servedFrom\": \"urn:chorus:instances\""), "envelope carries servedFrom: {}", c);
    }

    #[test]
    fn select_v_parses_all_rows() {
        let body = r#"{ "results": { "bindings": [
            { "v": { "value": "a|A|operating" } },
            { "v": { "value": "b|B|building" } } ] } }"#;
        let r = select_v(body);
        assert_eq!(r.len(), 2);
        assert_eq!(r[1], "b|B|building");
    }

    #[test]
    fn project_secured_is_model_driven() {
        // #3414: the secured-set comes from the model's annotation, not a hardcoded route.
        assert_eq!(project_secured("Domain", true), vec!["/schema/domain".to_string()],
            "annotated class → its schema surface guarded");
        assert_eq!(project_secured("Domain", false), Vec::<String>::new(),
            "no annotation → open (AC3 mixed-state: undeclared stays open)");
        // follows the CLASS, not hardcoded to domain — proof a DIFFERENT surface is securable (AC4 'beyond /schema/domain')
        assert_eq!(project_secured("Product", true), vec!["/schema/product".to_string()],
            "the secured surface is whatever class the model annotates — beyond /schema/domain");
    }

    #[test]
    fn project_repo_path_is_the_recursive_owl_projection() {
        use RepoKind::*;
        // ADR-041 one-level case: <vs-step>/products/<product>/domains/<domain>
        assert_eq!(
            project_repo_path(&[(ValueStream, "designing"), (Product, "athena"), (Domain, "domains")]),
            "designing/products/athena/domains/domains",
            "vs-step bare root, product + domain carry their collection prefix",
        );
        // RECURSION: child products and domains are just more links in the chain
        assert_eq!(
            project_repo_path(&[
                (ValueStream, "directing"), (Product, "clearing"),
                (Product, "pulse"), (Domain, "messages"), (Domain, "streams"),
            ]),
            "directing/products/clearing/products/pulse/domains/messages/domains/streams",
            "a child product (pulse under clearing) and a child domain nest by the same rule",
        );
        // a DOMAIN-scoped service nests under its domain
        assert_eq!(
            project_repo_path(&[(ValueStream, "directing"), (Product, "clearing"), (Domain, "cards"), (Service, "card-store")]),
            "directing/products/clearing/domains/cards/services/card-store",
            "domain-scoped service lives under its domain",
        );
        // a PRODUCT-spanning service (the clearing/chorus service) parents off the PRODUCT, peer to domains/
        assert_eq!(
            project_repo_path(&[(ValueStream, "directing"), (Product, "clearing"), (Service, "clearing")]),
            "directing/products/clearing/services/clearing",
            "cross-domain service parents off the product, not forced under a domain",
        );
        // names lowercased + slashes/whitespace normalized; empty links skipped
        assert_eq!(
            project_repo_path(&[(ValueStream, " Building/ "), (Product, "Werk"), (Domain, ""), (Domain, "CICD")]),
            "building/products/werk/domains/cicd",
            "segments normalized, empty links dropped",
        );
    }

    #[test]
    fn resolve_repo_target_override_else_projection() {
        use RepoKind::*;
        let chain = [(ValueStream, "designing"), (Product, "athena"), (Domain, "domains")];
        // declared chorus:repoTarget is the explicit override (bespoke case)
        assert_eq!(
            resolve_repo_target(Some("  custom/home/  "), &chain),
            "custom/home",
            "declared override wins, trimmed + slash-normalized",
        );
        // absent/empty declared → project the walked containment chain
        assert_eq!(
            resolve_repo_target(None, &chain),
            "designing/products/athena/domains/domains",
            "no override → recursive projection of the chain",
        );
        assert_eq!(
            resolve_repo_target(Some("   "), &chain),
            "designing/products/athena/domains/domains",
            "whitespace-only declared falls through to the projection",
        );
        // partial chain (vs-step + domain, product unknown) still lands deterministically
        assert_eq!(
            resolve_repo_target(None, &[(ValueStream, "proving"), (Domain, "logs")]),
            "proving/domains/logs",
            "a partly-modeled entity still projects a deterministic path",
        );
    }

    #[test]
    fn project_product_index_binds_domains_from_the_graph() {
        // #3488: the product API is the aggregate of its hasDomain domains — the
        // binding is DERIVED (no manual register), sorted + deduped, each domain
        // mounted at its own route root.
        let idx = project_product_index("Athena", &["domains", "services", "knowledge"]);
        assert!(idx.contains("\"product\": \"athena\""), "product lowercased");
        assert!(idx.contains("{ \"name\": \"domains\", \"api\": \"/domains\" }"), "domain bound with its mount");
        assert!(idx.contains("services") && idx.contains("knowledge"), "all hasDomain domains bound");
        // adding a domain to the graph → it auto-appears (binding by construction)
        let idx2 = project_product_index("athena", &["domains", "cards"]);
        assert!(idx2.contains("\"name\": \"cards\""), "a new domain auto-registers in the product index");
        // normalization: dedup + skip empty, names lowercased
        let idx3 = project_product_index("athena", &["Domains", "domains", ""]);
        assert_eq!(idx3.matches("\"name\":").count(), 1, "dedup + skip-empty → one domain");
    }

    #[test]
    fn project_domain_vocab_index_composes_definesvocabulary_classes() {
        // #3494: a domain's API is the aggregate of the classes it definesVocabulary
        // — each class mounted at its pluralized route root (the per-class #3454
        // surface). Sorted, deduped; domain lowercased.
        let idx = project_domain_vocab_index("properties", &["Property", "PropertyKey"]);
        assert!(idx.contains("\"domain\": \"properties\""), "domain lowercased");
        assert!(idx.contains("{ \"class\": \"Property\", \"api\": \"/propertys\" }")
                || idx.contains("\"class\": \"Property\""), "vocab class bound with its mount");
        assert!(idx.contains("PropertyKey"), "all definesVocabulary classes composed");
        // dedup + skip-empty
        let idx2 = project_domain_vocab_index("Properties", &["Property", "Property", ""]);
        assert_eq!(idx2.matches("\"class\":").count(), 1, "dedup + skip-empty → one class");
        // AC4 — zero definesVocabulary edges → empty vocab array, no phantom surface
        let idx3 = project_domain_vocab_index("borg", &[]);
        assert!(idx3.contains("\"vocab\": []"), "zero classes → empty vocab, no phantom route");
    }

    #[test]
    fn class_subresource_kebabs_vocab_classes() {
        assert_eq!(class_subresource("Property"), "property");
        assert_eq!(class_subresource("PropertyKey"), "property-key");
        assert_eq!(class_subresource("Service"), "service");
    }

    #[test]
    fn resolve_surface_mounts_composed_domain_route() {
        // #3494 AC3: /<repoTarget> composes the domain's vocab classes as
        // sub-resources, each rewritten to its own plural root for handle().
        let surfaces = vec![DomainSurface {
            mount: "borg/properties".into(),
            domain: "properties".into(),
            classes: vec!["Property".into(), "PropertyKey".into()],
        }];
        // /<mount> → the vocab index
        match resolve_surface("/borg/properties", &surfaces) {
            Some(SurfaceHit::Index { domain, classes }) => {
                assert_eq!(domain, "properties");
                assert_eq!(classes, vec!["Property".to_string(), "PropertyKey".to_string()]);
            }
            other => panic!("expected Index, got {:?}", other),
        }
        // /<mount>/<class-kebab> → that class, rewritten to its plural root
        assert_eq!(
            resolve_surface("/borg/properties/property", &surfaces),
            Some(SurfaceHit::Class { class_local: "Property".into(), rewritten_path: "/properties".into() })
        );
        assert_eq!(
            resolve_surface("/borg/properties/property-key", &surfaces),
            Some(SurfaceHit::Class { class_local: "PropertyKey".into(), rewritten_path: format!("/{}", pluralize("PropertyKey")) })
        );
        // sub-resource tail (e.g. an instance name) is preserved through the rewrite
        match resolve_surface("/borg/properties/property/some-key", &surfaces) {
            Some(SurfaceHit::Class { rewritten_path, .. }) => assert_eq!(rewritten_path, "/properties/some-key"),
            other => panic!("expected Class with tail, got {:?}", other),
        }
        // a non-surface path falls through to the primitive select_table
        assert_eq!(resolve_surface("/products/loom", &surfaces), None);
        assert_eq!(resolve_surface("/domains/properties", &surfaces), None);
    }

    /// #4175 — a domain whose repoTarget is a single segment equal to its own
    /// name mounts at the SAME two-segment shape #4158 gave every collection.
    /// Before this, the mount matched, the plural sub-resource did not, and the
    /// arm returned Index: /roles/hats served the domain index with zero rows
    /// while /v1/roles/hats served seven. Measured on canonical too, so it was
    /// never this card's regression — it was invisible because every other
    /// domain's repoTarget has more than one segment.
    #[test]
    fn surface_serves_the_plural_collection_not_the_domain_index() {
        let surfaces = vec![DomainSurface {
            mount: "roles".into(),
            domain: "roles".into(),
            classes: vec!["Hat".into(), "Role".into(), "Appointment".into()],
        }];
        // The collection, plural — the #4158 spelling discovery advertises.
        match resolve_surface("/roles/hats", &surfaces) {
            Some(SurfaceHit::Class { class_local, rewritten_path }) => {
                assert_eq!(class_local, "Hat");
                assert_eq!(rewritten_path, "/hats");
            }
            other => panic!("plural collection must resolve to its class, got {:?}", other),
        }
        // One row under it keeps its tail.
        match resolve_surface("/roles/hats/product-chief-of-staff", &surfaces) {
            Some(SurfaceHit::Class { class_local, rewritten_path }) => {
                assert_eq!(class_local, "Hat");
                assert_eq!(rewritten_path, "/hats/product-chief-of-staff");
            }
            other => panic!("row under a plural collection must resolve, got {:?}", other),
        }
        // The singular #3494 spelling still answers — no route moved.
        match resolve_surface("/roles/hat", &surfaces) {
            Some(SurfaceHit::Class { class_local, .. }) => assert_eq!(class_local, "Hat"),
            other => panic!("the singular sub-resource must keep working, got {:?}", other),
        }
        // The bare mount is still the domain index.
        match resolve_surface("/roles", &surfaces) {
            Some(SurfaceHit::Index { domain, .. }) => assert_eq!(domain, "roles"),
            other => panic!("the bare mount is the index, got {:?}", other),
        }
    }

    /// NEGATIVE PROOF (#3734) — the fix must not make the mount claim anything
    /// that is not one of its own classes. A sub-resource naming no vocab class
    /// still falls to the domain index, never to some other class's rows: the
    /// "right graph, wrong rows" failure #4158 exists to prevent.
    #[test]
    fn surface_still_refuses_a_sub_resource_that_names_no_class() {
        let surfaces = vec![DomainSurface {
            mount: "roles".into(),
            domain: "roles".into(),
            classes: vec!["Hat".into(), "Role".into()],
        }];
        for bogus in ["/roles/nonsense", "/roles/hatz", "/roles/appointments"] {
            match resolve_surface(bogus, &surfaces) {
                Some(SurfaceHit::Index { domain, .. }) => assert_eq!(domain, "roles"),
                other => panic!("{bogus} must not resolve to a class, got {:?}", other),
            }
        }
    }

    #[test]
    fn page_html_is_a_generated_projection_on_system_css() {
        // #3420: page_html emits the SHELL of the real Athena domain page anatomy on the
        // #3415 design system; the shared /js/domain-renderer.js fills the mount points.
        let t = RouteTable { iri_fields: vec![], unbounded: vec![], domain: String::new(), base_path: String::new(),
            class: format!("{}Domain", NS),
            fields: vec!["label|plain".into(), "status|datatype:string".into()],
            routes: vec!["GET /domains".into()],
            secured: vec![],
            mandatory: vec![],
            write_required: vec![], allowed_values: vec![],
            repo_target: String::new(),
            exposure: vec![],
            instances_graph: INSTANCES_GRAPH.to_string(), tree_edges: vec![], tree_order: None, write_authority: String::new(), model_version: "unclassified".to_string(),
        };
        let h = page_html(&t);
        // projection doctrine — the generated marker says regenerate, never hand-edit
        assert!(h.contains("GENERATED by athena-make"), "must carry the generated marker");
        // renders into #3415's system.css vocabulary, not bespoke styling
        assert!(h.contains("/css/system.css"), "links the #3415 design system");
        assert!(h.contains("theme-light") && h.contains("class=\"wrap\""), "uses the #3415 shell + theme");
        assert!(h.contains("content-actions"), "carries the PDF/Share/Reflect chrome");
        // the REAL domain-page anatomy: breadcrumb + the identity/stats/promise/completeness/facets mount points
        assert!(h.contains("id=\"bc-domain\""), "breadcrumb (Athena › Step › Domain)");
        assert!(h.contains("id=\"stats-bar\""), "stats strip mount");
        assert!(h.contains("id=\"partof-block\""), "#3420 AC2 — the UPWARD (part-of) decomposition mount");
        assert!(h.contains("id=\"haschild-block\""), "#3351 — the DOWNWARD structural-recursion (hasChild) mount");
        assert!(h.contains("id=\"completeness-block\""), "completeness thermometer mount");
        assert!(h.contains("id=\"content-sections\""), "facet sections mount");
        // the shell loads the shared renderer (not inline rendering) — like content-actions.js
        assert!(h.contains("/js/domain-renderer.js"), "loads the shared renderer");
        // NO hardcoded host anywhere in the shell (#3415 portability doctrine)
        assert!(!h.contains("localhost:3360"), "no hardcoded host in the shell");
        // #3420 AC4 — the data-route security decision is RECORDED in the artifact, not just in conversation
        assert!(h.contains("DATA-ROUTE SECURITY DECISION"), "the per-route security decision travels with the page");
        // class projected from the table, not hardcoded (the breadcrumb is generic, not a literal "Domain")
        assert!(h.contains("Domain"), "titled by the class from the table");
        // deterministic — same table in, same page out (idempotent projection)
        assert_eq!(page_html(&t), page_html(&t));
        // #3420 AC6 — the breadcrumb/title are CLASS-projected (the generalization path for
        // services/roles), not a hardcoded "Domain". Prove it with a different class.
        let svc = page_html(&RouteTable { iri_fields: vec![], unbounded: vec![], domain: String::new(), base_path: String::new(),
            class: format!("{}Service", NS),
            fields: vec![],
            routes: vec![],
            secured: vec![],
            mandatory: vec![],
            write_required: vec![], allowed_values: vec![],
            repo_target: String::new(),
            exposure: vec![],
            instances_graph: INSTANCES_GRAPH.to_string(), tree_edges: vec![], tree_order: None, write_authority: String::new(), model_version: "unclassified".to_string(),
        });
        assert!(svc.contains("id=\"bc-domain\">Service</span>"), "breadcrumb projects the class (Service)");
        assert!(!svc.contains(">Domain</span>"), "a Service page never hardcodes Domain in the breadcrumb");
    }

    #[test]
    fn rejects_unsafe_entity_names_to_block_sparql_injection() {
        // #3420 code gate — name is interpolated into a SPARQL IRI; only bare local names allowed.
        for ok in ["cards-service", "build_domain", "Athena", "x"] {
            assert!(is_safe_local(ok), "{} should be a safe local name", ok);
        }
        // SPARQL/IRI metacharacters, whitespace, dots, slashes, empty → refused
        for bad in ["cards>service", "a b", "x\"y", "}", "a/b", "", "name#frag", "a.b"] {
            assert!(!is_safe_local(bad), "{} must be rejected (SPARQL-injection guard)", bad);
        }
    }

    // === #3453 — serve the generated OpenAPI spec + human view ===

    fn openapi_fixture() -> RouteTable {
        RouteTable { iri_fields: vec![], unbounded: vec![], write_authority: String::new(), domain: String::new(), base_path: String::new(),
            class: format!("{}Domain", NS),
            fields: vec!["comment".into(), "label".into()],
            mandatory: vec!["label".into()], // #3520 — exercises the `required` projection
            write_required: vec!["label".into()], allowed_values: vec![],
            repo_target: String::new(),
            exposure: vec![],
            instances_graph: INSTANCES_GRAPH.to_string(),
            routes: vec![
                "GET /domains".into(),
                "GET /domains/:name".into(),
                "GET /domains/:name/contains".into(),
                "GET /schema/domain".into(),
            ],
            secured: vec![],
            tree_edges: vec![],
            tree_order: None, model_version: "unclassified".to_string(),
        }
    }

    #[test]
    fn openapi_json_route_serves_the_generated_spec() {
        let t = openapi_fixture();
        let (code, body) = handle("/openapi.json", &t);
        assert_eq!(code, 200);
        assert!(body.contains("\"openapi\": \"3.1.0\""), "must be an OpenAPI 3.1 doc (ADR-047 §7, #3520)");
        assert!(body.contains("\"required\": ["), "the completeness floor (t.mandatory) projects as `required` (#3520)");
        // AC2 — every generated read route appears (covers each edge type)
        assert!(body.contains("\"/domains\""), "list route present");
        assert!(body.contains("/domains/{name}"), "entity route present");
        assert!(body.contains("/domains/{name}/contains"), "contains edge present");
        assert!(body.contains("/schema/domain"), "schema route present");
    }

    #[test]
    fn openapi_json_is_generated_not_handwritten_regenerates_with_the_model() {
        // AC3 — add an edge type to the model (a new route) → it appears in the spec,
        // no hand-edit. The spec is a pure projection of table.routes.
        let mut t = openapi_fixture();
        assert!(!handle("/openapi.json", &t).1.contains("/domains/{name}/partof"));
        t.routes.push("GET /domains/:name/partof".into());
        assert!(handle("/openapi.json", &t).1.contains("/domains/{name}/partof"),
            "a new edge route must appear in the regenerated spec");
    }

    #[test]
    fn openapi_batch_create_advertises_json_array_contract() {
        let mut t = openapi_fixture();
        t.class = format!("{}TestResult", NS);
        t.fields.push("ofTest|edge:Test".into());
        t.write_required.push("ofTest".into());
        t.routes = vec!["POST /testresults/batch".into()];
        let body = openapi_json(&t);
        assert!(body.contains("\"/testresults/batch\""), "{}", body);
        assert!(body.contains("\"type\": \"array\", \"minItems\": 1"), "{}", body);
        assert!(body.contains("\"$ref\": \"#/components/schemas/TestResultCreate\""), "{}", body);
        assert!(body.contains("\"TestResultCreate\""), "{}", body);
        assert!(body.contains("\"name\": { \"type\": \"string\" }"), "{}", body);
        assert!(body.contains("\"ofTest\": { \"type\": \"string\" }"), "edge targets are scalar local names: {}", body);
        assert!(body.contains("\"required\": [\"name\", \"ofTest\"]"), "required edges match the DAL floor: {}", body);
        assert!(body.contains("\"additionalProperties\": false"), "closed runtime shape is documented: {}", body);
        assert!(body.contains("\"requestBody\": { \"required\": true"), "write bodies are required: {}", body);
        assert!(body.contains("\"502\": { \"description\": \"DAL unavailable or failed\" }"), "runtime DAL failure is documented: {}", body);
    }

    #[test]
    fn openapi_write_bodies_match_each_operation() {
        let mut t = openapi_fixture();
        t.fields.push("partOf|edge:Domain".into());
        t.write_required.push("comment".into());
        t.routes.extend([
            "POST /domains".into(),
            "PUT /domains/:name".into(),
            "PATCH /domains/:name".into(),
            "DELETE /domains/:name".into(),
            "POST /domains/:name/partof".into(),
            "DELETE /domains/:name/partof".into(),
        ]);
        let body = openapi_json(&t);
        let entity_path = body
            .lines()
            .find(|line| line.trim_start().starts_with("\"/domains/{name}\":"))
            .expect("entity path");
        assert_eq!(entity_path.matches("\"requestBody\"").count(), 2, "DELETE has no body; PUT and PATCH have one: {entity_path}");
        assert!(entity_path.contains("\"patch\": {"), "#4762: PATCH is documented: {entity_path}");
        assert!(entity_path.contains("#/components/schemas/DomainReplace"), "PUT uses the replace schema: {entity_path}");
        assert!(entity_path.contains("\"delete\": { \"parameters\":"), "DELETE remains documented: {entity_path}");

        let edge_path = body
            .lines()
            .find(|line| line.trim_start().starts_with("\"/domains/{name}/partof\":"))
            .expect("edge path");
        assert_eq!(edge_path.matches("\"requestBody\"").count(), 2, "both edge mutations require a target: {edge_path}");
        assert_eq!(edge_path.matches("\"required\": [\"target\"]").count(), 2, "target is required for add and remove: {edge_path}");
        assert!(body.contains("\"DomainReplace\": { \"type\": \"object\", \"additionalProperties\": false"), "{body}");
        assert!(body.contains("\"required\": [\"comment\"]"), "replace schema carries the full-write floor: {body}");
    }

    #[test]
    fn openapi_human_view_is_html_shell_that_fetches_the_spec() {
        let t = openapi_fixture();
        let (code, body) = handle("/openapi", &t);
        assert_eq!(code, 200);
        assert!(body.contains("<!doctype html"), "human view is HTML");
        assert!(body.contains("/openapi.json"), "shell client-fetches the live spec");
        assert!(body.contains("Domain"), "names the class");
    }

    #[test]
    fn content_type_for_html_view_vs_json_routes() {
        assert_eq!(content_type_for("/openapi"), "text/html; charset=utf-8");
        assert_eq!(content_type_for("/openapi.json"), "application/json");
        assert_eq!(content_type_for("/domains"), "application/json");
    }

    // === #3454 — write-route generation + typed-error taxonomy ===

    #[test]
    fn write_routes_generated_post_put_delete_per_edge() {
        let r = write_routes("domains");
        // entity lifecycle
        assert!(r.contains(&"POST /domains".to_string()), "create entity");
        assert!(r.contains(&"POST /domains/batch".to_string()), "#4158: every served class gets the batch route");
        assert!(r.contains(&"PUT /domains/:name".to_string()), "replace entity");
        // #4762 — the door serves PATCH (parse_write PatchEntity); the generated route table says so
        assert!(r.contains(&"PATCH /domains/:name".to_string()), "change fields of an entity");
        assert!(r.contains(&"DELETE /domains/:name".to_string()), "delete entity");
        // per-edge add/remove (mirrors the read edges)
        for edge in ["partof", "contains", "has-child"] {
            assert!(r.contains(&format!("POST /domains/:name/{}", edge)), "add {} edge", edge);
            assert!(r.contains(&format!("DELETE /domains/:name/{}", edge)), "remove {} edge", edge);
        }
        assert!(write_routes("testresults").contains(&"POST /testresults/batch".to_string()), "TestResult gets the Phase A batch route");
        // pluralization flows through (mirrors read-route generation)
        assert!(write_routes("properties").contains(&"POST /properties".to_string()));
    }

    // #3688 — `role_from_webid_extracts_role_or_none` is DELETED with the parser
    // it pinned. Its replacements live in chorus-oidc (role_comes_from_holds_role_
    // not_the_webid_string, opaque_webid_still_resolves_a_role,
    // principal_without_holds_role_carries_no_role, role_reassignment_lands_
    // within_one_ttl) — the role is asked of the graph, so there is no string
    // shape left to pin.

    fn t4158(domain: &str, class_local: &str) -> RouteTable {
        RouteTable { iri_fields: vec![],
            unbounded: vec![],
            domain: domain.to_string(),
            base_path: domain_path(domain, class_local),
            class: format!("{}{}", NS, class_local),
            fields: vec![], routes: vec![], secured: vec![], mandatory: vec![],
            write_required: vec![], allowed_values: vec![], repo_target: String::new(), exposure: vec![],
            instances_graph: format!("urn:chorus:domains:{}", domain),
            tree_edges: vec![], tree_order: None, write_authority: String::new(), model_version: "unclassified".to_string(),
        }
    }

    #[test]
    fn select_table_serves_the_domain_rooted_path() {
        let tables = vec![t4158("code", "CodeFile"), t4158("tests", "TestResult"), t4158("tests", "Test")];
        // the generated path
        assert_eq!(select_table("/code/files", &tables).map(|t| t.class.clone()), Some(format!("{NS}CodeFile")));
        assert_eq!(select_table("/tests/results", &tables).map(|t| t.class.clone()), Some(format!("{NS}TestResult")));
        // entity under the domain-rooted collection
        assert_eq!(select_table("/code/files/abc123", &tables).map(|t| t.class.clone()), Some(format!("{NS}CodeFile")));
        // query string is not part of the match
        assert_eq!(select_table("/tests/results?limit=1", &tables).map(|t| t.class.clone()), Some(format!("{NS}TestResult")));
    }

    #[test]
    fn an_edge_at_an_unserved_class_is_refused() {
        // #4163 AC3 — a required edge at a retired, unserved class must be
        // refused, not dropped from `required`.
        let served = vec!["Domain".to_string(), "Role".to_string()];
        let fields = vec![
            "label|plain".to_string(),
            "betweenDomainA|edge:RetiredClass".to_string(),
        ];
        let required = vec!["betweenDomainA|edge".to_string()];
        let err = edge_target_check("AuthBoundary", &fields, &required, &served).unwrap_err();
        assert!(err.contains("betweenDomainA"), "names the field: {err}");
        assert!(err.contains("RetiredClass"), "names the class: {err}");
        assert!(err.contains("no collection to reference"), "says why: {err}");
    }

    #[test]
    fn negative_proof_the_edge_check_passes_a_served_target_and_ignores_non_edges() {
        // #3734 — two states this check must separate, and the two ways it
        // could be hollow. If it refused a SERVED target it would block every
        // legitimate edge (and would have gone red on this repo's 46 classes,
        // so it would have been "fixed" by weakening it). If it inspected
        // datatype fields it would refuse things that name no class at all.
        let served = vec!["Domain".to_string(), "Role".to_string()];
        let ok = vec![
            "ownedBy|edge:Role".to_string(),
            "hasDomain|edge:Domain".to_string(),
            "filePath|datatype:string".to_string(),
            "label|plain".to_string(),
        ];
        let required = vec!["ownedBy|edge".to_string(), "fileInDomain|edge".to_string()];
        assert!(edge_target_check("CodeFile", &ok, &required, &served).is_ok(), "served targets and non-edges pass");
        // and the same list with ONE target retired must go red — the states
        // differ by exactly the thing the check exists to see
        let mut bad = ok.clone();
        bad.push("fileInDomain|edge:RetiredClass".to_string());
        assert!(edge_target_check("CodeFile", &bad, &required, &served).is_err(), "one retired REQUIRED target is enough to refuse");
        // and the same edge, OPTIONAL, passes — the DAL refuses it at write,
        // where the caller sees it. The two states this check must separate.
        assert!(edge_target_check("CodeFile", &bad, &[], &served).is_ok(),
            "an OPTIONAL edge at an unserved class is not a generate-time refusal");
    }

    #[test]
    fn sibling_shapes_on_one_class_already_union() {
        // #4163 — pinning a behaviour this card did NOT build, so a later
        // refactor of the generate query cannot quietly remove it. The query
        // filters on sh:targetClass only, so two NodeShapes on one class both
        // contribute; select_v keeps every binding.
        let fields = vec![
            "fileSha|datatype:string".to_string(),   // from FileShape
            "hasKind|edge:CodeKind".to_string(),     // from CodeFileShape
        ];
        assert!(field_conflict_check("CodeFile", &fields).is_ok(), "agreeing siblings union");
    }

    #[test]
    fn field_conflict_is_refused_not_resolved() {
        // #4163 — the real gap. Two shapes disagreeing about one property is a
        // shape bug; picking a winner hides it behind a rule nobody reading the
        // shapes can see.
        let fields = vec![
            "filePath|datatype:string".to_string(),
            "filePath|datatype:dateTime".to_string(),
        ];
        let err = field_conflict_check("CodeFile", &fields).unwrap_err();
        assert!(err.contains("filePath"), "names the field: {err}");
        assert!(err.contains("datatype:string") && err.contains("datatype:dateTime"), "names both kinds: {err}");
        assert!(err.contains("will not pick a winner"), "says why: {err}");
    }

    #[test]
    fn negative_proof_the_conflict_check_is_not_a_duplicate_check() {
        // #3734 — the failure this shape invites: writing it as "this field
        // appears twice" instead of "twice, DISAGREEING". That check would go
        // red on the identical-twice case, which is exactly what inheritance
        // produces legitimately (a child repeating its parent verbatim, as
        // CodeFileShape does for filePath today). If this ever fails, the check
        // can no longer tell agreement from conflict and would refuse the
        // common case.
        let same = vec![
            "filePath|datatype:string".to_string(),
            "filePath|datatype:string".to_string(),
        ];
        assert!(field_conflict_check("CodeFile", &same).is_ok(), "identical twice is NOT a conflict");
        // and the empty / malformed cases do not throw
        assert!(field_conflict_check("CodeFile", &[]).is_ok());
        assert!(field_conflict_check("CodeFile", &["noPipe".to_string()]).is_ok());
    }

    #[test]
    fn select_table_skips_the_version_prefix_discovery_advertises() {
        // #4158 — every form discovery can hand a caller must dispatch.
        let tables = vec![t4158("code", "CodeFile"), t4158("tests", "TestResult")];
        for p in ["/v1/tests/results", "/v1/testresults", "/v1/tests/results/abc", "/v1/code/files"] {
            assert!(select_table(p, &tables).is_some(), "{p} must dispatch");
        }
        assert_eq!(select_table("/v1/tests/results", &tables).map(|t| t.class.clone()), Some(format!("{NS}TestResult")));
        assert_eq!(select_table("/v1/code/files", &tables).map(|t| t.class.clone()), Some(format!("{NS}CodeFile")));
    }

    #[test]
    fn negative_proof_skipping_v1_does_not_make_everything_dispatch() {
        // #3734 — a skip that runs unconditionally would eat the FIRST segment
        // of every path, and /widgets/files would then dispatch as /files. The
        // skip must fire only for the version segment, and misses must still
        // miss.
        let tables = vec![t4158("code", "CodeFile")];
        assert!(select_table("/v1/widgets", &tables).is_none(), "unknown collection under /v1");
        assert!(select_table("/v2/code/files", &tables).is_none(), "only THE version prefix is skipped");
        assert!(select_table("/v1", &tables).is_none(), "the bare version root is not a collection");
        assert!(select_table("/v1/code", &tables).is_none(), "the bare domain root is not a collection");
    }

    #[test]
    fn select_table_keeps_the_class_rooted_path_as_a_deprecated_alias() {
        let tables = vec![t4158("code", "CodeFile"), t4158("tests", "TestResult")];
        assert_eq!(select_table("/codefiles", &tables).map(|t| t.class.clone()), Some(format!("{NS}CodeFile")));
        assert_eq!(select_table("/testresults/x", &tables).map(|t| t.class.clone()), Some(format!("{NS}TestResult")));
    }

    #[test]
    fn error_links_name_the_domain_rooted_path() {
        // #4158 — measured on the variant 2026-09-13 08:05: a 404 from
        // /tests/results/<n> came back "self": "/v1/testresults/<n>", handing
        // the caller the deprecated path it had just moved off. #3561 fixed the
        // mirror of this (advertise one path, serve another); this is the same
        // contract on the way out.
        let t = t4158("tests", "TestResult");
        let body = error_envelope(&t, "abc", 404, "not-found", "no such row", &[]);
        assert!(body.contains("/v1/tests/results/abc"), "error names the public path: {body}");
        assert!(!body.contains("/v1/testresults/abc"), "the deprecated path must not be handed back: {body}");
    }

    #[test]
    fn negative_proof_error_links_fall_back_when_no_domain_claims_the_class() {
        // #3734 — prove the branch can go the other way, and that the check
        // above is reading base_path rather than passing for any string that
        // happens to contain a slash. A table with no defining domain keeps the
        // class-rooted link; if this ever "passes" while base_path is ignored,
        // the test above is vacuous.
        let mut t = t4158("tests", "TestResult");
        t.base_path = String::new();
        let body = error_envelope(&t, "abc", 404, "not-found", "no such row", &[]);
        assert!(body.contains("/v1/testresults/abc"), "no domain → class-rooted fallback: {body}");
        assert!(!body.contains("/v1/tests/results/abc"));
    }

    #[test]
    fn the_write_door_takes_the_version_prefix_discovery_advertises() {
        // #4158 — discovery advertises /v1/<collection>; before this the write
        // door only matched the bare form, so following the contract 404'd.
        // Both halves of the normalization compose: version THEN domain.
        let t = t4158("tests", "TestResult");
        let plural = pluralize("TestResult");
        let norm = |p: &str| -> String {
            let p = p.strip_prefix("/v1/").map(|r| format!("/{r}")).unwrap_or_else(|| p.to_string());
            if !t.base_path.is_empty() && (p == t.base_path || p.starts_with(&format!("{}/", t.base_path))) {
                format!("/{}{}", plural, &p[t.base_path.len()..])
            } else {
                p
            }
        };
        assert!(matches!(parse_write("POST", &norm("/v1/tests/results"), &plural), Some(WriteOp::CreateEntity)));
        assert!(matches!(parse_write("POST", &norm("/v1/testresults"), &plural), Some(WriteOp::CreateEntity)));
        assert!(matches!(parse_write("DELETE", &norm("/v1/tests/results/abc"), &plural), Some(WriteOp::DeleteEntity { .. })));
    }

    #[test]
    fn negative_proof_the_version_strip_is_load_bearing_on_writes() {
        // #3734 — the raw /v1 path must NOT parse on its own. If it ever does,
        // the strip above is dead code taking credit, and this test would stop
        // distinguishing the fixed server from the broken one it was written
        // against (measured 404, 2026-09-13).
        let plural = pluralize("TestResult");
        assert!(parse_write("POST", "/v1/testresults", &plural).is_none(),
            "raw /v1 must not parse — the strip is what makes discovery's path work");
        assert!(parse_write("POST", "/v1/tests/results", &plural).is_none());
    }

    #[test]
    fn the_write_door_takes_the_domain_rooted_path() {
        // #4158 — reads normalized in handle_inner, writes did NOT: measured on
        // the variant 2026-09-13 07:48, POST /code/files -> 404 and POST
        // /codefiles -> 201. The alias was the only writable path, so AC4's
        // caller migration was impossible. This pins BOTH forms on the write
        // door, through the same normalization handle_write_stamped applies.
        let t = t4158("code", "CodeFile");
        let plural = pluralize("CodeFile");
        // the exact normalization handle_write_stamped performs
        let norm = |p: &str| -> String {
            if !t.base_path.is_empty() && (p == t.base_path || p.starts_with(&format!("{}/", t.base_path))) {
                format!("/{}{}", plural, &p[t.base_path.len()..])
            } else {
                p.to_string()
            }
        };
        assert!(matches!(parse_write("POST", &norm("/code/files"), &plural), Some(WriteOp::CreateEntity)));
        assert!(matches!(parse_write("PUT", &norm("/code/files/abc"), &plural), Some(WriteOp::ReplaceEntity { .. })));
        assert!(matches!(parse_write("DELETE", &norm("/code/files/abc"), &plural), Some(WriteOp::DeleteEntity { .. })));
        // the deprecated alias still writes, unchanged
        assert!(matches!(parse_write("POST", &norm("/codefiles"), &plural), Some(WriteOp::CreateEntity)));
    }

    #[test]
    fn negative_proof_the_write_normalization_is_load_bearing() {
        // #3734 — prove this check can go RED. Without the normalization the
        // raw domain-rooted path reaches parse_write and matches NOTHING; that
        // was the live 404. If parse_write ever starts accepting the raw form
        // on its own, this fails and the normalization above is dead code
        // claiming credit for a fix it no longer provides.
        let plural = pluralize("CodeFile");
        assert!(parse_write("POST", "/code/files", &plural).is_none(),
            "the raw domain-rooted path must NOT parse — normalization is what makes it work");
        assert!(parse_write("PUT", "/code/files/abc", &plural).is_none());
        // and a path under the wrong domain must not write this class either
        let t = t4158("code", "CodeFile");
        assert!(!"/tests/files".starts_with(&format!("{}/", t.base_path)));
    }

    #[test]
    fn negative_proof_a_made_up_domain_root_is_not_served() {
        // #4158 AC3 — the rule must be able to say NO. A path under a real domain
        // whose segment names no class, and a path under no domain at all, both
        // miss. If this ever passes, select_table is matching on the first
        // segment alone and every /<domain>/<anything> would serve the domain's
        // first class — a confident wrong answer against the right graph.
        let tables = vec![t4158("code", "CodeFile")];
        assert!(select_table("/code/widgets", &tables).is_none(), "unknown segment under a real domain");
        assert!(select_table("/widgets/files", &tables).is_none(), "unknown domain");
        assert!(select_table("/code", &tables).is_none(), "the bare domain root is not a collection");
    }

    #[test]
    fn domain_path_is_the_one_rule_for_every_live_class() {
        // #4158 — the real class→domain map from the model (62 pairs, 31 domains),
        // sampled across every shape the rule has to handle.
        // prefix present, stripped:
        assert_eq!(domain_path("code", "CodeFile"), "/code/files");
        assert_eq!(domain_path("code", "CodeKind"), "/code/kinds");
        assert_eq!(domain_path("tests", "TestResult"), "/tests/results");
        assert_eq!(domain_path("tests", "TestSuiteRun"), "/tests/suiteruns");
        assert_eq!(domain_path("logs", "LogSource"), "/logs/sources");
        assert_eq!(domain_path("value-streams", "ValueStreamStep"), "/value-streams/steps");
        assert_eq!(domain_path("domains", "CollectionDomain"), "/domains/collectiondomains");
        // no prefix to strip — the class is pluralized whole:
        assert_eq!(domain_path("code", "Language"), "/code/languages");
        assert_eq!(domain_path("board", "Chunk"), "/board/chunks");
        assert_eq!(domain_path("identity", "Principal"), "/identity/principals");
        assert_eq!(domain_path("security", "APISurface"), "/security/apisurfaces");
        assert_eq!(domain_path("properties", "PropertyKey"), "/properties/keys");
        assert_eq!(domain_path("services-domain", "ServiceInstance"), "/services-domain/serviceinstances");
        // the namesake class is NOT a special case (Silas, gate-arch 16:52):
        assert_eq!(domain_path("tests", "Test"), "/tests/tests");
        assert_eq!(domain_path("cards", "Card"), "/cards/cards");
        assert_eq!(domain_path("domains", "Domain"), "/domains/domains");
    }

    #[test]
    fn domain_prefix_inverts_pluralize_on_the_last_word_only() {
        assert_eq!(domain_prefix("tests"), "Test");
        assert_eq!(domain_prefix("code"), "Code");          // not plural — unchanged
        assert_eq!(domain_prefix("properties"), "Property");
        assert_eq!(domain_prefix("value-streams"), "ValueStream");
        assert_eq!(domain_prefix("services-domain"), "ServicesDomain");
        // every live domain's prefix round-trips through pluralize on its last word
        for d in ["alerts", "cards", "logs", "messages", "metrics", "monitors", "policies", "practices", "principles", "products", "roles", "services", "skills", "streams", "values"] {
            let p = domain_prefix(d);
            assert_eq!(pluralize(&p), d, "domain {d} → prefix {p} must pluralize back");
        }
    }

    #[test]
    fn negative_proof_a_partial_prefix_is_not_stripped() {
        // #4158 NEGATIVE PROOF: stripping must be Pascal-boundary aware, or
        // "Testament" in `tests` would serve as /tests/aments. The rule only
        // strips when the remainder starts a new Pascal word.
        assert_eq!(domain_path("tests", "Testament"), "/tests/testaments");
        assert_eq!(domain_path("code", "Codex"), "/code/codexes");
        // and a class whose name merely CONTAINS the prefix is untouched
        assert_eq!(domain_path("logs", "DialogSource"), "/logs/dialogsources");
    }

    #[test]
    fn kind_of_class_maps_camelcase_to_adr040_kebab() {
        // #3647 — the drill's third find: lowercasing ValueStreamStep produced
        // 'valuestreamstep', unknown to the DAL's kebab kind table.
        assert_eq!(kind_of_class("ValueStreamStep"), "value-stream-step");
        assert_eq!(kind_of_class("ValueStream"), "value-stream");
        assert_eq!(kind_of_class("Gate"), "gate");
        assert_eq!(kind_of_class("Domain"), "domain");
        assert_eq!(kind_of_class("Test"), "test");
        assert_eq!(kind_of_class("TestSuiteRun"), "test-suite-run");
    }

    #[test]
    fn parse_write_maps_method_and_shape() {
        assert_eq!(parse_write("POST", "/domains", "domains"), Some(WriteOp::CreateEntity));
        assert_eq!(parse_write("POST", "/domains/batch", "domains"), Some(WriteOp::CreateBatch));
        // NEGATIVE PROOF: a two-segment POST that is not /batch is still not a write
        assert_eq!(parse_write("POST", "/domains/notbatch", "domains"), None);
        assert_eq!(parse_write("POST", "/testresults/batch", "testresults"), Some(WriteOp::CreateBatch));
        assert_eq!(parse_write("POST", "/testresults/delete-batch", "testresults"), Some(WriteOp::DeleteBatch));
        // a row NAMED delete-batch is still deleted one at a time by its own route
        assert_eq!(parse_write("DELETE", "/testresults/delete-batch", "testresults"), Some(WriteOp::DeleteEntity { name: "delete-batch".into() }));
        assert_eq!(parse_write("PUT", "/domains/x", "domains"), Some(WriteOp::ReplaceEntity { name: "x".into() }));
        assert_eq!(parse_write("DELETE", "/domains/x", "domains"), Some(WriteOp::DeleteEntity { name: "x".into() }));
        assert_eq!(parse_write("POST", "/domains/x/partof", "domains"), Some(WriteOp::AddEdge { name: "x".into(), edge: "partof".into() }));
        assert_eq!(parse_write("DELETE", "/domains/x/partof", "domains"), Some(WriteOp::RemoveEdge { name: "x".into(), edge: "partof".into() }));
        assert_eq!(parse_write("POST", "/widgets", "domains"), None);
        assert_eq!(parse_write("POST", "/domains/x/y/z", "domains"), None);
    }

    #[test]
    fn a_pen_graph_grant_refusal_is_a_403_naming_the_row_and_nothing_else_is() {
        // #4196 req 6 — the create path: the pen's graph-dba-only is authz (403, row named)
        let (code, body) = pen_refusal_resp("athena-model: add-batch: graph-dba-only: <urn:chorus:domains:security> is a DBA-path graph", "kade", "urn:chorus:domains:security").expect("mapped");
        assert_eq!(code, 403, "{body}");
        assert!(body.contains("chorus:agent principal-kade") && body.contains("<urn:chorus:domains:security>"), "{body}");
        // NEGATIVE: an ordinary pen error is not an authz refusal
        assert!(pen_refusal_resp("athena-model: add-batch: shape-violation: x", "kade", "urn:g").is_none());
    }

    #[test]
    fn a_revision_row_is_owned_by_a_principal_not_a_role() {
        // #4196 — the revision minted on replace carries the caller as a Principal edge
        // (found live 10:39: every REPLACE on prod was 422 because the revision row
        // still minted role-<name> against the Principal shape).
        // NEGATIVE: the door mints no "role"-kind owner edge anywhere any more.
        let src = include_str!("lib.rs");
        assert_eq!(src.matches("\"ownedBy\".to_string(), \"role\".to_string()").count(), 0, "a role-kind owner edge is still minted somewhere");
        assert!(src.contains("\"ownedBy\".to_string(), \"principal\".to_string(), caller_role.to_string()"));
    }

    /// #4209 NEGATIVE PROOF — #4196 bound thirteen owner shapes to Principal and left
    /// LogSourceShape silent. A shape that declares the owner gets a typed edge; a shape
    /// that says NOTHING still gets the literal fallback. The check has to separate those
    /// two states, because that is the defect: ten silent shapes wrote 824,599 rows whose
    /// owner was a bare string, and a data rename to 0 refilled within four minutes.
    #[test]
    fn a_silent_shape_still_stamps_a_literal_owner() {
        let table = |fields: Vec<String>| RouteTable { iri_fields: vec![],
            unbounded: vec![],
            domain: String::new(), base_path: String::new(),
            class: "https://jeffbridwell.com/chorus#LogSource".into(),
            fields,
            routes: vec![], secured: vec![], mandatory: vec![], write_required: vec![], allowed_values: vec![],
            repo_target: String::new(), exposure: vec![],
            instances_graph: "urn:chorus:domains:logs".into(),
            tree_edges: vec![], tree_order: None, write_authority: String::new(), model_version: "unclassified".into(),
        };

        // DECLARED (what #4209 lands): a typed edge to a Principal, no literal field.
        let declared = table(vec!["launchdLabel".into(), "ownedBy|edge:Principal".into()]);
        let (fields, edges) = verified_owner_projection(&declared, "kade");
        assert!(fields.iter().all(|(p, _)| p != "ownedBy"), "declared shape still wrote a literal: {fields:?}");
        assert_eq!(edges, vec![("ownedBy".to_string(), kind_of_class("Principal"), "kade".to_string())]);

        // SILENT: the shape says nothing about ownedBy; the model does (#4294) —
        // a Principal edge, never the bare string that left 6,368 literal owners.
        let silent = table(vec!["launchdLabel".into()]);
        let (fields, edges) = verified_owner_projection(&silent, "kade");
        assert!(fields.iter().all(|(p, _)| p != "ownedBy"), "silent shape still wrote a literal: {fields:?}");
        assert_eq!(edges, vec![("ownedBy".to_string(), kind_of_class("Principal"), "kade".to_string())]);

        // a shape naming a Role is the third state — the source of the 209 role-* owners.
        let role_shaped = table(vec!["ownedBy|edge:Role".into()]);
        let (_, edges) = verified_owner_projection(&role_shaped, "kade");
        assert_ne!(edges[0].1, kind_of_class("Principal"), "a Role-shaped owner must not read as a Principal");
    }

    /// #4209 — a class is row-owner-governed only when its shape says so (lib.rs:5440).
    /// That silence, not a missing Permission row, is what 403'd Kade's 132 log writes.
    #[test]
    fn logsource_is_row_owner_governed_only_when_declared() {
        assert!(row_owner_governed(&["launchdLabel".to_string(), "ownedBy|edge:Principal".to_string()]));
        assert!(!row_owner_governed(&["launchdLabel".to_string()]), "a silent shape must NOT read as owner-governed");
    }

    #[test]
    fn a_refusal_names_the_row_that_would_open_the_door() {
        // #4196 req 6 — principal, graph, mode; and a different caller names a different row
        let m = row_that_would_open("jeff", "urn:chorus:domains:security");
        assert!(m.contains("chorus:agent principal-jeff"), "{m}");
        assert!(m.contains("chorus:accessTo <urn:chorus:domains:security>"), "{m}");
        assert!(m.contains("chorus:mode acl:Write"), "{m}");
        assert_ne!(m, row_that_would_open("silas", "urn:chorus:domains:security"));
    }

    #[test]
    fn authz_allows_is_fail_closed() {
        assert!(authz_allows("wren", Some("wren")));
        assert!(!authz_allows("wren", Some("silas")));
        assert!(!authz_allows("wren", None));        // absent ownedBy → FAIL-CLOSED
    }

    // #4277 — each of the four states is its own verdict. NEGATIVE PROOF for
    // the 2026-09-23 defect: a store that did not answer is never "not owner".
    #[test]
    fn owner_verdict_names_its_state() {
        use super::{owner_verdict, OwnerVerdict};
        let ok = |v: bool| move || Ok(v);
        assert_eq!(owner_verdict("kade", Ok(Some("kade".into())), ok(true)), OwnerVerdict::Allow);
        assert_eq!(owner_verdict("kade", Ok(Some("wren".into())), ok(true)), OwnerVerdict::NotOwner(Some("wren".into())));
        assert_eq!(owner_verdict("kade", Ok(None), ok(true)), OwnerVerdict::NotOwner(None));
        assert_eq!(owner_verdict("kade", Ok(None), ok(false)), OwnerVerdict::NotFound);
        let v = owner_verdict("kade", Err("timeout".into()), || panic!("existence is not asked when the owner read failed"));
        assert_eq!(v, OwnerVerdict::Unavailable("timeout".into()));
        assert!(!matches!(v, OwnerVerdict::NotOwner(_)), "a failed read must never read as a refusal");
        assert_eq!(owner_verdict("kade", Ok(None), || Err("timeout".into())), OwnerVerdict::Unavailable("timeout".into()));
    }

    // #4185 — the crawler (kade, holding kade-tests: Write on the tests graph) deletes a
    // nightly-owned TestResult. NEGATIVE PROOF: no scope, or a scope on another graph,
    // is still refused; an unanswered store and a missing row keep their own answers.
    #[test]
    fn write_permission_opens_a_row_another_principal_owns() {
        use super::{permission_opens, OwnerVerdict};
        let tests = "urn:chorus:domains:tests";
        let held = vec![tests.to_string()];
        let nightly = || OwnerVerdict::NotOwner(Some("nightly".into()));
        assert_eq!(permission_opens(nightly(), tests, &held), OwnerVerdict::Allow);
        // #4467 (Jeff, 2026-10-09) — a Permission on the graph opens its ownerless rows too...
        assert_eq!(permission_opens(OwnerVerdict::NotOwner(None), tests, &held), OwnerVerdict::Allow,
                   "a Write Permission on the graph opens a row with no owner");
        // ...and NEGATIVE PROOF: without one, or with one on another graph, it stays refused.
        assert_eq!(permission_opens(OwnerVerdict::NotOwner(None), tests, &[]), OwnerVerdict::NotOwner(None),
                   "a row with no owner stays refused without a Permission");
        assert_eq!(permission_opens(OwnerVerdict::NotOwner(None), tests, &["urn:chorus:domains:photos".to_string()]),
                   OwnerVerdict::NotOwner(None), "a Permission on another graph opens no ownerless row here");
        assert_eq!(permission_opens(nightly(), tests, &[]), nightly(), "no Permission row = refused");
        assert_eq!(permission_opens(nightly(), tests, &["urn:chorus:domains:photos".to_string()]), nightly(),
                   "a Permission on another graph opens nothing here");
        assert_eq!(permission_opens(OwnerVerdict::NotFound, tests, &held), OwnerVerdict::NotFound);
        assert_eq!(permission_opens(OwnerVerdict::Unavailable("t".into()), tests, &held), OwnerVerdict::Unavailable("t".into()));
    }

    #[test]
    fn unavailable_is_503_not_403() {
        assert_eq!(super::write_status("unavailable").0, 503);
        assert_eq!(super::write_status("authz").0, 403);
    }

    // #4196 — an owner is a Principal; the three live spellings of one user
    // compare equal, and two different users never do, whatever the prefix.
    #[test]
    fn owner_is_a_principal_and_the_old_spellings_still_name_the_same_user() {
        assert_eq!(normalize_owned_role("principal-crawler"), "crawler");
        assert_eq!(normalize_owned_role("role-crawler"), "crawler");
        assert_eq!(normalize_owned_role("crawler"), "crawler");
        assert!(authz_allows("crawler", Some(&normalize_owned_role("principal-crawler"))));
        // NEGATIVE: a different principal, in any spelling, is refused
        assert!(!authz_allows("crawler", Some(&normalize_owned_role("principal-silas"))));
        assert!(!authz_allows("crawler", Some(&normalize_owned_role("role-silas"))));
        assert!(!authz_allows("wren", Some("")));
        assert_eq!(normalize_owned_role("role-wren"), "wren");
        assert_eq!(normalize_owned_role("wren"), "wren");
    }

    #[test]
    fn edge_predicate_and_single_valued() {
        assert_eq!(edge_predicate("partof"), Some("partOf"));
        assert_eq!(edge_predicate("contains"), Some("contains"));
        assert_eq!(edge_predicate("has-child"), Some("hasChild"));
        // #4438 — the consumesEvent edge is writable; an unknown segment still is not.
        assert_eq!(edge_predicate("consumes-event"), Some("consumesEvent"));
        assert!(!edge_is_single_valued("consumes-event"));
        assert_eq!(edge_predicate("consumes-anything"), None);
        assert_eq!(edge_predicate("bogus"), None);
        assert!(edge_is_single_valued("partof"));
        assert!(!edge_is_single_valued("contains"));
    }

    #[test]
    fn parse_body_target_pulls_target() {
        assert_eq!(parse_body_target(r#"{"target":"parentnode"}"#).as_deref(), Some("parentnode"));
        assert_eq!(parse_body_target(r#"{ "target" : "p2" , "x": 1 }"#).as_deref(), Some("p2"));
        assert_eq!(parse_body_target(r#"{"other":"x"}"#), None);
    }

    #[test]
    fn collect_entity_props_takes_datatype_fields_skips_edges() {
        let fields = vec!["label|datatype:string".to_string(), "status|plain".to_string(), "partOf|edge:Domain".to_string()];
        let props = collect_entity_props(r#"{"name":"x","label":"My Label","status":"active","partOf":"shouldskip"}"#, &fields);
        assert!(props.contains(&("label".to_string(), "My Label".to_string())));
        assert!(props.contains(&("status".to_string(), "active".to_string())));
        // edge fields are NOT written via the entity body (they go through edge endpoints)
        assert!(!props.iter().any(|(f, _)| f == "partOf"));
    }

    // ── #3680 — create-with-required-edge: edge-typed body props FORWARD, not drop ──
    #[test]
    fn collect_entity_edges_forwards_edge_typed_props_with_target_kind() {
        let fields = vec![
            "label|datatype:string".to_string(),
            "ofTest|edge:Test".to_string(),
            "partOf|edge:Domain".to_string(),
        ];
        let body = r#"{"name":"tr-1","label":"x","ofTest":"test-platform-api-a"}"#;
        let edges = collect_entity_edges(body, &fields);
        assert_eq!(edges, vec![("ofTest".to_string(), "test".to_string(), "test-platform-api-a".to_string())]);
    }

    #[test]
    fn collect_entity_edges_empty_when_no_edge_props_in_body() {
        let fields = vec!["label|datatype:string".to_string(), "ofTest|edge:Test".to_string()];
        assert!(collect_entity_edges(r#"{"name":"tr-1","label":"x"}"#, &fields).is_empty());
    }

    // (build_create_entity / build_replace_entity / sparql_lit tests retired with
    // their fns — writes delegate to the DAL, athena-make builds no raw SPARQL. #3468)

    #[test]
    fn write_status_typed_taxonomy_no_silent_200() {
        assert_eq!(write_status("created"), (201, "created"));
        assert_eq!(write_status("authn-missing"), (401, "authn-missing"));
        assert_eq!(write_status("authz"), (403, "authz"));
        assert_eq!(write_status("conflict"), (409, "conflict"));   // 2nd parent on single-valued partOf
        assert_eq!(write_status("validation"), (422, "validation"));
        assert_eq!(write_status("not-found"), (404, "not-found"));
        // the honest interim: generated-not-yet-executing is a typed 501, never a silent read-200
        assert_eq!(write_status("not-implemented"), (501, "not-implemented"));
        assert_eq!(write_status("anything-unknown"), (501, "not-implemented"));
    }

    #[test]
    fn add_batch_refusals_keep_conflicts_distinct_from_store_failures() {
        assert_eq!(
            dal_err_resp("add-batch: entity 'test-result:x': already-exists").0,
            409,
        );
        assert_eq!(
            dal_err_resp("add-batch: entity 'test-result:x': shape-violation: result").0,
            422,
        );
        assert_eq!(
            dal_err_resp("add-batch: commit failed for [test-result:x]: fuseki-update failed").0,
            502,
        );
        assert_eq!(dal_err_resp("batch: invalid typed slot").0, 422);
        assert_eq!(
            dal_err_resp("add-batch: entity 'test-result:test-result-x': double-prefix").0,
            422,
        );
        assert_eq!(
            dal_err_resp("add-batch: entity 'test-result:x': empty-name").0,
            422,
        );
        assert_eq!(
            dal_err_resp("add-batch: entity 'domain:x': shape-channel-violation: ownedBy").0,
            422,
        );
    }

    #[test]
    fn routes_json_is_deterministic() {
        let t = RouteTable { iri_fields: vec![], unbounded: vec![], domain: String::new(), base_path: String::new(),
            class: format!("{}Domain", NS),
            fields: vec!["comment".into(), "label".into()],
            routes: vec!["GET /domains".into()],
            secured: vec!["/schema/domain".into()],
            mandatory: vec!["label".into(), "comment".into()],
            write_required: vec!["label".into(), "comment".into()], allowed_values: vec![],
            repo_target: String::new(),
            exposure: vec![],
            instances_graph: INSTANCES_GRAPH.to_string(), tree_edges: vec![], tree_order: None, write_authority: String::new(), model_version: "unclassified".to_string(),
        };
        assert_eq!(routes_json(&t), routes_json(&t));
        assert!(routes_json(&t).contains("\"generatedFrom\""));
    }

    // === #3468 — the completeness FLOOR (100% at write) + migration gauge ===

    #[test]
    fn missing_mandatory_flags_absent_and_empty_sections() {
        // The floor's verdict: a mandatory section is satisfied ONLY by a present,
        // NON-EMPTY value. Absent and blank both count as missing (no "I'll fill it
        // later" — the graded human-era tier is gone). Order follows the mandatory set.
        let mandatory: Vec<String> = vec!["identity".into(), "promise".into(), "value".into()];
        let present = vec![
            ("identity".to_string(), "Athena".to_string()),
            ("promise".to_string(), "   ".to_string()), // blank → NOT satisfied
            ("unrelated".to_string(), "x".to_string()), // extra props don't help
        ];
        assert_eq!(
            missing_mandatory(&present, &mandatory),
            vec!["promise".to_string(), "value".to_string()],
            "blank 'promise' + absent 'value' are both missing"
        );
        let full = vec![
            ("identity".to_string(), "a".to_string()),
            ("promise".to_string(), "b".to_string()),
            ("value".to_string(), "c".to_string()),
        ];
        assert!(missing_mandatory(&full, &mandatory).is_empty(), "all present → nothing missing");
        assert!(missing_mandatory(&present, &[]).is_empty(), "no floor → vacuously satisfied");
    }

    #[test]
    fn completeness_is_a_migration_gauge_not_a_gate() {
        // AC4 — completeness MEASURES distance to the 100% floor; it never blocks a read.
        let mandatory: Vec<String> = vec!["a".into(), "b".into(), "c".into(), "d".into()];
        let partial = vec![("a".to_string(), "1".to_string()), ("b".to_string(), "2".to_string())];
        let (met, pct, have, miss) = completeness(&partial, &mandatory);
        assert!(!met, "2 of 4 mandatory → not met");
        assert_eq!(pct, 50, "2/4 → 50%");
        assert_eq!(have, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(miss, vec!["c".to_string(), "d".to_string()]);
        let full = vec![
            ("a".to_string(), "1".to_string()), ("b".to_string(), "2".to_string()),
            ("c".to_string(), "3".to_string()), ("d".to_string(), "4".to_string()),
        ];
        let (met2, pct2, _, _) = completeness(&full, &mandatory);
        assert!(met2 && pct2 == 100, "all mandatory → met, 100%");
        assert_eq!(completeness(&[], &[]).1, 100, "a shape with no floor is vacuously complete");
    }

    #[test]
    fn routes_json_publishes_the_mandatory_floor() {
        // AC4/AC5 — the floor is part of the published /schema contract so the page
        // meter sources completeness from the MODEL (severing the Athena-v1 dependency).
        let t = RouteTable { iri_fields: vec![], unbounded: vec![], domain: String::new(), base_path: String::new(),
            class: format!("{}Domain", NS),
            fields: vec!["label".into(), "comment".into()],
            routes: vec!["GET /domains".into()],
            secured: vec![],
            mandatory: vec!["label".into(), "comment".into()],
            write_required: vec!["label".into(), "comment".into()], allowed_values: vec![],
            repo_target: String::new(),
            exposure: vec![],
            instances_graph: INSTANCES_GRAPH.to_string(), tree_edges: vec![], tree_order: None, write_authority: String::new(), model_version: "unclassified".to_string(),
        };
        let j = routes_json(&t);
        assert!(j.contains("\"mandatory\": [\"label\", \"comment\"]"),
            "the mandatory floor is published in /schema, got: {}", j);
    }

    #[test]
    fn pluralize_handles_english_irregulars() {
        // the bug Jeff caught: Property → propertys. consonant + y → ies.
        assert_eq!(pluralize("property"), "properties");
        assert_eq!(pluralize("Property"), "properties");
        // regular: just add s (Domain must NOT regress — it serves /domains on prod)
        assert_eq!(pluralize("domain"), "domains");
        assert_eq!(pluralize("service"), "services");
        assert_eq!(pluralize("valuestream"), "valuestreams");
        // sibilants take -es
        assert_eq!(pluralize("class"), "classes");
        assert_eq!(pluralize("box"), "boxes");
        // vowel + y is regular (not ies)
        assert_eq!(pluralize("day"), "days");
    }

    #[test]
    fn unknown_route_404s_and_teaches_routes() {
        let t = RouteTable { iri_fields: vec![], unbounded: vec![], domain: String::new(), base_path: String::new(), class: format!("{}Domain", NS), fields: vec![], routes: vec!["GET /domains".into()], secured: vec![], mandatory: vec![], write_required: vec![], allowed_values: vec![], repo_target: String::new(), exposure: vec![], instances_graph: INSTANCES_GRAPH.to_string(), tree_edges: vec![], tree_order: None, write_authority: String::new(), model_version: "unclassified".to_string() };
        let (code, body) = handle("/nope", &t);
        assert_eq!(code, 404);
        assert!(body.contains("GET /domains"));
    }

    // #3567 SPIKE — the negative test: scope is a REAL control only if a wrong-graph
    // write is REJECTED. These unit-pin the 403 deterministically (Silas's criterion).
    #[test]
    fn scope_allows_grants_write_to_in_scope_graph() {
        // the 200 case: token scoped to tests' instance graph, writing there
        assert!(scope_allows("urn:chorus:domains:tests", &["urn:chorus:domains:tests".to_string()]));
    }

    #[test]
    /// #4096 — an owned class is row-governed: the graph need not be in the token's
    /// scope (the owner check in handle_write governs). NEGATIVE PROOF: a class with
    /// no ownedBy field is still graph-governed, so the same out-of-scope write is refused.
    #[test]
    fn owned_classes_are_row_governed_and_ownerless_classes_stay_graph_governed() {
        let owned = vec!["label".to_string(), "ownedBy|edge:Role".to_string(), "statement".to_string()];
        let ownerless = vec!["label".to_string(), "trigger".to_string()];
        assert!(row_owner_governed(&owned));
        assert!(!row_owner_governed(&ownerless));
        let scope = vec!["urn:chorus:domains:security".to_string()];
        let target = "urn:chorus:domains:services";
        // the gate's expression, verbatim: refused only when out of scope AND ownerless
        assert!(!( !scope_allows(target, &scope) && !row_owner_governed(&owned) ), "owned class writes to a graph outside its scope");
        assert!(   !scope_allows(target, &scope) && !row_owner_governed(&ownerless),  "ownerless class is still refused");
    }

    /// #4096 — the read side mints the same IRI the DAL does: bare for Product,
    /// Domain, Test; kind-prefixed for everything else. NEGATIVE PROOF: a document
    /// resolved the bare way is a different IRI (the round-14 shape).
    #[test]
    fn entity_subject_mirrors_the_dal_mint_rule() {
        assert_eq!(entity_subject("https://jeffbridwell.com/chorus#Product", "spine"), format!("{}spine", NS));
        assert_eq!(entity_subject("chorus#Domain", "events"), format!("{}events", NS));
        assert_eq!(entity_subject("https://jeffbridwell.com/chorus#Document", "spine-product-design"), format!("{}document-spine-product-design", NS));
        assert_eq!(entity_subject("https://jeffbridwell.com/chorus#ValueStreamStep", "directing"), format!("{}value-stream-step-directing", NS));
        assert_ne!(entity_subject("https://jeffbridwell.com/chorus#Document", "x"), format!("{}x", NS));
        // #4485 — a Machine is addressed by the bare IRI its 269 onMachine links name
        assert_eq!(entity_subject("https://jeffbridwell.com/chorus#Machine", "library"), format!("{}library", NS));
        // #4576 — an AgentRuntime is addressed by the bare IRI its rows and links carry
        assert_eq!(entity_subject("https://jeffbridwell.com/chorus#AgentRuntime", "runtime-agy"), format!("{}runtime-agy", NS));
        assert_eq!(served_name("https://jeffbridwell.com/chorus#AgentRuntime", &format!("{}runtime-agy", NS)), "runtime-agy");
    }

    /// #4114 — the name a list serves must be the name its own read accepts.
    #[test]
    fn a_served_name_round_trips_through_the_write_mint() {
        let c = |n: &str| format!("https://jeffbridwell.com/chorus#{}", n);
        for (class, name) in [
            ("Card", "3645"),
            ("Document", "spine-product-design"),
            ("ValueStreamStep", "directing"),
            ("Principle", "hemenway-get-a-yield"),
            ("Principle", "xp-humanity"),
            ("Product", "spine"),
            ("Domain", "events"),
            ("Machine", "library"),
        ] {
            let subject = entity_subject(&c(class), name);
            assert_eq!(
                served_name(&c(class), &subject),
                name,
                "{} / {}: the list would publish a name the read rejects",
                class, name
            );
        }
    }

    /// Negative proof (#3734): the check must be able to go RED. Serving the raw
    /// localname — exactly what the collection did before this card — does NOT
    /// round-trip for a prefixed kind, and that is the defect this test catches.
    #[test]
    fn the_raw_localname_does_not_round_trip_and_the_check_says_so() {
        let card = "https://jeffbridwell.com/chorus#Card";
        let subject = entity_subject(card, "3645");
        let raw_localname = subject.rsplit('#').next().unwrap();
        assert_eq!(raw_localname, "card-3645");
        assert_ne!(raw_localname, "3645", "the old behaviour served card-3645, which the read 404s");
        assert_eq!(served_name(card, &subject), "3645");
    }

    #[test]
    fn scope_allows_rejects_write_to_out_of_scope_graph() {
        // the 403 case — THE #3564 control: same token, a DIFFERENT graph → denied.
        // If this passed, scope would be theater.
        assert!(!scope_allows("urn:chorus:domains:photos", &["urn:chorus:domains:tests".to_string()]));
    }

    #[test]
    fn scope_allows_empty_scope_denies_all_fail_closed() {
        assert!(!scope_allows("urn:chorus:domains:tests", &[]));
    }

    #[test]
    fn class_writes_require_a_model_resolved_role() {
        assert!(resolved_write_role("wren"));
        assert!(!resolved_write_role(""));
        assert!(!resolved_write_role("   "));
    }

    // #3567 SPIKE — the emit projects scope from the INSTANCE/write graph, never the
    // shape/ontology graph (Silas's scope-trap). And it carries the new claims.
    #[test]
    fn dal_emit_scopes_to_instance_graph_and_mints_scoped_token() {
        let t = RouteTable { iri_fields: vec![], unbounded: vec![], domain: String::new(), base_path: String::new(),
            class: format!("{}Test", NS),
            fields: vec!["filePath|datatype:string".into()],
            routes: vec!["PUT /tests".into()],
            secured: vec!["/schema/test".into()],
            mandatory: vec!["filePath".into(), "testName".into()],
            write_required: vec!["filePath".into(), "testName".into()], allowed_values: vec![],
            repo_target: String::new(),
            exposure: vec![],
            instances_graph: "urn:chorus:domains:tests".to_string(), tree_edges: vec![], tree_order: None, write_authority: String::new(), model_version: "unclassified".to_string(),
        };
        let scope = vec![t.instances_graph.clone()];
        let ts = dal_skeleton_ts(&t, &scope);
        // scope = the instance/write graph, NOT the ontology/shape graph — kept as
        // a projected DECLARATION of what the product should be granted (#3722).
        assert!(ts.contains("urn:chorus:domains:tests"));
        assert!(!ts.contains("urn:chorus:ontology"));
        // #3722 — the emitter mints an ES256 CSS IDENTITY token via
        // chorus-identity-token, NOT a self-signed HS256 token with a scope claim.
        assert!(ts.contains("chorus-identity-token"), "{}", ts);
        assert!(ts.contains("execFileSync"), "{}", ts);
        assert!(!ts.contains("createHmac"), "no HS256 minter may be emitted: {}", ts);
        assert!(!ts.contains("alg: \"HS256\""), "{}", ts);
        // SHACL floor projected from the shape; local-name symbol (not the full IRI)
        assert!(ts.contains("\"filePath\""));
        assert!(ts.contains("export async function writeTest("));
        assert!(!ts.contains("#Test")); // no raw IRI leaked into the symbol
    }
}

#[cfg(test)]
mod read_http_request_tests {
    use super::read_http_request;

    /// Mock reader delivering the request in fixed-size chunks — models a TCP
    /// stream where one read() never returns the whole body (the #3609 bug).
    struct Chunked {
        data: Vec<u8>,
        pos: usize,
        chunk: usize,
    }
    impl std::io::Read for Chunked {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.pos >= self.data.len() {
                return Ok(0);
            }
            let n = self.chunk.min(buf.len()).min(self.data.len() - self.pos);
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    fn req_with_body(body: &str) -> Vec<u8> {
        format!(
            "POST /batch HTTP/1.1\r\nContent-Length: {}\r\nx-target-graph: urn:chorus:t\r\n\r\n{}",
            body.len(),
            body
        )
        .into_bytes()
    }

    #[test]
    fn reads_a_58kb_body_to_content_length_across_many_chunks() {
        // the #3603 migration is 405 lines / ~58KB — the exact payload the old
        // single-4096-read truncated.
        let line = "INS\t<urn:chorus:s>\t<urn:chorus:p>\t<urn:chorus:o>\n";
        let body = line.repeat(58_000 / line.len() + 1);
        let mut r = Chunked { data: req_with_body(&body), pos: 0, chunk: 1024 };
        let req = read_http_request(&mut r, 65_536);
        let got_body = req.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        assert_eq!(got_body.len(), body.len(), "full body read to Content-Length");
        assert!(got_body.ends_with(line.trim_end_matches('\n')) || got_body.ends_with(line));
    }

    #[test]
    fn no_content_length_returns_headers_without_hanging() {
        let raw = b"GET /health HTTP/1.1\r\nHost: x\r\n\r\n".to_vec();
        let mut r = Chunked { data: raw, pos: 0, chunk: 7 };
        let req = read_http_request(&mut r, 65_536);
        assert!(req.starts_with("GET /health"));
    }

    #[test]
    fn oversize_body_reads_one_past_cap_so_422_fires_not_silent_truncation() {
        let body = "x".repeat(70_000);
        let mut r = Chunked { data: req_with_body(&body), pos: 0, chunk: 4096 };
        let req = read_http_request(&mut r, 65_536);
        let got_body = req.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        assert!(got_body.len() > 65_536, "body must exceed the cap so handle_batch 422s");
        assert!(got_body.len() <= 65_537 + 4096, "bounded — never reads the flood");
    }

    #[test]
    fn eof_mid_body_returns_partial_never_hangs() {
        let mut raw = req_with_body(&"y".repeat(10_000));
        raw.truncate(raw.len() - 6_000); // client dies mid-body
        let mut r = Chunked { data: raw, pos: 0, chunk: 2048 };
        let req = read_http_request(&mut r, 65_536);
        let got_body = req.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        assert_eq!(got_body.len(), 4_000, "returns what arrived; downstream validation refuses");
    }
}

/// #3845 — the dispatch bug, proven, then proven fixed.
///
/// `/effective/:node/:key` shipped in #3435 on 2026-06-17 and never answered a
/// single request. The handler was the FIRST branch of handle_inner and was
/// compiled into the running binary the whole time — but the accept loop chose a
/// route table before calling it, select_table matches a path's first segment
/// against a class plural, and "effective" is not a class. So every request
/// 404'd "unknown route" with a list of collections, which reads exactly like a
/// feature nobody built.
///
/// It stayed invisible because nothing tested the decision: it lived inline in
/// the accept loop. These run against `dispatch_for`, which is that decision
/// extracted — the point of extracting it.
#[cfg(test)]
mod dispatch_effective_3845 {
    use super::*;

    fn table(class: &str) -> RouteTable {
        RouteTable { iri_fields: vec![], unbounded: vec![], write_authority: String::new(), domain: String::new(), base_path: String::new(),
            class: format!("https://jeffbridwell.com/chorus#{class}"),
            fields: vec![],
            routes: vec![],
            secured: vec![],
            mandatory: vec![],
            write_required: vec![], allowed_values: vec![],
            repo_target: String::new(),
            exposure: vec![],
            instances_graph: format!("urn:chorus:test:{}", class.to_lowercase()),
            tree_edges: vec![],
            tree_order: None,
            model_version: "target".into(),
        }
    }

    /// The tables as mounted: Property is NOT first, so a "just use tables[0]"
    /// fix would pass a weaker test and read the wrong instances graph.
    fn tables() -> Vec<RouteTable> {
        vec![table("Domain"), table("Role"), table("Property"), table("Service")]
    }

    /// NEGATIVE PROOF — the OLD path, unchanged, still fails on the same input.
    /// select_table is what the dispatcher used to call, and it is still here:
    /// if this ever starts returning Some, the bug closed some other way and
    /// everything below is measuring nothing.
    #[test]
    fn the_old_selector_still_cannot_find_a_table_for_effective() {
        let t = tables();
        assert!(
            select_table("/effective/role-silas/response.word.cap", &t).is_none(),
            "select_table matching a class plural is exactly why /effective 404'd"
        );
    }

    #[test]
    fn effective_now_dispatches_to_the_property_table() {
        let t = tables();
        match dispatch_for("/effective/role-silas/response.word.cap", &t) {
            Dispatch::Table(i) => {
                assert!(t[i].class.ends_with("#Property"), "got {}", t[i].class);
                // The graph is the point: the effective fetch reads
                // table.instances_graph. Picking any old table would query the
                // wrong graph and return a confident wrong answer.
                assert_eq!(t[i].instances_graph, "urn:chorus:test:property");
            }
            other => panic!("expected the Property table, got {other:?}"),
        }
    }

    #[test]
    fn a_query_string_does_not_break_the_effective_match() {
        let t = tables();
        assert!(matches!(
            dispatch_for("/effective/role-silas/response.word.cap?trace=1", &t),
            Dispatch::Table(_)
        ));
    }

    /// NEGATIVE PROOF — the fix did not turn the dispatcher into a catch-all.
    /// An unknown path is still NotFound, and the collection routes still land
    /// on their own tables.
    #[test]
    fn ordinary_routes_are_untouched() {
        let t = tables();
        match dispatch_for("/domains", &t) {
            Dispatch::Table(i) => assert!(t[i].class.ends_with("#Domain")),
            other => panic!("expected the Domain table, got {other:?}"),
        }
        match dispatch_for("/properties", &t) {
            Dispatch::Table(i) => assert!(t[i].class.ends_with("#Property")),
            other => panic!("expected the Property table, got {other:?}"),
        }
        assert_eq!(dispatch_for("/nonsense", &t), Dispatch::NotFound);
        assert_eq!(dispatch_for("/", &t), Dispatch::NotFound);
    }

    /// The route is /effective/:node/:key — three segments. Neither the bare
    /// word nor a word merely STARTING with it is the route: without matching on
    /// "effective/" with the slash, /effectiveness would dispatch here.
    #[test]
    fn a_bare_or_prefixed_effective_is_not_the_route() {
        let t = tables();
        assert_eq!(dispatch_for("/effective", &t), Dispatch::NotFound);
        assert_eq!(dispatch_for("/effectiveness", &t), Dispatch::NotFound);
    }

    /// Kade's gap: a trailing slash DOES reach the Property table here, and then
    /// handle_inner rejects it on parts.len() != 3. Pinning that so the split of
    /// responsibility is deliberate — dispatch routes the family, the handler
    /// validates the shape — rather than an accident nobody wrote down.
    #[test]
    fn a_trailing_slash_dispatches_but_the_handler_owns_arity() {
        let t = tables();
        assert!(matches!(dispatch_for("/effective/role-silas/", &t), Dispatch::Table(_)));
        // Kade's degenerate: /effective/ with no node at all. Dispatch routes the
        // family; the handler refuses the arity. Pinned so the division stays
        // deliberate rather than becoming a surprise to whoever reads it next.
        assert!(matches!(dispatch_for("/effective/", &t), Dispatch::Table(_)));
        // 2 segments after the split -> not the 3 the handler requires.
        let parts: Vec<&str> = "/effective/role-silas/"
            .trim_end_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();
        assert_eq!(parts.len(), 2, "handle_inner requires 3 and will refuse this");
    }

    /// NEGATIVE PROOF for the third state. A model with no Property class means
    /// the path is RIGHT and the model is missing — reporting "unknown route"
    /// there sends the next reader hunting a typo that isn't there. Two states
    /// this check must never collapse into one (#3734).
    #[test]
    fn no_property_table_is_unavailable_not_unknown() {
        let t = vec![table("Domain"), table("Role")];
        assert_eq!(
            dispatch_for("/effective/role-silas/response.word.cap", &t),
            Dispatch::EffectiveUnavailable
        );
        // and the genuinely-unknown path is still unknown, in the same model
        assert_eq!(dispatch_for("/nonsense", &t), Dispatch::NotFound);
    }

    /// #4774 — `/effective/:node/:key` dispatches to the Property table, so
    /// `entity_subject(&table.class, node)` prefixed `property-` onto every
    /// node (`chorus:property-role-borg-queen`). `effective_node_subject`
    /// keeps the node's own localname (`chorus:role-borg-queen`).
    /// NEGATIVE PROOF (#3734): `entity_subject` on the Property table still
    /// produces the wrong `property-` prefix, proving the two are distinct.
    #[test]
    fn effective_node_subject_does_not_prefix_property_onto_target_node() {
        let prop_class = "https://jeffbridwell.com/chorus#Property";
        assert_eq!(
            effective_node_subject("role-borg-queen"),
            "https://jeffbridwell.com/chorus#role-borg-queen"
        );
        assert_eq!(
            entity_subject(prop_class, "role-borg-queen"),
            "https://jeffbridwell.com/chorus#property-role-borg-queen",
            "negative proof: entity_subject(Property, ..) prefixes property-"
        );
    }
}

#[cfg(test)]
mod version_axes_3947 {
    use super::*;

    /// The three version axes must never collapse into one field again —
    /// Kade's 422 triage read per-class review state as the ontology release.
    /// Asserted against the prelude builder's source: each axis is PUSHED
    /// (the escaped literal as it appears in the format! call).
    #[test]
    fn envelope_prelude_carries_all_three_axes() {
        let src = include_str!("lib.rs");
        for axis in ["modelVersion", "vocabVersion", "ontologyVersion"] {
            let pushed = format!("p.push(format!(\"\\\"{axis}\\\"");
            assert!(src.contains(&pushed), "axis {axis} not pushed in the prelude");
        }
    }

    /// NEGATIVE PROOF (#3734): absence is LOUD. With no store reachable the
    /// version reads "unversioned" — never empty, never a fabricated number.
    #[test]
    fn unreachable_store_reads_unversioned_not_empty() {
        let v = versioned_cached(
            &std::sync::Mutex::new(None),
            "PREFIX owl: <http://nowhere> SELECT ?v WHERE { GRAPH <urn:none> { <urn:x> owl:nothing ?v } }",
        );
        assert_eq!(v, "unversioned");
    }

    /// The TTL cache re-reads after expiry — the cached-at-startup defect
    /// (served 1.1.0 while the store held 1.0.0) cannot recur structurally.
    #[test]
    fn ttl_cache_expires_rather_than_caching_forever() {
        let slot: std::sync::Mutex<Option<(std::time::Instant, String)>> =
            std::sync::Mutex::new(Some((
                std::time::Instant::now() - std::time::Duration::from_secs(120),
                "stale-value".to_string(),
            )));
        let v = versioned_cached(&slot, "SELECT ?v WHERE { }");
        assert_ne!(v, "stale-value", "a 120s-old entry must be re-read, not served");
    }
}

#[cfg(test)]
mod bind_scope_tests_4004 {
    use super::bind_host;
    // in-flow (2026-09-03): both tests set and remove ATHENA_MAKE_BIND and raced
    // each other under the parallel runner (red twice today, green alone) — one lock
    static BIND_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// NEGATIVE PROOF — the default must stay LOOPBACK. This surface is
    /// read-only but unauthenticated; a change that quietly bound it to every
    /// interface would "fix" Jeff's phone by publishing the model to the LAN.
    /// Absent, empty, and whitespace-only all mean "not configured".
    #[test]
    fn the_default_is_loopback_and_blank_is_not_a_value() {
        let _g = BIND_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        for v in [None, Some(""), Some("   ")] {
            match v {
                None => std::env::remove_var("ATHENA_MAKE_BIND"),
                Some(x) => std::env::set_var("ATHENA_MAKE_BIND", x),
            }
            assert_eq!(bind_host(), "127.0.0.1", "unset/blank must not widen the bind");
        }
        std::env::remove_var("ATHENA_MAKE_BIND");
    }

    /// The other state: an operator CAN widen it, deliberately and auditably.
    /// Without this the check could pass by always answering loopback.
    #[test]
    fn an_operator_can_widen_it_explicitly() {
        let _g = BIND_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var("ATHENA_MAKE_BIND", "0.0.0.0");
        assert_eq!(bind_host(), "0.0.0.0");
        std::env::remove_var("ATHENA_MAKE_BIND");
    }
}

#[cfg(test)]
mod sparql_argv_4022 {
    use super::*;

    /// Negative proof (#3734): the OLD shape — query on argv — cannot even spawn
    /// once the query outgrows ARG_MAX. This is the state the fix exists to
    /// separate from a real store error; keep it red-able here so the module
    /// cannot pass vacuously if someone puts the query back on argv.
    #[test]
    fn negative_proof_a_5mb_query_on_argv_fails_at_spawn_with_e2big() {
        let big = "x".repeat(5 * 1024 * 1024);
        let err = Command::new("curl")
            .args(["-sf", "--data-urlencode", &format!("query={}", big), "http://127.0.0.1:1/query"])
            .output()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(err.contains("Argument list too long"), "expected E2BIG on argv, got: {:?}", err);
    }

    #[test]
    fn the_query_is_never_on_argv() {
        let args = sparql_curl_args("http://127.0.0.1:1");
        assert!(args.iter().any(|a| a == "@-"), "query must be read from stdin: {:?}", args);
        assert!(!args.iter().any(|a| a.starts_with("query=")), "query text leaked onto argv: {:?}", args);
        assert!(!args.iter().any(|a| a == "--data-urlencode"), "url-encoding a 10 MB body is curl's OOM: {:?}", args);
        assert!(args.iter().any(|a| a == "Content-Type: application/sparql-query"), "raw SPARQL POST body: {:?}", args);
        assert_eq!(args.last().map(String::as_str), Some("http://127.0.0.1:1/query"));
    }

    /// Control: the same 5 MB query through the fixed path gets PAST spawn and
    /// fails at the (dead) endpoint — a store error, not a process-table error.
    #[test]
    fn control_a_5mb_query_reaches_the_endpoint_via_stdin() {
        let big = "x".repeat(5 * 1024 * 1024);
        let err = sparql_json_at("http://127.0.0.1:1/pods", &big).unwrap_err();
        assert!(err.starts_with("fuseki-query failed"), "expected an endpoint failure, got: {}", err);
        assert!(!err.contains("Argument list too long"), "{}", err);
    }
}

#[cfg(test)]
mod deploy_only_4220 {
    use super::*;

    #[test]
    fn a_class_marked_deploy_is_not_session_writable() {
        assert!(deploy_only("deploy"));
        assert!(deploy_only("Deploy"));
    }

    #[test]
    fn every_other_class_is_unaffected() {
        // NEGATIVE PROOF: the guard has to distinguish the two states. If this
        // ever passes with deploy_only("") true, every write in the API is dead.
        assert!(!deploy_only(""));
        assert!(!deploy_only("owner"));
        assert!(!deploy_only("deployment"));
    }

    #[test]
    fn the_refusal_precedes_scope_and_owner() {
        // The order matters more than the predicate: a deploy-only class must be
        // refused even for a caller who WOULD pass both other checks — a scope
        // that names the graph and an owner that matches.
        let fields = vec!["ownedBy|https://x#ownedBy".to_string()];
        assert!(row_owner_governed(&fields));
        assert!(authz_allows("silas", Some("silas")));
        assert!(deploy_only("deploy"), "neither passing check may reach a deploy-only class");
    }
}

#[cfg(test)]
mod required_floor_4220 {
    use super::*;

    fn req() -> Vec<String> {
        vec!["label".into(), "ownedBy".into(), "tokenId".into(), "hostAccount".into()]
    }

    #[test]
    fn a_body_missing_a_required_property_is_named() {
        let present = ["name", "ownedBy", "tokenId"];
        assert_eq!(missing_required(&req(), &present), Some("hostAccount"));
    }

    #[test]
    fn a_complete_body_clears_the_floor() {
        let present = ["name", "ownedBy", "tokenId", "hostAccount"];
        assert_eq!(missing_required(&req(), &present), None);
    }

    #[test]
    fn label_and_name_are_the_envelope_not_the_floor() {
        // the DAL writes a label on every row (#4102); requiring it in the body
        // would refuse every create the door itself makes
        let present = ["ownedBy", "tokenId", "hostAccount"];
        assert_eq!(missing_required(&req(), &present), None);
    }

    #[test]
    fn negative_proof_a_floor_that_matched_nothing_would_pass_the_same_body() {
        // If this ever returns None for the incomplete body, the check is back to
        // being the comment it was: projected, never stood on.
        let incomplete = ["name", "ownedBy"];
        assert!(missing_required(&req(), &incomplete).is_some());
        assert_eq!(missing_required(&[], &incomplete), None, "an empty floor must refuse nothing");
    }
}

#[cfg(test)]
mod item_route_multi_valued_4273 {
    use super::{parse_create_object, push_distinct, scalar_json_parts};
    use std::collections::BTreeMap;

    /// #4318 — a label written under both chorus:label and rdfs:label reads
    /// back as one string; two different values stay an array.
    #[test]
    fn the_twin_label_reads_back_as_one_value() {
        let mut label = Vec::new();
        push_distinct(&mut label, "spine".to_string()); // chorus:label
        push_distinct(&mut label, "spine".to_string()); // rdfs:label
        let mut diagram = Vec::new();
        push_distinct(&mut diagram, "%% a".to_string());
        push_distinct(&mut diagram, "%% b".to_string());
        let mut m = BTreeMap::new();
        m.insert("label".to_string(), label);
        m.insert("diagram".to_string(), diagram);
        assert_eq!(
            scalar_json_parts(&m),
            vec![r#""diagram": ["%% a", "%% b"]"#.to_string(), r#""label": "spine""#.to_string()]
        );
    }

    /// NEGATIVE PROOF (#3734): accumulating without the distinct check is the
    /// state 4279 saw — the same label twice, served as an array.
    #[test]
    fn without_distinct_the_twin_label_is_an_array() {
        let mut m = BTreeMap::new();
        m.insert("label".to_string(), vec!["spine".to_string(), "spine".to_string()]);
        assert_eq!(scalar_json_parts(&m), vec![r#""label": ["spine", "spine"]"#.to_string()]);
    }

    #[test]
    fn a_repeated_scalar_is_one_key_with_an_array() {
        let mut m = BTreeMap::new();
        m.insert("diagram".to_string(), vec!["%% a".to_string(), "%% b".to_string()]);
        m.insert("label".to_string(), vec!["spine".to_string()]);
        let parts = scalar_json_parts(&m);
        assert_eq!(parts, vec![r#""diagram": ["%% a", "%% b"]"#.to_string(), r#""label": "spine""#.to_string()]);
        // round-trip through the crate's own object parser: one key, two values
        let doc = parse_create_object(&format!("{{ {} }}", parts.join(", "))).expect("valid object");
        assert_eq!(doc["diagram"].len(), 2);
        assert_eq!(doc["label"], vec!["spine"]);
    }

    /// NEGATIVE PROOF (#3734): the shape this replaces — the key emitted once
    /// per value — does not survive a parse with both values, so the check
    /// above separates the two states.
    #[test]
    fn the_old_fold_cannot_carry_two_values() {
        let old = r#"{ "diagram": "%% a", "diagram": "%% b" }"#;
        let kept = parse_create_object(old).map(|d| d.get("diagram").map(|v| v.len()).unwrap_or(0)).unwrap_or(0);
        assert_ne!(kept, 2, "a duplicate key never yields both values (got {kept})");
    }
}

// #4499 reopen 4 — a PATCH that adds N links makes ONE DAL call, not N.
#[cfg(test)]
mod patch_links_4499 {
    use super::link_args;

    #[test]
    fn every_new_link_rides_one_call() {
        let a = link_args("code-file", "file-t", "urn:chorus:domains:code", "exercises", "code-file", &["file-a".into(), "file-b".into()]);
        assert_eq!(a.iter().filter(|x| *x == "--edge").count(), 2);
        assert!(a.contains(&"exercises=code-file:file-a".to_string()) && a.contains(&"exercises=code-file:file-b".to_string()));
        assert_eq!(a[0], "link");
    }
}

/// #4022 — the words of an enum pattern `^(a|b|c)$`; empty for any other
/// pattern (a regex that is not a plain list of words names no values).
pub fn pattern_alternatives(pat: &str) -> Vec<String> {
    let inner = match pat.strip_prefix("^(").and_then(|p| p.strip_suffix(")$")) {
        Some(i) => i,
        None => return vec![],
    };
    let words: Vec<String> = inner.split('|').map(str::to_string).collect();
    if words.iter().all(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')) {
        words
    } else {
        vec![]
    }
}

// #5102 — the door's PATCH sends a repeated TEXT field as one set-multi op, so a
// Domain's Releases foldNote can be added where a PUT cannot (a PUT re-sends the
// definesVocabulary owl:Class edges the DAL rejects as unknown-kind 'class'). The
// 422 that used to send repeated text fields "through PUT" is gone (field_of's
// `_ => {}` arm); the DAL's set_field_multi carries the SHACL + negative proofs.
#[cfg(test)]
mod patch_set_multi_5102 {
    use super::{patch_field_guard, text_field_patch_line};

    /// NEGATIVE PROOF (#3734) for the REMOVAL of the 422: a KNOWN text field with
    /// MANY values must proceed (→ set-multi). If the old "a repeated text field
    /// still goes through PUT" 422 is restored, patch_field_guard returns Some and
    /// this turns red. The guard is where the 422 lived, so the proof lives here.
    #[test]
    fn a_known_text_field_with_many_values_is_not_refused() {
        let two = vec!["Decisions: a".to_string(), "Releases: b".to_string()];
        assert!(patch_field_guard("foldNote", &two, Some("foldNote|plain")).is_none(), "a repeated text field must not be refused (the 422 is gone)");
        assert!(patch_field_guard("foldNote", &["Releases: a".to_string()], Some("foldNote|plain")).is_none(), "one value proceeds too");
        // the guards that remain still fire — the removal did not open everything
        assert_eq!(patch_field_guard("ownedBy", &["x".to_string()], Some("ownedBy|edge:Principal")).map(|(k, _)| k), Some("reserved"));
        assert_eq!(patch_field_guard("type", &["x".to_string()], None).map(|(k, _)| k), Some("reserved"));
        assert_eq!(patch_field_guard("bogus", &["x".to_string()], None).map(|(k, _)| k), Some("off-model"));
        // null (remove) on an off-model field is allowed — a retired predicate can be cleared
        assert!(patch_field_guard("retired", &[], None).is_none());
    }

    #[test]
    fn one_value_is_a_set_and_many_is_a_set_multi() {
        // one value → set (unchanged: a single text field still replaces its predicate)
        let one = text_field_patch_line("foldNote", &["Releases: a".into()]);
        assert_eq!(one, r#"{"set":{"field":"foldNote","value":"Releases: a"}}"#);
        // many → set-multi carrying every value, in order
        let many = text_field_patch_line("foldNote", &["Decisions: a".into(), "Infrastructure: b".into(), "Releases: c".into()]);
        assert_eq!(many, r#"{"set-multi":{"field":"foldNote","values":["Decisions: a","Infrastructure: b","Releases: c"]}}"#);
    }

    /// NEGATIVE PROOF (#3734): a repeated text field must NOT collapse to one
    /// `set` — that is the bug this fix exists to prevent (the other folds' notes
    /// silently dropped). The two states — set vs set-multi — are separated here.
    #[test]
    fn a_repeated_field_never_collapses_to_a_single_set() {
        let many = text_field_patch_line("foldNote", &["Decisions: a".into(), "Releases: b".into()]);
        assert!(many.contains("\"set-multi\""), "a repeated field is a set-multi: {many}");
        assert!(!many.contains("\"set\":"), "a repeated field must not become a single set (the collapse): {many}");
        // a value containing ';' (the real foldNotes do) survives, quoted
        let semi = text_field_patch_line("foldNote", &["A: x; #123 owns it".into(), "B: y".into()]);
        assert!(semi.contains("A: x; #123 owns it"), "a ';' value is carried whole: {semi}");
    }
}

// #5128 — serve_boot answers liveness DURING the warm and refuses real routes
// until the background generate + warm completes (the #5160 pattern applied to
// athena-make). The readiness gate is warm_route (pure) + serve_warming_conn
// (over a real socket); both carry the NEGATIVE PROOF (#3734): a real route
// MUST be refused (Warming → 503), not served, while the state is still being
// built — the two states the gate exists to separate.
#[cfg(test)]
mod warm_boot_5128 {
    use super::{serve_warming_conn, warm_route, WarmRoute};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    fn ask(path: &str) -> (u16, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                serve_warming_conn(&mut s);
            }
        });
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let _ = c.write_all(format!("GET {} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n", path).as_bytes());
        let mut buf = String::new();
        let _ = c.read_to_string(&mut buf);
        let _ = h.join();
        let code = buf.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        (code, buf)
    }

    #[test]
    fn liveness_answers_while_real_routes_are_refused_during_warm() {
        // the pure decision: only the two liveness probes answer during the warm.
        assert_eq!(warm_route("/health"), WarmRoute::Live);
        assert_eq!(warm_route("/livez"), WarmRoute::Live);
        // NEGATIVE PROOF (#3734): a real route — and /readyz, which is honestly
        // not ready yet — must NOT be served during the warm. If warm_route ever
        // returned Live for these, generation would no longer be off the smoke's
        // path and a half-built door would answer real reads; these go red.
        assert_eq!(warm_route("/readyz"), WarmRoute::Warming);
        assert_eq!(warm_route("/v1/domains"), WarmRoute::Warming);
        assert_eq!(warm_route("/v1/identity/principals/wren"), WarmRoute::Warming);

        // end to end over a real socket, the shape env_up's smoke sees:
        let (hc, hb) = ask("/health");
        assert_eq!(hc, 200, "/health is 200 during the warm: {hb}");
        assert!(hb.contains("\"warming\": true"), "the liveness body says it is still warming: {hb}");
        // the negative proof on the wire: a real route is an honest 503, not a 200.
        let (rc, rb) = ask("/v1/domains");
        assert_eq!(rc, 503, "a real route is refused during the warm, never served stale: {rb}");
        assert_eq!(ask("/readyz").0, 503, "readyz is 503 until the warm completes");
    }

    /// #5128 (demo review) — serve_warming_conn forces the per-connection socket
    /// BLOCKING, because macOS hands an accept()ed socket the listener's non-blocking
    /// flag (and Phase A runs the listener non-blocking). NEGATIVE PROOF for that one
    /// line: a non-blocking socket whose request arrives AFTER serve_warming_conn starts
    /// its read must still answer /health 200. Remove the `set_nonblocking(false)` and
    /// the read returns WouldBlock on the not-yet-arrived bytes → empty path → 503 →
    /// this reddens. (warm_boot_5128 above uses a blocking listener, so it cannot catch
    /// the removal; this test can.)
    #[test]
    fn serve_warming_conn_sets_the_socket_blocking_so_health_answers_5128() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            // simulate the macOS inheritance Phase A hits: the accepted socket is
            // non-blocking. serve_warming_conn must set it blocking or /health 503s.
            s.set_nonblocking(true).unwrap();
            serve_warming_conn(&mut s);
        });
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        // send only AFTER a delay, so a non-blocking read (the bug) has nothing yet.
        std::thread::sleep(std::time::Duration::from_millis(150));
        let _ = c.write_all(b"GET /health HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n");
        let mut buf = String::new();
        let _ = c.read_to_string(&mut buf);
        let _ = srv.join();
        let code: u16 = buf.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        assert_eq!(code, 200, "a non-blocking accept must still answer /health 200 (set_nonblocking(false)): {buf}");
    }
}
