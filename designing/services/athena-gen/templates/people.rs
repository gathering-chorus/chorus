// @domain: domains
//! #5079 AC3 — this product's people (designing/data/people.trig), generated into the crate, so
//! they ship in the release with the binary and change only by a regenerate (a hand edit fails
//! the regenerate-and-diff check). The installer cannot load them: the store is locked while the
//! API runs (Silas 07:42). So the API loads them at start, before it opens its store for serving:
//!   1. resolve the graph sign-in reads Principals from (chorus-oidc's allow-set graph);
//!   2. refuse, before any write, a file whose rows are in any other graph (Silas 07:47);
//!   3. back the whole store up as TriG beside it;
//!   4. per subject the file names: delete that subject's rows in that graph, insert the file's.
//! Rows the file does not name (Principals the API made: invites) are left alone. Any failure
//! refuses to start (exit 2): launchd restarts it, and the installer's health check rolls back.
use crate::store::Engine as _;
use oxigraph::model::{GraphName, NamedOrBlankNode, Quad};

/// The rows to load and the graph they go into, from a TriG text. Pure. Err when a row is in the
/// default graph or a blank node, when the rows span two graphs, or when their graph is not
/// `allow_graph` (sign-in would never read them: the new-host WebID would answer 403).
pub fn plan(trig: &str, allow_graph: &str) -> Result<(Vec<Quad>, String, Vec<String>), String> {
    let quads: Vec<Quad> = oxigraph::io::RdfParser::from_format(oxigraph::io::RdfFormat::TriG)
        .for_slice(trig.as_bytes())
        .collect::<Result<_, _>>()
        .map_err(|e| format!("people: the people file does not parse: {e}"))?;
    if quads.is_empty() { return Err("people: the people file has no rows".into()); }
    // a row the file repeats is one row (the already-loaded count compares against this)
    let mut unique: Vec<Quad> = Vec::new();
    for q in quads { if !unique.contains(&q) { unique.push(q); } }
    let quads = unique;
    let mut graph: Option<String> = None;
    let mut subjects: Vec<String> = Vec::new();
    for q in &quads {
        let g = match &q.graph_name {
            GraphName::NamedNode(n) => n.as_str().to_string(),
            _ => return Err("people: a row is outside a named graph; every row names the graph sign-in reads".into()),
        };
        match &graph {
            Some(prev) if *prev != g => return Err(format!("people: the file writes two graphs, <{prev}> and <{g}>")),
            _ => graph = Some(g),
        }
        let s = match &q.subject {
            NamedOrBlankNode::NamedNode(n) => n.as_str().to_string(),
            _ => return Err("people: a row's subject is a blank node, which cannot be replaced by name".into()),
        };
        if !subjects.contains(&s) { subjects.push(s); }
    }
    let graph = graph.unwrap_or_default();
    if graph != allow_graph {
        return Err(format!("people: the file writes <{graph}> but sign-in reads Principals from <{allow_graph}>; nothing was written"));
    }
    Ok((quads, graph, subjects))
}

/// The one update that replaces the named subjects' rows in `graph`. Pure.
pub fn replace_update(quads: &[Quad], graph: &str, subjects: &[String]) -> String {
    let mut u = String::new();
    for s in subjects {
        u.push_str(&format!("DELETE WHERE {{ GRAPH <{graph}> {{ <{s}> ?p ?o }} }} ;\n"));
    }
    u.push_str(&format!("INSERT DATA {{ GRAPH <{graph}> {{\n"));
    for q in quads {
        u.push_str(&format!("  {} {} {} .\n", q.subject, q.predicate, q.object));
    }
    u.push_str("} }");
    u
}

