//! chorus-make generate <pipeline> <rows.tsv>            write the workflow to stdout
//!                                                       (`<pipeline>-land` writes the land half, #4494)
//! chorus-make check    <pipeline> <rows.tsv> <file>     exit 1 on drift (pre-commit / pipeline)
//! chorus-make graph    <pipeline>                       read the rows from the store (FUSEKI_QUERY), write the workflow
//! chorus-make walk     <stream label>                   walk stream → steps → pipeline → skills → domains; exit 1 on a broken link (AC7)
//! chorus-make check-straight <pipeline> <rows.tsv> <pipe.tsv> <known> <file>  exit 1 on drift (#4540)
//! chorus-make straight <pipeline> <rows.tsv> <pipe.tsv> <known,pipelines>  a pipeline its Pipeline row runs straight (#4540)
//! chorus-make parity   <rows.tsv> <tool names>          exit 1 when a tool-name list and the skills wrap different verbs (ADR-062 §9; the old MCP server is retired #4515, its names are a frozen fixture)
use std::process::exit;

fn read(p: &str) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| {
        eprintln!("chorus-make: cannot read {p}: {e}");
        exit(2)
    })
}

fn rows(p: &str) -> Vec<chorus_make::Row> {
    chorus_make::parse_rows(&read(p)).unwrap_or_else(|errs| {
        for e in errs {
            eprintln!("chorus-make: {e}");
        }
        exit(2)
    })
}

