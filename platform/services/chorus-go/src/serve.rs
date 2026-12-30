//! #4755 — the go page's request handling, moved unchanged from main.rs
//! (Silas 2026-10-27) so tests drive `handle` in process. Only `handle` and the
//! two config readers main needs are public: nothing outside this module can
//! answer a go step without `accept`'s signature check first.
use crate::*;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::Command;

const PAGE: &str = include_str!("page.html");
const OPS_PAGE: &str = include_str!("ops.html");
// #5150 — the wake link's page: opening it starts nothing; only its passkey-signed tap does.
const WAKE_PAGE: &str = include_str!("wake.html");

/// #5123 R5 — the operations page's state, read on every request and never cached: Library's running
/// release (from its installer, aws-wine-diary-release.sh), the parity record the pipeline's live arm
/// wrote into THIS server's 0700 store, and the box's EC2 state (aws-wine-diary-share.sh status). The
/// rules live in ops::ops_view; a script that cannot answer is passed on as unreadable, never guessed.
fn ops_status(store: &Store) -> Value {
    let script = |var: &str, name: &str| env_or(var, &format!("{}/platform/scripts/{name}", chorus_home()));
    let run = |path: String, args: &[&str]| Command::new("bash").arg(path).args(args).output().ok();
    let release = run(script("CHORUS_GO_OPS_RELEASE", "aws-wine-diary-release.sh"), &[])
        .filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).to_string());
    let parity = std::fs::read_to_string(store.dir.join("ops/wine-diary-parity.json")).ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok());
    let box_up = run(script("CHORUS_GO_OPS_SHARE", "aws-wine-diary-share.sh"), &["status"])
        .filter(|o| o.status.success())
        .and_then(|o| match String::from_utf8_lossy(&o.stdout).trim() {
            "running" => Some(true),
            "stopped" | "stopping" | "none" => Some(false),
            _ => None,
        });
    let mut v = ops::ops_view(release.as_deref(), parity.as_ref(), box_up, now());
    // #5149 AC2: the box's own release, recorded by its last good Start (fresher than the parity record)
    let box_release = std::fs::read_to_string(store.dir.join("ops/wine-diary-aws-release.json")).ok();
    ops::apply_box_release(&mut v, release.as_deref(), box_release.as_deref());
    // #5143 AC2: the cost, estimated from list price and box hours (read only while the box runs)
    let cost = if box_up == Some(true) {
        run(script("CHORUS_GO_OPS_SHARE", "aws-wine-diary-share.sh"), &["cost"])
            .filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).to_string())
    } else { None };
    v["aws"]["cost"] = ops::cost_view(cost.as_deref(), box_up, now());
    // #5143: the last start or stop, shown beside the buttons (a failed Start says why). Not a flag on
    // the Library/AWS verdict: an old failed op says nothing about whether the two behave the same.
    if let Some(op) = last_box_op(store) { v["last_op"] = op; }
    v
}

fn last_box_op(store: &Store) -> Option<Value> {
    let d = store.dir.join("ops");
    let read = |n: &str| std::fs::read_to_string(d.join(n)).ok();
    ops::box_op_view(read("box-op.json").as_deref(), read("box-op.exit").as_deref(), read("box-op.log").as_deref(), now())
}

/// #5123 R2 — run the op Jeff's passkey signed: `aws-wine-diary-share.sh up|down`, as this server's
/// account (jeffbridwell, his AWS profile; no role holds EC2 rights). Reached ONLY after decide_box
/// returned Ok. Started detached: bringing the box up takes minutes, longer than a page waits; the
/// ops page shows its state on the next load.
fn run_box(store: &Store, op: &str) -> Result<Value, String> {
    let share = env_or("CHORUS_GO_OPS_SHARE", &format!("{}/platform/scripts/aws-wine-diary-share.sh", chorus_home()));
    // #5143: one op at a time, and the op's output and exit code are kept, so the page can show a
    // failure. Before this the output went to /dev/null and a Start that failed read as "starting".
    if let Some(why) = ops::box_op_busy(last_box_op(store).as_ref()) { return Err(format!("signed, but {why}")); }
    let d = store.dir.join("ops");
    std::fs::create_dir_all(&d).map_err(|e| format!("signed, but the op record could not be written: {e}"))?;
    let _ = std::fs::remove_file(d.join("box-op.exit"));
    std::fs::write(d.join("box-op.json"), json!({"op": op, "started": now()}).to_string())
        .map_err(|e| format!("signed, but the op record could not be written: {e}"))?;
    let spawned = Command::new("bash").arg("-c").arg(r#"bash "$0" "$1" >"$2" 2>&1; echo $? >"$3""#)
        .arg(&share).arg(op).arg(d.join("box-op.log")).arg(d.join("box-op.exit"))
        .env_remove("CHORUS_ROLE").env_remove("ROLE")
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .spawn();
    if let Err(e) = spawned {
        // never leave a record that reads "running" for an op that never started
        let _ = std::fs::write(d.join("box-op.log"), format!("the box {op} could not start: {e}\n"));
        let _ = std::fs::write(d.join("box-op.exit"), "127\n");
        return Err(format!("signed, but the box {op} could not start: {e}"));
    }
    Ok(json!({"ok": true, "text": if op == "up" { "Signed. The box is starting; this page follows it until it is up or fails." } else { "Signed. The box is stopping." }}))
}

pub fn env_or(k: &str, d: &str) -> String {
    std::env::var(k).ok().filter(|s| !s.is_empty()).unwrap_or_else(|| d.to_string())
}
fn rp_id() -> String { env_or("CHORUS_GO_RP_ID", "lightlifeurbangardens.com") }
pub fn origin() -> String { env_or("CHORUS_GO_ORIGIN", "https://lightlifeurbangardens.com") }
pub fn chorus_home() -> String { env_or("CHORUS_HOME", &format!("{}/CascadeProjects/chorus", env_or("HOME", ""))) }
fn werk_base() -> String { env_or("CHORUS_WERK_BASE", &format!("{}/CascadeProjects/chorus-werk", env_or("HOME", ""))) }

struct Req { method: String, path: String, query: String, body: Vec<u8>, cookie: String, tunnel: bool }

fn read_req(s: &mut TcpStream) -> Result<Req, String> {
    s.set_read_timeout(Some(std::time::Duration::from_secs(10))).ok();
    let mut r = BufReader::new(s.try_clone().map_err(|e| e.to_string())?);
    let mut line = String::new();
    r.read_line(&mut line).map_err(|e| e.to_string())?;
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    let mut len = 0usize;
    let (mut cookie, mut tunnel) = (String::new(), false);
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).map_err(|e| e.to_string())? == 0 || h == "\r\n" || h == "\n" { break; }
        if let Some((k, v)) = h.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") { len = v.trim().parse().unwrap_or(0); }
            if k.eq_ignore_ascii_case("cookie") { cookie = v.trim().to_string(); }
            // #5039 — Cloudflare sets this on every request through the public tunnel and a
            // client cannot remove it; a request on localhost or the Wi-Fi never has it.
            if k.eq_ignore_ascii_case("cf-connecting-ip") { tunnel = true; }
        }
    }
    if len > 64 * 1024 { return Err("body too large".into()); }
    let mut body = vec![0; len];
    r.read_exact(&mut body).map_err(|e| e.to_string())?;
    let (path, query) = target.split_once('?').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((target, String::new()));
    Ok(Req { method, path, query, body, cookie, tunnel })
}

