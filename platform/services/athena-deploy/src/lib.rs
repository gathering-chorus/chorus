// @domain: domains — placed by chorus-crawl's domain rules (#4538)
//! athena-deploy core — the Athena value-stream DEPLOY verb (model → live graph).
//!
//! Atomic-verb contract (peer of werk-*, ADR-032/037):
//! - Zero-dep std-only; curl/riot/chorus-log invoked as subprocesses.
//! - Idempotent: same TTL → same graph (delete-staged-subjects-then-insert).
//! - ADDITIVE per-domain: a deploy replaces only the deploying domain's OWN subjects;
//!   sibling domains + live-loaded instance data survive (fixes the #3540/#3496 clobber).
//! - Never a whole-graph COPY/clear (dodges #3496's NodeTableTRDF large-clear failure);
//!   stages via GSP POST, merges via one SPARQL transaction.
//! - Emits spine events athena.deployed / athena.deploy.failed.
//! - Exit 0 deployed+verified; 1 on any failure (thin main maps Result→exit code).

use std::path::Path;
use std::process::Command;

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}

/// The model SET to deploy: an explicit `TTL` override (single member) else the
/// default set (chorus.ttl + werk-domains.ttl). Pure — unit-tested.
// #4186 — the one home for the model predicate; `athena-deploy scope` prints them.
pub mod model_scope { include!("../../shared/model_scope.rs"); }
/// #4423 — data staging: Write-Audit-Publish for the model graphs.
pub mod staging;
/// #4515 — `--card <n>`: the card's werk and model change (shared with
/// athena-validate and athena-gen).
#[allow(dead_code)]
pub mod card_scope { include!("../../shared/card_scope.rs"); }
/// #4515 — what `athena-deploy [staging] --card <n>` loads, and the served check.
pub mod card;

/// `athena-deploy scope <root> <git range>` — list the model sources a diff
/// touched, one per line as `model|<path>`. Exit 0 with no lines when
/// the range carries none (#4432: there is no seed leg). Exit 2 when git cannot read the range (never a silent
/// empty: an unreadable range must not read as "nothing to deploy").
pub fn scope(root: &str, range: &str) -> Result<String, String> {
    // #4064 — a DELETED model file is not a source to validate or load: its
    // rows leave through the retirement ledger. Listing it made riot reject a
    // file that no longer exists and failed the land's whole model deploy, so
    // the ledger lines that were the point never ran (2026-10-01 15:40).
    let out = Command::new("git").args(["-C", root, "diff", "--name-only", "--diff-filter=d", range]).output()
        .map_err(|e| format!("scope: git: {e}"))?;
    if !out.status.success() {
        return Err(format!("scope: git diff --name-only {range} failed in {root}: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let diff = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<String> = model_scope::changed_model_sources(&diff).into_iter().map(|p| format!("model|{p}")).collect();
    Ok(lines.join("\n"))
}

/// #4195 — the verdict on a run's own legibility: `count` spine lines carry its trace,
/// `want` is the floor for the legs that ran. Pure; the negative proofs are the tests.
pub fn trace_verdict(trace: &str, count: usize, want: usize) -> Result<String, String> {
    if trace.trim().is_empty() { return Err("prove-trace: empty trace id — the run never minted one".into()); }
    if count < want {
        return Err(format!("prove-trace: {} event(s) on trace {} but {} leg(s) ran — a step ran without leaving a record; the run is unreconstructable from the spine", count, trace, want));
    }
    Ok(format!("traceable: {} event(s) on {} (floor {}) — the run can be replayed from the spine", count, trace, want))
}

/// `athena-deploy prove-trace <trace> <want> [--spine <path>]`: count the spine lines
/// that carry the trace (as `"trace":"…"`, `"trace_id":"…"` or `trace_id=…`) and refuse
/// below the floor. An unreadable spine is a refusal, never a skip.
pub fn prove_trace(trace: &str, want: usize, spine: &str) -> Result<String, String> {
    let (count, read) = count_trace_from_tail(trace, spine, 4 << 20, 512 << 20)?;
    trace_verdict(trace, count, want).map(|s| format!("{} ({} bytes read from the tail)", s, read))
}

/// #4177 — count the spine lines carrying `trace`, reading the file BACKWARDS in
/// `chunk`-byte pieces and stopping early: a run's events sit at the tail of the spine,
/// so once matches have been seen and three whole chunks pass with none, the run's
/// start is behind us. `cap` bounds the read no matter what. The whole-file read this
/// replaces took 12m50 on a 2.56 GB spine (2026-09-17 11:17). Returns (count, bytes read).
pub fn count_trace_from_tail(trace: &str, spine: &str, chunk: usize, cap: usize) -> Result<(usize, usize), String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(spine).map_err(|e| format!("prove-trace: spine {} not readable ({}) — this run left no legible record", spine, e))?;
    let len = f.metadata().map_err(|e| format!("prove-trace: {}", e))?.len() as usize;
    let needles = [format!("\"trace\":\"{}\"", trace), format!("\"trace_id\":\"{}\"", trace), format!("trace_id={}", trace)];
    let mut end = len; let mut count = 0usize; let mut read = 0usize; let mut carry: Vec<u8> = Vec::new();
    let mut seen_any = false; let mut empty_since_match = 0usize;
    while end > 0 && read < cap {
        let start = end.saturating_sub(chunk);
        let mut buf = vec![0u8; end - start];
        f.seek(SeekFrom::Start(start as u64)).map_err(|e| format!("prove-trace: {}", e))?;
        f.read_exact(&mut buf).map_err(|e| format!("prove-trace: {}", e))?;
        read += buf.len();
        buf.extend_from_slice(&carry);
        // the first line of this chunk may be cut; keep it as carry for the next (earlier) chunk
        let cut = if start > 0 { buf.iter().position(|&b| b == b'\n').map(|i| i + 1).unwrap_or(buf.len()) } else { 0 };
        let (head, body) = buf.split_at(cut);
        let text = String::from_utf8_lossy(body);
        let here = text.lines().filter(|l| needles.iter().any(|n| l.contains(n.as_str()))).count();
        count += here;
        if here > 0 { seen_any = true; empty_since_match = 0; } else if seen_any { empty_since_match += 1; }
        carry = head.to_vec();
        end = start;
        if seen_any && empty_since_match >= 3 { break; }
    }
    Ok((count, read))
}

pub fn model_set(root: &str, ttl_override: Option<String>) -> Vec<String> {
    match ttl_override {
        Some(t) if !t.is_empty() => vec![t],
        // #4229 — the FULL set the bash deploys, not the two-member stub. The
        // stub is how this verb came to load 2 files where the bash loads 28
        // into the ontology graph, and report success either way.
        _ => vec![
            format!("{root}/roles/silas/ontology/chorus.ttl"),
            format!("{root}/roles/kade/ontology/werk-domains.ttl"),
            format!("{root}/roles/wren/ontology/domains-wren-silas.ttl"),
            format!("{root}/roles/kade/ontology/domains-kade-3581.ttl"),
            format!("{root}/roles/silas/ontology/sensors-4405.ttl"), // #4405 reopen 4
            format!("{root}/roles/kade/ontology/domains-builds-decisions-rcas-4022.ttl"),
            format!("{root}/roles/silas/ontology/alerts-4085.ttl"),
            format!("{root}/roles/kade/ontology/alerts-grafana-4091.ttl"), // #4091 Alert fields + ToolInputs
            format!("{root}/roles/kade/ontology/toolchain-4091.ttl"), // #4091 Tool, ToolType, Framework
            format!("{root}/roles/wren/ontology/clearing-domains-3860.ttl"),
            format!("{root}/roles/wren/ontology/memory-4010.ttl"),
            format!("{root}/roles/wren/ontology/board-3654.ttl"),
            format!("{root}/roles/wren/ontology/priorities-3686.ttl"),
            format!("{root}/roles/wren/ontology/policies-4077.ttl"),
            format!("{root}/roles/silas/ontology/security-model-3618.ttl"),
            format!("{root}/roles/silas/ontology/security-3619-surfaces.ttl"),
            format!("{root}/roles/silas/ontology/security-3619-surfaces-cards.ttl"),
            format!("{root}/roles/silas/ontology/security-3619-surfaces-jobs.ttl"),
            format!("{root}/roles/silas/ontology/security-3619-surfaces-wave2.ttl"),
            format!("{root}/roles/silas/ontology/security-3619-surfaces-final.ttl"),
            format!("{root}/roles/silas/ontology/nostr-credential-shape-3691.ttl"),
            format!("{root}/roles/silas/ontology/session-4202.ttl"),
            format!("{root}/roles/silas/ontology/session-model-4302.ttl"),
            format!("{root}/roles/silas/ontology/graph-status-3733.ttl"),
            format!("{root}/roles/wren/ontology/principles-3749.ttl"),
            format!("{root}/roles/wren/ontology/values-shape-4006.ttl"),
            format!("{root}/roles/wren/ontology/decisions-5056.ttl"),  // #5056: the Decision model (Business / Architecture), drafted on #4464
            format!("{root}/roles/kade/ontology/practices-3754.ttl"),
            format!("{root}/designing/data/model-version.ttl"),
            format!("{root}/roles/kade/ontology/pipelines-4040.ttl"),
            format!("{root}/roles/wren/ontology/hats-4175.ttl"),
            format!("{root}/roles/wren/ontology/skills-4467.ttl"),
            format!("{root}/roles/wren/ontology/awareness-4018.ttl"),
            format!("{root}/roles/wren/ontology/product-design-4018.ttl"),
            format!("{root}/roles/wren/ontology/pulse-settings-4490.ttl"),  // #4490: pulse-api's settings as Property rows
            // #4576: the AgentRuntime class, its fields and shape. Outside the set, the
            // class never reached the store (prod: the shape and 0 triples of the class),
            // so identity's claim on it pointed at nothing a validator calls a class.
            format!("{root}/roles/silas/ontology/agent-runtimes-4444.ttl"),
            format!("{root}/roles/silas/ontology/core-shape-4576.ttl"),  // #4576: CoreShape + StampedByTheDal
            // #4576 reopen: Borg's shapes (Engine, Environment, Resource) live here, in the
            // one graph the door reads; outside the set they reached it only on a card load.
            format!("{root}/roles/silas/ontology/borg.ttl"),
        ],
    }
}

/// #3752 — one staged retirement, as the JSONL carries it. The verb that
/// stages these never touches the store; this is the write boundary.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Retirement {
    pub subject_domain: String,
    pub object_class: String,
    pub retire_subject: String,
    pub graph: String,
    pub retire_graph: String,
    pub retire_class: String,
    /// #4338 — merge this subject INTO `into`, within `graph`.
    pub merge_subject: String,
    pub into: String,
    /// #4716 — one statement, retired alone (no subject or class widening)
    pub triple_subject: String,
    pub triple_predicate: String,
    pub triple_object: String,
    /// #5002 AC4 — every instance row whose door name starts with this prefix, and the
    /// Version rows that name such a row, each kind under its own ceiling.
    pub retire_name_prefix: String,
    pub rows_ceiling: String,
    pub versions_ceiling: String,
    /// #5002 (code review) — the last day (YYYY-MM-DD, UTC) a name-prefix line may run. A staged
    /// line replays on every deploy; without an end it would become a standing sweep that
    /// deletes a running test's own probes. Required for this kind.
    pub until: String,
    pub status: String,
}

/// What a retirement line asks the deploy to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetireAction {
    /// #3788 — not `staged`. Until this existed every deploy re-executed every
    /// line, so `status` was decoration: ten entries fired as intended on
    /// 2026-08-06, the records were restored from backup, and seven fired
    /// AGAIN during that card's land, removing every person and agent from the
    /// allow-set the doors read. Only `staged` executes.
    Skip { status: String, target: String },
    /// One definesVocabulary triple, re-checked against the live served routes.
    Claim { domain: String, class: String, graph: String },
    /// Every triple of one subject.
    Subject { iri: String, graph: String },
    /// Every row of one class in one graph (#4187).
    Class { class: String, graph: String },
    /// A whole graph, backed up and verified first (#3732).
    WholeGraph { graph: String },
    /// #4338 — one duplicate folded into the real subject in one graph: every
    /// triple pointing at `from` points at `into`, then `from`'s own triples go.
    Merge { from: String, into: String, graph: String },
    /// #4716 — exactly one statement `<s> <p> <o>` (IRIs), in `graph`.
    Triple { s: String, p: String, o: String, graph: String },
    /// #5002 AC4 (Jeff 11-18 10:23; guards Silas 10:28/10:33) — instance rows whose door name
    /// starts with `prefix` (never in the ontology, security or provenance graphs), and the
    /// provenance Version rows whose ofRow names such a row. Refused above either ceiling.
    NamePrefix { prefix: String, rows_ceiling: String, versions_ceiling: String, until: String },
}

/// Read one JSONL line. `Ok(None)` is a blank line. A line that is present but
/// unreadable is an ERROR, never a skip: fail-closed, #3752. The bash pays for
/// this with a python subprocess per line and a \x1f separator, because TAB
/// collapsed empty fields and turned a claim entry into a subject retirement
/// of its own graph name on the first test run.
pub fn parse_retirement(line: &str) -> Result<Option<Retirement>, String> {
    let t = line.trim();
    if t.is_empty() {
        return Ok(None);
    }
    let field = |key: &str| -> Result<String, String> {
        let pat = format!("\"{key}\"");
        let Some(k) = t.find(&pat) else { return Ok(String::new()) };
        let rest = &t[k + pat.len()..];
        let Some(colon) = rest.find(':') else {
            return Err(format!("key {key:?} has no value"));
        };
        let after = rest[colon + 1..].trim_start();
        if !after.starts_with('"') {
            return Err(format!("key {key:?} is not a string"));
        }
        let body = &after[1..];
        let end = body.find('"').ok_or_else(|| format!("key {key:?} is unterminated"))?;
        Ok(body[..end].to_string())
    };
    if !t.starts_with('{') || !t.ends_with('}') {
        return Err("line is not a JSON object".to_string());
    }
    let status = field("status")?;
    Ok(Some(Retirement {
        subject_domain: field("subject_domain")?,
        object_class: field("object_class")?,
        retire_subject: field("retire_subject")?,
        graph: field("graph")?,
        retire_graph: field("retire_graph")?,
        retire_class: field("retire_class")?,
        merge_subject: field("merge_subject")?,
        into: field("into")?,
        triple_subject: field("triple_subject")?,
        triple_predicate: field("triple_predicate")?,
        triple_object: field("triple_object")?,
        retire_name_prefix: field("retire_name_prefix")?,
        rows_ceiling: field("rows_ceiling")?,
        versions_ceiling: field("versions_ceiling")?,
        until: field("until")?,
        status: if status.is_empty() { "staged".into() } else { status },
    }))
}

/// #4531 — what a source-deleted refusal tells the caller to do. It named
/// `athena-model retire-subject`, a command that does not exist (10-14, #4515's
/// land). A retirement is a staged line in the retirements file, carried by a
/// card's land like any other source change.
pub fn stage_retirement_hint(name: &str) -> String {
    format!(
        "  -> stage it: append a line to designing/schemas/model-retirements.jsonl in your card, e.g.\n     \
         {{\"retire_subject\": \"https://jeffbridwell.com/chorus#{name}\", \"reason\": \"<why>\", \"by\": \"<role>\", \"card\": \"<id>\", \"status\": \"staged\"}}\n     \
         then land the card; or restore the subject to its file if the removal was accidental."
    )
}

/// Decide what one entry does. Pure, so the #3788 lockout has a test.
pub fn retirement_action(r: &Retirement, default_graph: &str) -> RetireAction {
    if r.status != "staged" {
        let target = if !r.retire_subject.is_empty() {
            r.retire_subject.clone()
        } else if !r.merge_subject.is_empty() {
            r.merge_subject.clone()
        } else if !r.retire_graph.is_empty() {
            r.retire_graph.clone()
        } else if !r.retire_name_prefix.is_empty() {
            format!("name prefix {}", r.retire_name_prefix)
        } else {
            "claim".to_string()
        };
        return RetireAction::Skip { status: r.status.clone(), target };
    }
    let graph = if r.graph.is_empty() { default_graph.to_string() } else { r.graph.clone() };
    // #4716 — checked first: an entry that names any triple part is a triple
    // retirement, never widened into the subject or class forms below
    if !(r.triple_subject.is_empty() && r.triple_predicate.is_empty() && r.triple_object.is_empty()) {
        return RetireAction::Triple {
            s: r.triple_subject.clone(), p: r.triple_predicate.clone(), o: r.triple_object.clone(), graph,
        };
    }
    if !r.retire_name_prefix.is_empty() {
        return RetireAction::NamePrefix {
            prefix: r.retire_name_prefix.clone(),
            rows_ceiling: r.rows_ceiling.clone(),
            versions_ceiling: r.versions_ceiling.clone(),
            until: r.until.clone(),
        };
    }
    if !r.retire_graph.is_empty() {
        return RetireAction::WholeGraph { graph: r.retire_graph.clone() };
    }
    if !r.retire_class.is_empty() {
        return RetireAction::Class { class: r.retire_class.clone(), graph };
    }
    if !r.merge_subject.is_empty() {
        return RetireAction::Merge { from: r.merge_subject.clone(), into: r.into.clone(), graph };
    }
    if !r.retire_subject.is_empty() {
        return RetireAction::Subject { iri: r.retire_subject.clone(), graph };
    }
    RetireAction::Claim {
        domain: r.subject_domain.clone(),
        class: r.object_class.clone(),
        graph,
    }
}

/// #4064 — the count, backup and delete for retiring one subject, WITH the
/// blank nodes only it reaches through SHACL structure (sh:property, the
/// sh:or/and/xone/not lists, sh:in, rdf:first/rest, and #4757 the property paths:
/// sh:path and the inverse/alternative/zeroOrMore/oneOrMore/zeroOrOne paths, and a
/// property's rdfs:domain/range [ owl:unionOf ( … ) ] lists — both survived a retirement on
/// staging, athena runs 4 and 8). Retiring a shape by its
/// IRI alone left its property shapes behind as orphans — the deploy never
/// removes a dropped sh:property block (2026-09-20, #4250), and a retirement
/// that did the same would leave the ghosts it exists to clear.
/// #3752 reopen 1 — which of these subjects still have triples in `graph`, in
/// one query. The retirement replay used to ask each retired subject with its
/// own count + dump: 644 subjects, all long gone, were 26.4s of a 27.4s deploy.
pub fn subjects_present_query(graph: &str, iris: &[&str]) -> String {
    let values: Vec<String> = iris.iter().map(|i| format!("<{i}>")).collect();
    format!("SELECT DISTINCT ?s WHERE {{ VALUES ?s {{ {} }} GRAPH <{graph}> {{ ?s ?p ?o }} }}", values.join(" "))
}

/// The subjects a SELECT ?s answer names. None when the store did not answer
/// (no `bindings`): the caller then checks each subject itself, never reading an
/// unanswered query as "all absent".
pub fn subjects_from_answer(body: &str) -> Option<std::collections::BTreeSet<String>> {
    let b = body.find("\"bindings\"")?;
    let mut out = std::collections::BTreeSet::new();
    let mut rest = &body[b..];
    while let Some(v) = rest.find("\"value\"") {
        rest = &rest[v + 7..];
        let Some(q) = rest.find('"') else { break };
        let inner = &rest[q + 1..];
        let Some(end) = inner.find('"') else { break };
        out.insert(inner[..end].to_string());
        rest = &inner[end..];
    }
    Some(out)
}

/// #5002 AC4 — the graphs a name-prefix retirement never touches: the model, the
/// security rows (their owner takes them by hand), and provenance (only its Versions go,
/// by their own rule).
pub const CHORUS_NS: &str = "https://jeffbridwell.com/chorus#";

pub const NAME_PREFIX_EXCLUDED: [&str; 3] = ["urn:chorus:ontology", "urn:chorus:domains:security", "urn:chorus:domains:provenance"];

/// A prefix this kind accepts: lowercase door-name characters, ending in '-', at least
/// five long, so a stray "z" or "" can never widen into every row.
pub fn name_prefix_ok(prefix: &str) -> bool {
    prefix.len() >= 5 && prefix.ends_with('-')
        && prefix.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// #5002 AC4 — the WHERE body that binds ?g ?s: an instance row whose IRI local name is
/// exactly its class's door slug, '-', then the prefix (the door name starts with it;
/// a real row with the prefix mid-name never matches). Instance graphs only.
pub fn name_prefix_rows_where(prefix: &str) -> String {
    let excluded = NAME_PREFIX_EXCLUDED.iter().map(|g| format!("<{g}>")).collect::<Vec<_>>().join(", ");
    format!(
        "GRAPH ?g {{ ?s a ?cls }} \
         FILTER(STRSTARTS(STR(?g), \"urn:chorus:domains:\") && ?g NOT IN ({excluded})) \
         FILTER(STRSTARTS(STR(?cls), \"{CHORUS_NS}\") && ?cls != <{CHORUS_NS}Version>) \
         BIND(REPLACE(STR(?s), \"^{CHORUS_NS}\", \"\") AS ?ln) \
         BIND(LCASE(REPLACE(REPLACE(STR(?cls), \"^.*#\", \"\"), \"([a-z0-9])([A-Z])\", \"$1-$2\")) AS ?slug) \
         FILTER(STRSTARTS(?ln, CONCAT(?slug, \"-{prefix}\")))"
    )
}

/// The provenance Version rows whose ofRow ("<collection>/<door name>") names a row whose
/// door name starts with the prefix. Most such rows are gone (orphans), so the match is on
/// the name the Version records, not a link to a live row (Silas 10:33).
pub fn name_prefix_versions_where(prefix: &str) -> String {
    format!(
        "GRAPH <urn:chorus:domains:provenance> {{ ?v a <{CHORUS_NS}Version> ; <{CHORUS_NS}ofRow> ?or }} \
         FILTER(STRSTARTS(STRAFTER(STR(?or), \"/\"), \"{prefix}\"))"
    )
}

/// (subject count, triple count, construct, delete) for the rows, then the same for the
/// Versions. Subject counts are held to the ceilings; triple counts feed `guarded_delete`.
pub fn name_prefix_retirement_sparql(prefix: &str) -> [(String, String, String, String); 2] {
    let rows = name_prefix_rows_where(prefix);
    let vers = name_prefix_versions_where(prefix);
    [
        (
            format!("SELECT (COUNT(DISTINCT ?s) AS ?n) WHERE {{ {rows} }}"),
            format!("SELECT (COUNT(*) AS ?n) WHERE {{ {{ SELECT DISTINCT ?g ?s WHERE {{ {rows} }} }} GRAPH ?g {{ ?s ?p ?o }} }}"),
            format!("CONSTRUCT {{ ?s ?p ?o }} WHERE {{ {{ SELECT DISTINCT ?g ?s WHERE {{ {rows} }} }} GRAPH ?g {{ ?s ?p ?o }} }}"),
            format!("DELETE {{ GRAPH ?g {{ ?s ?p ?o }} }} WHERE {{ {{ SELECT DISTINCT ?g ?s WHERE {{ {rows} }} }} GRAPH ?g {{ ?s ?p ?o }} }}"),
        ),
        (
            format!("SELECT (COUNT(DISTINCT ?v) AS ?n) WHERE {{ {vers} }}"),
            format!("SELECT (COUNT(*) AS ?n) WHERE {{ {{ SELECT DISTINCT ?v WHERE {{ {vers} }} }} GRAPH <urn:chorus:domains:provenance> {{ ?v ?p ?o }} }}"),
            format!("CONSTRUCT {{ ?v ?p ?o }} WHERE {{ {{ SELECT DISTINCT ?v WHERE {{ {vers} }} }} GRAPH <urn:chorus:domains:provenance> {{ ?v ?p ?o }} }}"),
            format!("DELETE {{ GRAPH <urn:chorus:domains:provenance> {{ ?v ?p ?o }} }} WHERE {{ {{ SELECT DISTINCT ?v WHERE {{ {vers} }} }} GRAPH <urn:chorus:domains:provenance> {{ ?v ?p ?o }} }}"),
        ),
    ]
}

/// Edges into the matched rows from subjects that are not themselves matched (rdf:type
/// aside): deleting the rows would leave them dangling, so any one refuses.
pub fn name_prefix_inbound_query(prefix: &str) -> String {
    let rows = name_prefix_rows_where(prefix);
    format!(
        "SELECT (COUNT(*) AS ?n) WHERE {{ {{ SELECT DISTINCT ?s WHERE {{ {rows} }} }} GRAPH ?g2 {{ ?x ?p ?s }} \
         FILTER(?p != <http://www.w3.org/1999/02/22-rdf-syntax-ns#type> && ?x != ?s) \
         FILTER NOT EXISTS {{ {{ SELECT DISTINCT (?s AS ?x) WHERE {{ {rows} }} }} }} }}"
    )
}

/// #5002 — may a name-prefix line still run on `today` (YYYY-MM-DD)? A missing or malformed
/// `until` refuses (fail-closed); past it, the line is spent and does nothing.
pub fn name_prefix_window(until: &str, today: &str) -> Result<bool, String> {
    let ok = |d: &str| d.len() == 10 && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-'
        && d.chars().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit());
    if !ok(until) { return Err(format!("name-prefix-until-missing-or-malformed:{until}")); }
    // an unreadable clock ("" sorts before every date) must never read as "still in window" (Silas 15:42)
    if !ok(today) { return Err(format!("name-prefix-today-unreadable:{today}")); }
    Ok(today <= until)
}