/// #5079 (Kade 08:55) — the store already holds exactly the file's rows for the named subjects:
/// every file row is there and those subjects have no other rows in the graph. Then a start
/// neither backs up nor writes, so a KeepAlive crash loop never prunes away the backup taken
/// before the first load (the only one holding the pre-move state).
pub fn already_loaded(e: &dyn crate::store::Engine, quads: &[Quad], graph: &str, subjects: &[String]) -> Result<bool, String> {
    let count = |q: &str| -> Result<u64, String> {
        let rows = e.select(q).map_err(|m| format!("people: {m}"))?;
        Ok(rows.first().and_then(|r| r.get("n")).and_then(|v| v["value"].as_str()).and_then(|v| v.parse().ok()).unwrap_or(0))
    };
    let vals: Vec<String> = subjects.iter().map(|s| format!("<{s}>")).collect();
    let held = count(&format!("SELECT (COUNT(*) AS ?n) WHERE {{ GRAPH <{graph}> {{ VALUES ?s {{ {} }} ?s ?p ?o }} }}", vals.join(" ")))?;
    if held != quads.len() as u64 { return Ok(false); }
    let triples: Vec<String> = quads.iter().map(|q| format!("{} {} {} .", q.subject, q.predicate, q.object)).collect();
    Ok(count(&format!("SELECT (COUNT(*) AS ?n) WHERE {{ GRAPH <{graph}> {{ {} }} }}", triples.join(" ")))? == 1)
}

/// Backups kept: a dump on every start would grow without end under KeepAlive restarts (Silas 07:49).
pub const KEEP_BACKUPS: usize = 5;

/// Remove all but the newest `keep` before-people backups in `dir` (named by time, so name order
/// is age order). Never touches another file.
pub fn prune_backups(dir: &str, keep: usize) {
    let mut names: Vec<String> = std::fs::read_dir(dir).map(|rd| rd.flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("before-people-") && n.ends_with(".trig")).collect()).unwrap_or_default();
    names.sort();
    let drop = names.len().saturating_sub(keep);
    for n in &names[..drop] { let _ = std::fs::remove_file(format!("{dir}/{n}")); }
}