fn param(q: &str, k: &str) -> String {
    q.split('&').filter_map(|kv| kv.split_once('=')).find(|(a, _)| *a == k).map(|(_, v)| v.to_string()).unwrap_or_default()
}

fn reply(s: &mut TcpStream, code: u16, ctype: &str, body: &str) -> Result<(), String> {
    let reason = match code { 200 => "OK", 400 => "Bad Request", 401 => "Unauthorized", 403 => "Forbidden", 404 => "Not Found", _ => "Error" };
    write!(s, "HTTP/1.1 {code} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}", body.len())
        .map_err(|e| e.to_string())
}

fn redirect(s: &mut TcpStream, to: &str) -> Result<(), String> {
    write!(s, "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n")
        .map_err(|e| e.to_string())
}

/// #5039 — the one sign-in door decides who is signed in: chorus-go asks the share guard's
/// `/_auth/whoami` with the caller's own cookie, and holds no session key of its own.
/// Anything but `200` with `"allowed": true` is no (unreachable guard included: fail closed).
#[derive(PartialEq)]
enum Who { Allowed, Unlisted, No }

fn signed_in(cookie: &str) -> Who {
    if cookie.is_empty() || cookie.contains(['\r', '\n']) { return Who::No; }
    let addr = env_or("CHORUS_GO_AUTHN", "127.0.0.1:8899");
    let Ok(sock) = addr.parse::<std::net::SocketAddr>() else { return Who::No };
    let Ok(mut c) = TcpStream::connect_timeout(&sock, std::time::Duration::from_secs(3)) else { return Who::No };
    c.set_read_timeout(Some(std::time::Duration::from_secs(5))).ok();
    if write!(c, "GET /_auth/whoami HTTP/1.1\r\nHost: {addr}\r\nCookie: {cookie}\r\nConnection: close\r\n\r\n").is_err() { return Who::No; }
    let mut out = String::new();
    if c.read_to_string(&mut out).is_err() { return Who::No; }
    // only a 200 is an answer about a person; any other status is no, whatever its body says
    if out.split_whitespace().nth(1) != Some("200") { return Who::No; }
    let body = out.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
    match serde_json::from_str::<Value>(body).ok().and_then(|v| v.get("allowed").and_then(Value::as_bool)) {
        Some(true) => Who::Allowed,
        Some(false) => Who::Unlisted,
        None => Who::No,
    }
}

/// #5039 — the way back that needs no go. If the sign-in check ever locks Jeff out of /go on
/// the road, undoing it by a land would need the go he cannot give. So the check reads one
/// property row, `go.tunnel_signin`: the value `off` (written through the door by its owner on
/// Jeff's word) serves the tunnel as before #5039. Anything else (on, missing, unreadable door)
/// keeps the check on: fail closed.
fn tunnel_signin_on() -> bool {
    let route = "/v1/properties/properties/prop-go-tunnel-signin";
    let Ok(o) = Command::new(curl_bin()).args(["-sf", "--max-time", "3", &format!("{}{route}", door())]).output() else { return true };
    if !o.status.success() { return true; }
    let v: Value = serde_json::from_slice(&o.stdout).unwrap_or(Value::Null);
    let d = v.get("data").unwrap_or(&Value::Null);
    let key = d.get("propertyKey").and_then(Value::as_str);
    let val = d.get("propertyValue").and_then(Value::as_str).map(str::trim);
    !(key == Some("go.tunnel_signin") && val == Some("off"))
}