/// The ceiling check: None = within it; Some(reason) = refuse. An unreadable ceiling and an
/// unanswered count both refuse (fail-closed); a count at the ceiling passes.
pub fn ceiling_refusal(kind: &str, count: Option<usize>, ceiling: &str) -> Option<String> {
    let Ok(max) = ceiling.trim().parse::<usize>() else {
        return Some(format!("name-prefix-{kind}-ceiling-missing"));
    };
    match count {
        None => Some(format!("name-prefix-{kind}-count-unanswered")),
        Some(n) if n > max => Some(format!("name-prefix-{kind}-over-ceiling:{n}>{max}")),
        Some(_) => None,
    }
}

pub fn subject_retirement_sparql(iri: &str, graph: &str) -> (String, String, String) {
    const SH: &str = "http://www.w3.org/ns/shacl#";
    const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
    const RDFS: &str = "http://www.w3.org/2000/01/rdf-schema#";
    const OWL: &str = "http://www.w3.org/2002/07/owl#";
    // #4757 — rdfs:domain/range are a FIRST hop only: a shape's sh:path lands on a property
    // IRI, and a domain hop after it would walk into that property's own domain list (and
    // the guard below would then see every shape naming the property as a second owner:
    // athena run 10 kept onCard's Turn∪Note union because TurnShape "reached" it).
    let structural = format!(
        "<{SH}property>|<{SH}or>|<{SH}and>|<{SH}xone>|<{SH}not>|<{SH}in>|<{RDF}first>|<{RDF}rest>\
         |<{SH}path>|<{SH}inversePath>|<{SH}alternativePath>|<{SH}zeroOrMorePath>|<{SH}oneOrMorePath>|<{SH}zeroOrOnePath>\
         |<{OWL}unionOf>|<{OWL}intersectionOf>"
    );
    let path = format!("(<{RDFS}domain>|<{RDFS}range>|{structural})/({structural})*");
    // #4579 reopen 2 — a blank node another named subject also reaches (CoreShape's
    // flattened property nodes, shared by every shape that uses it) is not this
    // subject's to delete; deleting it emptied 77 shapes on 10-18.
    let body = format!(
        "GRAPH <{graph}> {{ {{ BIND(<{iri}> AS ?s) <{iri}> ?p ?o }} UNION \
         {{ <{iri}> {path} ?s . FILTER(isBlank(?s)) ?s ?p ?o \
            FILTER NOT EXISTS {{ ?other {path} ?s . FILTER(isIRI(?other) && ?other != <{iri}>) }} }} }}"
    );
    (
        format!("SELECT (COUNT(*) AS ?n) WHERE {{ {body} }}"),
        format!("CONSTRUCT {{ ?s ?p ?o }} WHERE {{ {body} }}"),
        format!("DELETE {{ GRAPH <{graph}> {{ ?s ?p ?o }} }} WHERE {{ {body} }}"),
    )
}

/// #4338 — the count, backup and update that re-point every triple naming
/// `from` as its object to `into`, inside one graph. The backup is the old
/// triples; the update deletes them and inserts the re-pointed ones. Pure.
pub fn merge_refs_sparql(from: &str, into: &str, graph: &str) -> (String, String, String) {
    let body = format!("GRAPH <{graph}> {{ ?s ?p <{from}> }}");
    (
        format!("SELECT (COUNT(*) AS ?n) WHERE {{ {body} }}"),
        format!("CONSTRUCT {{ ?s ?p <{from}> }} WHERE {{ {body} }}"),
        format!("DELETE {{ GRAPH <{graph}> {{ ?s ?p <{from}> }} }} INSERT {{ GRAPH <{graph}> {{ ?s ?p <{into}> }} }} WHERE {{ {body} }}"),
    )
}

/// AC3 — may this delete proceed? Every delete path in the deploy unloads
/// first and REFUSES if the dump failed or landed short.
///
/// The bash applies this to whole-graph retirement only (#3732). Subject and
/// class retirement — the leg #4216's 226 rows went through — issue their
/// DELETE with no backup at all. One rule, all three.
///
/// `live` is what the store says is there; `dumped` is what the CONSTRUCT
/// actually wrote. Nothing live is idempotent, not an error: a retirement that
/// already ran has nothing to delete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteGuard {
    /// Nothing to delete — already retired.
    AlreadyAbsent,
    /// Backed up and verified; the delete may run.
    Proceed { backed_up: usize },
    /// Refuse, with the reason to put on the spine.
    Refuse(String),
}

pub fn delete_guard(live: Option<usize>, dumped: Option<usize>, target: &str) -> DeleteGuard {
    let Some(live) = live else {
        // The store did not answer the count. A blind delete is never allowed
        // — the same rule as a blind verify (#3726/#3732).
        return DeleteGuard::Refuse(format!(
            "could not count {target} — refusing a blind delete"
        ));
    };
    if live == 0 {
        return DeleteGuard::AlreadyAbsent;
    }
    let dumped = dumped.unwrap_or(0);
    if dumped < live {
        return DeleteGuard::Refuse(format!(
            "backup holds {dumped} line(s) for {live} live triple(s) in {target}; \
             no verified restore path, NOT deleting"
        ));
    }
    DeleteGuard::Proceed { backed_up: dumped }
}

/// The collection a class is served at, from its name. Pure.
pub fn route_for_class(class: &str) -> String {
    let c = class.trim().to_lowercase();
    match c.as_str() {
        "property" => "properties".to_string(),
        "propertykey" => "propertykeys".to_string(),
        _ if c.ends_with('y') => format!("{}ies", &c[..c.len() - 1]),
        _ => format!("{c}s"),
    }
}

/// Is that collection served RIGHT NOW, per athena-make's route list?
///
/// Matched anywhere in a collection path, never as a bare `/name`. Routes
/// carry a version and a domain — Credential is at `/v1/security/credentials`
/// and the discovery document holds no bare `/credentials` at all — so the old
/// needle could never match and no staged claim could be refused for being
/// served. The guard that exists to stop you retiring a live surface had gone
/// vacuous, and this suite was red about it from #4166 while it read as noise.
pub fn route_is_served(served_resp: &str, route: &str) -> bool {
    let needle = format!("/{route}\"");
    served_resp.match_indices(&needle).any(|(i, _)| {
        served_resp[..i].rfind('"').map(|q| !served_resp[q + 1..i].contains(' ')).unwrap_or(false)
    })
}

/// Did athena-make answer the route question at all? An unanswerable door must
/// never read as "nothing is served".
pub fn serve_check_answered(served_resp: &str) -> bool {
    served_resp.contains("\"served\"")
}

/// #4716 (Jeff 2026-10-24, option A) — the principal every model deploy writes
/// and signs as. Never DEPLOY_ROLE or CHORUS_ROLE: those are typed strings, and
/// "deploy" is one named writer the store can tell apart from the door.
pub fn deploy_principal() -> &'static str {
    "deploy"
}

/// #4080 — a bare run from INSIDE A WERK must not default to prod.
///
/// On 2026-09-03 a hand run from a werk wrote the live ontology graph because
/// these defaults are prod. The pipeline's env-up passes the werk store and the
/// canonical land runs from canonical; a role at a werk shell gets neither and
/// lands on prod silently. Refuse: name the store, or say canonical on purpose.
///
/// A test that names its own throwaway graph is not a prod write and passes —
/// only the LIVE graph is refused, or the guard would block every fixture and
/// be switched off. Pure: the four inputs are the whole decision.
pub fn werk_target_refused(
    in_werk: bool,
    fuseki_gsp_set: bool,
    deploy_target: Option<&str>,
    ontology_graph: &str,
) -> bool {
    in_werk
        && !fuseki_gsp_set
        && deploy_target != Some("canonical")
        && ontology_graph == "urn:chorus:ontology"
}

/// Is this path inside a werk?
pub fn path_in_werk(path: &str) -> bool {
    path.contains("/chorus-werk/")
}

/// #4029 — the blank-node cleanup, and it is the whole reason the graph grew.
///
/// The merge deletes a staged subject's OWN triples before re-inserting, but a
/// shape body is a blank-node tree (`sh:property [ … ]`) whose nodes get a
/// fresh identity on every load: nothing in staging ever matched the old ones,
/// so every deploy left the previous bodies behind and added new ones — 92
/// deploys, roughly +880 triples each, 5,230 to 77,770.
///
/// Two parts. First delete the blank-node trees hanging off staged subjects,
/// deepest first — a leaf must go before the node pointing at it, or the next
/// level's pattern no longer matches. Then sweep blank nodes nothing points
/// at: bodies orphaned by EARLIER deploys are unreachable from any subject, so
/// the walk cannot find them, and a blank node with no parent is garbage here
/// by definition. Six passes each, because removing a parent orphans children.
///
/// #4576 reopen — a node the staged shape only BORROWS through `sh:node` is not
/// its body: the flatten links every CoreShape user to CoreShape's own property
/// nodes, about 105 shapes to one pair, so walking into them from a user emptied
/// the name and description fields of every other user (2026-10-18, the #4544
/// land at 05:53 and 06:10). The owner's own deploy still cleans them, and the
/// flatten then drops the links left pointing at an emptied node.
pub fn bnode_cleanup(staging: &str, ontology: &str, depth: usize, sweeps: usize) -> String {
    cleanup(staging, ontology, depth, sweeps, true)
}

/// The #4029 walk without the borrowed-node guard: exists only so the negative
/// proof can show the break the guard prevents. Never called by a deploy.
pub fn bnode_cleanup_unguarded_for_proof(staging: &str, ontology: &str, depth: usize, sweeps: usize) -> String {
    cleanup(staging, ontology, depth, sweeps, false)
}

fn cleanup(staging: &str, ontology: &str, depth: usize, sweeps: usize, guard: bool) -> String {
    let borrowed = if guard {
        " FILTER NOT EXISTS { ?s <http://www.w3.org/ns/shacl#node>+ ?nn . ?nn <http://www.w3.org/ns/shacl#property> ?b1 }"
    } else {
        ""
    };
    let mut out = String::new();
    for d in (1..=depth).rev() {
        let mut chain = String::from("?s ?p0 ?b1 .");
        let mut filt = String::from("isBlank(?b1)");
        for i in 2..=d {
            chain.push_str(&format!(" ?b{} ?p{} ?b{} .", i - 1, i - 1, i));
            filt.push_str(&format!(" && isBlank(?b{i})"));
        }
        out.push_str(&format!(
            "DELETE {{ GRAPH <{ontology}> {{ ?b{d} ?pl ?ol }} }} WHERE {{ GRAPH <{staging}> \
             {{ ?s ?sp ?so }} GRAPH <{ontology}> {{ {chain} ?b{d} ?pl ?ol FILTER({filt}){borrowed} }} }} ; "
        ));
    }
    for _ in 0..sweeps {
        out.push_str(&format!(
            "DELETE {{ GRAPH <{ontology}> {{ ?ob ?op ?oo }} }} WHERE {{ GRAPH <{ontology}> \
             {{ ?ob ?op ?oo FILTER(isBlank(?ob)) FILTER NOT EXISTS {{ GRAPH <{ontology}> \
             {{ ?ox ?oy ?ob }} }} }} }} ; "
        ));
    }
    out
}

/// #3536 — RETIRE_ABSENT. Deploys never truncate by default.
///
/// "Stop truncating our data" (Jeff, 2026-06-30), after a deploy whose staging
/// lacked the 34 live domains retired every one of them — the 2026-06-26 wipe.
/// It is opt-in, and even opted in the empty-staging guard below is the last
/// backstop.
pub fn retire_absent_on(env_value: Option<&str>) -> bool {
    matches!(env_value.map(str::trim), Some("1"))
}

/// #3536 — the empty-staging guard. Retire DELETEs live domain subjects absent
/// from staging, so ZERO domains in staging would delete EVERY live domain.
///
/// A count against LIVE cannot be used: retiring N domains legitimately makes
/// staging = live − N, so "staging < live" wrongly blocks all retirement — TDD
/// caught that. The only safe question is whether staging has any domains at
/// all, and an unanswered count is a refusal, never a zero.
pub fn retire_guard_allows(staged_domains: Option<usize>) -> Result<(), String> {
    match staged_domains {
        None => Err(
            "REFUSING retire — could not count staging's domain subjects; \
             an unanswered count is not zero and not a licence to delete"
                .to_string(),
        ),
        Some(0) => Err(
            "REFUSING retire — staging has 0 domain subjects (empty/incomplete \
             staging would delete ALL live domains; #3536 guard)"
                .to_string(),
        ),
        Some(_) => Ok(()),
    }
}

/// #4125 — a subject deleted from source is NAMED, not silently kept.
///
/// The merge is per-subject additive: it deletes a STAGED subject's triples
/// and re-inserts them. A subject removed from a source file is never in
/// staging, so nothing touches it and it lives forever — nothing has ever left
/// the graph by absence.
///
/// The obvious fix, deleting whatever is absent from staging, is the
/// 2026-06-26 graph wipe: that is what RETIRE_ABSENT does, and it was turned
/// off by default after a deploy whose staging lacked the 34 live domains
/// retired them all. So absence drives a REFUSAL a human resolves by staging a
/// retirement, never a delete.
///
/// A file's DECLARED subjects: `chorus:<local> a …` at the start of a line.
/// A subject that appears only as an OBJECT is not this file's to retire.
pub fn declared_subjects(ttl: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in ttl.lines() {
        let Some(rest) = line.strip_prefix("chorus:") else { continue };
        let mut it = rest.split_whitespace();
        let Some(name) = it.next() else { continue };
        if it.next() != Some("a") {
            continue;
        }
        if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            continue;
        }
        if !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
    }
    out.sort();
    out
}

/// #4338 — a file as N-Triples, through riot. The clobber guard reads triples,
/// never Turtle lines: a full IRI, a second-line subject or odd spacing is still
/// the same subject, and a text match on `chorus:` misses all three.
pub fn to_ntriples(path: &str) -> Result<String, String> {
    let riot_bin = env_or("RIOT_BIN", "riot");
    let out = Command::new(&riot_bin).arg("--quiet").arg("--output=nt").arg(path).output()
        .map_err(|e| format!("riot-spawn:{path}:{e}"))?;
    if !out.status.success() {
        return Err(format!("riot-unreadable:{path}"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The subject and predicate of one N-Triples line (None for blank/comment).
fn nt_subject_predicate(line: &str) -> Option<(&str, &str)> {
    let mut it = line.split_whitespace();
    let s = it.next().filter(|s| s.starts_with('<') || s.starts_with("_:"))?;
    Some((s, it.next()?))
}

/// #4338 — the Domain IRIs declared across N-Triples files (`?s a chorus:Domain`).
pub fn declared_domains(files: &[(String, String)]) -> Vec<String> {
    let rdf_type = "<http://www.w3.org/1999/02/22-rdf-syntax-ns#type>";
    let domain = "<https://jeffbridwell.com/chorus#Domain>";
    let mut out: Vec<String> = Vec::new();
    for (_, nt) in files {
        for line in nt.lines() {
            let Some((s, p)) = nt_subject_predicate(line) else { continue };
            if p == rdf_type && line.split_whitespace().nth(2) == Some(domain)
                && !out.iter().any(|d| d == s) {
                out.push(s.to_string());
            }
        }
    }
    out.sort();
    out
}

/// #4338 — every Domain a domains-graph set file names as a SUBJECT, as
/// "file: <iri>". Such a subject is a clobber: the set's merge replaces it whole.
/// Domains count from the homes AND the set files, so a set file declaring a
/// Domain itself is a second home and is named too. Pure over N-Triples text.
pub fn domain_set_clobbers(homes: &[(String, String)], set_files: &[(String, String)]) -> Vec<String> {
    let all: Vec<(String, String)> = homes.iter().chain(set_files.iter()).cloned().collect();
    let domains = declared_domains(&all);
    let mut out: Vec<String> = Vec::new();
    for (label, nt) in set_files {
        for line in nt.lines() {
            let Some((s, _)) = nt_subject_predicate(line) else { continue };
            let hit = format!("{label}: {s}");
            if domains.iter().any(|d| d == s) && !out.contains(&hit) {
                out.push(hit);
            }
        }
    }
    out
}

/// Subjects present in the previously deployed version of a file and absent
/// from the working copy. Pure, so the refusal has a test that does not need
/// a store or a git history.
pub fn vanished_subjects(previous: &str, current: &str) -> Vec<String> {
    let now = declared_subjects(current);
    declared_subjects(previous)
        .into_iter()
        .filter(|n| !now.contains(n))
        .collect()
}

/// #4942 — the file that holds the identity rule, relative to the tree's root.
pub const IDENTITY_RULE_FILE: &str = "roles/silas/ontology/security-model-3618.ttl";

/// #4942 — the shapes graph for the identity gate: the shipped
/// AgentRunsAsItsOwnAccount constraint, cut from the security model's own text and
/// targeted at every Principal. None when the rule is not in the text, so a
/// deleted or renamed rule is a refusal, never a pass.
pub fn identity_rule_shapes(security_ttl: &str) -> Option<String> {
    let start = security_ttl.find("chorus:AgentRunsAsItsOwnAccount a sh:SPARQLConstraint")?;
    let rest = &security_ttl[start..];
    let end = rest.find("\"\"\" .")? + "\"\"\" .".len();
    Some(format!(
        "@prefix chorus: <https://jeffbridwell.com/chorus#> .\n@prefix sh: <http://www.w3.org/ns/shacl#> .\n\
         chorus:IdentityGate4942 a sh:NodeShape ; sh:targetClass chorus:Principal ; sh:sparql chorus:AgentRunsAsItsOwnAccount .\n{}\n",
        &rest[..end]
    ))
}

/// #4942 — "<focus node> = \"<value>\"" for each violation in a Jena shacl report
/// (Turtle, one sh:ValidationResult block per hit). Empty means conforms.
pub fn identity_gate_hits(report: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut focus, mut value): (Option<String>, String) = (None, String::new());
    let mut flush = |f: &mut Option<String>, v: &mut String| {
        if let Some(n) = f.take() { out.push(format!("{n} = \"{v}\"")); }
        v.clear();
    };
    for line in report.lines() {
        let t = line.trim();
        if t.contains("sh:ValidationResult") { flush(&mut focus, &mut value); }
        if let Some(r) = t.strip_prefix("sh:focusNode") {
            focus = Some(r.trim().trim_end_matches([';', '.']).trim().to_string());
        }
        if let Some(r) = t.strip_prefix("sh:value") {
            value = r.trim().trim_end_matches([';', '.', ']']).trim().trim_matches('"').to_string();
        }
    }
    flush(&mut focus, &mut value);
    out
}

/// #4942 — run the identity rule over the files a land would write. Ok when no
/// file states a principalKind (nothing to check) or every agent conforms; Err names
/// each offending principal, or why the check could not run (a missing rule, an
/// absent or crashed validator: a gate that cannot ask refuses, #3734).
pub fn identity_gate(root: &str, files: &[(String, String)]) -> Result<(), String> {
    let about_principals = |t: &str| t.contains("principalKind") || t.contains("hostAccount");
    if !files.iter().any(|(_, t)| about_principals(t)) {
        return Ok(());
    }
    // A card land carries only its changed files: a hostAccount here may belong to a
    // principal whose principalKind lives in an untouched file (Wren, pair 4942). So
    // the check reads every principal file in the tree's ontology dirs as well. The
    // tree is the werk, so a changed file reads the same either way; RDF union of a
    // triple stated twice is one triple.
    let mut files: Vec<(String, String)> = files.to_vec();
    if let Ok(roles) = std::fs::read_dir(format!("{root}/roles")) {
        for r in roles.flatten() {
            let Ok(ents) = std::fs::read_dir(r.path().join("ontology")) else { continue };
            for e in ents.flatten() {
                let p = e.path();
                if p.extension().and_then(|x| x.to_str()) != Some("ttl") { continue; }
                let Ok(t) = std::fs::read_to_string(&p) else { continue };
                if about_principals(&t) { files.push((p.display().to_string(), t)); }
            }
        }
    }
    let rule = std::fs::read_to_string(format!("{root}/{IDENTITY_RULE_FILE}")).unwrap_or_default();
    let shapes = identity_rule_shapes(&rule).ok_or_else(|| {
        format!("this land writes principals, but the rule AgentRunsAsItsOwnAccount is not in {IDENTITY_RULE_FILE}")
    })?;
    let tmp = std::env::temp_dir();
    let (sp, dp) = (
        tmp.join(format!("athena-deploy-identity-shapes-{}.ttl", std::process::id())),
        tmp.join(format!("athena-deploy-identity-data-{}.ttl", std::process::id())),
    );
    let mut body = String::new();
    for (_, t) in &files {
        body.push_str(strip_bom(t));
        body.push('\n');
    }
    std::fs::write(&sp, shapes).and_then(|_| std::fs::write(&dp, body))
        .map_err(|e| format!("could not write the gate's temp files: {e}"))?;
    let out = Command::new(env_or("SHACL_BIN", "shacl"))
        .args(["validate", "--shapes"]).arg(&sp).arg("--data").arg(&dp).output();
    let _ = std::fs::remove_file(&sp);
    let _ = std::fs::remove_file(&dp);
    let o = out.map_err(|e| format!("the SHACL validator could not run ({e}); the gate cannot ask, so it refuses"))?;
    if !o.status.success() {
        return Err(format!("the SHACL validator failed: {}", String::from_utf8_lossy(&o.stderr).lines().next().unwrap_or("")));
    }
    let hits = identity_gate_hits(&String::from_utf8_lossy(&o.stdout));
    if hits.is_empty() { Ok(()) } else {
        Err(format!("an agent principal must run as its own account, hostAccount chorus-<name>:\n  {}", hits.join("\n  ")))
    }
}

/// #3536 AC2 / #3731 — the SHACL report. Report-only, never a gate: the model
/// is mid-migration, so a hard gate would refuse every deploy.
///
/// Its three states must stay distinguishable. A crashed validator used to
/// report "0 violation(s)" — migration-complete-by-crash, the could-not-ask
/// class — and because of that, plus two parsing bugs (an extensionless temp
/// file and a mid-stream BOM), this leg had never actually validated the model
/// on any full deploy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShaclReport {
    Ran { violations: usize },
    Crashed,
    ValidatorAbsent,
}

impl ShaclReport {
    /// What goes on the spine. `unknown` is NOT zero, and the two must never
    /// print the same way.
    pub fn violations_field(&self) -> String {
        match self {
            ShaclReport::Ran { violations } => violations.to_string(),
            _ => "unknown".to_string(),
        }
    }
    pub fn status_field(&self) -> &'static str {
        match self {
            ShaclReport::Ran { .. } => "ran",
            ShaclReport::Crashed => "crashed",
            ShaclReport::ValidatorAbsent => "absent",
        }
    }
}

/// Count violations in a validator report. Pure.
pub fn shacl_violations(report: &str) -> usize {
    report.lines().filter(|l| l.contains("sh:resultSeverity")).count()
}

/// Strip a UTF-8 BOM from the START of one member before it joins the union.
/// Jena tolerates a BOM at the start of a file, so riot validated the offending
/// file alone and nobody noticed; inside a concatenation the same three bytes
/// land mid-stream and the whole union dies. Stripping per file, rather than
/// fixing the one file that had it, is the difference between this recurring
/// on the next authored .ttl and not.
pub fn strip_bom(member: &str) -> &str {
    member.strip_prefix('\u{feff}').unwrap_or(member)
}

/// #4125 — a source file may not author a Role as an owner.
///
/// `chorus:ownedBy` is `a owl:ObjectProperty ; rdfs:range chorus:Principal`.
/// A store fix cannot hold while the source authors the violation: the bad
/// owners were taken to 0 on 2026-09-18 and the next three deploys put 208
/// back, because a deploy re-creates whatever the source says. So the refusal
/// belongs where the source enters the store.
///
/// Scoped to the `ownedBy` predicate ONLY. `chorus:role-<name>` is legitimate
/// elsewhere — holdsRole, appointedHat — and a guard that cannot tell those
/// two apart is the #3734 shape again. Returns one line per offending file.
pub fn role_owner_offences(file_label: &str, ttl: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (i, line) in ttl.lines().enumerate() {
        let code = line.split('#').next().unwrap_or("");
        if let Some(pos) = code.find("ownedBy") {
            let rest = code[pos + "ownedBy".len()..].trim_start();
            if rest.starts_with("chorus:role-") {
                out.push(format!("{file_label}:{}: {}", i + 1, code.trim()));
            }
        }
    }
    out
}

/// #4250 — one property, one declaration. A property declared twice is not an
/// override: RDF reads two `rdfs:domain` statements as an intersection, so
/// `chorus:filePath` declared on CodeFile and again on File came to mean "only
/// on something that is both", and the writeOwner sat on whichever copy you
/// did not read.
///
/// It never surfaced as itself. It surfaced as four unrelated reds in three
/// suites: the hydration validator said a predicate had no writeOwner,
/// athena-make refused to generate EmitContract, Metric, Property and
/// PropertyKey ("two shapes disagree about one property"), and the
/// instances-graph suite then 404'd on those four routes. Nine properties were
/// in this state before this card. The tenth must fail here, at the deploy,
/// named — not next week in a suite that cannot say why.
///
/// Takes every file in the set at once, because the two declarations are
/// usually in two different roles' files. Comments are stripped first so a
/// commented-out declaration is not an offence. Returns one line per property
/// that is declared more than once, naming every file and line.
pub fn duplicate_property_declarations(files: &[(String, String)]) -> Vec<String> {
    use std::collections::BTreeMap;
    let mut seen: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (label, text) in files {
        for (i, line) in text.lines().enumerate() {
            let code = line.split('#').next().unwrap_or("").trim_end();
            let Some(rest) = code.strip_prefix("chorus:") else { continue };
            let Some((name, tail)) = rest.split_once(' ') else { continue };
            let tail = tail.trim_start();
            if !(tail.starts_with("a owl:DatatypeProperty")
                || tail.starts_with("a owl:ObjectProperty"))
            {
                continue;
            }
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
                continue;
            }
            seen.entry(name.to_string())
                .or_default()
                .push(format!("{label}:{}", i + 1));
        }
    }
    seen.into_iter()
        .filter(|(_, at)| at.len() > 1)
        .map(|(name, at)| format!("chorus:{name} declared {} times — {}", at.len(), at.join(", ")))
        .collect()
}