/// At start, before the store opens for serving. Only an embedded store: a remote store is
/// loaded by its own owner. Returns what it did, for the log.
pub fn load_at_start(s: &crate::settings::Settings) -> Result<String, String> {
    if s.store_kind != "embedded" {
        return Ok(format!("people: store.kind is '{}', not embedded; not loaded here", s.store_kind));
    }
    crate::configure_identity(&s.identity_graph_prefix)?;
    let e = crate::store::Embedded::open(&s.store_path)?;
    // Priming here sets chorus-oidc's process-wide answer (a OnceLock) from this store: the
    // verifier auth::build makes later reuses it, so the graph checked is the graph sign-in reads.
    let allow = chorus_oidc::oidc::prime_allow_set_graph(|q| e.select_json(q).ok());
    let (quads, graph, subjects) = plan(PEOPLE, &allow)?;
    if already_loaded(&e, &quads, &graph, &subjects)? {
        return Ok(format!("people: already loaded in <{graph}> ({} subject(s)); no backup, no write", subjects.len()));
    }
    let dir = format!("{}-backups", s.store_path.trim_end_matches('/'));
    std::fs::create_dir_all(&dir).map_err(|x| format!("people: backup folder {dir}: {x}"))?;
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let backup = format!("{dir}/before-people-{secs}-{}.trig", std::process::id());
    std::fs::write(&backup, e.dump_trig()?).map_err(|x| format!("people: backup {backup}: {x}"))?;
    prune_backups(&dir, KEEP_BACKUPS);
    e.update(&replace_update(&quads, &graph, &subjects)).map_err(|m| format!("people: load: {m}"))?;
    Ok(format!("people: {} subject(s), {} row(s) loaded into <{graph}> (backup {backup})", subjects.len(), quads.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: &str = "urn:wine:domains:security";
    fn file(graph: &str, web_id: &str) -> String {
        format!("<{graph}> {{ <urn:wine:principal-jeff> <urn:wine:webId> <{web_id}> . }}\n")
    }

    #[test]
    fn the_file_graph_must_be_the_one_sign_in_reads_5079() {
        let (q, g, subs) = plan(&file(G, "https://wine-diary-id.chorusconsulting.ai/jeff/profile/card#me"), G).unwrap();
        assert_eq!((q.len(), g.as_str(), subs.len()), (1, G, 1));
        // NEGATIVE PROOF (Silas 07:47): the model's domains:access, where sign-in does not read
        let e = plan(&file("urn:wine:domains:access", "https://x/#me"), G).unwrap_err();
        assert!(e.contains("sign-in reads Principals from") && e.contains("nothing was written"), "{e}");
    }

    /// The update replaces only the named subjects: a Principal the API made is left alone, and
    /// the old WebID row of a named subject is gone (else the old-host WebID would still sign in).
    #[test]
    fn negative_proof_only_named_subjects_are_replaced_5079() {
        let e = crate::store::Embedded::memory();
        e.update(&format!("INSERT DATA {{ GRAPH <{G}> {{ <urn:wine:principal-jeff> <urn:wine:webId> <https://wine-diary-id.lightlifeurbangardens.com/jeff/profile/card#me> . <urn:wine:principal-invite> <urn:wine:webId> <https://x/invite#me> . }} }}")).unwrap();
        let (q, g, subs) = plan(&file(G, "https://wine-diary-id.chorusconsulting.ai/jeff/profile/card#me"), G).unwrap();
        e.update(&replace_update(&q, &g, &subs)).unwrap();
        let rows = e.select(&format!("SELECT ?s ?w WHERE {{ GRAPH <{G}> {{ ?s <urn:wine:webId> ?w }} }}")).unwrap();
        let pairs: Vec<(String, String)> = rows.iter().map(|r| (r["s"]["value"].as_str().unwrap().to_string(), r["w"]["value"].as_str().unwrap().to_string())).collect();
        assert!(pairs.contains(&("urn:wine:principal-jeff".into(), "https://wine-diary-id.chorusconsulting.ai/jeff/profile/card#me".into())), "{pairs:?}");
        assert!(pairs.contains(&("urn:wine:principal-invite".into(), "https://x/invite#me".into())), "an API-made Principal survives: {pairs:?}");
        assert!(!pairs.iter().any(|(_, w)| w.contains("lightlifeurbangardens")), "the old WebID row is gone: {pairs:?}");
        assert_eq!(pairs.len(), 2, "{pairs:?}");
    }

    /// NEGATIVE PROOF: before the load the store is not "already loaded" (old WebID); after it,
    /// it is; an extra row on a named subject makes it not loaded again.
    #[test]
    fn negative_proof_already_loaded_tells_the_two_states_apart_5079() {
        let e = crate::store::Embedded::memory();
        e.update(&format!("INSERT DATA {{ GRAPH <{G}> {{ <urn:wine:principal-jeff> <urn:wine:webId> <https://old/#me> . }} }}")).unwrap();
        let (q, g, subs) = plan(&file(G, "https://new/#me"), G).unwrap();
        assert!(!already_loaded(&e, &q, &g, &subs).unwrap(), "the old WebID is not the file");
        e.update(&replace_update(&q, &g, &subs)).unwrap();
        assert!(already_loaded(&e, &q, &g, &subs).unwrap(), "after the load it is");
        e.update(&format!("INSERT DATA {{ GRAPH <{G}> {{ <urn:wine:principal-jeff> <urn:wine:note> \"x\" . }} }}")).unwrap();
        assert!(!already_loaded(&e, &q, &g, &subs).unwrap(), "an extra row on a named subject is a difference");
    }

    /// NEGATIVE PROOF: the oldest backups go, the newest five and any other file stay.
    #[test]
    fn negative_proof_backups_keep_the_newest_five_5079() {
        let d = std::env::temp_dir().join(format!("people-bk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap();
        for t in 1_700_000_001u64..=1_700_000_007 { std::fs::write(d.join(format!("before-people-{t}-1.trig")), "").unwrap(); }
        std::fs::write(d.join("other.trig"), "").unwrap();
        prune_backups(d.to_str().unwrap(), KEEP_BACKUPS);
        let mut left: Vec<String> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left.len(), 6, "{left:?}");
        assert!(left.contains(&"other.trig".to_string()) && !left.iter().any(|n| n.contains("1700000001") || n.contains("1700000002")), "{left:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn negative_proof_a_default_graph_or_two_graphs_are_refused_5079() {
        assert!(plan("<urn:a> <urn:b> <urn:c> .\n", G).unwrap_err().contains("outside a named graph"));
        let two = format!("{}{}", file(G, "https://a/#me"), file("urn:wine:domains:access", "https://b/#me"));
        assert!(plan(&two, G).unwrap_err().contains("two graphs"));
    }
}