fn login_url(path: &str, query: &str) -> String {
    let back = if query.is_empty() { format!("{}{path}", origin()) } else { format!("{}{path}?{query}", origin()) };
    let enc: String = back.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
        _ => format!("%{b:02X}"),
    }).collect();
    format!("{}?next={enc}", env_or("CHORUS_GO_LOGIN", "https://chorus.lightlifeurbangardens.com/_auth/login"))
}

pub fn handle(store: &Store, mut s: TcpStream) -> Result<(), String> {
    let req = read_req(&mut s)?;
    let path = req.path.trim_end_matches('/');
    // #5039 — over the public tunnel every /go route needs a signed-in, allowed person first;
    // the passkey on decide still signs the go itself. Pages go to sign-in, the API says 401.
    if req.tunnel {
        let who = signed_in(&req.cookie);
        // the way back is read only when the check would refuse, so a signed-in person costs no extra call
        if who != Who::Allowed && !tunnel_signin_on() {
            // the way back is in use: say so on every request, so it is never left off unseen
            eprintln!("chorus-go: WARNING go.tunnel_signin is off: {} {} served over the tunnel with no sign-in", req.method, req.path);
            let _ = Command::new(format!("{}/platform/scripts/chorus-log", chorus_home()))
                .args(["go.tunnel_signin.off", "system", &format!("path={}", req.path), "level=warn"]).output();
        } else if who == Who::Unlisted {
            // signed in but not on the list: a refusal, not another sign-in (that would loop)
            return reply(&mut s, 403, "application/json", "{\"ok\":false,\"text\":\"Signed in, but not allowed on the go page.\"}");
        } else if who == Who::No {
            if req.method == "GET" && !path.starts_with("/go/api") {
                return redirect(&mut s, &login_url(&req.path, &req.query));
            }
            return reply(&mut s, 401, "application/json", "{\"ok\":false,\"text\":\"Signed out. Reload the page to sign in again.\"}");
        }
    }
    let json_body = || serde_json::from_slice::<Value>(&req.body).unwrap_or(Value::Null);
    let field = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let out = match (req.method.as_str(), path) {
        // #4642: one go path. The old per-run link (/go?card=&run=) lands on the one list.
        ("GET", "/go") if req.query.contains("card=") => return redirect(&mut s, "/go/approvals"),
        ("GET", "/go") | ("GET", "/go/register") | ("GET", "/go/approvals") => return reply(&mut s, 200, "text/html; charset=utf-8", PAGE),
        // #4505: Jeff's one list of asks, decided by his passkey like a go.
        ("GET", "/go/api/approvals") => pending_approvals().map(offered).and_then(|mut rows| {
            rows.extend(signed_not_sent()?);
            // #5129 AC4 — a go ask whose card is Done or whose dagu run is gone leaves the list (#4977).
            let rows = drop_stale_gos(rows, card_is_done, run_gone);
            // #5129 S2 — each go shows the red reviews it overrules, from the stored verdicts
            Ok(json!({"ok": true, "approvals": rows.into_iter().map(|r| with_overrule(store, r)).collect::<Vec<_>>()}))
        }),
        ("POST", "/go/api/approvals/challenge") => { let v = json_body(); approval_challenge_for(store, &field(&v, "row"), &field(&v, "shown")) }
        ("POST", "/go/api/approvals/decide") => {
            let v = json_body();
            decide(store, &field(&v, "row"), &field(&v, "nonce"), &field(&v, "decision"),
                &field(&v, "authData"), &field(&v, "clientDataJSON"), &field(&v, "signature"))
        }
        ("GET", "/go/api/register-options") => Ok(json!({
            "challenge": b64url(&register_challenge(&param(&req.query, "token"))), "rpId": rp_id(), "registered": store.passkey().ok().flatten().is_some()})),
        ("POST", "/go/api/register") => {
            let v = json_body();
            register(store, &field(&v, "token"), &field(&v, "credId"), &field(&v, "publicKey"),
                &unb64(&field(&v, "clientDataJSON")).unwrap_or_default(), &rp_id(), &origin())
                .map(|_| json!({"ok": true, "text": "Your phone is registered. From now on only a go it signs lands a card."}))
        }
        // #4642 recovery: Jeff's go is recorded but its run never took it (dagu busy or down).
        ("POST", "/go/api/approvals/resend") => resend_go(store, &field(&json_body(), "row")),
        // #5123 R5 — the Wine Diary operations page: Library and AWS side by side, read live
        ("GET", "/go/ops/wine-diary") => return reply(&mut s, 200, "text/html; charset=utf-8", OPS_PAGE),
        ("GET", "/go/api/ops/wine-diary") => Ok(ops_status(store)),
        ("GET", "/go/wake/wine-diary") => return reply(&mut s, 200, "text/html; charset=utf-8", WAKE_PAGE),
        // #5123 R2 — start/stop the AWS box, signed by Jeff's passkey like a go, one op per challenge
        ("POST", "/go/api/box/challenge") => {
            let op = field(&json_body(), "op");
            store.passkey().and_then(|pk| pk.ok_or_else(|| "no passkey registered yet".to_string()))
                .and_then(|pk| store.mint_box_challenge(&op).map(|nonce| json!({"ok": true, "op": op, "nonce": nonce,
                    "rpId": pk.rp_id, "credId": pk.cred_id, "challenge": b64url(&box_challenge(&op, &nonce))})))
        }
        ("POST", "/go/api/box/decide") => {
            let v = json_body();
            decide_box(store, &field(&v, "op"), &field(&v, "nonce"), &field(&v, "authData"), &field(&v, "clientDataJSON"), &field(&v, "signature"))
                .and_then(|op| run_box(store, &op))
        }
        _ => return reply(&mut s, 404, "text/plain", "not found"),
    };
    match out {
        Ok(v) => reply(&mut s, 200, "application/json", &v.to_string()),
        Err(e) => reply(&mut s, 403, "application/json", &json!({"ok": false, "text": e}).to_string()),
    }
}