/// Does this run deploy the eight domain sets? The bash gates every one of
/// them behind `[ -z "${TTL:-}" ]`: a single-file partial run deploys ONLY the
/// file it was handed, and must not quietly re-stage thirteen others. Pure.
pub fn sets_run(ttl_override: Option<&str>) -> bool {
    !matches!(ttl_override.map(str::trim), Some(t) if !t.is_empty())
}

/// One TTL set staged into one domain graph. #4229 — the eight copies of this
/// leg in athena-deploy-model.sh become eight rows of data and one
/// implementation. Four of those copies were one verify and two refusals
/// weaker than the others, because later fixes only reached some of them;
/// data cannot drift from itself that way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainSet {
    pub name: String,
    pub graph: String,
    /// CHORUS_ROOT-relative, in staging order.
    pub files: Vec<String>,
    /// #4254 — replace the live graph instead of merging into it.
    ///
    /// Merge is the default and must stay the default: every other set shares
    /// its graph with rows nobody in that set authored, so delete-by-absence
    /// there would silently retire another role's work.
    ///
    /// A set opts in only when it OWNS its graph outright. The vocabulary graph
    /// is written by exactly two files and nothing else, and for a graph like
    /// that delete-by-absence is safe by construction — and is the only way a
    /// term removed from source actually leaves the STORE, since the merge
    /// keeps siblings and a concept would survive after its class is gone (the
    /// #4250 ghost). Wren's call, 2026-09-21.
    ///
    /// Guarded at parse time: flagging a graph that another set also targets is
    /// a refusal, because that is the 2026-08-28 wipe with a config switch.
    pub replace: bool,
}

/// Parse the domain-set manifest. Pure.
///
/// A malformed line is a REFUSAL, never a skip: a deploy that quietly drops a
/// row from its own manifest is the silent-miss class this card exists to end
/// (the Rust verb deployed 2 files while the bash deployed 41, and said
/// success). Blank lines and `#` comments are the only things ignored.
pub fn parse_domain_sets(text: &str) -> Result<Vec<DomainSet>, String> {
    let mut out: Vec<DomainSet> = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('|').map(str::trim).collect();
        if !(3..=4).contains(&parts.len()) || parts.iter().take(3).any(|p| p.is_empty()) {
            return Err(format!(
                "domain-set-manifest line {}: expected <set>|<graph>|<path>[|replace], got {:?}",
                i + 1,
                line
            ));
        }
        // An unknown 4th column is a REFUSAL, never a shrug. A typo silently
        // read as merge would leave delete-by-absence off on a set that asked
        // for it, and nothing anywhere would say so.
        let replace = match parts.get(3).copied() {
            None | Some("") => false,
            Some("replace") => true,
            Some(other) => {
                return Err(format!(
                    "domain-set-manifest line {}: 4th column must be `replace` or absent, got {:?}",
                    i + 1,
                    other
                ))
            }
        };
        let (name, graph, path) = (parts[0], parts[1], parts[2]);
        if !graph.starts_with("urn:") {
            return Err(format!(
                "domain-set-manifest line {}: {:?} is not a graph IRI",
                i + 1,
                graph
            ));
        }
        match out.iter_mut().find(|s| s.name == name) {
            Some(existing) => {
                if existing.graph != graph {
                    return Err(format!(
                        "domain-set-manifest line {}: set {:?} already targets <{}>, cannot also target <{}>",
                        i + 1,
                        name,
                        existing.graph,
                        graph
                    ));
                }
                existing.files.push(path.to_string());
                // Every line of a set must agree about replace. One line saying
                // replace and another not is not a preference, it is two
                // contradictory claims about whether the graph may be emptied.
                if existing.replace != replace {
                    return Err(format!(
                        "domain-set-manifest line {}: set {:?} disagrees with itself about \
                         `replace` — every line of one set must say the same thing",
                        i + 1,
                        name
                    ));
                }
            }
            None => out.push(DomainSet {
                name: name.to_string(),
                graph: graph.to_string(),
                files: vec![path.to_string()],
                replace,
            }),
        }
    }

    // #4254 — replace is only safe when ONE set writes that graph. Flagging a
    // shared graph would drop every co-tenant's rows on the next deploy, which
    // is the 2026-08-28 ontology wipe with a config switch in front of it. The
    // guard is here, at parse, so the refusal happens before any write.
    for s in &out {
        if !s.replace {
            continue;
        }
        let co: Vec<&str> = out
            .iter()
            .filter(|o| o.graph == s.graph && o.name != s.name)
            .map(|o| o.name.as_str())
            .collect();
        if !co.is_empty() {
            return Err(format!(
                "domain-set-manifest: set {:?} asks to REPLACE <{}>, but {} also target(s) it — \
                 replacing a shared graph deletes the other set(s)' rows. Drop the flag, or give \
                 this set a graph nothing else writes.",
                s.name,
                s.graph,
                co.join(", ")
            ));
        }
    }

    Ok(out)
}

/// The additive-merge update: DELETE only the triples whose SUBJECT is (re)defined
/// in staging, then INSERT staging — one transaction. Touches only the deploying
/// domain's own subjects; leaves every sibling's triples intact. Pure — unit-tested.
pub fn merge_sparql(staging: &str, ontology: &str) -> String {
    format!(
        "DELETE {{ GRAPH <{ont}> {{ ?s ?p ?o }} }} \
         WHERE {{ GRAPH <{stg}> {{ ?s ?sp ?so }} GRAPH <{ont}> {{ ?s ?p ?o }} }} ; \
         INSERT {{ GRAPH <{ont}> {{ ?s ?p ?o }} }} \
         WHERE {{ GRAPH <{stg}> {{ ?s ?p ?o }} }}",
        ont = ontology,
        stg = staging,
    )
}

/// #4338 — a Domain lives in the domains graph and nowhere else (Jeff 2026-10-02:
/// "one and only one of each fucking domain"). A Domain is no longer an
/// owl:Class (ADR-045 superseded): measured on prod, none of the 42 punned rows
/// had an instance or a subClassOf/targetClass/domain/range/sh:class reference.
/// Runs in the same transaction as the merge, after it, so every deploy re-homes
/// what the model set loads. For each predicate a staged Domain asserts, its
/// values in the domains graph are replaced (fields an API wrote under other
/// predicates are left alone); then EVERY triple of every Domain subject leaves
/// the ontology graph, the class axioms included. Pure.
pub const DOMAINS_GRAPH: &str = "urn:chorus:domains:domains";
pub const ROLES_GRAPH: &str = "urn:chorus:domains:roles";
const ONTOLOGY_DEFAULT: &str = "urn:chorus:ontology";
pub fn rehome_domain_rows_sparql(staging: &str, ontology: &str, domains: &str, additive: bool) -> String {
    let c = "https://jeffbridwell.com/chorus#";
    let rdf_type = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
    // what the row carries in the domains graph (labels ride along: a row needs one)
    let row = format!("!((?p = <{rdf_type}> && ?o != <{c}Domain>) || STRSTARTS(STR(?p), \"http://www.w3.org/2002/07/owl#\"))");
    // #4576 — a Domain is one the staging OR the domains graph types: a card
    // load stages only the subjects it changed, and a domain whose type line
    // did not change (roles, gaining Teammate) is still a Domain.
    let is_domain = |g: &str| format!("{{ GRAPH <{g}> {{ ?s a <{c}Domain> }} }} UNION {{ GRAPH <{domains}> {{ ?s a <{c}Domain> }} }}");
    // #4576 — a card load is additive: it stages only the lines of the files it
    // changed, so replacing a predicate's values would drop the ones held in
    // files it did not touch (identity lost Session, SessionRun and Presence).
    // Removals on a card go through the retirements ledger.
    let replace = if additive { String::new() } else {
        format!("DELETE {{ GRAPH <{domains}> {{ ?s ?p ?old }} }} WHERE {{ GRAPH <{staging}> {{ ?s ?p ?o FILTER({row}) }} {} \
                 GRAPH <{domains}> {{ ?s ?p ?old }} }} ; ", is_domain(staging))
    };
    format!(
        "{replace}INSERT {{ GRAPH <{dom}> {{ ?s ?p ?o }} }} WHERE {{ GRAPH <{stg}> {{ ?s ?p ?o FILTER({row}) }} {} }} ; \
         DELETE {{ GRAPH <{ont}> {{ ?s ?p ?o }} }} WHERE {{ GRAPH <{ont}> {{ ?s ?p ?o }} {} }}",
        is_domain(staging), is_domain(ontology),
        dom = domains, stg = staging, ont = ontology,
    )
}

/// #4695 — a Role lives in urn:chorus:domains:roles and changes there through the
/// door (#4432: rows live in the store). A role subject staged from a model file
/// leaves the ontology graph and is written nowhere: never a row file over the store.
pub fn drop_role_rows_sparql(ontology: &str) -> String {
    let c = "https://jeffbridwell.com/chorus#";
    format!("DELETE {{ GRAPH <{ontology}> {{ ?s ?p ?o }} }} WHERE {{ GRAPH <{ontology}> {{ ?s a <{c}Role> ; ?p ?o }} }}")
}

/// #4695 — the deploy transaction SPARQL: merge, domain rehoming, and role drops.
/// #4338 — the ontology graph holds the model only: Domain rows go home.
/// #4695 — Role rows are dropped from urn:chorus:ontology (roles live in
/// urn:chorus:domains:roles and change through the door). Always drops; no off-switch.
pub fn deploy_transaction_sparql(
    staging: &str,
    ontology: &str,
    is_card: bool,
    retire_clause: &str,
    bnodes: &str,
) -> String {
    deploy_transaction_sparql_with_options(
        staging,
        ontology,
        is_card,
        retire_clause,
        bnodes,
        true,
    )
}

pub fn deploy_transaction_sparql_with_options(
    staging: &str,
    ontology: &str,
    is_card: bool,
    retire_clause: &str,
    bnodes: &str,
    wire_role_drop: bool,
) -> String {
    let rehome_dom = if ontology == ONTOLOGY_DEFAULT {
        format!(" ; {}", rehome_domain_rows_sparql(staging, ontology, DOMAINS_GRAPH, is_card))
    } else {
        String::new()
    };
    let drop_roles = if ontology == ONTOLOGY_DEFAULT && wire_role_drop {
        format!(" ; {}", drop_role_rows_sparql(ontology))
    } else {
        String::new()
    };
    format!("{retire_clause}{bnodes}{}{rehome_dom}{drop_roles}", merge_sparql(staging, ontology))
}

fn ok_http(code: &str) -> bool {
    matches!(code, "200" | "201" | "204")
}

/// The Fuseki write credential as curl args. Empty when unset — unauthenticated,
/// which is the pre-Shiro behaviour `fuseki-auth.sh` is careful to preserve
/// (#3566 "deploy the credential before requiring it").
///
/// #3561: the bash script this verb replaced sourced `fuseki-auth.sh`; the Rust
/// port did not, so every write went out anonymous and Shiro answered 401. The
/// verb then reported `staging-load-http-401` — true, and useless: a refusal that
/// names the store's answer cannot name a missing credential.
fn fuseki_auth() -> Vec<String> {
    match fuseki_login_in(std::path::Path::new(&fuseki_credential_file())) {
        Some((user, pw)) => vec!["-u".to_string(), format!("{user}:{pw}")],
        None => Vec::new(),
    }
}

/// #4716 AC2 — who the deploy logs in to the store as. Its own `deploy` user
/// once `fuseki-deploy.env` sits beside `shared` (minted by fuseki-shiro-deploy),
/// so the store's log names the writer; until then the shared login, so a land
/// before Jeff's shiro deploy still works.
pub fn fuseki_login_in(shared: &std::path::Path) -> Option<(String, String)> {
    let key_in = |file: &std::path::Path, key: &str| -> Option<String> {
        std::fs::read_to_string(file).ok()?.lines()
            .find_map(|l| l.trim().strip_prefix(&format!("{key}=")).map(|v| v.trim().trim_matches('"').to_string()))
            .filter(|v| !v.is_empty())
    };
    if let Some(pw) = shared.parent().and_then(|d| key_in(&d.join("fuseki-deploy.env"), "FUSEKI_DEPLOY_PASSWORD")) {
        return Some(("deploy".to_string(), pw));
    }
    fuseki_password_in(shared).map(|pw| (env_or("FUSEKI_ADMIN_USER", "admin"), pw))
}

/// #4533 — where the write credential lives when the environment has none:
/// the same 0600 file `fuseki-auth.sh` reads. Since #4515 the land runs this
/// verb through the runner, which carries no store password, so #4531's model
/// deploy got `staging-load-http-401-no-credential` (2026-10-14 20:29).
pub fn fuseki_credential_file() -> String {
    std::env::var("FUSEKI_WRITE_ENV").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| {
        format!("{}/.gathering/data/fuseki-write.env", std::env::var("HOME").unwrap_or_default())
    })
}

/// The write password: the environment first, else the credential file. Never printed.
pub fn fuseki_password() -> Option<String> {
    if let Ok(pw) = std::env::var("FUSEKI_ADMIN_PASSWORD") {
        if !pw.is_empty() {
            return Some(pw);
        }
    }
    fuseki_password_in(std::path::Path::new(&fuseki_credential_file()))
}

fn fuseki_password_in(file: &std::path::Path) -> Option<String> {
    if let Ok(pw) = std::env::var("FUSEKI_ADMIN_PASSWORD") {
        if !pw.is_empty() {
            return Some(pw);
        }
    }
    let body = std::fs::read_to_string(file).ok()?;
    body.lines()
        .find_map(|l| l.trim().strip_prefix("FUSEKI_ADMIN_PASSWORD="))
        .map(|v| v.trim().trim_matches('"').to_string())
        .filter(|v| !v.is_empty())
}

/// The refusal when no credential exists anywhere: it names the file looked for.
pub fn no_credential_refusal(prefix: &str) -> String {
    format!("{prefix}-http-401-no-credential (no FUSEKI_ADMIN_PASSWORD in the environment or in {})", fuseki_credential_file())
}

/// Run a curl invocation, returning its stdout (trimmed) or a failure message.
/// The write credential is prepended HERE, at the one door, so no call site can
/// forget it — the same "one place owns the credential" rule `fuseki-auth.sh`
/// states for the bash writers.
/// #4576 — the update that copies each sh:node target's properties AND its
/// SPARQL rules (sh:sparql: the DAL stamp is a rule, #4312) onto the shape that
/// names it (transitively). The property nodes are shared, not
/// copied, so a CoreShape property is one node however many shapes carry it.
/// Pure; idempotent (an INSERT of triples already present adds nothing).
pub fn flatten_node_shapes_sparql(graph: &str) -> String {
    // #4576 — the class wins: a node-target property is NOT copied when the
    // class already has a field of that NAME (the door names a field by its
    // path's local name, so rdfs:comment and chorus:comment are both
    // "comment"), declared by ANY shape athena-make reads for the class: every
    // shape targeting the class or a superclass (rdfs:subClassOf*; Heartbeat
    // inherits Memory's rdfs:label), not only the one naming sh:node (Principal
    // has four). Two declarations of one field make athena-make refuse the
    // class. The first statement removes any such copy an earlier flatten left.
    let same_field = "?p sh:path ?pa . ?s sh:targetClass ?tc . ?tc rdfs:subClassOf* ?anc . \
         ?s2 sh:targetClass ?anc ; sh:property ?own . ?own sh:path ?oa . FILTER(?own != ?p) \
         FILTER NOT EXISTS { ?n sh:property ?own } \
         FILTER(REPLACE(STR(?pa), \".*[#/]\", \"\") = REPLACE(STR(?oa), \".*[#/]\", \"\"))";
    // #4576 reopen — first drop every link to a property node with nothing in
    // it: when the owner (CoreShape) is redeployed its old nodes are emptied, and
    // a user still pointing at one would serve a field with no path.
    format!(
        "PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX rdfs: <http://www.w3.org/2000/01/rdf-schema#>\n\
         DELETE {{ GRAPH <{graph}> {{ ?s sh:property ?e }} }}\n\
         WHERE {{ GRAPH <{graph}> {{ ?s sh:property ?e . FILTER(isBlank(?e)) FILTER NOT EXISTS {{ ?e ?ep ?eo }} }} }} ;\n\
         DELETE {{ GRAPH <{graph}> {{ ?s sh:property ?p }} }}\n\
         WHERE {{ GRAPH <{graph}> {{ ?s sh:node+ ?n . ?n sh:property ?p . FILTER(?s != ?n) {same_field} }} }} ;\n\
         INSERT {{ GRAPH <{graph}> {{ ?s ?k ?p }} }}\n\
         WHERE {{ GRAPH <{graph}> {{ ?s sh:node+ ?n . ?n ?k ?p . VALUES ?k {{ sh:property sh:sparql }} FILTER(?s != ?n) \
           FILTER NOT EXISTS {{ {same_field} }} }} }}"
    )
}

/// #4576 — the one backfill left on old rows (Jeff 2026-10-17 12:58: "manufacturing
/// data on this is a lot of work and not much gain"): a creator written as a role
/// slug becomes that role's Principal IRI, the same fact in the form the DAL writes.
/// Nothing else is filled in: a row with no stamp keeps none.
pub const CORE_STAMPS: [&str; 1] = ["creator-iri"];

const STAMP_PREFIXES: &str = "PREFIX sh: <http://www.w3.org/ns/shacl#> PREFIX chorus: <https://jeffbridwell.com/chorus#> PREFIX dct: <http://purl.org/dc/terms/>";

/// The rows a stamp pass touches: every row of a class whose shape names
/// chorus:CoreShape (TestResult does not), in every graph but test-ephemeral
/// ones, still missing the stamp. Pure.
fn core_rows(ontology: &str, missing: &str) -> String {
    format!(
        "{{ SELECT DISTINCT ?c WHERE {{ GRAPH <{ontology}> {{ ?sh sh:targetClass ?c ; sh:node chorus:CoreShape }} }} }}\n\
         GRAPH ?g {{ ?s a ?c . {missing} }}\n\
         FILTER NOT EXISTS {{ GRAPH ?ng {{ ?n chorus:graphIri ?gs ; chorus:graphStatus \"test-ephemeral\" }} FILTER(STR(?g) = ?gs) }}"
    )
}

/// #4576 — a slug creator converts only when principal-<slug> exists. Run 11: 23
/// code rows say "athena-deploy-model", a deploy script, not a Principal; they keep
/// that name rather than borrow an owner who did not write them, and the pass does
/// not count them, so it cannot loop on them.
const CREATOR_IRI_FROM: &str = "\n\
    BIND(IRI(CONCAT(STR(chorus:), \"principal-\", STR(?lit))) AS ?w0)\n\
    FILTER EXISTS { GRAPH ?pg { ?w0 a chorus:Principal } }";

/// What a pass selects, and where its value comes from. Pure.
///   creator-iri  a slug literal -> its Principal (literal removed)
fn stamp_pass(_prop: &str) -> (&'static str, String, &'static str, &'static str) {
    // (pattern binding ?lit, extra binds, delete template, insert predicate)
    ("?s dct:creator ?lit . FILTER(isLiteral(?lit) && REGEX(STR(?lit), \"^[a-z0-9-]+$\"))",
        String::new(), "?s dct:creator ?lit .", "creator")
}

/// The rows a pass selects: core rows missing the stamp, and for creator-iri
/// only the ones whose Principal can be named.
fn stamp_rows(ontology: &str, prop: &str, pat: &str) -> String {
    let from = if prop == "creator-iri" { CREATOR_IRI_FROM } else { "" };
    format!("{}{from}", core_rows(ontology, pat))
}

pub fn core_stamp_count_sparql(ontology: &str, prop: &str) -> String {
    let (pat, _, _, _) = stamp_pass(prop);
    format!("{STAMP_PREFIXES}\nSELECT (COUNT(*) AS ?n) WHERE {{ SELECT DISTINCT ?g ?s WHERE {{ {} }} }}", stamp_rows(ontology, prop, pat))
}

/// One bounded pass: at most `limit` rows per update, so a 100k-row class is
/// several short updates, never one that holds the store.
pub fn core_stamp_insert_sparql(ontology: &str, prop: &str, limit: u32) -> String {
    let (pat, bind, del, pred) = stamp_pass(prop);
    let (inner, sel, group) = (pat.to_string(), "?g ?s ?lit (SAMPLE(?w0) AS ?w)", " GROUP BY ?g ?s ?lit");
    let delete = if del.is_empty() { String::new() } else { format!("DELETE {{ GRAPH ?g {{ {del} }} }}\n") };
    format!(
        "{STAMP_PREFIXES}\n{delete}INSERT {{ GRAPH ?g {{ ?s dct:{pred} ?w }} }}\n\
         WHERE {{ {{ SELECT {sel} WHERE {{ {} }}{group} LIMIT {limit} }} {bind} }}",
        stamp_rows(ontology, prop, &inner)
    )
}

/// #4579 reopen 2 — how many shapes point at a property node with nothing in it.
/// A retirement that reached shared CoreShape nodes left 77 on 10-18 and Actor
/// lost its route; the deploy only found out from the route check, after.
pub fn empty_property_nodes_sparql(graph: &str) -> String {
    format!(
        "PREFIX sh: <http://www.w3.org/ns/shacl#> SELECT (COUNT(DISTINCT ?s) AS ?n) WHERE {{ GRAPH <{graph}> {{ \
         ?s sh:property ?b . FILTER(isBlank(?b)) FILTER NOT EXISTS {{ ?b ?p ?o }} }} }}"
    )
}

/// The deploy goes on only at 0. A count the store did not give is a refusal,
/// never a pass (#3734: a check that measured nothing cannot be green).
pub fn empty_property_nodes_verdict(count: Option<u64>) -> Result<(), String> {
    match count {
        Some(0) => Ok(()),
        Some(n) => Err(format!("empty-property-nodes:{n} shape(s) point at a property node with nothing in it (#4579)")),
        None => Err("empty-property-nodes:unmeasured (the store did not answer the count)".into()),
    }
}

