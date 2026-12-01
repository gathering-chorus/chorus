// @domain: tests
//! #5057 AC2 — rerun only what failed, on the same commit.
//!
//! A run folder names itself in `meta` (card, role, head, started), written by the scope step.
//! `plan` reads the card's newest finished folder for that role and answers the suites to run
//! again: every planned suite that failed, was unmeasured, or never ran. `round` folds a rerun
//! with the runs it reruns (`rerun-of`: `<trace>\t<attempt>`) and answers whether every suite the
//! FIRST run planned has a green result. A folder in the chain that cannot be read leaves its
//! suites unmeasured, never green (Wren 06:42).
//!
//! Why the land's prove step needs no change (Wren 06:43): borg-prove reads every case event of
//! the card and takes each check file's newest run. A rerun is refused on any other commit, so
//! the newest run of a check file the rerun did not touch is a run of this same code.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub struct Meta {
    pub card: String,
    pub role: String,
    pub head: String,
    pub started: u64,
}

fn read_lines(p: &Path) -> Option<Vec<String>> {
    std::fs::read_to_string(p).ok().map(|s| s.lines().map(str::to_string).collect())
}

pub fn meta_lines(card: &str, role: &str, head: &str, started: u64) -> Vec<String> {
    vec![format!("card\t{card}"), format!("role\t{role}"), format!("head\t{head}"), format!("started\t{started}")]
}

pub fn meta_of(dir: &Path) -> Option<Meta> {
    let mut m: BTreeMap<String, String> = BTreeMap::new();
    for l in read_lines(&dir.join("meta"))? {
        if let Some((k, v)) = l.split_once('\t') {
            m.insert(k.to_string(), v.to_string());
        }
    }
    Some(Meta {
        card: m.get("card")?.clone(),
        role: m.get("role")?.clone(),
        head: m.get("head")?.clone(),
        started: m.get("started")?.parse().ok()?,
    })
}

/// The key a unit's results carry in `ran-<type>` (`failed`, `secs`, `unmeasured` lines).
pub fn unit_key(line: &str) -> Option<String> {
    match line.split_once('\t')? {
        ("crate", n) => Some(format!("cargo-test:{n}")),
        ("ts", n) => Some(format!("jest:{n}")),
        ("bats", n) => Some(format!("bats:{n}")),
        _ => None,
    }
}

/// What one folder says about each key: ran clean, failed, or unmeasured (absent = never ran).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Outcome {
    Green,
    Red,
    Unmeasured,
}

struct Folder {
    units: Vec<String>,
    outcomes: BTreeMap<String, Outcome>,
    /// failed or unmeasured results that are not suites (tsc, ui, perf): a rerun of suites cannot clear them
    other_red: Vec<String>,
    verdict: Option<String>,
    rerun_of: Option<(String, u32)>,
}

fn folder(dir: &Path) -> Option<Folder> {
    let units = read_lines(&dir.join("units"))?;
    let keys: Vec<String> = units.iter().filter_map(|u| unit_key(u)).collect();
    let mut other_red = Vec::new();
    let (mut timed, mut failed, mut unmeasured) = (Vec::new(), Vec::new(), Vec::new());
    let mut ran: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("ran-"))).collect();
    ran.sort();
    for p in ran {
        for l in read_lines(&p).unwrap_or_default() {
            let Some((k, rest)) = l.split_once('\t') else { continue };
            match k {
                "secs" => timed.push(rest.rsplit_once('\t').map(|(u, _)| u).unwrap_or(rest).to_string()),
                "failed" if keys.iter().any(|x| x == rest) => failed.push(rest.to_string()),
                "failed" => other_red.push(rest.to_string()),
                // gate-code 12-01 (rerun.rs:88): written `<path> — <reason>`, the bare path, never a
                // unit key; and the suite has a `secs` line too, so it must win over `secs`
                "unmeasured" => unmeasured.push(rest.split(" — ").next().unwrap_or(rest).trim().to_string()),
                _ => {}
            }
        }
    }
    let path_of = |k: &str| k.split_once(':').map(|(_, p)| p.to_string()).unwrap_or_default();
    // an unmeasured result that is no suite of this run (a lane, a type) is red outside the suites
    for u in &unmeasured {
        if !keys.iter().any(|k| path_of(k) == *u) {
            other_red.push(format!("unmeasured {u}"));
        }
    }
    let outcomes: BTreeMap<String, Outcome> = keys.iter().filter_map(|k| {
        let o = if failed.contains(k) { Outcome::Red }
            else if unmeasured.contains(&path_of(k)) { Outcome::Unmeasured }
            else if timed.contains(k) { Outcome::Green }
            else { return None };
        Some((k.clone(), o))
    }).collect();
    let verdict = read_lines(&dir.join("verdict")).and_then(|v| v.first().cloned());
    let rerun_of = read_lines(&dir.join("rerun-of")).and_then(|v| {
        let (t, a) = v.first()?.split_once('\t')?;
        Some((t.to_string(), a.parse().ok()?))
    });
    Some(Folder { units, outcomes, other_red, verdict, rerun_of })
}

