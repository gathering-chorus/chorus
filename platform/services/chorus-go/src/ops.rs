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

/// #5149 AC2 — what the box runs after its last good Start. `share.sh up` installs Library's release
/// when the box runs another, then writes `<go store>/ops/wine-diary-aws-release.json`
/// ({"commit": "<40 hex>", "at": <unix secs>}, 0600 in the 0700 go store). That is fresher than the
/// parity record, so the AWS version shown is the box's own, and the page says "same as Library" or
/// names the difference. A record that cannot be read leaves the view as it was, never guesses.
pub fn apply_box_release(view: &mut Value, library_release: Option<&str>, box_release: Option<&str>) {
    let Some(rec) = box_release.and_then(|t| serde_json::from_str::<Value>(t).ok()) else { return };
    let Some(aws) = rec.get("commit").and_then(Value::as_str).filter(|c| is_commit(c)).map(str::to_string) else { return };
    view["aws"]["version"] = json!(aws);
    view["aws"]["installed_at"] = json!(rec.get("at").and_then(Value::as_u64).unwrap_or(0));
    let lib = release_commit(library_release);
    view["aws"]["same_as_library"] = json!(lib.as_deref() == Some(aws.as_str()));
    if let Some(l) = lib.filter(|l| *l != aws) {
        let msg = format!("version: AWS runs {}, Library runs {}: the next Start installs Library's", &aws[..12], &l[..12]);
        if let Some(f) = view["flags"].as_array_mut() { f.push(json!(msg)); }
        view["ok"] = json!(false);
    }
}

/// #5143 — a box start or stop that is still running after this long is reported as stuck, and no
/// longer holds the one-at-a-time lock (bringing the box up takes minutes, never half an hour).
pub const OP_STUCK_SECS: u64 = 30 * 60;

/// #5143 — the last start or stop Jeff signed, from the three files run_box keeps in the go store:
/// `box-op.json` ({"op","started"}), `box-op.exit` (the script's exit code, written when it ends) and
/// `box-op.log` (its output). None when no op was ever run. state: running | ok | failed | stuck.
/// A failure carries the last log line, so the page says what went wrong instead of "starting".
pub fn box_op_view(op_json: Option<&str>, exit: Option<&str>, log: Option<&str>, now: u64) -> Option<Value> {
    let rec: Value = serde_json::from_str(op_json?).ok()?;
    let op = rec.get("op").and_then(Value::as_str).unwrap_or("").to_string();
    let started = rec.get("started").and_then(Value::as_u64).unwrap_or(0);
    // the reason is the last line BEFORE the teardown's own notes ("share: teardown: …"): a failed
    // start tears the box down, and "box stopped" is not why it failed. A stop's reason IS a teardown
    // note, so with nothing else printed the last teardown line is the reason.
    let lines: Vec<&str> = log.unwrap_or("").lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let mut tail = lines.iter().rev().find(|l| !l.starts_with("share: teardown:")).or(lines.last())
        .map(|l| l.to_string()).unwrap_or_default();
    // an empty exit file is one created but not yet written: the op is still running
    let state = match exit.map(str::trim).filter(|c| !c.is_empty()) {
        Some("0") => "ok",
        Some(_) => "failed",
        None if now.saturating_sub(started) > OP_STUCK_SECS => "stuck",
        None => "running",
    };
    // a failed op whose teardown also failed (the box may still be up) says both, never hides it.
    // share.sh marks its own failed teardown notes "share: teardown: FAILED:".
    if state == "failed" {
        if let Some(t) = lines.iter().rev().find(|l| l.starts_with("share: teardown: FAILED:")) {
            if tail != *t { tail = format!("{tail}; {t}"); }
        }
    }
    Some(json!({"op": op, "started": started, "state": state, "detail": if state == "ok" { String::new() } else { tail }}))
}

/// #5143 — one op at a time: a new start or stop is refused while the last one is still running.
pub fn box_op_busy(view: Option<&Value>) -> Option<String> {
    let v = view?;
    (v["state"] == "running").then(|| format!("a box {} is still running; wait for it to finish", v["op"].as_str().unwrap_or("")))
}

/// #5143 AC2 — on-demand list price per hour, us-east-1, in hundredths of a cent (so no float drift).
/// An estimate from the list price, never the bill. A type not listed here reads "unknown", never $0.
pub const HOURLY_LIST: [(&str, u64); 3] = [("t4g.small", 168), ("t4g.medium", 336), ("t4g.large", 672)];

/// #5143 AC2 — the cost line from `aws-wine-diary-share.sh cost` (`type<TAB>launch secs`). Running:
/// the hourly price and this start's cost so far. Stopped: no compute cost (storage only, a few cents
/// a month). None in = cannot be read: says so, never guesses.
pub fn cost_view(cost_tsv: Option<&str>, running: Option<bool>, now: u64) -> Value {
    if running == Some(false) { return json!({"text": "stopped: no compute cost (disk storage only, a few cents a month)", "estimate": true}); }
    let mut f = cost_tsv.unwrap_or("").trim().split('\t');
    let (typ, launch) = (f.next().unwrap_or(""), f.next().and_then(|s| s.trim().parse::<u64>().ok()));
    let rate = HOURLY_LIST.iter().find(|(t, _)| *t == typ).map(|(_, r)| *r);
    match (running, rate, launch) {
        (Some(true), Some(r), Some(at)) if at <= now => {
            let secs = now - at;
            let so_far = r * secs / 3600; // hundredths of a cent
            json!({"text": format!("running {} h {} min: about ${} so far, ${}.{:04} an hour ({typ}, list price)",
                secs / 3600, secs % 3600 / 60, dollars(so_far), r / 10000, r % 10000), "estimate": true})
        }
        (Some(true), None, _) if !typ.is_empty() => json!({"text": format!("unknown: no list price for {typ}"), "estimate": true}),
        _ => json!({"text": "unknown: the box's type and start time could not be read", "estimate": true}),
    }
}

/// Hundredths of a cent as dollars to the cent, rounded up so an estimate never reads low.
fn dollars(h: u64) -> String { let c = h.div_ceil(100); format!("{}.{:02}", c / 100, c % 100) }