fn csv_count(body: &str) -> Option<u64> {
    body.lines().nth(1).and_then(|l| l.trim().trim_matches('"').parse().ok())
}

/// Runs the passes for each stamp until none is missing; refuses if a pass makes
/// no progress (the count would loop forever otherwise).
pub fn backfill_core_stamps(ontology: &str, query: &str, update: &str) -> Result<String, String> {
    let limit: u32 = env_or("CORE_STAMP_BATCH", "50000").parse().unwrap_or(50000);
    let mut report = Vec::new();
    for prop in CORE_STAMPS {
        let count = |q: &str| -> Result<u64, String> {
            let b = curl(&["-s", "--data-urlencode", &format!("query={q}"), "-H", "Accept: text/csv", query])?;
            csv_count(&b).ok_or_else(|| format!("core-stamps: could not read the {prop} count: {}", b.trim()))
        };
        let cq = core_stamp_count_sparql(ontology, prop);
        let mut left = count(&cq)?;
        let first = left;
        while left > 0 {
            let code = curl(&["-s", "-o", "/dev/null", "-w", "%{http_code}", "-X", "POST",
                "-H", "Content-Type: application/sparql-update", "--data-binary",
                &core_stamp_insert_sparql(ontology, prop, limit), update])?;
            if !ok_http(&code) { return Err(format!("core-stamps-{prop}-failed-http-{code}")); }
            let now = count(&cq)?;
            if now >= left { return Err(format!("core-stamps: {prop} pass made no progress ({left} rows still missing it)")); }
            left = now;
        }
        report.push(format!("{prop} +{first}"));
    }
    Ok(format!("core stamps backfilled: {}", report.join(", ")))
}