pub struct Plan {
    pub rerun_of: String,
    pub attempt: u32,
    pub units: Vec<String>,
}

/// The card's newest folder for `role`, by the start it recorded itself.
fn newest(base: &Path, card: &str, role: &str) -> Option<(String, Meta)> {
    std::fs::read_dir(base).ok()?.flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            let m = meta_of(&e.path())?;
            (m.card == card && m.role == role).then_some((name, m))
        })
        .max_by_key(|(_, m)| m.started)
}

pub fn plan(base: &Path, card: &str, role: &str, head: &str) -> Result<Plan, String> {
    let (trace, meta) = newest(base, card, role)
        .ok_or_else(|| format!("no run of #{card} by {role} records its commit; nothing to rerun from"))?;
    let dir = base.join(&trace);
    let f = folder(&dir).ok_or_else(|| format!("run {trace} has no readable units; a full run is needed"))?;
    let Some(v) = f.verdict.as_deref() else {
        return Err(format!("run {trace} has no verdict (it never finished); a full run is needed"));
    };
    // `meta.head` is the commit the scope step read, after cicd's werk-commit rebased the werk:
    // the commit the tests ran on, never the one the role had before the rebase (Wren 08:20)
    if meta.head != head {
        return Err(format!("run {trace} tested {}, the werk is at {}; a new commit needs a full run", meta.head, head));
    }
    let attempt = f.rerun_of.as_ref().map(|(_, a)| a + 1).unwrap_or(1);
    // #5057 AC5 (Jeff 08:18) — the tests were green and the run stopped after them (demo,
    // deploy, env-up): plan a carry, no suite; the next run's round takes this run's green
    if v == "0" {
        return Ok(Plan { rerun_of: trace, attempt, units: Vec::new() });
    }
    if !f.other_red.is_empty() {
        return Err(format!("run {trace} is red outside the suites ({}); a full run is needed", f.other_red.join(", ")));
    }
    let units: Vec<String> = f.units.iter()
        .filter(|u| unit_key(u).is_some_and(|k| f.outcomes.get(&k) != Some(&Outcome::Green)))
        .cloned().collect();
    if units.is_empty() {
        return Err(format!("run {trace} is red but names no suite to rerun; a full run is needed"));
    }
    Ok(Plan { rerun_of: trace, attempt, units })
}

/// #5057 AC5 — a run's final exit. A carry plans no suite, so its own verdict is "ran nothing,
/// unmeasured" (2); for a carry the round decides. A red of its own always stands, and a rerun
/// that planned suites and measured nothing stays unmeasured.
pub fn final_exit(own: i32, planned: usize, round: i32) -> i32 {
    match own {
        0 => round,
        2 if planned == 0 => round,
        _ => own,
    }
}

pub fn plan_lines(p: &Plan) -> Vec<String> {
    let mut v = vec![format!("rerun-of {} attempt {}", p.rerun_of, p.attempt)];
    v.extend(p.units.iter().map(|u| format!("unit {u}")));
    v
}

/// `werk-rerun`'s half: plan the rerun for this HEAD and, only when it plans, leave the request
/// (`<base>/rerun-<card>` = `<trace>\t<head>`, written whole) that the next run's scope step
/// takes. werk-test is the request's one writer and one reader.
pub fn request(base: &Path, card: &str, role: &str, head: &str) -> Result<Plan, String> {
    let p = plan(base, card, role, head)?;
    let req = base.join(format!("rerun-{card}"));
    let tmp = base.join(format!("rerun-{card}.{}", std::process::id()));
    std::fs::write(&tmp, format!("{}\t{head}\n", p.rerun_of))
        .and_then(|_| std::fs::rename(&tmp, &req))
        .map_err(|e| format!("could not leave the rerun request at {}: {e}", req.display()))?;
    Ok(p)
}

/// What a run's scope step makes of `<base>/rerun-<card>`.
pub enum Taken {
    NoRequest,
    Rerun(Plan),
    Ignored(String),
}

fn short(h: &str) -> &str {
    h.get(..9).unwrap_or(h)
}