/// The round is the werk's HEAD: the commit the demo showed.
fn round_of(role: &str, card: u64) -> Result<String, String> {
    let werk = format!("{}/{role}-{card}", werk_base());
    werk_head(&werk).map_err(|_| format!("no werk for #{card} ({role})"))
}

/// #4758 — the dag and run that hold the go of the link's run (lib go_target).
fn go_run(run: &str) -> (&'static str, String) {
    go_target(run, &run_status("cicd-go", &format!("go-{run}")))
}

/// The first line of `dagu status <dag> --run-id <run>`; empty when dagu cannot say.
fn run_status(dag: &str, run: &str) -> String {
    let dagu = env_or("CHORUS_GO_DAGU", "/opt/homebrew/bin/dagu");
    let cfg = format!("{}/platform/config/dagu.yaml", chorus_home());
    Command::new(&dagu)
        .args(["--config", &cfg, "status", dag, "--run-id", run])
        .env_remove("CHORUS_ROLE").env_remove("ROLE")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

/// Answer the run's go step with what Jeff's phone signed. `accepter=jeff` here is
/// not a role typing Jeff's name (DEC-048): handle reaches this only after
/// verify_assertion has checked Jeff's passkey signature over this round.
/// Answer the run's go step: `go` or `no`, as Jeff (only after his passkey signature checked).
fn complete_go(run: &str, decision: &str) -> Result<(), String> {
    let dagu = env_or("CHORUS_GO_DAGU", "/opt/homebrew/bin/dagu");
    let cfg = format!("{}/platform/config/dagu.yaml", chorus_home());
    let (dag, id) = go_run(run);
    let o = Command::new(&dagu)
        .args(["--config", &cfg, "human-task", "complete", dag, "--run-id", &id, "--step", "skill_werk_go",
               "--input", "accepter=jeff", "--input", &format!("decision={decision}")])
        .env_remove("CHORUS_ROLE").env_remove("ROLE")
        .output().map_err(|e| format!("dagu: {e}"))?;
    if !o.status.success() {
        return Err(format!("signed, but the run did not take it: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(())
}

/// #4885 — answer one run's human step as Jeff, only after his passkey signature was checked.
fn complete_step(st: &StepAction, verdict: &str) -> Result<(), String> {
    let dagu = env_or("CHORUS_GO_DAGU", "/opt/homebrew/bin/dagu");
    let cfg = format!("{}/platform/config/dagu.yaml", chorus_home());
    let o = Command::new(&dagu)
        .args(["--config", &cfg, "human-task", "complete", &st.dag, "--run-id", &st.run, "--step", &st.step,
               "--input", "by=jeff", "--input", &format!("decision={verdict}")])
        .env_remove("CHORUS_ROLE").env_remove("ROLE")
        .output().map_err(|e| format!("dagu: {e}"))?;
    if !o.status.success() {
        return Err(format!("signed, but the run did not take it: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(())
}

/// #4885 — what a step's next check asks (`chorus-go check-step <dag> <run> <step>`): Jeff's signed
/// answer to that step, from the door's rows. No passkey, or no door, refuses: fail closed.
pub fn land_step(store: &Store, dag: &str, run: &str, step: &str) -> Result<(), String> {
    let pk = store.passkey()?.ok_or("no passkey registered, so no step can be signed")?;
    let a = door_get("/decisions/approvals")?;
    let d = door_get("/decisions/approvaldecisions")?;
    land_step_from_rows(&pk, &a, &d, dag, run, step)
}

// ---- #4505: approvals. Rows live on the door (decisions domain); this process only reads them,
// verifies Jeff's passkey, writes his ApprovalDecision as principal-jeff, and replays an approved
// `cards add` argv as data. Nothing here PATCHes a row.

fn door() -> String { env_or("CHORUS_GO_DOOR", "http://localhost:3360") }
fn curl_bin() -> String { env_or("CHORUS_GO_CURL", "/usr/bin/curl") }

fn door_get(route: &str) -> Result<Vec<Value>, String> {
    let o = Command::new(curl_bin()).args(["-sf", "--max-time", "8", &format!("{}{route}?limit=10000", door())])
        .output().map_err(|e| format!("door: {e}"))?;
    if !o.status.success() { return Err(format!("the door did not answer {route}")); }
    let v: Value = serde_json::from_slice(&o.stdout).map_err(|_| format!("the door's {route} is not JSON"))?;
    Ok(v.get("data").and_then(Value::as_array).cloned().unwrap_or_default())
}

fn s_of(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Object(o)) => o.get("@id").or_else(|| o.get("id")).and_then(Value::as_str).unwrap_or("").to_string(),
        _ => String::new(),
    }
}
/// A link may come back as a full IRI or a local name; compare on the local name.
fn local(s: &str) -> &str { s.rsplit(|c| c == '#' || c == '/' || c == ':').next().unwrap_or(s) }

/// Approvals with no decision by principal-jeff pointing at them, oldest first.
/// A decision row owned by anyone else is ignored: it decides nothing.
fn pending_approvals() -> Result<Vec<Value>, String> {
    let decided: std::collections::HashSet<String> = door_get("/decisions/approvaldecisions")?.iter()
        .filter(|d| local(&s_of(d, "ownedBy")) == "principal-jeff")
        .map(|d| approval_key(&s_of(d, "decides")).to_string()).collect();
    let mut rows: Vec<Value> = door_get("/decisions/approvals")?.into_iter()
        .filter(|a| !decided.contains(approval_key(&s_of(a, "name"))))
        .map(|a| json!({"row": s_of(&a, "name"), "asker": local(&s_of(&a, "ownedBy")),
            "kind": s_of(&a, "approvalKind"), "title": s_of(&a, "approvalSubject"),
            "action": s_of(&a, "approvalAction"), "at": s_of(&a, "createdAt")}))
        .collect();
    rows.sort_by(|a, b| s_of(a, "at").cmp(&s_of(b, "at")).then(s_of(a, "row").cmp(&s_of(b, "row"))));
    Ok(rows)
}

/// The row as it stands now: pending only while no jeff decision points at it.
fn row_now(row: &str) -> Result<ApprovalRow, String> {
    let all = pending_approvals()?;
    if let Some(r) = all.iter().find(|r| s_of(r, "row") == row) {
        let (kind, action) = (s_of(r, "kind"), s_of(r, "action"));
        // #4642: a go row is checked against the werk's HEAD now (the asker's werk for that card).
        let round_now = if kind == "go" {
            go_action(&action).ok().and_then(|g| round_of(s_of(r, "asker").trim_start_matches("principal-"), g.card).ok())
        } else { None };
        return Ok(ApprovalRow { id: row.to_string(), state: "pending".into(), action, kind, round_now });
    }
    let exists = door_get("/decisions/approvals")?.iter().any(|a| s_of(a, "name") == row);
    if exists { Ok(ApprovalRow { id: row.to_string(), state: "decided".into(), action: String::new(), kind: String::new(), round_now: None }) }
    else { Err(format!("no approval '{row}'")) }
}

/// #4771 AC2 — the first line of `dagu status` for a go row's run.
fn go_row_status(action: &str) -> Result<String, String> {
    let g = go_action(action)?;
    let (dag, id) = go_run(&g.run);
    Ok(run_status(dag, &id))
}

/// Whether a go row's run still waits at the go. A run cicd-supersede stopped
/// (a newer run of the card started) reads Aborted: that go is stale.
fn go_row_open(action: &str) -> Result<(), String> {
    go_run_open(&go_row_status(action)?)
}

/// The list drops a go row only when its run was superseded (Aborted). Any
/// other state that is not waiting (dagu unreadable, not there yet) stays on
/// the list with its reason, so Jeff never sees an empty list and no why.
fn offered(rows: Vec<Value>) -> Vec<Value> {
    let rows = newest_go_per_card(rows);
    rows.into_iter().filter_map(|mut r| {
        if s_of(&r, "kind") != "go" { return Some(r); }
        let status = go_row_status(&s_of(&r, "action"));
        if status.as_deref().map(superseded_status).unwrap_or(false) { return None; }
        // #4771 — a go whose run dagu reads and that no longer waits (answered, landed) cannot
        // be signed: it leaves the list. Only an unreadable dagu keeps the row, with the reason.
        if status.as_deref().map(|st| st.trim().is_empty() || go_run_open(st).is_ok()) == Ok(false) { return None; }
        if let Err(why) = status.and_then(|st| go_run_open(&st)) { r["state"] = json!(why); }
        Some(r)
    }).collect()
}

/// #5129 AC4 — the card is in a CLOSED column (it will never land, so a lingering go for it is
/// stale): "Done" or "Won't Do" (run 6). The #4977 case is a go for a Done card. An unreadable board
/// is NOT closed (keep the go).
fn card_is_done(card: u64) -> bool {
    let cards = env_or("CHORUS_GO_CARDS", &format!("{}/platform/scripts/cards", chorus_home()));
    match Command::new(&cards).args(["view", &card.to_string(), "--json"])
        .env_remove("CHORUS_ROLE").env_remove("ROLE").output()
    {
        Ok(o) if o.status.success() => serde_json::from_slice::<Value>(&o.stdout).ok()
            .and_then(|v| v.get("status").and_then(Value::as_str).map(str::to_string))
            .as_deref().map(is_closed_status).unwrap_or(false),
        _ => false,
    }
}

/// #5129 run 7 — whether the go's cicd run is gone, SOUNDLY: a run is gone only if dagu + its config
/// are WORKING (a run-INDEPENDENT `dagu status <dag>` query exits 0) AND dagu does not know THIS run
/// (the run-id query exits non-zero — "dag-run ID not found"). A down or misconfigured dagu fails the
/// dag query → never "gone", so it cannot false-drop a real go (the run-6 bug). A pruned run fails
/// only the run-id query → gone. Two cheap status calls, no model.
fn run_gone(run: &str) -> bool {
    let dagu = env_or("CHORUS_GO_DAGU", "/opt/homebrew/bin/dagu");
    let cfg = format!("{}/platform/config/dagu.yaml", chorus_home());
    let (dag, id) = go_run(run);
    let run_dagu = |args: &[&str]| Command::new(&dagu).args(["--config", &cfg]).args(args)
        .env_remove("CHORUS_ROLE").env_remove("ROLE").output();
    // control: dagu + config are working (run-independent)
    let dag_ok = run_dagu(&["status", dag]).map(|o| o.status.success()).unwrap_or(false);
    // this run: gone only if dagu AFFIRMS "not found" — a transient non-zero exit is NOT "gone".
    // The parse is dagu_run_not_found (pure, tested); here we only feed it dagu's real exit+output.
    let run_not_found = match run_dagu(&["status", dag, "--run-id", &id]) {
        Ok(o) => dagu_run_not_found(
            o.status.success(),
            &format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)),
        ),
        Err(_) => false,
    };
    run_gone_verdict(dag_ok, run_not_found)
}

/// #4771 AC2 — a stale go is refused before Jeff signs and before any decision
/// is written or any run answered, pointing to the card's newest open go.
fn refuse_stale_go(row: &str, action: &str) -> Result<(), String> {
    // #4771 — one go per card: a newer go row of the card supersedes this one even while
    // dagu still has this run waiting (a run that reached its go after the newer run started).
    let (card, mine) = go_action(action).map(|g| (g.card, run_started_ms(&g.run))).unwrap_or((0, None));
    // #5129 run 6 — a go for a CLOSED card is stale: refuse before Jeff signs, so a direct
    // challenge/decide on a stale row is stopped, not just hidden from the list.
    if card != 0 && card_is_done(card) {
        return Err(format!("#{card} is closed (Done / Won't Do); this go is stale and does not land"));
    }
    let pending = pending_approvals().unwrap_or_default();
    if let Some(mine) = mine {
        if let Some((_, newer)) = pending.iter()
            .filter(|r| s_of(r, "kind") == "go" && s_of(r, "row") != row)
            .filter_map(|r| go_action(&s_of(r, "action")).ok().filter(|g| g.card == card)
                .and_then(|g| run_started_ms(&g.run)).filter(|t| *t > mine).map(|t| (t, s_of(r, "row"))))
            .max_by_key(|(t, _)| *t) {
            return Err(stale_go_refusal(card, "this run was superseded by a newer run of the card", Some(&newer)));
        }
    }
    let status = go_row_status(action);
    let Err(why) = status.clone().and_then(|st| go_run_open(&st)) else { return Ok(()) };
    // #4771 — a go answered no by cicd-supersede reads Succeeded; to Jeff it is superseded
    let why = if status.as_deref().map(superseded_status).unwrap_or(false) {
        "this run was superseded by a newer run of the card".to_string()
    } else { why };
    let newest = pending_approvals().unwrap_or_default().into_iter()
        .filter(|r| s_of(r, "kind") == "go" && s_of(r, "row") != row)
        .filter(|r| go_action(&s_of(r, "action")).map(|g| g.card == card).unwrap_or(false))
        .filter(|r| go_row_open(&s_of(r, "action")).is_ok())
        .max_by(|a, b| s_of(a, "at").cmp(&s_of(b, "at")))
        .map(|r| s_of(&r, "row"));
    Err(stale_go_refusal(card, &why, newest.as_deref()))
}

/// #5129 S2 — the go's overrule, read from this server's store (in prod the same ~/.chorus/go the
/// land reads from the fixed home) for its signed run: the red reviews it waives (gate + stored
/// findings) and why it cannot be signed, if the land would refuse. The page is a guard for Jeff,
/// not the enforcement: if the two stores ever differ, the land refuses, never passes.
fn go_overrule(store: &Store, g: &GoAction) -> (Vec<Value>, Option<String>) {
    overrule_view(&store.verdicts_for_run(g.card, &g.run), &g.waives)
}

/// A go row on Jeff's list carries `reds` (what his go overrules) and `blocked` (why it can't land).
fn with_overrule(store: &Store, mut r: Value) -> Value {
    if s_of(&r, "kind") != "go" { return r; }
    if let Ok(g) = go_action(&s_of(&r, "action")) {
        let (reds, blocked) = go_overrule(store, &g);
        r["shown"] = json!(shown_digest(&reds));
        r["reds"] = json!(reds);
        if let Some(b) = blocked { r["blocked"] = json!(b); }
    }
    r
}

fn approval_challenge_for(store: &Store, row: &str, shown: &str) -> Result<Value, String> {
    let pk = store.passkey()?.ok_or("no passkey registered yet: run `chorus-go register-link` on the Library")?;
    let r = row_now(row)?;
    if r.state != "pending" { return Err("this ask was already decided".into()); }
    let mut approve_block: Option<String> = None;
    if r.kind == "go" {
        refuse_stale_go(row, &r.action)?;
        let g = go_action(&r.action)?;
        if r.round_now.as_deref() != Some(g.round.as_str()) {
            return Err(format!("this go is for round {}; the demo moved on, so wait for the new one", short(&g.round)));
        }
        // #5129 S2 — never let Jeff sign an approve the land would refuse on its reviews, nor one over
        // reviews other than the ones he was shown (one read here, digested here). A decline stays
        // open: a go that cannot land can still be cleared (code review, run 3).
        let (reds, blocked) = go_overrule(store, &g);
        approve_block = blocked.map(|why| format!("this go cannot land: {why}")).or_else(|| (shown_digest(&reds) != shown)
            .then(|| "the review results changed since this page showed them; reload before signing".to_string()));
    }
    let sha = action_sha(&r.action);
    let nonce = store.mint_approval_challenge(row, &sha)?;
    let mut out = json!({"ok": true, "row": row, "nonce": nonce, "rpId": pk.rp_id, "credId": pk.cred_id,
        "challengeDecline": b64url(&approval_challenge(row, &sha, "decline", &nonce))});
    match approve_block {
        // no approve challenge is minted, so no approve can be signed
        Some(why) => out["approveBlocked"] = json!(why),
        None => out["challengeApprove"] = json!(b64url(&approval_challenge(row, &sha, "approve", &nonce))),
    }
    Ok(out)
}

fn decide(store: &Store, row: &str, nonce: &str, decision: &str, ad: &str, cd: &str, sig: &str) -> Result<Value, String> {
    let r = row_now(row)?;
    // #4771 AC2 — the run may have been superseded between challenge and decide.
    if r.kind == "go" { refuse_stale_go(row, &r.action)?; }
    let d = decide_approval(store, nonce, decision, &r, ad, cd, sig)?;
    let sha = action_sha(&r.action);
    if let Some(g) = &d.go {
        // A go: Jeff's decision row (with the round it signed), then the run's go step.
        // The door row can fail (no identity minted for jeff): the go still counts — the land reads
        // the signed record chorus-go already wrote — and the failure is alerted, never silent.
        if let Err(why) = write_decision(&d, &sha, ad, cd, sig, Some(&g.round)) {
            alert_unrecorded(&d.row, &why);
        }
        let verb = if d.decision == "approve" { "go" } else { "no" };
        complete_go(&g.run, verb)?;
        return Ok(json!({"ok": true, "text": if verb == "go" { format!("Go signed for #{}. It's landing.", g.card) } else { format!("No signed for #{}. It's held.", g.card) }}));
    }
    if let Some(st) = &d.step {
        // #4885 — a step: Jeff's signed decision row first (the record the step's next check reads),
        // then the run's human step, answered from what his passkey signed and nothing typed.
        write_decision(&d, &sha, ad, cd, sig, None)?;
        let verdict = if d.decision == "approve" { "agreed" } else { "rejected" };
        complete_step(st, verdict)?;
        return Ok(json!({"ok": true, "text": format!("{} signed for #{} ({} {}).", if verdict == "agreed" { "Agreed" } else { "Rejected" }, st.card, st.dag, st.step)}));
    }
    // A card: Jeff's signed decision is written first, the record that must never be lost (Silas
    // 18:48); a door refusal files nothing. Then an approve replays the argv as data.
    write_decision(&d, &sha, ad, cd, sig, None)?;
    if d.decision != "approve" {
        return Ok(json!({"ok": true, "text": "Declined. Nothing was filed."}));
    }
    let o = Command::new(env_or("CHORUS_GO_CARDS", &format!("{}/platform/scripts/cards", chorus_home())))
        .args(&d.argv).env("DEPLOY_ROLE", "jeff").env_remove("CHORUS_ROLE").env_remove("ROLE")
        .output().map_err(|e| format!("cards: {e}"))?;
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    if !o.status.success() {
        return Err(format!("approved and recorded, but cards add failed: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(json!({"ok": true, "text": format!("Approved. {}", out.lines().find(|l| l.contains('#')).unwrap_or("Filed.").trim())}))
}

/// Jeff's decision is his own row, written as principal-jeff, only after verify_assertion passed.
fn write_decision(d: &ApprovalDecision, sha: &str, ad: &str, cd: &str, sig: &str, round: Option<&str>) -> Result<(), String> {
    let mint = env_or("CHORUS_GO_IDENTITY_TOKEN_BIN", &format!("{}/platform/scripts/chorus-identity-token", chorus_home()));
    let t = Command::new(&mint).arg("jeff").output().map_err(|e| format!("identity mint: {e}"))?;
    let token = String::from_utf8_lossy(&t.stdout).trim().to_string();
    if !t.status.success() || token.is_empty() {
        return Err("signed, but there is no identity for jeff to record it with (Jeff's step: seed principal-jeff)".into());
    }
    let mut body = json!({"name": format!("decision-{}", d.row), "label": format!("{} {}", d.decision, d.row),
        "decides": d.row, "approvalVerdict": d.decision, "decidedAt": iso(d.at), "actionSha": sha,
        // the nonce rides with the signature so the land can re-verify a go (#4642)
        "passkeyProof": json!({"nonce": d.nonce, "authData": ad, "clientDataJSON": cd, "signature": sig}).to_string()});
    if let Some(r) = round { body["signedRound"] = json!(r); }
    // The token goes on curl's stdin (`-H @-`), never its argv: argv is readable by any account via `ps`.
    let mut child = Command::new(curl_bin()).args(["-sS", "--max-time", "8", "-X", "POST", "-w", "\n%{http_code}",
            "-H", "Content-Type: application/json", "-H", "@-",
            "--data-binary", &body.to_string(), &format!("{}/decisions/approvaldecisions", door())])
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped())
        .spawn().map_err(|e| format!("door: {e}"))?;
    {
        use std::io::Write as _;
        let mut stdin = child.stdin.take().ok_or("door: no stdin")?;
        writeln!(stdin, "Authorization: Bearer {token}").map_err(|e| format!("door: {e}"))?;
    }
    let o = child.wait_with_output().map_err(|e| format!("door: {e}"))?;
    // A second decision for one ask is refused by the door (the name `decision-<row>` exists),
    // so two racing decides file at most once.
    // #4771: the refusal carries the door's own answer. `-f` used to drop it, so on 11-02 run
    // 10's decision row failed with only "(already decided?)" and nobody could say why.
    decision_post_result(o.status.success(), &String::from_utf8_lossy(&o.stdout), &String::from_utf8_lossy(&o.stderr))
}

fn iso(secs: u64) -> String {
    let days = (secs / 86_400) as i64; let rem = secs % 86_400;
    // civil-from-days (Howard Hinnant)
    let z = days + 719_468; let era = z.div_euclid(146_097); let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1; let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// #4642 — what the land asks (`chorus-go check <card> <round> <patch>`): Jeff's go for this card at
/// this round, read from the door's rows and re-verified against his passkey. One go path.
/// #5129 S3 — then the reviews: the verdicts stored at `patch` (werk-merge's patch_id of the HEAD it
/// merges) in the FIXED store (never an env path), each gate passed or waived inside Jeff's signed go
/// (review_clearance). No passkey: a red, missing or unmeasured
/// review still blocks; only a signed go can carry a waiver (Silas 12-18, hole #1).
pub fn land_go(store: &Store, card: u64, round: &str, patch: &str) -> Result<LandGo, String> {
    let verdicts = Store { dir: fixed_go_store_dir()? };
    let Some(pk) = store.passkey()? else {
        land_reviews(&verdicts, card, patch, None)?;
        return Ok(LandGo::NoPasskey);
    };
    let door = door_get("/decisions/approvals")
        .and_then(|a| door_get("/decisions/approvaldecisions").map(|d| (a, d)))
        .and_then(|(a, d)| land_go_from_rows(&pk, &a, &d, card, round));
    // break-glass (Silas 19:27): the door has no row (a failed mint) or cannot answer; the
    // signed record chorus-go wrote before the door POST still lands, re-verified.
    let go = match door {
        Ok(g) => g,
        Err(door_why) => land_go_from_local(&pk, store, card, round)
            .map_err(|local_why| format!("{door_why}; {local_why} (#4642)"))?,
    };
    land_reviews(&verdicts, card, patch, Some(&go))?;
    Ok(LandGo::Signed)
}

/// Go rows Jeff approved whose run still waits at its go step: his decision is recorded, the run
/// never took it. They stay on his list until it does (Silas, Kade 19:17).
fn signed_not_sent() -> Result<Vec<Value>, String> {
    let decided_go: std::collections::HashSet<String> = door_get("/decisions/approvaldecisions")?.iter()
        .filter(|d| local(&s_of(d, "ownedBy")) == "principal-jeff" && s_of(d, "approvalVerdict") == "approve")
        .map(|d| approval_key(&s_of(d, "decides")).to_string()).collect();
    let mut out = Vec::new();
    for a in door_get("/decisions/approvals")?.into_iter().filter(|a| s_of(a, "approvalKind") == "go") {
        let row = local(&s_of(&a, "name")).to_string();
        if !decided_go.contains(approval_key(&row)) { continue; }
        let Ok(g) = go_action(&s_of(&a, "approvalAction")) else { continue };
        let (dag, id) = go_run(&g.run);
        if go_run_open(&run_status(dag, &id)).is_ok() {
            out.push(json!({"row": row, "asker": local(&s_of(&a, "ownedBy")), "kind": "go", "state": "signed-not-sent",
                "title": s_of(&a, "approvalSubject"), "action": s_of(&a, "approvalAction"), "at": s_of(&a, "createdAt")}));
        }
    }
    Ok(out)
}

/// Re-send a recorded go to its run. No new signature: the recorded one is re-verified, exactly as
/// the land will, before the run's go step is answered.
fn resend_go(store: &Store, row: &str) -> Result<Value, String> {
    let pk = store.passkey()?.ok_or("no passkey registered yet")?;
    let approvals = door_get("/decisions/approvals")?;
    let a = approvals.iter().find(|a| local(&s_of(a, "name")) == row && s_of(a, "approvalKind") == "go")
        .ok_or(format!("no go approval '{row}'"))?;
    let g = go_action(&s_of(a, "approvalAction"))?;
    land_go_from_rows(&pk, &approvals, &door_get("/decisions/approvaldecisions")?, g.card, &g.round)?;
    complete_go(&g.run, "go")?;
    Ok(json!({"ok": true, "text": format!("Go sent for #{}. It's landing.", g.card)}))
}

/// A go decision the door did not record: loud on the spine and in the log (alert rules read the
/// spine); the land still has the signed local record.
fn alert_unrecorded(row: &str, why: &str) {
    eprintln!("chorus-go: approval.decision.unrecorded row={row}: {why}");
    let log = format!("{}/platform/scripts/chorus-log", chorus_home());
    let _ = Command::new(log).args(["approval.decision.unrecorded", "system", &format!("row={row}"), &format!("reason={}", why.replace(' ', "_"))]).output();
}
