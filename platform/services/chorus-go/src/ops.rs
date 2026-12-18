//! #5123 R5 — the Wine Diary operations page's view (Jeff 17:37: "i need to see same behavior and
//! data to prove all works"). Library and the AWS copy side by side: the version each RUNS, every
//! behavior check, and whether the box is up. Any difference is a red flag, named. Pure: the server
//! reads the state and hands it here, so the rules are tested without AWS.
//!
//! The behavior checks come from the parity record the pipeline's live arm writes (Silas 17:44):
//! `<go store>/ops/wine-diary-parity.json`, 0600 in the 0700 go store only the pipeline's account can
//! write, so no role can forge a green panel. Its schema is pinned here (PARITY_SCHEMA) and in the
//! writer's test, so writer and reader cannot drift:
//!   {"schema": 1, "library_commit": "<40 hex>", "aws_commit": "<40 hex>", "at": <unix secs>,
//!    "lines": "<aws-wine-diary-parity.sh stdout>"}
//! A record for another commit than Library runs now, or older than STALE_SECS, never reads green.
use serde_json::{json, Value};

pub const PARITY_SCHEMA: u64 = 1;
/// A parity record older than this proves nothing about now.
pub const STALE_SECS: u64 = 24 * 3600;

/// The `commit` line of a running release (`key<TAB>value`, aws-wine-diary-release.sh). None when the
/// record could not be read or names no full commit.
pub fn release_commit(release_tsv: Option<&str>) -> Option<String> {
    release_tsv?.lines().find_map(|l| l.strip_prefix("commit\t")).map(str::trim)
        .filter(|c| is_commit(c)).map(str::to_string)
}

fn is_commit(c: &str) -> bool { c.len() == 40 && c.bytes().all(|b| b.is_ascii_hexdigit()) }

/// Probe lines from aws-wine-diary-parity.sh: `probe<TAB>library<TAB>aws<TAB>verdict`.
pub fn parse_probes(parity_out: &str) -> Vec<Value> {
    parity_out.lines().filter(|l| !l.starts_with('#')).filter_map(|l| {
        let f: Vec<&str> = l.split('\t').collect();
        (f.len() == 4).then(|| json!({"probe": f[0], "library": f[1], "aws": f[2], "verdict": f[3]}))
    }).collect()
}

/// The page's view. `library_release` is read live from Library's installer; `parity` is the stored
/// record (None when absent); `box_up` is the live EC2 state (None = unreadable); `now` unix secs.
pub fn ops_view(library_release: Option<&str>, parity: Option<&Value>, box_up: Option<bool>, now: u64) -> Value {
    let lib = release_commit(library_release);
    let mut flags: Vec<String> = Vec::new();
    if lib.is_none() { flags.push("version: Library's running release could not be read".into()); }
    let s = |k: &str| parity.and_then(|p| p.get(k)).and_then(Value::as_str).unwrap_or("").to_string();
    let (rec_lib, rec_aws) = (s("library_commit"), s("aws_commit"));
    let at = parity.and_then(|p| p.get("at")).and_then(Value::as_u64).unwrap_or(0);
    let age = now.saturating_sub(at);
    let probes = parity.map(|p| parse_probes(p.get("lines").and_then(Value::as_str).unwrap_or(""))).unwrap_or_default();
    match parity {
        None => flags.push("behavior: no behavior check has run yet".into()),
        Some(p) if p.get("schema").and_then(Value::as_u64) != Some(PARITY_SCHEMA) =>
            flags.push("behavior: the stored check is in an unknown format".into()),
        Some(_) => {
            if !is_commit(&rec_aws) || !is_commit(&rec_lib) { flags.push("version: the stored check names no full commit".into()); }
            else if rec_aws != rec_lib { flags.push(format!("version: Library ran {}, AWS ran {} at the last check", &rec_lib[..12], &rec_aws[..12])); }
            if let Some(l) = &lib {
                if is_commit(&rec_lib) && *l != rec_lib {
                    flags.push(format!("behavior: the last check was for {}, but Library now runs {}: re-check needed", &rec_lib[..12], &l[..12]));
                }
            }
            if age > STALE_SECS { flags.push(format!("behavior: the last check is {} hours old", age / 3600)); }
            if probes.is_empty() { flags.push("behavior: the stored check holds no results".into()); }
            for p in &probes {
                let v = p["verdict"].as_str().unwrap_or("");
                if v != "same" {
                    flags.push(format!("behavior: {} — Library {}, AWS {} ({v})", p["probe"].as_str().unwrap_or(""),
                        p["library"].as_str().unwrap_or(""), p["aws"].as_str().unwrap_or("")));
                }
            }
        }
    }
    let same = probes.iter().filter(|p| p["verdict"] == "same").count();
    json!({
        "library": {"version": lib},
        "aws": {"version": if is_commit(&rec_aws) { Some(rec_aws) } else { None },
                "box": match box_up { Some(true) => "running", Some(false) => "stopped", None => "unknown" }},
        "checks": {"same": same, "total": probes.len(), "rows": probes, "checked_at": at, "age_secs": age},
        "flags": flags,
        "ok": flags.is_empty(),
    })
}