/// Consumes <base>/rerun-<card> whatever happens; narrows only when the request's trace and
/// head match a valid plan for this HEAD; otherwise says why the full scope runs.
/// An empty `head` is a werk whose commit could not be read: never narrowed.
pub fn take_request(base: &Path, card: &str, role: &str, head: &str) -> Taken {
    let req = base.join(format!("rerun-{card}"));
    let Ok(text) = std::fs::read_to_string(&req) else { return Taken::NoRequest };
    let _ = std::fs::remove_file(&req);
    let Some((trace, want)) = text.lines().next().and_then(|l| l.split_once('\t')).map(|(t, h)| (t.trim(), h.trim())) else {
        return Taken::Ignored(format!("the request {:?} is not <trace>\\t<head>", text.trim()));
    };
    if head.is_empty() {
        return Taken::Ignored("the werk's commit could not be read".to_string());
    }
    if want != head {
        return Taken::Ignored(format!("the request was for {}, the werk is at {}", short(want), short(head)));
    }
    match plan(base, card, role, head) {
        Err(e) => Taken::Ignored(e),
        Ok(p) if p.rerun_of != trace => {
            Taken::Ignored(format!("the request names run {trace}, the newest run is {}", p.rerun_of))
        }
        Ok(p) => Taken::Rerun(p),
    }
}

/// The one line a scope step (and `werk-test rerun-take`) says about the request.
pub fn taken_line(t: &Taken) -> String {
    match t {
        Taken::NoRequest => "werk-test: no rerun request".to_string(),
        Taken::Ignored(why) => format!("werk-test: rerun request ignored ({why}); running the full scope"),
        Taken::Rerun(p) => {
            let paths: Vec<&str> = p.units.iter().map(|u| u.split_once('\t').map(|(_, n)| n).unwrap_or(u)).collect();
            format!("werk-test: rerun of {} attempt {}: {} suite(s) — {}", p.rerun_of, p.attempt, p.units.len(), paths.join(", "))
        }
    }
}

/// The round across a rerun chain: (exit 0 green / 1 red / 2 unmeasured, report lines).
pub fn round(base: &Path, trace: &str) -> (i32, Vec<String>) {
    // newest first: (trace, folder or None, attempt of that folder)
    let mut chain: Vec<(String, Option<Folder>, u32)> = Vec::new();
    let mut next = Some((trace.to_string(), 0u32));
    while let Some((t, _)) = next.take() {
        if chain.iter().any(|(x, _, _)| *x == t) {
            break;
        }
        let f = folder(&base.join(&t));
        let attempt = f.as_ref().and_then(|f| f.rerun_of.as_ref().map(|(_, a)| *a)).unwrap_or(0);
        next = f.as_ref().and_then(|f| f.rerun_of.clone());
        chain.push((t, f, attempt));
    }
    let mut lines = Vec::new();
    let broken: Vec<&str> = chain.iter().filter(|(_, f, _)| f.is_none()).map(|(t, _, _)| t.as_str()).collect();
    let root_units: Vec<String> = match chain.last() {
        Some((_, Some(f), _)) => f.units.clone(),
        _ => Vec::new(),
    };
    if !broken.is_empty() || root_units.is_empty() {
        lines.push(format!("unmeasured: the run this reruns cannot be read ({}); no suite counts green from it",
                           if broken.is_empty() { "no first run" .to_string() } else { broken.join(", ") }));
        return (2, lines);
    }
    let (mut green, mut red, mut unmeasured) = (0usize, 0usize, 0usize);
    for u in &root_units {
        let Some(k) = unit_key(u) else { continue };
        let path = k.split_once(':').map(|(_, p)| p).unwrap_or(&k);
        // the newest folder that planned this suite decides it
        let decided = chain.iter().find_map(|(_, f, a)| {
            let f = f.as_ref()?;
            f.units.iter().any(|x| x == u).then(|| (f.outcomes.get(&k).copied().unwrap_or(Outcome::Unmeasured), *a))
        });
        match decided {
            Some((Outcome::Green, a)) => {
                green += 1;
                if a > 0 {
                    lines.push(format!("{path} green on rerun attempt {a}"));
                }
            }
            Some((Outcome::Red, a)) => {
                red += 1;
                lines.push(if a > 0 { format!("{path} red on rerun attempt {a}") } else { format!("{path} red") });
            }
            _ => {
                unmeasured += 1;
                lines.push(format!("{path} unmeasured (never ran)"));
            }
        }
    }
    // #5057 AC5 — a carry (this run planned no suite) names the first run, whose tests it carries;
    // a carry of a carry still names the first run
    if chain.first().and_then(|(_, f, _)| f.as_ref()).is_some_and(|f| f.units.is_empty()) {
        if let Some((root, _, _)) = chain.last() {
            lines.insert(0, format!("tests carried from {root}"));
        }
    }
    lines.insert(0, format!("round: {green} of {} suites green", root_units.len()));
    let exit = if red > 0 { 1 } else if unmeasured > 0 { 2 } else { 0 };
    (exit, lines)
}
