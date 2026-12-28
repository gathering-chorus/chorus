// @domain: domains — placed by chorus-crawl's domain rules (#5175)
//! #5081 — `athena-validate --product <name>`: validate a product's OWN model, where it
//! lives (the product repo, never loaded into Chorus): its designing/data/* rows against
//! its designing/ontology/*.ttl shapes (Jena `shacl`, the engine the Wine Diary move
//! scripts gate loads with), and a definition on every shaped class and field (the
//! Atlas's definition, so its red and this run count the same things).
//!
//! Lines: graph-target|product|<name>|<root>, one graph-issue per finding, then exactly
//! one graph-summary. Exit 0 clean, 1 dirty, 2 UNMEASURED: a product that could not be
//! found, a model or data file that does not parse, no shapes, no data, or a tool that
//! would not run is never reported clean.

#[allow(dead_code)] // each crate uses part of the shared rule
mod card_scope {
    include!("../../shared/card_scope.rs");
}

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const SH: &str = "http://www.w3.org/ns/shacl#";
const RDFS_COMMENT: &str = "<http://www.w3.org/2000/01/rdf-schema#comment>";

/// A product name: a-z, 0-9 and '-', never a path.
pub fn product_name_ok(product: &str) -> bool {
    !product.is_empty()
        && product.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && product.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// #5096 — where a product's repo is: the Repository its Product row links (inRepository),
/// asked of `crawl-products --root`, the one rule the crawler and the Atlas share. Err carries
/// the resolver's reason (no row, no link, the linked repo not checked out), never a guess.
pub fn product_root(product: &str) -> Result<PathBuf, String> {
    let home = std::env::var("CHORUS_HOME").ok().filter(|v| !v.is_empty()).map(PathBuf::from)
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default().join("../.."));
    let script = home.join("platform/scripts/crawl-products");
    let out = std::process::Command::new(&script).args(["--root", product]).output()
        .map_err(|e| format!("cannot run {}: {e}", script.display()))?;
    let root = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if out.status.success() && !root.is_empty() {
        Ok(PathBuf::from(root))
    } else {
        let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if why.is_empty() { format!("crawl-products --root {product} exited {:?}", out.status.code()) } else { why })
    }
}

fn unmeasured(reason: &str, detail: &str) -> i32 {
    println!("graph-issue|unmeasured|-|-|{detail}");
    println!("graph-summary|UNMEASURED|{reason}");
    2
}