fn curl(args: &[&str]) -> Result<String, String> {
    // #4175 — EVERY Fuseki call carries a timeout, applied here at the one door
    // so no call site can forget it. On 2026-09-14 a compaction held the write
    // lock from 15:01 and a bare DELETE sat for 32 minutes, taking a test run
    // with it; reads answered in 0.011s the whole time. An unbounded write
    // turns "someone else holds the lock" into a hang nobody can read, instead
    // of a failure in seconds that names itself. Overridable, never absent.
    let timeout = env_or("FUSEKI_WRITE_TIMEOUT", "120");
    let out = Command::new("curl")
        .args(["--max-time", &timeout])
        .args(fuseki_auth())
        .args(args)
        .output()
        .map_err(|e| format!("curl spawn failed: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Best-effort spine emit (never blocks the deploy result).
fn emit_spine(chorus_log: &str, event: &str, role: &str, fields: &[(&str, String)]) {
    let mut args: Vec<String> = vec![event.to_string(), role.to_string()];
    for (k, v) in fields {
        args.push(format!("{k}={v}"));
    }
    let _ = Command::new(chorus_log).args(&args).output();
}

pub fn run_athena_deploy() -> Result<String, String> {
    run_athena_deploy_plan(None)
}

/// #4515 — the deploy, optionally limited to one card's plan: its ontology files
/// load into the ontology graph and only the domain sets its files belong to are
/// deployed. A card run is a partial run (like `TTL=`), so the full manifest is
/// not replayed; every refusal of a full run still applies to what it loads.
pub fn run_athena_deploy_plan(plan: Option<&card::CardPlan>) -> Result<String, String> {
    let root = env_or("CHORUS_ROOT", "/Users/jeffbridwell/CascadeProjects/chorus");
    // #4515 — where the model FILES are read from. A landed card's plan names a
    // snapshot of its merged commit (files_root); git, the spine and the werk
    // guard still work on CHORUS_ROOT. Otherwise the two are the same tree.
    let src = plan.and_then(|p| p.files_root.clone()).unwrap_or_else(|| root.clone());
    let ontology = env_or("ONTOLOGY_GRAPH", "urn:chorus:ontology");
    let gsp = env_or("FUSEKI_GSP", "http://localhost:3030/pods/data");
    let query = env_or("FUSEKI_QUERY", "http://localhost:3030/pods/query");
    let update = env_or("FUSEKI_UPDATE", "http://localhost:3030/pods/update");
    let chorus_log = env_or("CHORUS_LOG", &format!("{root}/platform/scripts/chorus-log"));
    let role = deploy_principal().to_string();
    // #4080 — refuse a bare werk run before anything else touches the store.
    let cwd = std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default();
    let in_werk = path_in_werk(&root) || path_in_werk(&cwd);
    if werk_target_refused(
        in_werk,
        std::env::var("FUSEKI_GSP").is_ok(),
        std::env::var("DEPLOY_TARGET").ok().as_deref(),
        &ontology,
    ) {
        eprintln!(
            "athena-deploy: REFUSED — running inside a werk with no FUSEKI_GSP set; the default \
             is PROD (localhost:3030/pods). Set FUSEKI_GSP/FUSEKI_QUERY/FUSEKI_UPDATE to the werk \
             store (werk-<role>), or DEPLOY_TARGET=canonical to write prod on purpose (#4080)."
        );
        std::process::exit(78);
    }
    if std::env::var("ATHENA_DEPLOY_TARGET_CHECK_ONLY").as_deref() == Ok("1") {
        println!("target-check: ok gsp={}", std::env::var("FUSEKI_GSP").unwrap_or_else(|_| "<default pods>".into()));
        std::process::exit(0);
    }

    let ttl_override = std::env::var("TTL").ok();
    // #4515 — a card plan names its own files; otherwise the model set (or TTL=).
    let set = match plan {
        Some(p) => p.ontology.clone(),
        None => model_set(&src, ttl_override),
    };
    let full = plan.is_none() && sets_run(std::env::var("TTL").ok().as_deref());
    let staging = format!("{ontology}-staging-deploy");

    let fail = |reason: &str| -> String {
        emit_spine(&chorus_log, "athena.deploy.failed", &role,
            &[("graph", ontology.clone()), ("reason", reason.to_string())]);
        format!("athena-deploy: {reason}")
    };

    // #4125 — refuse before any write if a source authors a Role as an owner.
    let mut offences: Vec<String> = Vec::new();
    for ttl in &set {
        if let Ok(text) = std::fs::read_to_string(ttl) {
            let label = ttl.strip_prefix(&format!("{src}/")).unwrap_or(ttl);
            offences.extend(role_owner_offences(label, &text));
        }
    }
    if !offences.is_empty() {
        eprintln!(
            "athena-deploy: REFUSED — a source file authors a Role as an owner (#4125). \
             chorus:ownedBy ranges over chorus:Principal:"
        );
        for o in offences.iter().take(5) {
            eprintln!("  {o}");
        }
        eprintln!(
            "  -> change chorus:role-<name> to chorus:principal-<name> on the ownedBy line only; \
             other chorus:role-* uses (holdsRole, appointedHat) are fine and untouched."
        );
        return Err(fail(&format!("source-authors-role-owner:{}", offences.len())));
    }

    // #4250 — one property, one declaration. Cross-file, so it runs over the
    // whole set rather than per file.
    let mut loaded: Vec<(String, String)> = Vec::new();
    for ttl in &set {
        if let Ok(text) = std::fs::read_to_string(ttl) {
            let label = ttl.strip_prefix(&format!("{src}/")).unwrap_or(ttl).to_string();
            loaded.push((label, text));
        }
    }
    let dupes = duplicate_property_declarations(&loaded);
    if !dupes.is_empty() {
        eprintln!(
            "athena-deploy: REFUSED — a property is declared more than once (#4250). \
             Two rdfs:domain statements intersect, they do not override, and athena-make \
             will refuse to generate the class rather than pick a winner:"
        );
        for d in dupes.iter().take(10) {
            eprintln!("  {d}");
        }
        eprintln!(
            "  -> keep ONE declaration. Drop rdfs:domain when the property is genuinely \
             shared across classes, and put its range and writeOwner on that one. If the \
             two mean different things, they are a name collision: rename one."
        );
        return Err(fail(&format!("duplicate-property-declaration:{}", dupes.len())));
    }

    // #4942 — the identity gate, before any store call. The SHACL leg below is
    // report-only (#3536), so a land setting an agent to "jeffbridwell" (#4773)
    // went through and locked every role out. This runs ONLY the PrincipalShape
    // rule AgentRunsAsItsOwnAccount, read from this tree's own TTL, over the files
    // this land would write, and refuses with exit 2 on any hit.
    if let Err(why) = identity_gate(&src, &loaded) {
        eprintln!("athena-deploy: REFUSED — identity gate (#4942): {why}");
        let _ = fail(&format!("identity-gate:{}", why.lines().count()));
        std::process::exit(2);
    }

    // #4338 — a domain set's merge REPLACES every subject its files name. A file
    // merged into the domains graph that names a Domain declared elsewhere wipes
    // that Domain's row down to
    // whatever the set file says: the 2026-10-02 15:51 land lost 12 domains to
    // cmdb-layers-4293.ttl this way. Checked before any write, over the WHOLE
    // model set (a TTL= partial run still has to know which subjects are Domains).
    // #4515 — a card run that deploys a domain set is guarded the same way.
    if full || plan.is_some_and(|p| !p.sets.is_empty()) {
        let manifest_path = env_or(
            "DOMAIN_SET_MANIFEST",
            &format!("{src}/platform/config/domain-set-manifest.txt"),
        );
        let text = std::fs::read_to_string(&manifest_path)
            .map_err(|e| fail(&format!("domain-set-manifest-unreadable:{manifest_path}:{e}")))?;
        let sets = parse_domain_sets(&text).map_err(|e| fail(&e))?;
        // fail closed: a file the guard cannot read as triples is a refusal, not a pass
        let read_all = |paths: Vec<String>| -> Result<Vec<(String, String)>, String> {
            paths.into_iter().map(|p| {
                let label = p.strip_prefix(&format!("{src}/")).unwrap_or(&p).to_string();
                to_ntriples(&p).map(|t| (label, t))
            }).collect()
        };
        let homes = read_all(model_set(&src, None)).map_err(|e| fail(&e))?;
        // only sets merged into the graph Domain rows live in; a set into its own
        // graph (principles naming chorus:principles) replaces nothing of the row
        let set_files = read_all(sets.iter().filter(|ds| ds.graph == DOMAINS_GRAPH)
            .flat_map(|ds| ds.files.iter().map(|f| format!("{src}/{f}"))).collect())
            .map_err(|e| fail(&e))?;
        let clobbers = domain_set_clobbers(&homes, &set_files);
        if !clobbers.is_empty() {
            eprintln!(
                "athena-deploy: REFUSED — a domain-set file names a Domain declared in the model \
                 set (#4338). That set's merge replaces every subject it names, so the Domain's \
                 row would be wiped down to these lines:"
            );
            for c in clobbers.iter().take(20) {
                eprintln!("  {c}");
            }
            eprintln!("  -> move these lines onto the Domain's own row, in the file that declares it.");
            return Err(fail(&format!("domain-set-names-domain:{}", clobbers.len())));
        }
    }


    // #4125 — a subject deleted from source is named, not silently kept.
    // Compared against the commit the STORE says it was deployed from, not
    // HEAD~1: the question is what this store has lost since it was last
    // written, and only the store can answer it.
    let prev = curl(&["-s", "--data-urlencode",
        &format!("query=SELECT ?c WHERE {{ GRAPH <{ontology}> {{ <urn:chorus:model-deploy> \
                  <urn:chorus:vocab#deployedFromCommit> ?c }} }}"),
        "-H", "Accept: text/csv", &query])
        .ok()
        .and_then(|csv| csv.lines().next_back().map(|l| {
            l.chars().filter(|c| c.is_ascii_hexdigit()).collect::<String>()
        }))
        .filter(|c| c.len() >= 7);
    // DEPLOY_SOURCE_DELETE_CHECK=0 disables the guard — only so the negative
    // proof can show what it catches: a green deploy with the row still live.
    let prev = if env_or("DEPLOY_SOURCE_DELETE_CHECK", "1") == "1" { prev } else { None };
    match prev {
        None => println!(
            "athena-deploy: no deployedFromCommit stamp in <{ontology}> — \
             source-delete check SKIPPED (first deploy into this store)"
        ),
        Some(prev) if run_git(&root, &["cat-file", "-e", &format!("{prev}^{{commit}}")]).is_none() => {
            eprintln!(
                "athena-deploy: stamped commit {prev} is not in this tree — source-delete \
                 check SKIPPED (shallow clone or rewritten history)"
            );
        }
        Some(prev) => {
            let staged_for_retirement: Vec<String> = std::fs::read_to_string(env_or(
                "RETIREMENTS_FILE",
                &format!("{src}/designing/schemas/model-retirements.jsonl"),
            ))
            .map(|t| {
                t.lines()
                    .filter_map(|l| parse_retirement(l).ok().flatten())
                    .filter(|r| r.status == "staged")
                    .map(|r| r.retire_subject)
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
            // #4256 — the question is "is this subject still DECLARED anywhere
            // in the model set", not "is it still in the file it used to be in".
            // Per-file comparison cannot tell a deletion from a move: #4250
            // moved nine property declarations between files and this guard
            // read all nine as deleted, refused the land's deploy, and left the
            // store on the pre-#4250 model for a day. Build the union first.
            let mut declared_now: Vec<String> = Vec::new();
            for ttl in &set {
                if let Ok(now) = std::fs::read_to_string(ttl) {
                    declared_now.extend(declared_subjects(&now));
                }
            }
            let mut gone: Vec<(String, String)> = Vec::new();
            for ttl in &set {
                let rel = ttl.strip_prefix(&format!("{src}/")).unwrap_or(ttl).to_string();
                let Some(before) = run_git(&root, &["show", &format!("{prev}:{rel}")]) else {
                    continue; // file is new since the stamp
                };
                let Ok(now) = std::fs::read_to_string(ttl) else { continue };
                for name in vanished_subjects(&before, &now) {
                    // Moved to a sibling file in the same set, not deleted.
                    if declared_now.contains(&name) {
                        continue;
                    }
                    // Already staged for retirement? The retirement leg above
                    // removes it; reporting it here would refuse a deploy for
                    // work that is already done, and the guard would be
                    // switched off rather than obeyed.
                    let iri = format!("https://jeffbridwell.com/chorus#{name}");
                    if staged_for_retirement.contains(&iri) {
                        continue;
                    }
                    gone.push((name, rel.clone()));
                }
            }
            if !gone.is_empty() {
                eprintln!(
                    "athena-deploy: REFUSED — {} subject(s) were deleted from source since \
                     {prev} (#4125). Absence never deletes here; stage a retirement:",
                    gone.len()
                );
                for (name, file) in gone.iter().take(5) {
                    eprintln!("  chorus:{name}  (was declared in {file})");
                }
                eprintln!("{}", stage_retirement_hint(&gone[0].0));
                return Err(fail(&format!("source-deleted-subjects:{}", gone.len())));
            }
        }
    }

    // #3731 — an ABSENT validator used to mean every file deployed unvalidated
    // with output identical to a clean run (fail-open hole 3). Refuse loudly,
    // with one explicit escape whose output cannot be mistaken for a clean run.
    let riot_here = riot_available();
    if !riot_here {
        if std::env::var("ALLOW_UNVALIDATED").as_deref() == Ok("1") {
            eprintln!(
                "athena-deploy: WARNING — riot NOT INSTALLED, deploying UNVALIDATED TTL \
                 (ALLOW_UNVALIDATED=1 set; #3731). This is not a clean run."
            );
            emit_spine(&chorus_log, "model.deploy.unvalidated", &role,
                &[("graph", ontology.clone()), ("reason", "riot-absent-allowed".to_string())]);
        } else {
            eprintln!(
                "athena-deploy: REFUSING — riot (Jena) not installed; cannot validate the model \
                 before deploy. Install jena, or set ALLOW_UNVALIDATED=1 to proceed loudly \
                 (#3731 fail-closed)."
            );
            return Err(fail("riot-absent"));
        }
    }

    // Validate every member exists + is riot-valid (don't deploy a broken model).
    for ttl in &set {
        if !Path::new(ttl).exists() {
            return Err(fail(&format!("ttl-not-found:{ttl}")));
        }
        if riot_here {
            let riot_bin = env_or("RIOT_BIN", "riot");
            let status = Command::new(&riot_bin).arg("--validate").arg(ttl)
                .output().map(|o| o.status.success()).unwrap_or(false);
            if !status {
                return Err(fail(&format!("riot-invalid:{ttl}")));
            }
        }
    }

    // Step 1: stage the SET into a fresh staging graph (GSP POST merges).
    let _ = curl(&["-s", "-X", "DELETE", "-o", "/dev/null",
        &format!("{gsp}?graph={staging}")]);
    for ttl in &set {
        let code = curl(&["-s", "-o", "/dev/null", "-w", "%{http_code}", "-X", "POST",
            "-H", "Content-Type: text/turtle", "--data-binary", &format!("@{ttl}"),
            &format!("{gsp}?graph={staging}")])?;
        if !ok_http(&code) {
            // Name the credential state, never just the store's answer. A bare
            // 401 sent two roles looking at Fuseki when the cause was an empty
            // FUSEKI_ADMIN_PASSWORD in the calling environment.
            if code == "401" && fuseki_auth().is_empty() {
                return Err(fail(&no_credential_refusal("staging-load")));
            }
            return Err(fail(&format!("staging-load-http-{code}")));
        }
    }

    // #3536 — RETIRE_ABSENT. Opt-in only, and even opted in the empty-staging
    // guard runs first: retire deletes live domain subjects ABSENT from
    // staging, so zero domains in staging would delete every live domain.
    // That is the 2026-06-26 wipe, and this is its last backstop.
    let mut retire_clause = String::new();
    if retire_absent_on(std::env::var("RETIRE_ABSENT").ok().as_deref()) {
        let c = "https://jeffbridwell.com/chorus#";
        let staged = curl(&["-s", "--data-urlencode",
            &format!("query=SELECT (COUNT(DISTINCT ?s) AS ?n) WHERE {{ GRAPH <{staging}> \
                      {{ ?s a ?t . FILTER(?t = <{c}Domain>) }} }}"),
            "-H", "Accept: text/csv", &query]).unwrap_or_default();
        if let Err(why) = retire_guard_allows(verify_missing(&staged)) {
            eprintln!("athena-deploy: {why}");
            let _ = curl(&["-s", "-X", "DELETE", "-o", "/dev/null", &format!("{gsp}?graph={staging}")]);
            return Err(fail("retire-guard-empty-staging"));
        }
        retire_clause = format!(
            "DELETE {{ GRAPH <{ontology}> {{ ?s ?p ?o }} }} WHERE {{ GRAPH <{ontology}> \
             {{ ?s a <{c}Domain> ; ?p ?o }} FILTER NOT EXISTS {{ GRAPH <{staging}> {{ ?s ?q ?r }} }} }} ; "
        );
    }

    // Step 2: additive merge (delete-staged-subjects-then-insert), one transaction.
    // DEPLOY_BNODE_CLEANUP=0 disables it — only so the negative proof can
    // show the growth it prevents.
    let bnodes = if env_or("DEPLOY_BNODE_CLEANUP", "1") == "1" {
        bnode_cleanup(&staging, &ontology, 6, 6)
    } else {
        String::new()
    };
    // #4338 / #4695 — merge, domain rehoming, and role drops in one transaction.
    let sparql = deploy_transaction_sparql(&staging, &ontology, plan.is_some(), &retire_clause, &bnodes);
    let mcode = curl(&["-s", "-o", "/dev/null", "-w", "%{http_code}", "-X", "POST",
        "-H", "Content-Type: application/sparql-update", "--data-binary", &sparql, &update])?;
    if !ok_http(&mcode) {
        let _ = curl(&["-s", "-X", "DELETE", "-o", "/dev/null", &format!("{gsp}?graph={staging}")]);
        return Err(fail(&format!("merge-http-{mcode}")));
    }

    // Step 3 — verify. NOT "is the graph non-empty": that passes even when the
    // merge dropped every staged subject, and it cannot fail against a dead
    // query endpoint either. Ask how many staged subjects are ABSENT after the
    // merge, before staging is dropped, and refuse on an unanswered question
    // (#3726 single-request-truth, #3731 fail-closed).
    let c = "https://jeffbridwell.com/chorus#";
    let vresp = curl(&["-s", "--data-urlencode",
        &format!("query=SELECT (COUNT(DISTINCT ?s) AS ?n) WHERE {{ GRAPH <{staging}> {{ ?s ?p ?o }} \
                  FILTER NOT EXISTS {{ {{ GRAPH <{ontology}> {{ ?s ?q ?r }} }} UNION {{ GRAPH <{DOMAINS_GRAPH}> {{ ?s ?q ?r }} }} UNION {{ GRAPH <{staging}> {{ ?s a <{c}Role> }} }} }} }}"),
        "-H", "Accept: text/csv", &query]).unwrap_or_default();
    let verdict = verify_missing(&vresp);
    let _ = curl(&["-s", "-X", "DELETE", "-o", "/dev/null", &format!("{gsp}?graph={staging}")]);
    match verdict {
        None => {
            eprintln!(
                "athena-deploy: VERIFY could not ask <{ontology}> — refusing to pass a blind \
                 verify (#3726 single-request-truth)"
            );
            return Err(fail("verify-unanswered"));
        }
        Some(0) => {}
        Some(n) => return Err(fail(&format!("verify-missing-{n}"))),
    }

    emit_spine(&chorus_log, "athena.deployed", &role,
        &[("graph", ontology.clone()), ("members", set.len().to_string())]);
    // #3561 compatibility — everything watching the deploy reads the bash's
    // names. Both pairs are emitted until every reader is repointed; dropping
    // one at the swap is how a dashboard goes blind without anyone noticing.
    emit_spine(&chorus_log, "model.deployed", &role,
        &[("graph", ontology.clone()), ("members", set.len().to_string())]);

    // #3736 — stamp which commit this store was deployed from. Not decoration:
    // the source-delete guard (#4125) reads deployedFromCommit to know what to
    // diff the working tree against, so without the stamp that guard can never
    // run. Caught by the graph diff against the bash, not by reading the code
    // — it was the only real difference between the two, two triples.
    // #4515 — a landed card's deploy is stamped with the card's merged commit,
    // not whatever canonical's HEAD has moved on to since.
    let stamp_sha = plan.and_then(|p| p.commit.clone())
        .or_else(|| run_git(&root, &["rev-parse", "HEAD"])).unwrap_or_else(|| "unknown".into());
    let stamp_ts = Command::new("date").args(["-u", "+%Y-%m-%dT%H:%M:%SZ"]).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let stamp = format!(
        "DELETE WHERE {{ GRAPH <{ontology}> {{ <urn:chorus:model-deploy> ?p ?o }} }};\n\
         INSERT DATA {{ GRAPH <{ontology}> {{ \
         <urn:chorus:model-deploy> <urn:chorus:vocab#deployedFromCommit> \"{stamp_sha}\" ; \
         <urn:chorus:vocab#deployedAt> \"{stamp_ts}\" . }} }}"
    );
    let scode = curl(&["-s", "-o", "/dev/null", "-w", "%{http_code}", "-X", "POST",
        "-H", "Content-Type: application/sparql-update", "--data-binary", &stamp, &update])?;
    if !ok_http(&scode) {
        // #3736 — a deploy nobody can tie to a commit is unverifiable, so this
        // fails loud rather than passing with the model already applied.
        return Err(fail(&format!("stamp-write-failed-http-{scode}")));
    }
    println!("athena-deploy: stamped deployedFromCommit={stamp_sha}");

    // #4576 — flatten sh:node at load: every shape that names another with sh:node
    // (chorus:CoreShape) gets that shape's properties as its own, so every reader
    // that walks sh:property (athena-make, -gen, -validate, -model, the atlas)
    // sees them with no change. One source place, the TTL; the store carries all.
    let flat = flatten_node_shapes_sparql(&ontology);
    let fcode = curl(&["-s", "-o", "/dev/null", "-w", "%{http_code}", "-X", "POST",
        "-H", "Content-Type: application/sparql-update", "--data-binary", &flat, &update])?;
    if !ok_http(&fcode) {
        return Err(fail(&format!("sh-node-flatten-failed-http-{fcode}")));
    }
    println!("athena-deploy: flattened sh:node shapes in <{ontology}>");

    // #4576 — a role-slug creator becomes its Principal; nothing else is filled in
    // on old rows (Jeff 2026-10-17 12:58).
    match backfill_core_stamps(&ontology, &query, &update) {
        Ok(line) => println!("athena-deploy: {line}"),
        Err(e) => return Err(fail(&e)),
    }

    // #3752 — execute what `athena-model retire-claim` staged. Fail-closed at
    // every ask, idempotent on absent, and every delete backed up first (AC3).
    let retirements_file = env_or(
        "RETIREMENTS_FILE",
        &format!("{src}/designing/schemas/model-retirements.jsonl"),
    );
    if Path::new(&retirements_file).is_file() {
        let text = std::fs::read_to_string(&retirements_file)
            .map_err(|e| fail(&format!("retirements-unreadable:{e}")))?;
        let ctx = StoreCtx {
            gsp: gsp.clone(), query: query.clone(), update: update.clone(),
            chorus_log: chorus_log.clone(), role: role.clone(),
        };
        let mut actions = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let n = i + 1;
            let entry = match parse_retirement(line) {
                Ok(Some(e)) => e,
                Ok(None) => continue,
                Err(why) => {
                    eprintln!(
                        "athena-deploy: RETIREMENTS line {n} is MALFORMED — refusing the deploy \
                         (fail-closed, #3752): {why}"
                    );
                    return Err(fail(&format!("retirement-staging-malformed:line-{n}")));
                }
            };
            actions.push((n, retirement_action(&entry, &ontology)));
        }
        // #3752 reopen 1 — one presence query per graph for every subject
        // retirement; only a subject still there goes through backup + delete.
        let gone = absent_subjects(&ctx, &actions);
        let retiring = classes_retired(&actions);
        for (n, action) in &actions {
            if let RetireAction::Subject { iri, graph } = action {
                if gone.contains(&(graph.clone(), iri.clone())) {
                    println!("athena-deploy: <{graph}> subject <{iri}> already absent (idempotent — previously retired)");
                    continue;
                }
            }
            run_retirement_with(action, *n, &ctx, &retiring, None)?;
        }
    }

    // #4579 reopen 2 — after every write to the model, before anything restarts on it
    let empties = curl(&["-s", "--data-urlencode", &format!("query={}", empty_property_nodes_sparql(&ontology)),
        "-H", "Accept: text/csv", &query]).ok().and_then(|b| csv_count(&b));
    empty_property_nodes_verdict(empties).map_err(|e| fail(&e))?;
    println!("athena-deploy: 0 empty property nodes in <{ontology}>");

    // #3536 AC2 / #3731 — the SHACL report. Non-gating, three distinguishable
    // states, full deploys only (SHACL_REPORT=1 is the test seam).
    if full
        || std::env::var("SHACL_REPORT").as_deref() == Ok("1")
    {
        let report = run_shacl_report(&root, &set);
        match &report {
            ShaclReport::Ran { violations } => println!(
                "athena-deploy: SHACL report (V2 shapes, non-gating) — {violations} violation(s) \
                 [migration-progress signal, not a gate]"
            ),
            ShaclReport::Crashed => eprintln!(
                "athena-deploy: SHACL validator CRASHED — violations UNKNOWN, not 0 \
                 (#3731; report-only, deploy continues)"
            ),
            ShaclReport::ValidatorAbsent => eprintln!(
                "athena-deploy: SHACL report SKIPPED — validator not installed; model deployed \
                 WITHOUT the V2-shape report (#3731; not a clean-run signal)"
            ),
        }
        emit_spine(&chorus_log, "model.deploy.shacl", &role, &[
            ("graph", ontology.clone()),
            ("violations", report.violations_field()),
            ("gating", "false".to_string()),
            ("status", report.status_field().to_string()),
        ]);
    }

    // #4229 — then the eight domain sets, from the manifest. A TTL= partial
    // run deploys ONLY what it was given, the same gate the bash applies.
    let mut deployed: Vec<String> = Vec::new();
    if full {
        let manifest_path = env_or(
            "DOMAIN_SET_MANIFEST",
            &format!("{src}/platform/config/domain-set-manifest.txt"),
        );
        // A missing manifest is a REFUSAL. Treating it as "no sets" is how a
        // run deploys 2 files where it was asked for 41 and reports success.
        let text = std::fs::read_to_string(&manifest_path)
            .map_err(|e| fail(&format!("domain-set-manifest-unreadable:{manifest_path}:{e}")))?;
        let sets = parse_domain_sets(&text).map_err(|e| fail(&e))?;

        // #4254 — one word, one concept, per scheme. Runs over every file in
        // every set, because the two concepts claiming one word usually sit in
        // two roles' files, the way #4250's duplicate properties did.
        //
        // REPORTS, never refuses. Jeff, 2026-09-21: non-blocking until the
        // vocabulary stabilises — we start from colliding words, so a refusal
        // on day one would stop every deploy and take the nightly with it. The
        // count it prints IS the trigger for the card that flips it to a
        // refusal: when the count reaches zero, the guard can bite.
        let mut vocab_files: Vec<(String, String)> = Vec::new();
        for ds in &sets {
            for f in &ds.files {
                let path = format!("{src}/{f}");
                if let Ok(text) = std::fs::read_to_string(&path) {
                    vocab_files.push((f.clone(), text));
                }
            }
        }
        let collisions = duplicate_concept_labels(&vocab_files);
        eprintln!(
            "athena-deploy: vocabulary label collisions: {} (#4254, reporting only)",
            collisions.len()
        );
        for c in collisions.iter().take(20) {
            eprintln!("  {c}");
        }
        if !collisions.is_empty() {
            eprintln!(
                "  -> one skos:prefLabel per idea per scheme. A word that genuinely means \
                 two things belongs in two schemes; otherwise one of the two is renamed."
            );
        }

        // The blind spot, counted. Reported beside the collisions so the number
        // that CAN go to zero is never read as "nothing repeats anywhere".
        // #4254 — how many terms name nothing that exists yet. Counted from
        // skos:exactMatch, never from a hand-written marker: a marker nothing
        // reads is a comment (Wren, 2026-09-21).
        let ungrounded = ungrounded_concepts(&vocab_files);
        eprintln!(
            "athena-deploy: vocabulary terms naming nothing in the model: {} (#4254, reported)",
            ungrounded.len()
        );
        for u in ungrounded.iter().take(20) {
            eprintln!("  {u}");
        }

        let repeats = cross_scheme_repeats(&vocab_files);
        eprintln!(
            "athena-deploy: vocabulary cross-scheme repeats: {} (#4254, reported not judged — \
             not part of the refusal trigger)",
            repeats.len()
        );
        for r in repeats.iter().take(20) {
            eprintln!("  {r}");
        }

        let ctx = StoreCtx {
            gsp: gsp.clone(),
            query: query.clone(),
            update: update.clone(),
            chorus_log: chorus_log.clone(),
            role: role.clone(),
        };
        for ds in &sets {
            deployed.push(deploy_domain_set(ds, &src, &ctx)?);
        }
    } else if let Some(p) = plan {
        // #4515 — only the sets the card's files belong to, each whole.
        let ctx = StoreCtx {
            gsp: gsp.clone(),
            query: query.clone(),
            update: update.clone(),
            chorus_log: chorus_log.clone(),
            role: role.clone(),
        };
        for ds in &p.sets {
            deployed.push(deploy_domain_set(ds, &src, &ctx)?);
        }
    }

    Ok(format!(
        "athena-deploy: deployed {} model file(s) -> <{}> (additive merge, siblings preserved){}",
        set.len(),
        ontology,
        if deployed.is_empty() {
            String::new()
        } else {
            format!("\n  {}", deployed.join("\n  "))
        }
    ))
}

/// #4229 — the ONE set leg, carrying every refusal `stage_merge_set()` makes
/// plus the two that four of the bash's copies were missing. The bash wrote
/// this eight times; here it runs once per manifest row.
///
/// Order matters and is the bash's: validate every file BEFORE touching the
/// store, so a broken member cannot leave a half-loaded staging graph behind.
pub fn deploy_domain_set(set: &DomainSet, root: &str, ctx: &StoreCtx) -> Result<String, String> {
    let staging = format!("{}-staging-deploy", set.graph);
    let fail = |reason: &str| -> String {
        emit_spine(&ctx.chorus_log, "model.deploy.failed", &ctx.role,
            &[("graph", set.graph.clone()), ("reason", reason.to_string())]);
        format!("athena-deploy: {} — {reason}", set.name)
    };

    // 1 + 2 — every member exists and parses, before any write.
    for f in &set.files {
        let path = format!("{}/{}", root.trim_end_matches('/'), f);
        if !Path::new(&path).exists() {
            return Err(fail(&format!("{}-ttl-not-found:{f}", set.name)));
        }
        if riot_available() {
            let ok = Command::new("riot").arg("--validate").arg(&path)
                .output().map(|o| o.status.success()).unwrap_or(false);
            if !ok {
                return Err(fail(&format!("riot-invalid-{}:{f}", set.name)));
            }
        }
    }

    // 3 — a staging graph left by a previous run is not a base to build on.
    let _ = curl(&["-s", "-X", "DELETE", "-o", "/dev/null", &format!("{}?graph={staging}", ctx.gsp)]);
    for f in &set.files {
        let path = format!("{}/{}", root.trim_end_matches('/'), f);
        let code = curl(&["-s", "-o", "/dev/null", "-w", "%{http_code}", "-X", "POST",
            "-H", "Content-Type: text/turtle", "--data-binary", &format!("@{path}"),
            &format!("{}?graph={staging}", ctx.gsp)])?;
        if !ok_http(&code) {
            if code == "401" && fuseki_auth().is_empty() {
                return Err(fail(&no_credential_refusal(&format!("{}-staging", set.name))));
            }
            return Err(fail(&format!("{}-staging-http-{code}", set.name)));
        }
    }

    // #4254 — a set that OWNS its graph replaces it. Everything already in the
    // live graph goes, so a term removed from source actually leaves the STORE
    // rather than surviving the merge as a ghost. Only reachable for a set the
    // parse guard has confirmed is the sole writer of this graph.
    if set.replace {
        let dcode = curl(&["-s", "-o", "/dev/null", "-w", "%{http_code}", "-X", "DELETE",
            &format!("{}?graph={}", ctx.gsp, set.graph)])?;
        // 404 is "already absent", which is the state we wanted. Anything else
        // failing is a REFUSAL: replacing means the old rows must be gone, and
        // continuing on a failed delete would merge into them instead.
        if !ok_http(&dcode) && dcode != "404" {
            let _ = curl(&["-s", "-X", "DELETE", "-o", "/dev/null", &format!("{}?graph={staging}", ctx.gsp)]);
            return Err(fail(&format!("{}-replace-delete-http-{dcode}", set.name)));
        }
    }

    // 4 — per-subject additive merge, one transaction. Siblings survive.
    let sparql = merge_sparql(&staging, &set.graph);
    let mcode = curl(&["-s", "-o", "/dev/null", "-w", "%{http_code}", "-X", "POST",
        "-H", "Content-Type: application/sparql-update", "--data-binary", &sparql, &ctx.update])?;
    if !ok_http(&mcode) {
        let _ = curl(&["-s", "-X", "DELETE", "-o", "/dev/null", &format!("{}?graph={staging}", ctx.gsp)]);
        return Err(fail(&format!("{}-merge-http-{mcode}", set.name)));
    }

    // 5 + 6 — the verify the Rust verb did not have: how many staged subjects
    // are ABSENT from the live graph after the merge. "The graph is non-empty"
    // passes even when the merge dropped every subject, which is a check that
    // cannot tell the two states it exists to separate (#3734). Asked BEFORE
    // staging is dropped, and an unanswered question is a refusal, never a pass.
    let resp = curl(&["-s", "--data-urlencode",
        &format!("query=SELECT (COUNT(DISTINCT ?s) AS ?n) WHERE {{ GRAPH <{staging}> {{ ?s ?p ?o }} \
                  FILTER NOT EXISTS {{ GRAPH <{}> {{ ?s ?q ?r }} }} }}", set.graph),
        "-H", "Accept: text/csv", &ctx.query])?;
    let _ = curl(&["-s", "-X", "DELETE", "-o", "/dev/null", &format!("{}?graph={staging}", ctx.gsp)]);
    let missing = match verify_missing(&resp) {
        Some(n) => n,
        None => return Err(fail(&format!("{}-verify-unanswered", set.name))),
    };
    if missing != 0 {
        return Err(fail(&format!("{}-verify-missing-{missing}", set.name)));
    }

    // The SET NAME rides the event, so the spine stays queryable by it. In the
    // bash each set's messages were a copy, and the practices block said
    // "principles" throughout — the copy bug #4011 exists to catch. One
    // implementation reading a name from data cannot make that mistake.
    emit_spine(&ctx.chorus_log, "model.deployed", &ctx.role, &[
        ("graph", set.graph.clone()),
        ("set", set.name.clone()),
        ("files", set.files.len().to_string()),
    ]);
    Ok(format!("{}: {} file(s) -> <{}>", set.name, set.files.len(), set.graph))
}

/// Read the verify answer. `None` means the store did not answer the question
/// — which the bash calls `verify-unanswered` and refuses on, because a blind
/// verify that passes is worse than no verify (#3726). A CSV whose first line
/// is not the `n` header is not an answer.
pub fn verify_missing(csv: &str) -> Option<usize> {
    let mut lines = csv.lines().filter(|l| !l.trim().is_empty());
    let header = lines.next()?.trim();
    if header != "n" {
        return None;
    }
    let last = lines.next_back().or_else(|| Some(""))?;
    let digits: String = last.chars().filter(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// A COUNT answer, from either shape the store returns: CSV with an `n`
/// header, or SPARQL-results JSON. `None` means the store did not answer the
/// question, which every caller here treats as a refusal rather than a zero.
pub fn count_from_answer(body: &str) -> Option<usize> {
    if let Some(n) = verify_missing(body) {
        return Some(n);
    }
    // {"results":{"bindings":[{"n":{"value":"42"}}]}}
    let b = body.find("\"bindings\"")?;
    let v = body[b..].find("\"value\"")?;
    let rest = &body[b + v..];
    let q1 = rest.find(':')?;
    let after = rest[q1 + 1..].trim_start();
    let inner = after.strip_prefix('"')?;
    let end = inner.find('"')?;
    inner[..end].parse().ok()
}

/// #4338 — what athena-make serves, as text a run can keep and compare: one
/// `route <collection>` line per discovery entry, sorted, and `domains <n>`.
/// REFUSES rather than snapshotting nothing: a discovery document with no
/// collections, or a count the store did not answer, is an unmeasured state,
/// and a comparison against it would pass every drop.
pub fn served_snapshot(discovery: &str, domain_count_answer: &str) -> Result<String, String> {
    let mut routes: Vec<&str> = discovery
        .split("\"collection\"")
        .skip(1)
        .filter_map(|rest| {
            let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
            rest.find('"').map(|end| &rest[..end])
        })
        .collect();
    routes.sort();
    routes.dedup();
    if routes.is_empty() {
        return Err("served-snapshot: the discovery document lists no collection — unmeasured, not empty".into());
    }
    let n = count_from_answer(domain_count_answer)
        .ok_or("served-snapshot: the store did not answer the Domain count — unmeasured")?;
    let mut out: Vec<String> = routes.iter().map(|r| format!("route {r}")).collect();
    out.push(format!("domains {n}"));
    Ok(out.join("\n") + "\n")
}

/// #4338 — what a land took away: every route served before and not after, and a
/// Domain count that went down. Additions are not drops. The 2026-10-02 15:51 land
/// would have read `domains 60 -> 49` plus a route per lost class, and failed.
pub fn served_drops(before: &str, after: &str) -> Vec<String> {
    let routes = |t: &str| -> Vec<String> {
        t.lines().filter_map(|l| l.strip_prefix("route ")).map(str::to_string).collect()
    };
    let domains = |t: &str| -> Option<usize> {
        t.lines().find_map(|l| l.strip_prefix("domains ")).and_then(|n| n.trim().parse().ok())
    };
    let now = routes(after);
    let mut out: Vec<String> = routes(before)
        .into_iter()
        .filter(|r| !now.contains(r))
        .map(|r| format!("route gone: {r}"))
        .collect();
    match (domains(before), domains(after)) {
        (Some(b), Some(a)) if a < b => out.push(format!("domains {b} -> {a}")),
        (Some(_), Some(_)) => {}
        _ => out.push("domain count missing from a snapshot — unmeasured".into()),
    }
    out
}

/// #4338 — a land that removes a route or a Domain ON PURPOSE names each drop,
/// exactly as `served_drops` prints it, in ATHENA_ALLOW_DROPS (one per line).
/// Only an exact match passes; anything else the land took away still refuses.
pub fn unapproved_drops(drops: Vec<String>, allow: &str) -> Vec<String> {
    let allowed: Vec<&str> = allow.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    drops.into_iter().filter(|d| !allowed.contains(&d.as_str())).collect()
}

const DOMAIN_COUNT_QUERY: &str = "SELECT (COUNT(DISTINCT ?d) AS ?n) WHERE { GRAPH <urn:chorus:domains:domains> \
    { ?d a <https://jeffbridwell.com/chorus#Domain> } }";

/// #4338 — read the live snapshot: athena-make's discovery document at `api`,
/// and the Domain count from FUSEKI_QUERY.
pub fn read_served(api: &str) -> Result<String, String> {
    read_served_from(api, &env_or("FUSEKI_QUERY", "http://localhost:3030/pods/query"))
}

/// #4423 — the same snapshot, naming the store explicitly (staging audits read
/// prod's API + /pods and the staging API + /staging in one run).
pub fn read_served_from(api: &str, query: &str) -> Result<String, String> {
    let disco = curl(&["-s", "-m", "10", &format!("{}/", api.trim_end_matches('/'))])?;
    let count = curl(&["-s", "--data-urlencode", &format!("query={DOMAIN_COUNT_QUERY}"),
        "-H", "Accept: text/csv", query])?;
    served_snapshot(&disco, &count)
}

/// #4452 — the land restarts athena-make while the athena run reads it: athena
/// starts at merge and werk-deploy-prod restarts the door a minute later, so a read
/// can land mid-restart (2026-10-12 #4081: "the discovery document lists no
/// collection", and the model never reached the store). An unmeasured read is
/// retried until the door answers or `tries` run out; then the LAST reason is
/// returned, still a refusal. A snapshot is never taken of a half-started door.
pub fn wait_until_served(mut read: impl FnMut() -> Result<String, String>, tries: u32, pause: &dyn Fn(u32)) -> Result<String, String> {
    let mut last = String::from("served-snapshot: never read");
    for i in 0..tries.max(1) {
        match read() {
            Ok(s) => return Ok(s),
            Err(e) => last = e,
        }
        if i + 1 < tries {
            pause(i);
        }
    }
    Err(format!("{last} (still so after {} tries — the door was restarting or down)", tries.max(1)))
}

/// `read_served`, waiting (bounded) for a door that is mid-restart. Default 24
/// tries 5 s apart, about two minutes: a restart that has not answered by then
/// is a real failure, named.
pub fn read_served_ready(api: &str) -> Result<String, String> {
    let tries = env_or("ATHENA_SERVED_TRIES", "24").parse().unwrap_or(24);
    wait_until_served(|| read_served(api), tries, &|_| std::thread::sleep(std::time::Duration::from_secs(5)))
}

/// Where the store is and who is deploying. Threaded rather than re-read per
/// set so every leg of one run talks to the same store.
pub struct StoreCtx {
    pub gsp: String,
    pub query: String,
    pub update: String,
    pub chorus_log: String,
    pub role: String,
}

/// Build the BOM-stripped union and ask the validator. The union file must end
/// in `.ttl` — Jena picks its parser from the extension, and an extensionless
/// mktemp name killed every full deploy before it read a triple (#4085).
fn run_shacl_report(root: &str, set: &[String]) -> ShaclReport {
    let shacl_bin = env_or("SHACL_BIN", "shacl");
    let available = Command::new("sh").arg("-c").arg(format!("command -v {shacl_bin}"))
        .output().map(|o| o.status.success()).unwrap_or(false);
    if !available {
        return ShaclReport::ValidatorAbsent;
    }
    let union = std::env::temp_dir().join(format!("athena-deploy-union-{}.ttl", std::process::id()));
    let mut body = String::new();
    for m in set {
        if let Ok(text) = std::fs::read_to_string(m) {
            body.push_str(strip_bom(&text));
            body.push('\n');
        }
    }
    if std::fs::write(&union, body).is_err() {
        return ShaclReport::Crashed;
    }
    let shapes = format!("{root}/roles/silas/ontology/chorus.ttl");
    let out = Command::new(&shacl_bin)
        .args(["validate", "--shapes", &shapes, "--data"])
        .arg(&union)
        .output();
    let _ = std::fs::remove_file(&union);
    match out {
        Ok(o) if o.status.success() => ShaclReport::Ran {
            violations: shacl_violations(&String::from_utf8_lossy(&o.stdout)),
        },
        _ => ShaclReport::Crashed,
    }
}

/// The (graph, subject) pairs of subject retirements the store says are gone,
/// asked in chunks of 200 per graph. A chunk the store does not answer adds
/// nothing, so those subjects take the per-subject path as before.
fn absent_subjects(ctx: &StoreCtx, actions: &[(usize, RetireAction)]) -> std::collections::BTreeSet<(String, String)> {
    let mut by_graph: std::collections::BTreeMap<&str, Vec<&str>> = std::collections::BTreeMap::new();
    for (_, a) in actions {
        if let RetireAction::Subject { iri, graph } = a {
            by_graph.entry(graph.as_str()).or_default().push(iri.as_str());
        }
    }
    let mut gone = std::collections::BTreeSet::new();
    for (graph, iris) in by_graph {
        for chunk in iris.chunks(200) {
            let q = subjects_present_query(graph, chunk);
            let body = curl(&["-s", "--data-urlencode", &format!("query={q}"),
                "-H", "Accept: application/sparql-results+json", &ctx.query]).unwrap_or_default();
            if let Some(present) = subjects_from_answer(&body) {
                for iri in chunk {
                    if !present.contains(*iri) {
                        gone.insert((graph.to_string(), iri.to_string()));
                    }
                }
            }
        }
    }
    gone
}

/// Execute one decided retirement. Every delete asks `delete_guard` first, so
/// subject and class retirement get the backup rule the bash gives only to
/// whole-graph — AC3, and subject retirement is the leg #4216's 226 rows went
/// through with nothing written down.
/// #4757 — the classes this deploy's file also retires, by local name: its rows
/// (retire_class) or the class itself (retire_subject; Kade: Note has a claim and no rows).
pub fn classes_retired(actions: &[(usize, RetireAction)]) -> std::collections::BTreeSet<String> {
    actions.iter().filter_map(|(_, a)| match a {
        RetireAction::Class { class, .. } => Some(class.rsplit('#').next().unwrap_or(class).to_string()),
        RetireAction::Subject { iri, .. } => Some(iri.rsplit('#').next().unwrap_or(iri).to_string()),
        _ => None,
    }).collect()
}

/// #4757 — may a claim be retired while its class is served? Only when the same deploy
/// retires the class itself: the door serves a class BECAUSE a domain claims it, so
/// "unserve first" can never come true for a class whose claim and rows go together.
/// A served claim with no class retirement beside it still refuses (#3752).
pub fn served_claim_may_retire(class: &str, retiring: &std::collections::BTreeSet<String>) -> bool {
    retiring.contains(class)
}

/// One retirement against a store. Public so a test can drive the real path (#5002 AC4).
pub fn run_retirement(action: &RetireAction, line: usize, ctx: &StoreCtx) -> Result<(), String> {
    run_retirement_with(action, line, ctx, &std::collections::BTreeSet::new(), None)
}

/// #5002 (code review 11-18, Silas 17:32) — the name-prefix window's "today", passed in by a
/// test rather than read from an env var on the prod path. Prod always asks the clock.
pub fn run_retirement_on(action: &RetireAction, line: usize, ctx: &StoreCtx, today: &str) -> Result<(), String> {
    run_retirement_with(action, line, ctx, &std::collections::BTreeSet::new(), Some(today))
}

fn run_retirement_with(action: &RetireAction, line: usize, ctx: &StoreCtx, retiring: &std::collections::BTreeSet<String>, today: Option<&str>) -> Result<(), String> {
    let refuse = |reason: String| -> String {
        emit_spine(&ctx.chorus_log, "model.deploy.failed", &ctx.role,
            &[("reason", reason.clone()), ("line", line.to_string())]);
        format!("athena-deploy: retirement line {line} — {reason}")
    };
    match action {
        RetireAction::Skip { status, target } => {
            println!("athena-deploy: retirement line {line} is '{status}', not staged — skipping (#3788)");
            emit_spine(&ctx.chorus_log, "model.retirement.skipped", &ctx.role, &[
                ("line", line.to_string()), ("status", status.clone()), ("target", target.clone()),
            ]);
            Ok(())
        }
        RetireAction::Claim { domain, class, graph } => {
            if domain.is_empty() || class.is_empty() {
                return Err(refuse("retirement-entry-empty".into()));
            }
            // Serve-gate at EXECUTE time. The verb's own check runs at STAGE
            // time, and a surface can come back up in between — Wren's window.
            let owl = env_or("OWL_API_URL", "http://localhost:3360");
            let served = curl(&["-s", "-m", "5", &format!("{owl}/__model_deploy_probe__")])
                .unwrap_or_default();
            if !serve_check_answered(&served) {
                // #4080 — DEFER, do not die. This used to exit before the
                // security set loaded, so a fresh werk store landed 0 Principal
                // rows and every token was refused. Try again on the next
                // deploy that can answer; the rest of this one proceeds.
                eprintln!(
                    "athena-deploy: RETIREMENT serve-check UNANSWERED (athena-make gave no \
                     route list) — refusing to execute claim retirements blind (#3752)"
                );
                emit_spine(&ctx.chorus_log, "model.retirement.deferred", &ctx.role, &[
                    ("reason", "retirement-serve-check-unanswered".to_string()),
                    ("line", line.to_string()),
                ]);
                return Ok(());
            }
            let route = route_for_class(class);
            if route_is_served(&served, &route) && served_claim_may_retire(class, retiring) {
                println!("athena-deploy: claim {domain}->{class} retires while /{route} is served: this deploy retires the class too (#4757)");
            } else if route_is_served(&served, &route) {
                eprintln!(
                    "athena-deploy: RETIREMENT REFUSED — class {class} is SERVED at /{route} \
                     RIGHT NOW (surface came up since staging); unserve first (#3752)"
                );
                return Err(refuse("retirement-claim-served-at-execute".into()));
            }
            let base = "https://jeffbridwell.com/chorus#";
            let (s_iri, p_iri, o_iri) = (
                format!("{base}{domain}"),
                format!("{base}definesVocabulary"),
                format!("{base}{class}"),
            );
            // The entry's OWN graph, not the ontology graph: a claim is a
            // triple in whatever graph the staging line names.
            let label = format!("claim {domain}->{class}");
            ask_delete_verify(
                ctx, line, &label, &graph,
                &format!("ASK {{ GRAPH <{graph}> {{ <{s_iri}> <{p_iri}> <{o_iri}> }} }}"),
                &format!("DELETE DATA {{ GRAPH <{graph}> {{ <{s_iri}> <{p_iri}> <{o_iri}> }} }}"),
            )
        }
        RetireAction::Triple { s, p, o, graph } => {
            let iri_ok = |x: &str| !x.is_empty() && x.contains(':') && !x.contains(['<', '>', '"', ' ', '{', '}', '\n']);
            if !(iri_ok(s) && iri_ok(p) && iri_ok(o)) {
                return Err(refuse("retirement-entry-empty".into()));
            }
            let label = format!("triple <{s}> <{p}> <{o}>");
            ask_delete_verify(
                ctx, line, &label, graph,
                &format!("ASK {{ GRAPH <{graph}> {{ <{s}> <{p}> <{o}> }} }}"),
                &format!("DELETE DATA {{ GRAPH <{graph}> {{ <{s}> <{p}> <{o}> }} }}"),
            )
        }
        RetireAction::Subject { iri, graph } => {
            let (count, construct, delete) = subject_retirement_sparql(iri, graph);
            guarded_delete(ctx, line, &format!("<{graph}> subject <{iri}>"), &count, &construct, &delete)
        }
        RetireAction::Merge { from, into, graph } => {
            if from.is_empty() || into.is_empty() || from == into {
                return Err(refuse("merge-entry-needs-from-and-a-different-into".into()));
            }
            let (count, construct, update) = merge_refs_sparql(from, into, graph);
            guarded_delete(ctx, line, &format!("<{graph}> refs <{from}> -> <{into}>"), &count, &construct, &update)?;
            let (count, construct, delete) = subject_retirement_sparql(from, graph);
            guarded_delete(ctx, line, &format!("<{graph}> subject <{from}>"), &count, &construct, &delete)
        }
        RetireAction::Class { class, graph } => {
            let local = class.rsplit('#').next().unwrap_or(class).to_string();
            // Three guards before any delete, all fail-closed.
            //
            // 0. UNANSWERABLE DOOR. If athena-make cannot tell us what it
            //    serves, we do not know whether something can still read this
            //    class. Defer and try again on a deploy that can ask — never
            //    delete blind (#4080's lesson: defer, do not die).
            let owl = env_or("OWL_API_URL", "http://localhost:3360");
            let served = curl(&["-s", "-m", "5", &format!("{owl}/__model_deploy_probe__")])
                .unwrap_or_default();
            if served.trim().is_empty() {
                eprintln!("athena-deploy: CLASS retirement {local} — athena-make gave no route list; refusing to delete blind (#3752)");
                emit_spine(&ctx.chorus_log, "model.retirement.deferred", &ctx.role,
                    &[("class", class.clone()), ("reason", "class-serve-check-unanswered".into()), ("line", line.to_string())]);
                return Ok(());
            }

            //
            // 1. CLAIMED. A class no domain claims cannot be mounted; a
            //    claimed one must have its claim retired first. Asked of the
            //    MODEL, not of the served routes: a route is <domain>/<plural>
            //    and a substring match cannot tell CodeFile's /code/files from
            //    a File route — it refused File on exactly that collision.
            //    #4576 — asked of the domains graph, where a claim lives (#4338)
            //    and the only place athena-make reads one: counting every graph
            //    let a test's leftover copy of the model refuse the retirement.
            let claimed = curl(&["-s", "--data-urlencode",
                &format!("query=SELECT (COUNT(*) AS ?n) WHERE {{ GRAPH <{DOMAINS_GRAPH}> {{ ?d \
                          <https://jeffbridwell.com/chorus#definesVocabulary> <{class}> }} }}"),
                "-H", "Accept: application/sparql-results+json", &ctx.query]).unwrap_or_default();
            match count_from_answer(&claimed) {
                None => {
                    eprintln!("athena-deploy: CLASS retirement {local} — the claim check did not answer; refusing (fail-closed)");
                    emit_spine(&ctx.chorus_log, "model.retirement.deferred", &ctx.role,
                        &[("class", class.clone()), ("reason", "claim-check-unanswered".into()), ("line", line.to_string())]);
                    return Ok(());
                }
                Some(0) => {}
                Some(n) => {
                    eprintln!("athena-deploy: REFUSED — {n} domain(s) claim {local} in definesVocabulary; retire the claim first");
                    return Err(refuse(format!("class-retirement-claimed:{n}")));
                }
            }
            // 2. CONSUMERS. Any inbound edge from another subject means
            //    deleting these rows would leave dangling edges.
            let inbound = curl(&["-s", "--data-urlencode",
                &format!("query=SELECT (COUNT(*) AS ?n) WHERE {{ GRAPH <{graph}> {{ ?s a <{class}> }} \
                          GRAPH ?g2 {{ ?x ?p ?s }} FILTER(?p != \
                          <http://www.w3.org/1999/02/22-rdf-syntax-ns#type>) FILTER(?x != ?s) }}"),
                "-H", "Accept: application/sparql-results+json", &ctx.query]).unwrap_or_default();
            match count_from_answer(&inbound) {
                None => {
                    eprintln!("athena-deploy: CLASS retirement {local} — the inbound-edge check did not answer; refusing (fail-closed)");
                    emit_spine(&ctx.chorus_log, "model.retirement.deferred", &ctx.role,
                        &[("class", class.clone()), ("reason", "inbound-check-unanswered".into()), ("line", line.to_string())]);
                    return Ok(());
                }
                Some(0) => {}
                Some(n) => {
                    eprintln!("athena-deploy: REFUSED — {n} triple(s) point at rows of {local}; deleting would leave dangling edges");
                    return Err(refuse(format!("class-retirement-has-consumers:{n}")));
                }
            }
            // The class path does its own count → delete → verify, because a
            // half-done delete must NAME what it left: a count alone sends the
            // next person to re-run it blind (2026-09-18). It still backs up
            // first, through the same guard.
            let count_q = format!(
                "SELECT (COUNT(DISTINCT ?s) AS ?n) WHERE {{ GRAPH <{graph}> {{ ?s a <{class}> }} }}"
            );
            let ask_count = |q: &str| -> Option<usize> {
                curl(&["-s", "--data-urlencode", &format!("query={q}"),
                    "-H", "Accept: application/sparql-results+json", &ctx.query])
                    .ok().and_then(|b| count_from_answer(&b))
            };
            let before = ask_count(&count_q).unwrap_or(0);
            if before == 0 {
                println!("athena-deploy: class {local} already absent from <{graph}> (idempotent — previously executed)");
                return Ok(());
            }
            let code = curl(&["-s", "-o", "/dev/null", "-w", "%{http_code}", "-X", "POST",
                "--data-urlencode",
                &format!("update=DELETE {{ GRAPH <{graph}> {{ ?s ?p ?o }} }} WHERE {{ GRAPH <{graph}> {{ ?s a <{class}> ; ?p ?o }} }}"),
                &ctx.update])?;
            if !ok_http(&code) {
                eprintln!("athena-deploy: CLASS retirement {local} — the store answered {code} on the delete");
                return Err(refuse(format!("class-retirement-http-{code}")));
            }
            let after = ask_count(&count_q);
            if after != Some(0) {
                let surv = curl(&["-s", "--data-urlencode",
                    &format!("query=SELECT ?s WHERE {{ GRAPH <{graph}> {{ ?s a <{class}> }} }} LIMIT 10"),
                    "-H", "Accept: application/sparql-results+json", &ctx.query]).unwrap_or_default();
                let names: Vec<&str> = surv.match_indices("\"value\"").filter_map(|(i, _)| {
                    let rest = &surv[i..];
                    let c = rest.find(':')?;
                    let a = rest[c + 1..].trim_start().strip_prefix('"')?;
                    let e = a.find('"')?;
                    Some(&a[..e])
                }).collect();
                eprintln!(
                    "athena-deploy: CLASS retirement {local} did NOT take — {before} before, {} after",
                    after.map(|n| n.to_string()).unwrap_or_else(|| "unreadable".into())
                );
                eprintln!("athena-deploy:   survivors: {}",
                    if names.is_empty() { "<could not be listed>".to_string() } else { names.join(" ") });
                return Err(refuse("class-retirement-did-not-take".into()));
            }
            println!("athena-deploy: class retirement executed — {local} removed from <{graph}> ({before} rows)");
            emit_spine(&ctx.chorus_log, "model.retirement.executed", &ctx.role, &[
                ("line", line.to_string()),
                ("target", format!("class {class}")),
                ("rows", before.to_string()),
            ]);
            Ok(())
        }
        RetireAction::NamePrefix { prefix, rows_ceiling, versions_ceiling, until } => {
            if !name_prefix_ok(prefix) {
                return Err(refuse(format!("name-prefix-unsafe:{prefix}")));
            }
            let today = today.map(str::to_string).unwrap_or_else(||
                Command::new("date").args(["-u", "+%Y-%m-%d"]).output()
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default());
            match name_prefix_window(until, &today) {
                Err(why) => return Err(refuse(why)),
                Ok(false) => {
                    println!("athena-deploy: name prefix {prefix}: past its until {until} — spent, nothing done");
                    // #5002 (code review 11-18) — a spent line is a fact on the spine, never silent
                    emit_spine(&ctx.chorus_log, "model.retirement.skipped", &ctx.role, &[
                        ("line", line.to_string()),
                        ("status", "spent".to_string()),
                        ("target", format!("name-prefix {prefix}")),
                        ("reason", format!("spent: past until {until}")),
                    ]);
                    return Ok(());
                }
                Ok(true) => {}
            }
            let ask = |q: &str| curl(&["-s", "--data-urlencode", &format!("query={q}"),
                "-H", "Accept: application/sparql-results+json", &ctx.query]).ok().and_then(|b| count_from_answer(&b));
            let [rows, vers] = name_prefix_retirement_sparql(prefix);
            // Both ceilings before any delete: nothing is half-done on a refusal.
            let (n_rows, n_vers) = (ask(&rows.0), ask(&vers.0));
            if let Some(why) = ceiling_refusal("rows", n_rows, rows_ceiling) { return Err(refuse(why)); }
            if let Some(why) = ceiling_refusal("versions", n_vers, versions_ceiling) { return Err(refuse(why)); }
            match ask(&name_prefix_inbound_query(prefix)) {
                None => return Err(refuse("name-prefix-inbound-check-unanswered".into())),
                Some(0) => {}
                Some(n) => return Err(refuse(format!("name-prefix-rows-have-inbound-edges:{n}"))),
            }
            let dry = std::env::var("ATHENA_RETIRE_DRY_RUN").is_ok_and(|v| v == "1");
            println!("athena-deploy: {}name prefix {prefix}: {} rows, {} versions (ceilings {rows_ceiling}/{versions_ceiling}; never {})",
                if dry { "DRY RUN — " } else { "" }, n_rows.unwrap_or(0), n_vers.unwrap_or(0), NAME_PREFIX_EXCLUDED.join(", "));
            if dry { return Ok(()); }
            // each delete backs up first and verifies the dump (guarded_delete)
            guarded_delete(ctx, line, &format!("name-prefix {prefix} rows"), &rows.1, &rows.2, &rows.3)?;
            guarded_delete(ctx, line, &format!("name-prefix {prefix} versions"), &vers.1, &vers.2, &vers.3)
        }
        RetireAction::WholeGraph { graph } => guarded_delete(
            ctx, line,
            &format!("graph <{graph}>"),
            &format!("SELECT (COUNT(*) AS ?n) WHERE {{ GRAPH <{graph}> {{ ?s ?p ?o }} }}"),
            &format!("CONSTRUCT {{ ?s ?p ?o }} WHERE {{ GRAPH <{graph}> {{ ?s ?p ?o }} }}"),
            &format!("DROP GRAPH <{graph}>"),
        ),
    }
}

/// Ask, delete, verify — the shape every retirement shares. A pre-ask that
/// goes unanswered refuses rather than executing blind; already-absent is
/// idempotent and noted; and the post-verify refuses if the triple is still
/// there, so "executed but unverified" can never read as done.
fn ask_delete_verify(
    ctx: &StoreCtx, line: usize, label: &str, graph: &str, ask: &str, delete: &str,
) -> Result<(), String> {
    let refuse = |reason: String| -> String {
        emit_spine(&ctx.chorus_log, "model.deploy.failed", &ctx.role,
            &[("reason", reason.clone()), ("line", line.to_string())]);
        format!("athena-deploy: retirement line {line} — {reason}")
    };
    let present = |resp: &str| -> Option<bool> {
        if !resp.contains("\"boolean\"") {
            return None;
        }
        Some(resp.replace(' ', "").contains("\"boolean\":true"))
    };
    let pre = curl(&["-s", "--data-urlencode", &format!("query={ask}"),
        "-H", "Accept: application/sparql-results+json", &ctx.query]).unwrap_or_default();
    match present(&pre) {
        None => {
            eprintln!("athena-deploy: RETIREMENT pre-ask unanswered for {label} — refusing a blind execute");
            return Err(refuse("retirement-ask-unanswered".into()));
        }
        Some(false) => {
            println!("athena-deploy: retirement {label} already absent from <{graph}> (idempotent — previously executed)");
            return Ok(());
        }
        Some(true) => {}
    }
    let code = curl(&["-s", "-o", "/dev/null", "-w", "%{http_code}", "-X", "POST",
        "-H", "Content-Type: application/sparql-update", "--data-binary", delete, &ctx.update])?;
    if !ok_http(&code) {
        return Err(refuse(format!("retirement-delete-http-{code}")));
    }
    let post = curl(&["-s", "--data-urlencode", &format!("query={ask}"),
        "-H", "Accept: application/sparql-results+json", &ctx.query]).unwrap_or_default();
    match present(&post) {
        None => Err(refuse("retirement-verify-unanswered".into())),
        Some(true) => Err(refuse("retirement-still-present".into())),
        Some(false) => {
            println!("athena-deploy: retirement executed — {label} removed from <{graph}>");
            emit_spine(&ctx.chorus_log, "model.retirement.executed", &ctx.role,
                &[("line", line.to_string()), ("target", label.to_string())]);
            Ok(())
        }
    }
}

/// Count, dump, check the dump against the count, then delete. The order is
/// the whole rule: a delete that runs before its backup is verified has no
/// restore path, which is what 2026-05-30 cost us.
fn guarded_delete(
    ctx: &StoreCtx, line: usize, target: &str,
    count_q: &str, construct_q: &str, delete_q: &str,
) -> Result<(), String> {
    let refuse = |reason: String| -> String {
        emit_spine(&ctx.chorus_log, "model.deploy.failed", &ctx.role,
            &[("reason", reason.clone()), ("line", line.to_string())]);
        format!("athena-deploy: retirement line {line} — {reason}")
    };
    let live = curl(&["-s", "--data-urlencode", &format!("query={count_q}"),
        "-H", "Accept: application/sparql-results+json", &ctx.query])
        .ok().and_then(|b| count_from_answer(&b));
    // #3752 reopen 1 — nothing left to retire writes no backup. Every replay
    // used to dump an empty .nt per absent target: 762k empty files (#4022).
    if live == Some(0) {
        if target.starts_with("graph ") {
            println!("athena-deploy: {target} already empty (idempotent — previously retired)");
        } else {
            println!("athena-deploy: {target} already absent (idempotent — previously retired)");
        }
        return Ok(());
    }
    let dir = env_or(
        "GRAPH_BACKUP_DIR",
        &format!("{}/platform/backups/graph-retirements", env_or("CHORUS_ROOT", ".")),
    );
    let _ = std::fs::create_dir_all(&dir);
    let stamp = Command::new("date").args(["-u", "+%Y%m%dT%H%M%SZ"]).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    let safe: String = target.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let backup = format!("{dir}/{safe}-{stamp}.nt");
    let _ = curl(&["-s", "--data-urlencode", &format!("query={construct_q}"),
        "-H", "Accept: application/n-triples", "-o", &backup, &ctx.query]);
    let dumped = std::fs::read_to_string(&backup)
        .map(|t| t.lines().filter(|l| !l.trim().is_empty()).count())
        .ok();
    match delete_guard(live, dumped, target) {
        DeleteGuard::AlreadyAbsent => {
            if target.starts_with("graph ") {
                println!("athena-deploy: {target} already empty (idempotent — previously retired)");
            } else {
                println!("athena-deploy: {target} already absent (idempotent — previously retired)");
            }
            Ok(())
        }
        DeleteGuard::Refuse(why) => Err(refuse(format!("retire-refused:{why}"))),
        DeleteGuard::Proceed { backed_up } => {
            let code = curl(&["-s", "-o", "/dev/null", "-w", "%{http_code}", "-X", "POST",
                "-H", "Content-Type: application/sparql-update", "--data-binary", delete_q, &ctx.update])?;
            if !ok_http(&code) {
                return Err(refuse(format!("retire-delete-http-{code}")));
            }
            if target.starts_with("graph ") {
                println!("athena-deploy: graph retirement executed — {target} dropped ({backed_up} triple(s), backup {backup})");
            } else if target.contains(" class ") {
                println!("athena-deploy: class retirement executed — {target} ({backed_up} triple(s), backup {backup})");
            } else {
                println!("athena-deploy: retirement executed — {target} ({backed_up} triple(s), backup {backup})");
            }
            emit_spine(&ctx.chorus_log, "model.retirement.executed", &ctx.role, &[
                ("line", line.to_string()), ("target", target.to_string()),
                ("rows", backed_up.to_string()), ("backup", backup.clone()),
            ]);
            Ok(())
        }
    }
}

fn run_git(root: &str, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(root).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn riot_available() -> bool {
    let riot_bin = env_or("RIOT_BIN", "riot");
    Command::new("sh").arg("-c").arg(format!("command -v {riot_bin}"))
        .output().map(|o| o.status.success()).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #4576 — sh:node is flattened in the deploy's own graph, transitively, and
    /// never onto the target itself. The store proof (a shape naming CoreShape
    /// gains its property; a shape that does not, does not; a second run adds
    /// nothing) was run on the in-memory chorus-test dataset, 2026-10-17 08:20.
    #[test]
    fn flatten_update_targets_the_graph_and_follows_sh_node() {
        let q = flatten_node_shapes_sparql("urn:chorus:ontology");
        assert!(q.contains("INSERT { GRAPH <urn:chorus:ontology> { ?s ?k ?p } }"), "{q}");
        assert!(q.contains("?s sh:node+ ?n . ?n ?k ?p . VALUES ?k { sh:property sh:sparql }"), "rules travel with properties: {q}");
        assert!(q.contains("FILTER NOT EXISTS { ?p sh:path ?pa . ?s sh:targetClass ?tc . ?tc rdfs:subClassOf* ?anc"), "any shape the class reads wins, inherited ones too: {q}");
        assert!(q.contains("REPLACE(STR(?pa), \".*[#/]\", \"\") = REPLACE(STR(?oa)"), "compared by field name, not path: {q}");
        assert!(q.starts_with("PREFIX sh:") && q.contains("DELETE { GRAPH <urn:chorus:ontology> { ?s sh:property ?p } }"), "an earlier duplicate is removed: {q}");
        assert!(q.contains("FILTER(?s != ?n)"), "{q}");
    }

    /// #4576 — the one backfill left converts a role-slug creator to its Principal,
    /// follows the model (only classes that name CoreShape), skips test-ephemeral
    /// graphs and is bounded per pass. Nothing is invented: no date, no owner.
    #[test]
    fn core_stamp_backfill_converts_a_slug_and_invents_nothing() {
        assert_eq!(CORE_STAMPS, ["creator-iri"], "#4576: no made-up stamps on old rows (Jeff 12:58)");
        let iri = core_stamp_insert_sparql("urn:chorus:ontology", "creator-iri", 7);
        assert!(iri.contains("DELETE { GRAPH ?g { ?s dct:creator ?lit . } }") && iri.contains("principal-"), "the literal goes, the IRI comes: {iri}");
        assert!(iri.contains("^[a-z0-9-]+$") && iri.contains("LIMIT 7") && iri.contains("sh:node chorus:CoreShape") && iri.contains("test-ephemeral"), "{iri}");
        assert!(iri.contains("FILTER EXISTS { GRAPH ?pg { ?w0 a chorus:Principal } }") && !iri.contains("ownedBy"), "a Principal or nothing, never an owner: {iri}");
        assert_eq!(csv_count("n\n42\n"), Some(42));
        assert_eq!(csv_count("error"), None);
    }

    #[test]
    fn prove_trace_refuses_a_run_that_left_no_record_4195() {
        // NEGATIVE PROOF (#3734): fewer events than legs is red and names both numbers
        let e = trace_verdict("athena-1-2", 1, 4).unwrap_err();
        assert!(e.contains("1 event(s)") && e.contains("4 leg(s)") && e.contains("athena-1-2"), "{}", e);
        assert!(trace_verdict("", 9, 2).is_err(), "no trace id is a refusal, never a pass");
        assert!(trace_verdict("athena-1-2", 4, 4).is_ok());
        // the spine reader: an unreadable spine refuses; a fixture with the trace counts
        assert!(prove_trace("athena-1-2", 1, "/nonexistent/spine.log").is_err());
        // #4177 NEGATIVE PROOF: the run's events sit at the tail of a big spine and the
        // reader must NOT read it whole — 40 MB of other lines in front, 4 MB chunks.
        let big = std::env::temp_dir().join(format!("prove-trace-big-{}", std::process::id()));
        {
            use std::io::Write;
            let mut w = std::io::BufWriter::new(std::fs::File::create(&big).unwrap());
            let filler = "{\"event\":\"other.noise\",\"trace\":\"werk-0\",\"pad\":\"".to_string() + &"x".repeat(200) + "\"}\n";
            for _ in 0..(40 * 1024 * 1024 / filler.len()) { w.write_all(filler.as_bytes()).unwrap(); }
            for _ in 0..7 { w.write_all(b"{\"event\":\"athena.x\",\"trace\":\"athena-9-9\"}\n").unwrap(); }
        }
        let (n, read) = count_trace_from_tail("athena-9-9", &big.to_string_lossy(), 4 << 20, 512 << 20).unwrap();
        assert_eq!(n, 7);
        assert!(read < 20 * 1024 * 1024, "read {} bytes of a 40 MB spine — the tail reader is reading the whole file", read);
        let (n0, _) = count_trace_from_tail("athena-none", &big.to_string_lossy(), 4 << 20, 8 << 20).unwrap();
        assert_eq!(n0, 0, "an absent trace stops at the cap, never reads forever");
        let _ = std::fs::remove_file(&big);
        let dir = std::env::temp_dir().join(format!("prove-trace-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("spine.log");
        std::fs::write(&f, "{\"event\":\"athena.pipeline.started\",\"trace\":\"athena-1-2\"}\n{\"event\":\"other\",\"trace\":\"werk-9\"}\n{\"event\":\"athena.pipeline.completed\",\"trace_id\":\"athena-1-2\"}\n").unwrap();
        let p = f.to_string_lossy().to_string();
        assert!(prove_trace("athena-1-2", 2, &p).is_ok());
        let e = prove_trace("athena-1-2", 3, &p).unwrap_err();
        assert!(e.contains("2 event(s)"), "a werk line must not count toward an athena trace: {}", e);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scope_predicates_are_the_shared_definition_4186() {
        use super::model_scope::*;
        assert!(is_model_source("roles/wren/ontology/principles-3749.ttl"));
        assert!(is_model_source("designing/schemas/model-retirements.jsonl"));
        assert!(is_model_source("designing/schemas/row-changes.jsonl"), "#4576: a card's row changes post only if the ledger is a source");
        assert!(!is_model_source("designing/schemas/row-changes.jsonl.bak"));
        assert!(!is_model_source("roles/wren/notes/x.ttl"), "a TTL outside ontology/ is not a model source");
        assert!(!is_model_source("platform/tests/fixtures/principles-4186-violations.ttl"), "a fixture is never a model source");
        let diff = "roles/wren/ontology/a.ttl\nplatform/services/x/src/lib.rs\ndesigning/data/b.ttl\n";
        assert_eq!(changed_model_sources(diff), vec!["roles/wren/ontology/a.ttl".to_string()]);
        // #4432 — a row file under designing/data is not deployed: no seed leg.
        assert!(!is_model_source("designing/data/b.ttl"));
    }

    #[test]
    fn model_set_default_is_the_whole_set_the_bash_deploys() {
        // #4229 — was a two-member stub, which is how this verb loaded 2 files
        // where the bash loads 28 and reported success either way.
        let s = model_set("/R", None);
        assert_eq!(s.len(), 38, "the ontology set is 38 files (#5056 added decisions-5056.ttl; #4960 took out governance-checks-3846.ttl: GovernanceCheck is folded into Policy; #4757 took out pulse-tree-4638.ttl, which #4638 added; #4091 added alerts-grafana-4091.ttl and toolchain-4091.ttl; #4576 reopen added borg.ttl; #4576 added core-shape-4576.ttl; #4576 added agent-runtimes-4444.ttl; #4405 added sensors-4405.ttl; #4302 added session-model-4302.ttl; #4432 took out product-instances.ttl; #4467 added skills-4467.ttl; #4018 added awareness-4018.ttl and product-design-4018.ttl; #4490 added pulse-settings-4490.ttl)");
        // #4432 (Jeff 2026-10-06) — product rows live in the store; a land never replays them.
        assert!(!s.iter().any(|m| m.ends_with("product-instances.ttl")));
        assert!(s[0].ends_with("/roles/silas/ontology/chorus.ttl"));
        assert!(s[1].ends_with("/roles/kade/ontology/werk-domains.ttl"));
        // #3593 — the 34-domain sources must be in it or a deploy retires them.
        assert!(s.iter().any(|m| m.ends_with("domains-wren-silas.ttl")));
        assert!(s.iter().any(|m| m.ends_with("domains-kade-3581.ttl")));
        // #4302 — the Layer rows and the inLayer / dependsOn / hosts edges are ROWS, and
        // rows in the ontology graph are not served: /domains reads urn:chorus:domains:domains
        // and showed every layer empty. They load through the domain-set manifest now.
        assert!(!s.iter().any(|m| m.ends_with("cmdb-layers-4293.ttl")));
        // #4302 — SessionRun and Presence; dropping it unserves both routes.
        assert!(s.iter().any(|m| m.ends_with("session-model-4302.ttl")));
        // #4576 reopen (Silas 2026-10-18): Borg's shapes live in the ontology graph,
        // the only graph flatten, CoreShape and the door read. Outside the set, a
        // card that edited borg.ttl loaded it there while a stale copy sat in
        // urn:borg:ontology, and every pipeline went red on source exclusivity.
        assert!(s.iter().any(|m| m.ends_with("/roles/silas/ontology/borg.ttl")));
    }

    #[test]
    fn model_set_honors_ttl_override_as_single_member() {
        let s = model_set("/R", Some("/x/werk-domains.ttl".into()));
        assert_eq!(s, vec!["/x/werk-domains.ttl".to_string()]);
    }

    #[test]
    fn model_set_empty_override_falls_back_to_default() {
        assert_eq!(model_set("/R", Some(String::new())).len(), model_set("/R", None).len());
    }

    #[test]
    fn merge_sparql_deletes_only_staged_subjects_then_inserts() {
        let q = merge_sparql("urn:stg", "urn:ont");
        // DELETE is scoped to subjects that appear in staging (the join on ?s),
        // never an unconditional clear of the ontology graph.
        assert!(q.contains("DELETE { GRAPH <urn:ont>"));
        assert!(q.contains("GRAPH <urn:stg> { ?s ?sp ?so }"));
        assert!(q.contains("INSERT { GRAPH <urn:ont>"));
        // Must NOT contain a whole-graph COPY/CLEAR/DROP (the #3496 clobber).
        assert!(!q.to_uppercase().contains("COPY"));
        assert!(!q.to_uppercase().contains("CLEAR"));
        assert!(!q.to_uppercase().contains("DROP"));
    }

    #[test]
    fn ok_http_accepts_2xx_only() {
        assert!(ok_http("200") && ok_http("201") && ok_http("204"));
        assert!(!ok_http("500") && !ok_http("000") && !ok_http("404"));
    }
}

/// #4254 — one word, one concept, per scheme.
///
/// A controlled vocabulary is only controlled if a second concept cannot
/// quietly claim a label a first one already holds. SKOS makes `prefLabel`
/// unique PER CONCEPT SCHEME, which is the scope this uses: "agent" as a
/// principal kind and "agent" as a launchd unit are two schemes and two
/// concepts, and that is legal. Both inside one scheme is the defect.
///
/// REPORTS, never refuses. Jeff, 2026-09-21: non-blocking until the vocabulary
/// stabilises. We start from colliding words — a refusal on day one would stop
/// every deploy and take the nightly with it. The count it prints is the
/// trigger for the card that flips it to a refusal: when the count reaches
/// zero, the guard can bite.
///
/// prefLabel and altLabel are both claims on a word, so both are compared, and
/// the report says which kind each one is. Matching is case-insensitive:
/// "LaunchAgent" and "launchagent" are the same claim on the same word.
pub fn duplicate_concept_labels(files: &[(String, String)]) -> Vec<String> {
    use std::collections::BTreeMap;

    // (scheme, lowercased label) -> ["vocab:agent (prefLabel) at file:12", ...]
    let mut claims: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();

    for (label_file, text) in files {
        let mut subject = String::new();
        let mut subject_line = 0usize;
        let mut is_concept = false;
        let mut scheme = String::new();
        let mut pending: Vec<(String, String, usize)> = Vec::new(); // (kind, label, line)

        let flush = |subject: &str,
                         subject_line: usize,
                         scheme: &str,
                         pending: &mut Vec<(String, String, usize)>,
                         claims: &mut BTreeMap<(String, String), Vec<String>>| {
            if subject.is_empty() || scheme.is_empty() {
                pending.clear();
                return;
            }
            for (kind, word, line) in pending.drain(..) {
                let at = if line == 0 { subject_line } else { line };
                claims
                    .entry((scheme.to_string(), word.to_lowercase()))
                    .or_default()
                    .push(format!("{subject} ({kind}) at {label_file}:{at}"));
            }
        };

        for (i, raw) in text.lines().enumerate() {
            let code = raw.split('#').next().unwrap_or("");
            let trimmed = code.trim();
            if trimmed.is_empty() {
                continue;
            }
            // A new subject starts at column 0 with a prefixed name.
            if !code.starts_with(char::is_whitespace) && trimmed.contains(':') {
                flush(&subject, subject_line, &scheme, &mut pending, &mut claims);
                subject = trimmed.split_whitespace().next().unwrap_or("").to_string();
                subject_line = i + 1;
                // "skos:ConceptScheme" CONTAINS "skos:Concept", so a bare substring
                // test counts the three scheme titles as terms — a check matching
                // the negation of its own rule, the #3725 shape. Caught by
                // a_scheme_is_not_a_term, not by reading it.
                is_concept = trimmed.contains("skos:Concept")
                    && !trimmed.contains("skos:ConceptScheme");
                scheme.clear();
            }
            if !is_concept {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("skos:inScheme") {
                scheme = rest
                    .trim()
                    .trim_end_matches(&[';', '.'][..])
                    .trim()
                    .to_string();
            }
            for kind in ["skos:prefLabel", "skos:altLabel"] {
                if let Some(rest) = trimmed.strip_prefix(kind) {
                    if let Some(word) = rest.split('"').nth(1) {
                        pending.push((
                            kind.trim_start_matches("skos:").to_string(),
                            word.to_string(),
                            i + 1,
                        ));
                    }
                }
            }
        }
        flush(&subject, subject_line, &scheme, &mut pending, &mut claims);
    }

    claims
        .into_iter()
        .filter(|(_, at)| at.len() > 1)
        .map(|((scheme, word), at)| {
            format!("\"{word}\" claimed {} times in {scheme} — {}", at.len(), at.join(", "))
        })
        .collect()
}

/// #4254 — the cost of scoping the report within a scheme, made visible.
///
/// The report above cannot see across a scheme boundary, so every boundary is
/// a place it is blind by construction. This counts the words that repeat
/// ACROSS schemes: `agent` in identity and in runtime, `session` in both.
///
/// REPORTED, never judged, and NOT part of the refusal trigger. A legitimate
/// homonym and a term filed in the wrong scheme look identical to a machine —
/// only a person can tell them apart — so a guard here could not distinguish
/// its two states and would be the #3734 shape. Wren's call, 2026-09-21.
pub fn cross_scheme_repeats(files: &[(String, String)]) -> Vec<String> {
    use std::collections::{BTreeMap, BTreeSet};
    let mut by_word: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for (_, text) in files {
        let mut scheme = String::new();
        let mut is_concept = false;
        let mut pending: Vec<String> = Vec::new();
        for raw in text.lines() {
            let code = raw.split('#').next().unwrap_or("");
            let trimmed = code.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !code.starts_with(char::is_whitespace) && trimmed.contains(':') {
                for w in pending.drain(..) {
                    if !scheme.is_empty() {
                        by_word.entry(w).or_default().insert(scheme.clone());
                    }
                }
                // "skos:ConceptScheme" CONTAINS "skos:Concept", so a bare substring
                // test counts the three scheme titles as terms — a check matching
                // the negation of its own rule, the #3725 shape. Caught by
                // a_scheme_is_not_a_term, not by reading it.
                is_concept = trimmed.contains("skos:Concept")
                    && !trimmed.contains("skos:ConceptScheme");
                scheme.clear();
            }
            if !is_concept {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("skos:inScheme") {
                scheme = rest.trim().trim_end_matches(&[';', '.'][..]).trim().to_string();
            }
            if let Some(rest) = trimmed.strip_prefix("skos:prefLabel") {
                if let Some(w) = rest.split('"').nth(1) {
                    pending.push(w.to_lowercase());
                }
            }
        }
        for w in pending {
            if !scheme.is_empty() {
                by_word.entry(w).or_default().insert(scheme.clone());
            }
        }
    }

    by_word
        .into_iter()
        .filter(|(_, schemes)| schemes.len() > 1)
        .map(|(word, schemes)| {
            format!("\"{word}\" in {}", schemes.into_iter().collect::<Vec<_>>().join(" and "))
        })
        .collect()
}

/// #4254 — a concept that points at nothing in the model.
///
/// Wren's ask, 2026-09-21: "a marker nothing reads is a comment." The file had
/// a `PROPOSED` note on the one term that names no existing class, and nothing
/// anywhere read it, so it was documentation pretending to be a control.
///
/// This counts instead of reading the note: a concept with no
/// `skos:exactMatch` names nothing that exists today. That is mechanical, so
/// the count cannot drift from the file the way a hand-written marker can, and
/// a term that gets a real class later stops being counted without anyone
/// remembering to delete a comment.
///
/// REPORTED, not refused — a proposed term is how a rename starts, and
/// refusing them would mean the vocabulary could never name anything we have
/// not already built.
pub fn ungrounded_concepts(files: &[(String, String)]) -> Vec<String> {
    let mut out = Vec::new();
    for (label, text) in files {
        let mut subject = String::new();
        let mut is_concept = false;
        let mut grounded = false;
        let mut pref = String::new();

        let finish = |subject: &str, is_concept: bool, grounded: bool, pref: &str, out: &mut Vec<String>| {
            if is_concept && !grounded && !subject.is_empty() {
                let word = if pref.is_empty() { subject } else { pref };
                out.push(format!("\"{word}\" ({subject} in {label}) names nothing in the model"));
            }
        };

        for raw in text.lines() {
            let code = raw.split('#').next().unwrap_or("");
            let trimmed = code.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !code.starts_with(char::is_whitespace) && trimmed.contains(':') {
                finish(&subject, is_concept, grounded, &pref, &mut out);
                subject = trimmed.split_whitespace().next().unwrap_or("").to_string();
                // "skos:ConceptScheme" CONTAINS "skos:Concept", so a bare substring
                // test counts the three scheme titles as terms — a check matching
                // the negation of its own rule, the #3725 shape. Caught by
                // a_scheme_is_not_a_term, not by reading it.
                is_concept = trimmed.contains("skos:Concept")
                    && !trimmed.contains("skos:ConceptScheme");
                grounded = false;
                pref.clear();
            }
            if !is_concept {
                continue;
            }
            if trimmed.starts_with("skos:exactMatch") {
                grounded = true;
            }
            if let Some(rest) = trimmed.strip_prefix("skos:prefLabel") {
                if let Some(w) = rest.split('"').nth(1) {
                    pref = w.to_string();
                }
            }
        }
        finish(&subject, is_concept, grounded, &pref, &mut out);
    }
    out
}

#[cfg(test)]
mod subject_closure_4064 {
    use super::subject_retirement_sparql;

    #[test]
    fn a_subject_retirement_reaches_its_shape_blank_nodes() {
        let (count, construct, delete) = subject_retirement_sparql("https://x#S", "urn:g");
        for q in [&count, &construct, &delete] {
            assert!(q.contains("<https://x#S> ?p ?o"), "the subject's own triples: {q}");
            assert!(q.contains("shacl#property>|"), "the property shapes: {q}");
            assert!(q.contains("isBlank(?s)"), "only blank nodes ride along: {q}");
            assert!(q.contains("GRAPH <urn:g>"), "one graph: {q}");
        }
        assert!(delete.starts_with("DELETE { GRAPH <urn:g> { ?s ?p ?o } }"));
    }
}

/// #4064 — the closure query RUN, not read: Jena's `update` applies the delete
/// to a fixture holding the retired shape and a neighbour shape.
#[cfg(test)]
mod subject_closure_runs_4064 {
    use super::subject_retirement_sparql;
    use std::process::Command;

    #[test]
    fn retiring_a_shape_removes_its_property_shapes_and_nothing_of_its_neighbour() {
        let Ok(out) = Command::new("sh").args(["-c", "command -v update"]).output() else { return };
        let update = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if update.is_empty() { eprintln!("UNMEASURED: no Jena update CLI on this box"); return; }
        let dir = std::env::temp_dir().join(format!("closure-4064-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let data = dir.join("d.trig");
        std::fs::write(&data, r#"@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix x: <https://x#> .
<urn:g> {
  x:GoneShape a sh:NodeShape ; sh:targetClass x:Gone ;
    sh:property [ sh:path x:a ; sh:in ( "p" "q" ) ] ;
    sh:property [ sh:path x:b ; sh:or ( [ sh:nodeKind sh:IRI ] [ sh:datatype x:s ] ) ] ;
    sh:property [ sh:path ( x:seq1 [ sh:inversePath x:inv ] ) ; sh:minCount 1 ] .
  x:KeptShape a sh:NodeShape ; sh:targetClass x:Kept ;
    sh:property [ sh:path x:k ; sh:minCount 1 ] .
}"#).unwrap();
        let (_, _, delete) = subject_retirement_sparql("https://x#GoneShape", "urn:g");
        let ru = dir.join("u.ru");
        std::fs::write(&ru, &delete).unwrap();
        let o = Command::new(&update).arg(format!("--data={}", data.display()))
            .arg(format!("--update={}", ru.display())).arg("--dump").output().unwrap();
        let after = String::from_utf8_lossy(&o.stdout).to_string();
        assert!(o.status.success(), "update failed: {}", String::from_utf8_lossy(&o.stderr));
        // the dump writes prefixed names (x:a), so the checks read them that way
        // #4757 — a retired property's rdfs:domain [ owl:unionOf ( … ) ] list goes with it
        let data2 = dir.join("d2.trig");
        std::fs::write(&data2, r#"@prefix owl: <http://www.w3.org/2002/07/owl#> . @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> . @prefix x: <https://x#> .
<urn:g> {
  x:onCard rdfs:domain [ owl:unionOf ( x:Turn x:Note ) ] ; rdfs:range x:Card .
  x:CardUseShape <http://www.w3.org/ns/shacl#property> [ <http://www.w3.org/ns/shacl#path> x:onCard ] .
  x:kept rdfs:domain [ owl:unionOf ( x:Kept1 x:Kept2 ) ] .
  x:KeptShape <http://www.w3.org/ns/shacl#property> [ <http://www.w3.org/ns/shacl#path> x:kept ] .
}"#).unwrap();
        let (_, _, del2) = subject_retirement_sparql("https://x#onCard", "urn:g");
        let ru2 = dir.join("u2.ru");
        std::fs::write(&ru2, &del2).unwrap();
        let o2 = Command::new(&update).arg(format!("--data={}", data2.display()))
            .arg(format!("--update={}", ru2.display())).arg("--dump").output().unwrap();
        let after2 = String::from_utf8_lossy(&o2.stdout).to_string();
        assert!(!after2.contains("x:Turn") && !after2.contains("x:Note"), "the union list survived:\n{after2}");
        // NEGATIVE PROOF: another property's union list is not this retirement's
        assert!(after2.contains("x:Kept1") && after2.contains("x:Kept2"), "a neighbour's list went:\n{after2}");
        // #4757 — a list path and the inverse path inside it go with the shape; the
        // walk skipped sh:path, so these survived (negative proof: drop the path
        // predicates from the walk and x:seq1 / x:inv stay in the dump)
        for gone in ["GoneShape", "x:a", "x:b", "\"p\"", "nodeKind", "x:seq1", "x:inv"] {
            assert!(!after.contains(gone), "{gone} survived the retirement:\n{after}");
        }
        // NEGATIVE PROOF: the neighbour shape and its own property shape are untouched
        assert!(after.contains("KeptShape") && after.contains("x:k") && after.contains("minCount"),
            "the retirement reached a shape it does not own:\n{after}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #4579 reopen 2 — the deploy refuses on any empty property node.
    #[test]
    fn the_empty_property_node_count_finds_an_emptied_node() {
        use super::{empty_property_nodes_sparql, empty_property_nodes_verdict};
        let out = Command::new("sh").args(["-c", "command -v sparql"]).output().expect("sh runs");
        let sparql = String::from_utf8_lossy(&out.stdout).trim().to_string();
        assert!(!sparql.is_empty(), "UNMEASURED: no Jena sparql CLI on this box; this guard cannot run");
        let dir = std::env::temp_dir().join(format!("empty-4579-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let count = |trig: &str| -> u64 {
            let d = dir.join("d.trig");
            std::fs::write(&d, trig).unwrap();
            let q = dir.join("q.rq");
            std::fs::write(&q, empty_property_nodes_sparql("urn:g")).unwrap();
            let o = Command::new(&sparql).arg(format!("--data={}", d.display()))
                .arg(format!("--query={}", q.display())).args(["--results", "csv"]).output().unwrap();
            super::csv_count(&String::from_utf8_lossy(&o.stdout)).expect("a count")
        };
        let whole = r#"@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix x: <https://x#> .
<urn:g> { x:A sh:property _:n . x:B sh:property _:n . _:n sh:path x:label . }"#;
        assert_eq!(count(whole), 0);
        assert!(empty_property_nodes_verdict(Some(0)).is_ok());
        // NEGATIVE PROOF: the 10-18 state, the shared node emptied
        let emptied = r#"@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix x: <https://x#> .
<urn:g> { x:A sh:property _:n . x:B sh:property _:n . x:C sh:property [ sh:path x:c ] . }"#;
        assert_eq!(count(emptied), 2);
        assert!(empty_property_nodes_verdict(Some(2)).is_err());
        // a store that did not answer refuses too
        assert!(empty_property_nodes_verdict(None).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #4579 reopen 2 — athena-deploy's flatten points every CoreShape user at
    /// the SAME property nodes. Retiring TestSuiteRunShape (10-18 20:06) deleted
    /// them and left 77 shapes with empty nodes; Actor lost its route. A blank
    /// node another named subject also reaches is shared, never the retired one's.
    #[test]
    fn retiring_a_shape_keeps_property_nodes_another_shape_shares() {
        let out = Command::new("sh").args(["-c", "command -v update"]).output().expect("sh runs");
        let update = String::from_utf8_lossy(&out.stdout).trim().to_string();
        // #4579 — a guard that cannot run must not read green (#3734)
        assert!(!update.is_empty(), "UNMEASURED: no Jena update CLI on this box; this guard cannot run");
        let dir = std::env::temp_dir().join(format!("closure-4579-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let data = dir.join("d.trig");
        // _:name is CoreShape's node, flattened onto both shapes; _:own is Gone's alone
        std::fs::write(&data, r#"@prefix sh: <http://www.w3.org/ns/shacl#> . @prefix x: <https://x#> .
<urn:g> {
  x:CoreShape a sh:NodeShape ; sh:property _:name .
  _:name sh:path x:label ; sh:name "name" ; sh:in ( "n1" "n2" ) .
  x:GoneShape a sh:NodeShape ; sh:targetClass x:Gone ; sh:property _:name , _:own .
  _:own sh:path x:gonefield .
  x:KeptShape a sh:NodeShape ; sh:targetClass x:Kept ; sh:property _:name .
}"#).unwrap();
        let (_, _, delete) = subject_retirement_sparql("https://x#GoneShape", "urn:g");
        let ru = dir.join("u.ru");
        std::fs::write(&ru, &delete).unwrap();
        let o = Command::new(&update).arg(format!("--data={}", data.display()))
            .arg(format!("--update={}", ru.display())).arg("--dump").output().unwrap();
        let after = String::from_utf8_lossy(&o.stdout).to_string();
        assert!(o.status.success(), "update failed: {}", String::from_utf8_lossy(&o.stderr));
        assert!(!after.contains("GoneShape") && !after.contains("x:gonefield"), "the retired shape's own nodes survived:\n{after}");
        // NEGATIVE PROOF: the shared node keeps its content, nested list included
        for kept in ["x:label", "\"name\"", "\"n1\"", "\"n2\""] {
            assert!(after.contains(kept), "{kept} was deleted from a node another shape shares:\n{after}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod scope_deleted_4064 {
    use super::scope;
    use std::process::Command;

    fn git(dir: &std::path::Path, args: &[&str]) {
        let ok = Command::new("git").arg("-C").arg(dir).args(args)
            .env("GIT_AUTHOR_NAME", "t").env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t").env("GIT_COMMITTER_EMAIL", "t@t")
            .status().unwrap().success();
        assert!(ok, "git {args:?}");
    }

    #[test]
    fn a_deleted_model_file_is_not_in_scope_and_a_changed_one_is() {
        let d = std::env::temp_dir().join(format!("scope-4064-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("roles/silas/ontology")).unwrap();
        git(&d, &["init", "-q"]);
        std::fs::write(d.join("roles/silas/ontology/gone.ttl"), "# a\n").unwrap();
        std::fs::write(d.join("roles/silas/ontology/kept.ttl"), "# a\n").unwrap();
        git(&d, &["add", "."]);
        git(&d, &["commit", "-qm", "one"]);
        std::fs::remove_file(d.join("roles/silas/ontology/gone.ttl")).unwrap();
        std::fs::write(d.join("roles/silas/ontology/kept.ttl"), "# b\n").unwrap();
        git(&d, &["add", "-A"]);
        git(&d, &["commit", "-qm", "two"]);
        let s = scope(d.to_str().unwrap(), "HEAD^..HEAD").unwrap();
        assert!(!s.contains("gone.ttl"), "a deleted file was put in scope:\n{s}");
        // NEGATIVE PROOF: the filter must not drop a file that still exists
        assert!(s.contains("model|roles/silas/ontology/kept.ttl"), "the changed file left scope:\n{s}");
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// #4338 — the merge ledger op, parsed and RUN with Jena on a fixture.
#[cfg(test)]
mod merge_4338 {
    use super::{merge_refs_sparql, parse_retirement, retirement_action, subject_retirement_sparql, RetireAction};
    use std::process::Command;

    #[test]
    fn a_merge_line_parses_to_a_merge() {
        let r = parse_retirement(r#"{"merge_subject": "https://jeffbridwell.com/chorus#gates-domain", "into": "https://jeffbridwell.com/chorus#gates", "graph": "urn:chorus:gates", "status": "staged"}"#).unwrap().unwrap();
        assert_eq!(retirement_action(&r, "urn:chorus:ontology"), RetireAction::Merge {
            from: "https://jeffbridwell.com/chorus#gates-domain".into(),
            into: "https://jeffbridwell.com/chorus#gates".into(),
            graph: "urn:chorus:gates".into(),
        });
        let done = parse_retirement(r#"{"merge_subject": "x", "into": "y", "status": "executed"}"#).unwrap().unwrap();
        assert!(matches!(retirement_action(&done, "g"), RetireAction::Skip { .. }), "only staged lines run");
    }

    #[test]
    fn a_twin_folds_into_the_real_domain_and_only_in_its_graph() {
        let Ok(out) = Command::new("sh").args(["-c", "command -v update"]).output() else { return };
        let update = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if update.is_empty() { eprintln!("UNMEASURED: no Jena update CLI on this box"); return; }
        let dir = std::env::temp_dir().join(format!("merge-4338-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let data = dir.join("d.trig");
        std::fs::write(&data, r#"@prefix c: <https://jeffbridwell.com/chorus#> .
<urn:g> { c:gates-domain a c:Domain ; c:ownedBy c:principal-wren .
          c:gate-1 c:hasDomain c:gates-domain . c:gate-2 c:hasDomain c:gates-domain . }
<urn:other> { c:doc-1 c:hasDomain c:gates-domain . }
"#).unwrap();
        let (_, _, repoint) = merge_refs_sparql("https://jeffbridwell.com/chorus#gates-domain", "https://jeffbridwell.com/chorus#gates", "urn:g");
        let (_, _, drop) = subject_retirement_sparql("https://jeffbridwell.com/chorus#gates-domain", "urn:g");
        // run twice: the second run must change nothing (idempotent on every deploy)
        let q = format!("{repoint} ; {drop} ; {repoint} ; {drop}");
        let ru = dir.join("u.ru");
        std::fs::write(&ru, &q).unwrap();
        let o = Command::new(&update).arg(format!("--data={}", data.display()))
            .arg(format!("--update={}", ru.display())).arg("--dump").output().unwrap();
        assert!(o.status.success(), "update failed: {}", String::from_utf8_lossy(&o.stderr));
        let after = String::from_utf8_lossy(&o.stdout).to_string();
        let block = |g: &str| { let i = after.find(&format!("<{g}>")).unwrap_or(0); let j = after[i..].find('}').map(|k| i + k).unwrap_or(after.len()); after[i..j].to_string() };
        let (g, other) = (block("urn:g"), block("urn:other"));
        // NEGATIVE PROOF: both edges still exist, now on the real domain (a delete-only merge loses them)
        assert!(g.contains("c:gate-1") && g.contains("c:gate-2"), "an edge was lost:\n{after}");
        assert!(!g.contains("gates-domain"), "the twin survived in its graph:\n{after}");
        // another graph is its own line: untouched by this one
        assert!(other.contains("gates-domain"), "the merge reached a graph its line does not name:\n{after}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// #4338 — the re-home RUN, not read: Jena's `update` applies merge + re-home to
/// a store holding a staged Domain, an API-written field on it, and a schema class.
#[cfg(test)]
mod rehome_4338 {
    use super::{merge_sparql, rehome_domain_rows_sparql};
    use std::process::Command;

    #[test]
    fn a_domain_leaves_the_ontology_graph_entirely() {
        let Ok(out) = Command::new("sh").args(["-c", "command -v update"]).output() else { return };
        let update = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if update.is_empty() { eprintln!("UNMEASURED: no Jena update CLI on this box"); return; }
        let dir = std::env::temp_dir().join(format!("rehome-4338-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let data = dir.join("d.trig");
        // urn:ont holds what earlier deploys left: two punned Domains (one no
        // longer staged at all) and a real class. The staged model set no longer
        // puns: identity is a plain Domain.
        std::fs::write(&data, r#"@prefix c: <https://jeffbridwell.com/chorus#> . @prefix owl: <http://www.w3.org/2002/07/owl#> . @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
<urn:stg> { c:identity a c:Domain ; rdfs:label "identity" ; c:definesVocabulary c:Principal ; c:ownedBy c:principal-silas .
            c:Principal a owl:Class ; rdfs:label "Principal" . }
<urn:ont> { c:identity a owl:Class , c:Domain ; rdfs:label "identity" ; rdfs:comment "old" .
            c:legacy a owl:Class , c:Domain ; rdfs:label "legacy" ; c:definesVocabulary c:Principal . }
<urn:dom> { c:identity c:gaps "written by the API, keep" ; c:definesVocabulary c:Retired . }
"#).unwrap();
        let q = format!("{} ; {}", merge_sparql("urn:stg", "urn:ont"), rehome_domain_rows_sparql("urn:stg", "urn:ont", "urn:dom", false));
        let ru = dir.join("u.ru");
        std::fs::write(&ru, &q).unwrap();
        let o = Command::new(&update).arg(format!("--data={}", data.display()))
            .arg(format!("--update={}", ru.display())).arg("--dump").output().unwrap();
        assert!(o.status.success(), "update failed: {}", String::from_utf8_lossy(&o.stderr));
        let after = String::from_utf8_lossy(&o.stdout).to_string();
        let block = |g: &str| { let i = after.find(&format!("<{g}>")).unwrap_or(0); let j = after[i..].find('}').map(|k| i + k).unwrap_or(after.len()); after[i..j].to_string() };
        let (ont, dom) = (block("urn:ont"), block("urn:dom"));
        // the ontology keeps the real class and nothing of any Domain, class axioms included
        assert!(ont.contains("c:Principal") && ont.contains("owl:Class"), "{after}");
        assert!(!ont.contains("c:identity") && !ont.contains("c:legacy") && !ont.contains("c:Domain"), "a Domain stayed in the ontology:\n{after}");
        // the row lives in the domains graph, its staged values replaced, never punned
        assert!(dom.contains("c:Domain") && dom.contains("c:Principal") && dom.contains("principal-silas"), "{after}");
        assert!(!dom.contains("owl:Class"), "the pun followed the row into the domains graph:\n{after}");
        // NEGATIVE PROOF: the old value of a re-staged predicate is gone; an API-written field survives
        assert!(!dom.contains("c:Retired"), "a stale definesVocabulary survived:\n{after}");
        assert!(dom.contains("written by the API, keep"), "the re-home wiped an API-written field:\n{after}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// #4576 — a card load stages only the subjects it changed. Run, not read: the
/// re-home must add a card's claims without dropping the ones in files it left
/// alone, and must re-home a claim for a domain whose type line it did not stage.
#[cfg(test)]
mod rehome_card_4576 {
    use super::{merge_sparql, rehome_domain_rows_sparql};
    use std::process::Command;

    fn run(additive: bool) -> Option<String> {
        let out = Command::new("sh").args(["-c", "command -v update"]).output().ok()?;
        let update = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if update.is_empty() { eprintln!("UNMEASURED: no Jena update CLI on this box"); return None; }
        let dir = std::env::temp_dir().join(format!("rehome-4576-{}-{additive}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let data = dir.join("d.trig");
        // the card changed identity's AgentRuntime line and added roles' Teammate claim;
        // Session is claimed in a file it did not touch, roles' type line is unchanged
        std::fs::write(&data, r#"@prefix c: <https://jeffbridwell.com/chorus#> .
<urn:stg> { c:identity a c:Domain ; c:definesVocabulary c:AgentRuntime .
            c:roles c:definesVocabulary c:Teammate . }
<urn:dom> { c:identity a c:Domain ; c:definesVocabulary c:Session , c:Principal .
            c:roles a c:Domain ; c:definesVocabulary c:Role . }
"#).unwrap();
        let q = format!("{} ; {}", merge_sparql("urn:stg", "urn:ont"), rehome_domain_rows_sparql("urn:stg", "urn:ont", "urn:dom", additive));
        let ru = dir.join("u.ru");
        std::fs::write(&ru, &q).unwrap();
        let o = Command::new(&update).arg(format!("--data={}", data.display()))
            .arg(format!("--update={}", ru.display())).arg("--dump").output().unwrap();
        assert!(o.status.success(), "update failed: {}", String::from_utf8_lossy(&o.stderr));
        let _ = std::fs::remove_dir_all(&dir);
        Some(String::from_utf8_lossy(&o.stdout).to_string())
    }

    fn block(after: &str, g: &str) -> String {
        let Some(i) = after.find(&format!("<{g}>")) else { return String::new() };
        let j = after[i..].find('}').map(|k| i + k).unwrap_or(after.len());
        after[i..j].to_string()
    }

    #[test]
    fn a_card_load_adds_claims_and_keeps_the_rest() {
        let Some(after) = run(true) else { return };
        let (dom, ont) = (block(&after, "urn:dom"), block(&after, "urn:ont"));
        assert!(dom.contains("c:AgentRuntime") && dom.contains("c:Session") && dom.contains("c:Principal"),
            "a claim from a file the card did not touch was dropped:\n{after}");
        assert!(dom.contains("c:Teammate") && dom.contains("c:Role"), "roles' new claim did not reach the domains graph:\n{after}");
        assert!(!ont.contains("c:roles") && !ont.contains("c:identity"), "a Domain stayed in the ontology graph:\n{after}");
    }

    #[test]
    fn negative_proof_the_full_replace_drops_an_unstaged_claim() {
        // the replace a full model-set deploy keeps is exactly what a card load must not run
        let Some(after) = run(false) else { return };
        let dom = block(&after, "urn:dom");
        assert!(!dom.contains("c:Session"), "the replace no longer replaces, so this proof cannot tell the two apart:\n{after}");
        assert!(dom.contains("c:Teammate"), "{after}");
    }
}

/// #4695 — Role rows staged into staging leave the ontology graph entirely and
/// are dropped from ontology rather than written to either graph (#4432).
#[cfg(test)]
mod drop_roles_4695 {
    use super::{deploy_transaction_sparql, drop_role_rows_sparql};
    use std::process::Command;

    fn get_update_cli() -> String {
        let out = Command::new("sh").args(["-c", "command -v update"]).output().expect("update check");
        let update = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if update.is_empty() {
            panic!("UNMEASURED: no Jena update CLI on PATH (CLAUDE.md #3734)");
        }
        update
    }

    #[test]
    fn a_role_leaves_the_ontology_graph_and_live_roles_are_preserved() {
        let update = get_update_cli();
        let dir = std::env::temp_dir().join(format!("drop-roles-4695-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let data = dir.join("d.trig");
        std::fs::write(&data, r#"@prefix c: <https://jeffbridwell.com/chorus#> . @prefix owl: <http://www.w3.org/2002/07/owl#> . @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
<urn:stg> { c:role-borg-queen a c:Role ; rdfs:label "Borg Queen" ; c:roleKind "agent" ; c:hasProperty c:prop-borg-queen .
            c:Role a owl:Class ; rdfs:label "Role" . }
<urn:chorus:ontology> { c:Role a owl:Class ; rdfs:label "Role" . }
<urn:chorus:domains:roles> { c:role-kade a c:Role ; rdfs:label "Kade" ; c:doorWritten "true" . }
"#).unwrap();
        let q = deploy_transaction_sparql("urn:stg", "urn:chorus:ontology", true, "", "");
        let ru = dir.join("u.ru");
        std::fs::write(&ru, &q).unwrap();
        let o = Command::new(&update).arg(format!("--data={}", data.display()))
            .arg(format!("--update={}", ru.display())).arg("--dump").output().unwrap();
        assert!(o.status.success(), "update failed: {}", String::from_utf8_lossy(&o.stderr));
        let after = String::from_utf8_lossy(&o.stdout).to_string();
        let block = |g: &str| { let i = after.find(&format!("<{g}>")).unwrap_or(0); let j = after[i..].find('}').map(|k| i + k).unwrap_or(after.len()); after[i..j].to_string() };
        let (ont, roles) = (block("urn:chorus:ontology"), block("urn:chorus:domains:roles"));
        // ontology retains schema class and 0 role individuals
        assert!(ont.contains("c:Role") && ont.contains("owl:Class"), "schema class lost from ontology:\n{after}");
        assert!(!ont.contains("c:role-borg-queen"), "role stayed in ontology:\n{after}");
        // roles domain is UNTOUCHED by deploy: kade retains door-written property, borg-queen is not written
        assert!(roles.contains("c:role-kade") && roles.contains("c:doorWritten"), "live role lost door property:\n{after}");
        assert!(!roles.contains("c:role-borg-queen"), "deploy must not write roles to roles domain (#4432):\n{after}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn negative_proof_wiring_omission_leaves_staged_role_in_ontology() {
        // Negative proof (#3734): when the role drop wiring is omitted (wire_role_drop = false,
        // simulating run_athena_deploy_plan stopping its call to drop_role_rows_sparql), the staged
        // role is NOT dropped and remains in urn:chorus:ontology.
        let update = get_update_cli();
        let dir = std::env::temp_dir().join(format!("drop-roles-wiring-neg-4695-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let data = dir.join("d.trig");
        std::fs::write(&data, r#"@prefix c: <https://jeffbridwell.com/chorus#> .
<urn:stg> { c:role-borg-queen a c:Role ; c:roleKind "agent" . }
<urn:chorus:ontology> { }
<urn:chorus:domains:roles> { }
"#).unwrap();
        // The deploy SPARQL wiring MUST contain the drop clause by default
        let q_wired = deploy_transaction_sparql("urn:stg", "urn:chorus:ontology", true, "", "");
        assert!(q_wired.contains(&drop_role_rows_sparql("urn:chorus:ontology")), "wiring must include role drop");

        // With role drop omitted from the deploy transaction wiring
        let q_unwired = super::deploy_transaction_sparql_with_options("urn:stg", "urn:chorus:ontology", true, "", "", false);
        assert!(!q_unwired.contains("a <https://jeffbridwell.com/chorus#Role>"), "unwired transaction must omit role drop");

        let ru = dir.join("u.ru");
        std::fs::write(&ru, &q_unwired).unwrap();
        let o = Command::new(&update).arg(format!("--data={}", data.display()))
            .arg(format!("--update={}", ru.display())).arg("--dump").output().unwrap();
        assert!(o.status.success(), "update failed: {}", String::from_utf8_lossy(&o.stderr));
        let after = String::from_utf8_lossy(&o.stdout).to_string();
        let i = after.find("<urn:chorus:ontology>").unwrap_or(0);
        let j = after[i..].find('}').map(|k| i + k).unwrap_or(after.len());
        let ont = after[i..j].to_string();
        assert!(ont.contains("c:role-borg-queen"), "without wiring, role should remain in ontology");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn release_with_3838_roles_leaves_zero_roles_in_ontology_and_preserves_live_roles() {
        let update = get_update_cli();
        let dir = std::env::temp_dir().join(format!("drop-roles-3838-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let data = dir.join("d.trig");
        std::fs::write(&data, r#"@prefix c: <https://jeffbridwell.com/chorus#> . @prefix owl: <http://www.w3.org/2002/07/owl#> . @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
<urn:stg> {
    c:role-jeff a c:Role ; rdfs:label "Jeff" .
    c:role-wren a c:Role ; rdfs:label "Wren" .
    c:role-silas a c:Role ; rdfs:label "Silas" .
    c:role-kade a c:Role ; rdfs:label "Kade" .
    c:role-abby-normal a c:Role ; rdfs:label "Abby Normal" .
    c:role-nightly a c:Role ; rdfs:label "nightly" .
    c:role-crawler a c:Role ; rdfs:label "crawler" .
    c:Role a owl:Class ; rdfs:label "Role" .
}
<urn:chorus:ontology> {
    c:Role a owl:Class ; rdfs:label "Role" .
}
<urn:chorus:domains:roles> {
    c:role-abby-normal a c:Role ; rdfs:label "role-abby-normal" ; c:hasProperty c:prop-door-written .
}
"#).unwrap();
        let q = deploy_transaction_sparql("urn:stg", "urn:chorus:ontology", false, "", "");
        let ru = dir.join("u.ru");
        std::fs::write(&ru, &q).unwrap();
        let o = Command::new(&update).arg(format!("--data={}", data.display()))
            .arg(format!("--update={}", ru.display())).arg("--dump").output().unwrap();
        assert!(o.status.success(), "update failed: {}", String::from_utf8_lossy(&o.stderr));
        let after = String::from_utf8_lossy(&o.stdout).to_string();
        let block = |g: &str| { let i = after.find(&format!("<{g}>")).unwrap_or(0); let j = after[i..].find('}').map(|k| i + k).unwrap_or(after.len()); after[i..j].to_string() };
        let (ont, roles) = (block("urn:chorus:ontology"), block("urn:chorus:domains:roles"));
        for r in &["role-jeff", "role-wren", "role-silas", "role-kade", "role-abby-normal", "role-nightly", "role-crawler"] {
            assert!(!ont.contains(r), "{r} stayed in ontology:\n{after}");
        }
        // live role-abby-normal in roles domain must NOT be overwritten by 3838's rdfs:label "Abby Normal"
        assert!(roles.contains("role-abby-normal") && roles.contains("prop-door-written"),
            "live role-abby-normal door property overwritten:\n{after}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// #4576 — the creator-iri pass, run, not read: a slug that names a Principal
/// becomes it; one that names no Principal keeps its name and is not counted, so
/// the pass ends.
#[cfg(test)]
mod creator_iri_4576 {
    use super::{core_stamp_count_sparql, core_stamp_insert_sparql};
    use std::process::Command;

    #[test]
    fn a_slug_becomes_its_principal_and_nothing_else_is_invented() {
        let Ok(out) = Command::new("sh").args(["-c", "command -v update"]).output() else { return };
        let update = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if update.is_empty() { eprintln!("UNMEASURED: no Jena update CLI on this box"); return; }
        let dir = std::env::temp_dir().join(format!("creator-4576-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let data = dir.join("d.trig");
        std::fs::write(&data, r#"@prefix c: <https://jeffbridwell.com/chorus#> . @prefix sh: <http://www.w3.org/ns/shacl#> . @prefix d: <http://purl.org/dc/terms/> .
<urn:chorus:ontology> { c:LangShape sh:targetClass c:Language ; sh:node c:CoreShape . }
<urn:sec> { c:principal-kade a c:Principal . }
<urn:chorus:domains:domains> { c:code c:instancesGraph "urn:code" ; c:ownedBy c:principal-kade .
                               c:loose c:instancesGraph "urn:loose" . }
<urn:code> { c:lang-rust a c:Language ; d:creator "kade" .
             c:lang-sql a c:Language ; d:creator "athena-deploy-model" . }
<urn:loose> { c:lang-x a c:Language ; d:creator "athena-deploy-model" . }
"#).unwrap();
        let q = core_stamp_insert_sparql("urn:chorus:ontology", "creator-iri", 50);
        let ru = dir.join("u.ru");
        std::fs::write(&ru, &q).unwrap();
        let o = Command::new(&update).arg(format!("--data={}", data.display()))
            .arg(format!("--update={}", ru.display())).arg("--dump").output().unwrap();
        assert!(o.status.success(), "update failed: {}\n{q}", String::from_utf8_lossy(&o.stderr));
        let after = String::from_utf8_lossy(&o.stdout).to_string();
        // the made-up IRI must not appear anywhere
        assert!(!after.contains("principal-athena-deploy-model"), "a slug that is not a Principal became one:\n{after}");
        // both script-named rows keep their name: the code domain's owner did not write them
        assert_eq!(after.matches("\"athena-deploy-model\"").count(), 2, "a script-named row was given someone's name:\n{after}");
        // NEGATIVE PROOF: lang-rust's slug did convert, so the pass is not a no-op
        assert!(!after.contains("d:creator \"kade\"") && !after.contains("creator> \"kade\""), "the Principal slug did not convert:\n{after}");
        assert!(after.contains("principal-kade"), "{after}");
        // the count cannot see a name with no Principal, so the pass loop ends
        assert!(core_stamp_count_sparql("urn:chorus:ontology", "creator-iri").contains("FILTER EXISTS { GRAPH ?pg { ?w0 a chorus:Principal } }"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod run_retirement_triple_4716 {
    use super::{run_retirement, RetireAction, StoreCtx};

    const C: &str = "https://jeffbridwell.com/chorus#";

    /// A store nobody answers on: anything that gets past the entry check stops
    /// at the pre-ask, so no test here can delete a thing.
    fn dead_store() -> StoreCtx {
        let dead = "http://127.0.0.1:1".to_string();
        StoreCtx { gsp: dead.clone(), query: dead.clone(), update: dead, chorus_log: "true".into(), role: "kade".into() }
    }
    fn triple(s: &str, p: &str, o: &str) -> RetireAction {
        RetireAction::Triple { s: s.into(), p: p.into(), o: o.into(), graph: "urn:chorus:ontology".into() }
    }

    // negative proof: run_retirement itself refuses a triple with an empty part,
    // before it asks the store anything.
    #[test]
    fn negative_proof_run_retirement_refuses_a_triple_with_an_empty_iri() {
        for a in [
            triple(&format!("{C}chorus"), &format!("{C}hasDomain"), ""),
            triple("", &format!("{C}hasDomain"), &format!("{C}tests")),
            triple(&format!("{C}chorus"), "", &format!("{C}tests")),
        ] {
            let e = run_retirement(&a, 1, &dead_store()).unwrap_err();
            assert!(e.contains("retirement-entry-empty"), "{e}");
        }
    }

    // negative proof: a part that would break out of <...> in the SPARQL is refused too.
    #[test]
    fn negative_proof_run_retirement_refuses_a_part_that_is_not_an_iri() {
        let a = triple(&format!("{C}chorus"), &format!("{C}hasDomain"), &format!("{C}x> . <{C}y"));
        let e = run_retirement(&a, 1, &dead_store()).unwrap_err();
        assert!(e.contains("retirement-entry-empty"), "{e}");
    }

    // the contrast: a whole triple passes the entry check and reaches the pre-ask,
    // which a dead store leaves unanswered, so it refuses for that reason instead.
    #[test]
    fn a_whole_triple_passes_the_entry_check_and_stops_at_the_ask() {
        let a = triple(&format!("{C}chorus"), &format!("{C}hasDomain"), &format!("{C}tests"));
        let e = run_retirement(&a, 1, &dead_store()).unwrap_err();
        assert!(e.contains("retirement-ask-unanswered"), "{e}");
    }
}

#[cfg(test)]
mod served_claim_4757 {
    use super::{classes_retired, served_claim_may_retire, RetireAction};
    const C: &str = "https://jeffbridwell.com/chorus#";

    fn class(n: &str) -> RetireAction { RetireAction::Class { class: format!("{C}{n}"), graph: "urn:chorus:domains:awareness".into() } }
    fn subject(n: &str) -> RetireAction { RetireAction::Subject { iri: format!("{C}{n}"), graph: "urn:chorus:ontology".into() } }

    /// The door serves a class because a domain claims it: a claim whose class this
    /// deploy retires (rows or the class itself) may go while the route is still up.
    #[test]
    fn a_served_claim_retires_when_the_same_deploy_retires_its_class() {
        let r = classes_retired(&[(1, class("Prompt")), (2, subject("Note")), (3, subject("PromptShape"))]);
        assert!(served_claim_may_retire("Prompt", &r));
        assert!(served_claim_may_retire("Note", &r));
    }

    /// NEGATIVE PROOF: a served claim with no retirement of its class beside it still refuses.
    #[test]
    fn negative_proof_a_served_claim_alone_still_refuses() {
        let r = classes_retired(&[(1, class("Prompt"))]);
        assert!(!served_claim_may_retire("Turn", &r));
        assert!(!served_claim_may_retire("Turn", &classes_retired(&[])));
    }
}