/// One SELECT against the store (FUSEKI_QUERY), TSV back. A refusal is exit 2.
fn sparql(query: &str) -> String {
    let endpoint = std::env::var("FUSEKI_QUERY").unwrap_or_else(|_| "http://localhost:3030/pods/query".into());
    let out = std::process::Command::new("curl")
        .args(["-sfS", "--max-time", "60", "-H", "Accept: text/tab-separated-values", "--data-urlencode"])
        .arg(format!("query={query}"))
        .arg(&endpoint)
        .output()
        .unwrap_or_else(|e| { eprintln!("chorus-make: curl: {e}"); exit(2) });
    if !out.status.success() {
        eprintln!("chorus-make: {endpoint} refused the query: {}", String::from_utf8_lossy(&out.stderr).trim());
        exit(2);
    }
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let usage = "usage: chorus-make generate <pipeline> <rows.tsv> | check <pipeline> <rows.tsv> <file> | graph <pipeline> | parity <rows.tsv> <server.ts> | walk <stream>";
    let text = |pipeline: &str, tsv: &str| {
        chorus_make::generate_named(pipeline, &rows(tsv)).unwrap_or_else(|errs| {
            for e in errs {
                eprintln!("chorus-make: refused: {e}");
            }
            exit(1)
        })
    };
    match a.get(1).map(String::as_str) {
        Some("generate") if a.len() == 4 => print!("{}", text(&a[2], &a[3])),
        Some("check") if a.len() == 5 => {
            if let Err(e) = chorus_make::drift(&text(&a[2], &a[3]), &read(&a[4])) {
                eprintln!("chorus-make: {} — {e}", a[4]);
                exit(1);
            }
            println!("chorus-make: {} matches the graph", a[4]);
        }
        Some("walk") if a.len() == 3 => {
            let tsv = sparql(&chorus_make::walk_query(&a[2]));
            let w = chorus_make::walk_from_sparql_tsv(&tsv).unwrap_or_else(|errs| {
                for e in errs { eprintln!("chorus-make: {e}"); }
                exit(1)
            });
            println!("{} ← pipeline {}", a[2], w.pipeline);
            for r in &w.rows {
                println!("  {:<10} {:<8} {:>2} {:<32} {}", r.stream_step, r.pipeline_step, r.order, r.skill, r.domain);
            }
            if !w.uncovered.is_empty() { println!("  outside the pipeline: {}", w.uncovered.join(", ")); }
            if let Err(errs) = chorus_make::walk_check(&w) {
                for e in errs { eprintln!("chorus-make: {e}"); }
                exit(1);
            }
        }
        Some("graph") if a.len() == 3 => {
            let rows = chorus_make::rows_from_sparql_tsv(&sparql(&chorus_make::rows_query(chorus_make::pipeline_of(&a[2])))).unwrap_or_else(|errs| {
                for e in errs { eprintln!("chorus-make: {e}"); }
                exit(1)
            });
            // #4540 — a Pipeline row that says how it runs (a queue) is generated straight
            let pipe_tsv = chorus_make::pipe_tsv_from_sparql(&sparql(&chorus_make::pipe_query(&a[2])));
            if !pipe_tsv.is_empty() {
                let pipe = chorus_make::parse_pipe(&pipe_tsv).unwrap_or_else(|errs| {
                    for e in errs { eprintln!("chorus-make: {e}"); }
                    exit(1)
                });
                let mut known = chorus_make::labels_from_sparql(&sparql(chorus_make::PIPELINES_QUERY));
                // #5191 — and the pipelines kept as files, from the repo root (cwd) or CHORUS_HOME
                let dir = if std::path::Path::new("platform/pipelines").is_dir() { "platform/pipelines".into() }
                    else { format!("{}/platform/pipelines", std::env::var("CHORUS_HOME").unwrap_or_default()) };
                known.extend(chorus_make::pipeline_files(std::path::Path::new(&dir)));
                match chorus_make::generate_straight(&a[2], &pipe, &rows, &known) {
                    Ok(t) => print!("{t}"),
                    Err(errs) => { for e in errs { eprintln!("chorus-make: refused: {e}"); } exit(1) }
                }
                return;
            }
            match chorus_make::generate_named(&a[2], &rows) {
                Ok(t) => print!("{t}"),
                Err(errs) => { for e in errs { eprintln!("chorus-make: refused: {e}"); } exit(1) }
            }
        }
        // #4540 — drift for a straight pipeline: the committed file vs its rows
        Some("check-straight") if a.len() == 7 => {
            let pipe = chorus_make::parse_pipe(&read(&a[4])).unwrap_or_else(|errs| {
                for e in errs { eprintln!("chorus-make: {e}"); }
                exit(1)
            });
            let known: Vec<String> = a[5].split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            let want = chorus_make::generate_straight(&a[2], &pipe, &rows(&a[3]), &known).unwrap_or_else(|errs| {
                for e in errs { eprintln!("chorus-make: refused: {e}"); }
                exit(1)
            });
            if let Err(e) = chorus_make::drift(&want, &read(&a[6])) {
                eprintln!("chorus-make: {} — {e}", a[6]);
                exit(1);
            }
            println!("chorus-make: {} matches its rows", a[6]);
        }
        // #4540 — a pipeline whose Pipeline row says how it runs (cicd-test, nightly)
        Some("straight") if a.len() == 6 => {
            let pipe = chorus_make::parse_pipe(&read(&a[4])).unwrap_or_else(|errs| {
                for e in errs { eprintln!("chorus-make: {e}"); }
                exit(1)
            });
            let known: Vec<String> = a[5].split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            match chorus_make::generate_straight(&a[2], &pipe, &rows(&a[3]), &known) {
                Ok(t) => print!("{t}"),
                Err(errs) => { for e in errs { eprintln!("chorus-make: refused: {e}"); } exit(1) }
            }
        }
        Some("parity") if a.len() == 4 => {
            match chorus_make::verb_parity(&chorus_make::skill_verbs(&rows(&a[2])), &chorus_make::mcp_verbs(&read(&a[3]))) {
                Ok(()) => println!("chorus-make: MCP and the skills wrap the same verbs"),
                Err(e) => { eprintln!("chorus-make: {e}"); exit(1) }
            }
        }
        _ => {
            eprintln!("{usage}");
            exit(2)
        }
    }
}