/// The files in `dir` with one of `exts`, sorted (an absent folder is an empty list).
fn files(dir: &Path, exts: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file() && p.extension().and_then(|x| x.to_str()).is_some_and(|x| exts.contains(&x)))
                .map(|p| p.to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

/// One N-Triples line as (subject, predicate, object), or None for a blank or odd line.
fn triple(line: &str) -> Option<(&str, &str, &str)> {
    let l = line.trim().strip_suffix('.')?.trim_end();
    let (s, rest) = l.split_once(' ')?;
    let (p, o) = rest.trim_start().split_once(' ')?;
    Some((s, p, o.trim()))
}

fn local(iri: &str) -> String {
    let t = iri.trim_start_matches('<').trim_end_matches('>');
    t.rsplit(['#', '/']).next().unwrap_or(t).to_string()
}

/// A literal's text with its quotes, datatype and language dropped.
fn literal(o: &str) -> String {
    if let Some(rest) = o.strip_prefix('"') {
        if let Some(end) = rest.rfind('"') {
            return rest[..end].replace("\\\"", "\"").replace('|', "/");
        }
    }
    local(o)
}

/// Every file parses on its own, so a failure names the file (riot reads many at once and
/// would stop at the first without saying which).
fn read_all(paths: &[String]) -> Result<String, String> {
    let mut nt = String::new();
    for p in paths {
        let one = card_scope::ntriples(std::slice::from_ref(p)).map_err(|why| format!("{p}: {why}"))?;
        nt.push_str(&one);
        nt.push('\n');
    }
    Ok(nt)
}

/// Every file as N-Quads through riot, each quad flattened to a triple (its graph dropped).
fn read_flat(paths: &[String]) -> Result<String, String> {
    let mut nt = String::new();
    for p in paths {
        let out = std::process::Command::new(std::env::var("RIOT_BIN").unwrap_or_else(|_| "riot".into()))
            .args(["--quiet", "--output=nquads"])
            .arg(p)
            .output()
            .map_err(|e| format!("riot not runnable ({e})"))?;
        if !out.status.success() {
            return Err(format!("{p}: riot could not read it: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some(t) = flatten(line) {
                nt.push_str(&t);
                nt.push('\n');
            }
        }
    }
    Ok(nt)
}

/// One N-Quads line as an N-Triples line: the graph term, when there is one, dropped.
fn flatten(line: &str) -> Option<String> {
    let l = line.trim().strip_suffix('.')?.trim_end();
    let (s, rest) = l.split_once(' ')?;
    let (p, rest) = rest.trim_start().split_once(' ')?;
    let rest = rest.trim_start();
    // the object: one IRI or blank node token, or a literal up to its closing quote
    // (escapes skipped) plus its ^^datatype or @lang
    let end = if rest.starts_with('"') {
        let b = rest.as_bytes();
        let mut i = 1;
        while i < b.len() && b[i] != b'"' {
            i += if b[i] == b'\\' { 2 } else { 1 };
        }
        let mut j = i + 1;
        while j < b.len() && b[j] != b' ' {
            j += 1;
        }
        j.min(b.len())
    } else {
        rest.find(' ').unwrap_or(rest.len())
    };
    Some(format!("{s} {p} {} .", &rest[..end]))
}

/// Run the product's validation. Returns the exit code.
pub fn run(product: &str) -> i32 {
    if !product_name_ok(product) {
        println!("graph-target|product|{product}|-");
        return unmeasured("bad-product", &format!("'{product}' is not a product name (a-z, 0-9, -)"));
    }
    let root = match product_root(product) {
        Ok(r) => r,
        Err(why) => {
            println!("graph-target|product|{product}|-");
            return unmeasured("no-product-repository", &why);
        }
    };
    println!("graph-target|product|{product}|{}", root.display());
    if !root.is_dir() {
        return unmeasured("no-product", &format!("no product repo at {}", root.display()));
    }
    let shape_files = files(&root.join("designing/ontology"), &["ttl"]);
    let data_files = files(&root.join("designing/data"), &["ttl", "trig"]);
    if shape_files.is_empty() {
        return unmeasured("no-shapes", &format!("no .ttl under {}/designing/ontology", root.display()));
    }
    if data_files.is_empty() {
        return unmeasured("no-data", &format!("no .ttl or .trig under {}/designing/data", root.display()));
    }
    let shapes = match read_all(&shape_files) {
        Ok(nt) => nt,
        Err(why) => return unmeasured("model-unreadable", &why),
    };
    // TriG flattens here: SHACL reads one default graph, so every quad loses its graph
    // name and rows in a named graph are still checked. (riot's N-Triples output does NOT
    // flatten: it drops quads with a warning, which would leave nothing to check.)
    let data = match read_flat(&data_files) {
        Ok(nt) => nt,
        Err(why) => return unmeasured("data-unreadable", &why),
    };
    if data.lines().filter_map(triple).next().is_none() {
        return unmeasured("no-data", "the data files hold no rows");
    }
    let node_shapes = shapes.lines().filter_map(triple).filter(|(_, p, o)| {
        *p == "<http://www.w3.org/1999/02/22-rdf-syntax-ns#type>" && *o == format!("<{SH}NodeShape>")
    }).count();
    if node_shapes == 0 {
        return unmeasured("no-shapes", "the ontology declares no sh:NodeShape: nothing would be checked");
    }
    println!("graph-scope|product|{} shape file(s), {node_shapes} node shape(s), {} data file(s)", shape_files.len(), data_files.len());

    let mut issues = 0usize;
    match shape_issues(&shapes, &data) {
        Ok(found) => {
            for (focus, path, msg) in found {
                issues += 1;
                println!("graph-issue|shape|{focus}|{path}|{msg}");
            }
        }
        Err(why) => return unmeasured("shacl", &why),
    }
    for (class, field) in definition_gaps(&shapes) {
        issues += 1;
        let what = if field == "-" { "the class has no definition (rdfs:comment)".to_string() } else { "the field has no definition (rdfs:comment or sh:description)".to_string() };
        println!("graph-issue|definition|{class}|{field}|{what}");
    }
    if issues > 0 {
        println!("graph-summary|{issues}|dirty");
        return 1;
    }
    println!("graph-summary|0|clean — {node_shapes} shape(s), every row conforms, every class and field defined");
    0
}

/// SHACL over the data with the model's shapes. Each result as (row, field, message).
/// The report is read as triples through riot, never by matching its Turtle layout.
fn shape_issues(shapes: &str, data: &str) -> Result<Vec<(String, String, String)>, String> {
    let dir = std::env::temp_dir().join(format!("athena-validate-product-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|e| format!("tmp: {e}"))?;
    let (sp, dp, rp) = (dir.join("shapes.nt"), dir.join("data.nt"), dir.join("report.ttl"));
    // shapes ride in the data too: sh:class and sh:in need the model's own triples
    let write = |p: &Path, s: &str| std::fs::write(p, s).map_err(|e| format!("tmp: {e}"));
    write(&sp, shapes)?;
    write(&dp, &format!("{data}\n{shapes}"))?;
    let out = std::process::Command::new(std::env::var("SHACL_BIN").unwrap_or_else(|_| "shacl".into()))
        .args(["validate", "--shapes"])
        .arg(&sp)
        .arg("--data")
        .arg(&dp)
        .output()
        .map_err(|e| format!("shacl not runnable ({e})"))?;
    write(&rp, &String::from_utf8_lossy(&out.stdout))?;
    if !out.status.success() {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(format!("shacl failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let report = card_scope::ntriples(&[rp.to_string_lossy().into_owned()]);
    let _ = std::fs::remove_dir_all(&dir);
    let report = report.map_err(|why| format!("the shacl report did not parse: {why}"))?;
    let conforms: Vec<&str> = report.lines().filter_map(triple).filter(|(_, p, _)| *p == format!("<{SH}conforms>")).map(|(_, _, o)| o).collect();
    if conforms.len() != 1 {
        return Err(format!("the shacl report carries {} sh:conforms (want 1)", conforms.len()));
    }
    let mut by: BTreeMap<String, (String, String, String)> = BTreeMap::new();
    for (s, p, o) in report.lines().filter_map(triple) {
        let e = by.entry(s.to_string()).or_default();
        if p == format!("<{SH}focusNode>") {
            e.0 = local(o);
        } else if p == format!("<{SH}resultPath>") {
            e.1 = local(o);
        } else if p == format!("<{SH}resultMessage>") {
            e.2 = literal(o);
        }
    }
    // results are keyed by the report's blank-node labels, which change every run: sort by
    // row, field and message so the same model always prints the same lines (Silas 14:11)
    let mut found: Vec<_> = by.into_values().filter(|(f, _, _)| !f.is_empty()).collect();
    found.sort();
    // the two must agree: a report saying false with no result read is not clean, and a
    // report saying true with results is not either
    let says_true = conforms[0].starts_with("\"true\"");
    if says_true != found.is_empty() {
        return Err(format!("the shacl report says conforms {} but {} result(s) were read", conforms[0], found.len()));
    }
    Ok(found)
}

/// Every shaped class with no rdfs:comment as (Class, "-"), and every field of it whose
/// path has no rdfs:comment and whose property shape has no sh:description as (Class,
/// field). The Atlas's definition (class-atlas.ts: classDef / propDef / shapeDef).
fn definition_gaps(shapes: &str) -> Vec<(String, String)> {
    let t: Vec<(&str, &str, &str)> = shapes.lines().filter_map(triple).collect();
    let commented: BTreeSet<&str> = t.iter().filter(|(_, p, _)| *p == RDFS_COMMENT).map(|(s, _, _)| *s).collect();
    let described: BTreeSet<&str> = t.iter().filter(|(_, p, _)| *p == format!("<{SH}description>")).map(|(s, _, _)| *s).collect();
    let target = format!("<{SH}targetClass>");
    let prop = format!("<{SH}property>");
    let path = format!("<{SH}path>");
    let inverse = format!("<{SH}inversePath>");
    let mut gaps = BTreeSet::new();
    for (shape, _, class) in t.iter().filter(|(_, p, _)| *p == target) {
        let cname = local(class);
        if !commented.contains(class) {
            gaps.insert((cname.clone(), "-".to_string()));
        }
        for (_, _, b) in t.iter().filter(|(s, p, _)| s == shape && *p == prop) {
            for (_, _, pth) in t.iter().filter(|(s, p, _)| s == b && *p == path) {
                // an inverse edge takes its definition from the predicate it inverts
                let def_on = t.iter().find(|(s, p, _)| s == pth && *p == inverse).map(|(_, _, o)| *o).unwrap_or(pth);
                if !commented.contains(def_on) && !described.contains(b) {
                    gaps.insert((cname.clone(), local(def_on)));
                }
            }
        }
    }
    gaps.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quad_flattens_to_its_triple_and_a_triple_is_kept() {
        assert_eq!(flatten("<a> <p> \"x y\\\" z\"^^<t> <g> ."), Some("<a> <p> \"x y\\\" z\"^^<t> .".into()));
        assert_eq!(flatten("<a> <p> <o> <g> ."), Some("<a> <p> <o> .".into()));
        assert_eq!(flatten("<a> <p> <o> ."), Some("<a> <p> <o> .".into()));
        assert_eq!(flatten("<a> <p> \"x\"@en ."), Some("<a> <p> \"x\"@en .".into()));
    }

    #[test]
    fn a_name_with_a_path_is_refused() {
        assert!(!product_name_ok("../etc"));
        assert!(!product_name_ok("Wine"));
        assert!(!product_name_ok(""));
        assert!(product_name_ok("wine-diary"));
    }

    #[test]
    fn a_class_and_a_field_each_report_their_own_gap() {
        let nt = "<http://x/S> <http://www.w3.org/ns/shacl#targetClass> <http://x/C> .\n\
                  <http://x/S> <http://www.w3.org/ns/shacl#property> _:b .\n\
                  _:b <http://www.w3.org/ns/shacl#path> <http://x/f> .\n";
        let gaps = definition_gaps(nt);
        assert!(gaps.contains(&("C".into(), "-".into())));
        assert!(gaps.contains(&("C".into(), "f".into())));
        // NEGATIVE PROOF: a described field and a commented class are not gaps
        let defined = format!("{nt}<http://x/C> {RDFS_COMMENT} \"c\" .\n_:b <http://www.w3.org/ns/shacl#description> \"d\" .\n");
        assert!(definition_gaps(&defined).is_empty());
    }
}
