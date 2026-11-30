// @domain: spine — placed by chorus-crawl's domain rules (#4538)
//! #4328 — the rows a login writes, and the edits that keep them true. Pure.
//!
//! Jeff, 2026-09-26 08:29: "is ur session better now?" It was not: #4302 and
//! #4323 landed the model and nothing wrote it. A login now writes, through
//! the generated API:
//!
//!   Session     actsAs + startedAt added to the row #4202 already wrote
//!   SessionRun  this Claude process; previousRun names the one it replaced
//!   Presence    where it can be reached: pane, tty, account; reachability
//!               starts "unknown" and turns "reachable" only when a delivery
//!               lands (lastDeliveredAt), never because a pid exists
//!   Context     kind boot: what the run was given at login
//!
//! Every PUT on these routes replaces the whole row, so each edit takes the
//! full row the login saved and changes only its own fields.

use serde_json::{json, Value};

/// The run row for this start. `conversation` is the transcript id when it is
/// known at start (an attach, or `claude -c`), else "pending": the first turn's
/// `seen` writes the real one (the hook input carries it).
pub fn run_row(role: &str, name: &str, session: &str, conversation: &str, started: &str, previous: Option<&str>) -> Value {
    let mut v = json!({
        "name": name,
        "label": format!("{} run {}", role, started),
        "comment": format!("{}'s Claude Code process started {} by chorus-principal. #4328.", role, started),
        "ownedBy": format!("principal-{}", role),
        "runOf": session,
        "startedAt": started,
        "conversationId": conversation,
    });
    if let Some(p) = previous.filter(|p| !p.is_empty()) { v["previousRun"] = Value::String(p.into()); }
    v
}

/// #4424 — the channel a session is started on, from `CHORUS_SESSION_CHANNEL`.
/// Unset = pane (every Claude launch today); `agent` = a supervised runtime.
/// Anything else is refused: a typo must not quietly become a pane session.
pub fn session_channel(raw: Option<&str>) -> Result<&'static str, String> {
    match raw.unwrap_or("") {
        "" | "pane" => Ok("pane"),
        "agent" => Ok("agent"),
        other => Err(format!("CHORUS_SESSION_CHANNEL={:?} is not a session channel (pane|agent)", other)),
    }
}

pub fn presence_row(role: &str, name: &str, run: &str, pane: &str, tty: &str, host_account: &str, channel: &str) -> Value {
    let mut v = json!({
        "name": name,
        "label": format!("{} presence {}", role, if pane.is_empty() { tty } else { pane }),
        "comment": format!("Where {}'s run {} is reached. reachable only after a delivery lands. #4328.", role, run),
        "ownedBy": format!("principal-{}", role),
        "presenceOf": run,
        "hostAccount": host_account,
        "reachability": "unknown",
        // #4340 — the pane is reached over the nudge channel (pulse types into it);
        // #4424 — a supervised runtime is reached over the agent channel.
        "reachableOver": if channel == "agent" { "agent" } else { "nudge" },
    });
    if !pane.is_empty() { v["pane"] = Value::String(pane.into()); }
    if !tty.is_empty() { v["tty"] = Value::String(tty.into()); }
    v
}

pub fn boot_context_row(role: &str, name: &str, run: &str, started: &str) -> Value {
    json!({
        "name": name,
        "label": format!("{} boot context {}", role, started),
        "comment": format!("The SessionStart envelope {} was given at login {}. #4328.", role, started),
        "ownedBy": format!("principal-{}", role),
        "contextOf": run,
        "contextKind": "boot",
    })
}

/// #4342 — the conversation a run speaks in: its Claude Code transcript id.
/// None while the id is still unknown ("pending"): no row for a guess.
pub fn conversation_row(role: &str, run: &str, conversation: &str) -> Option<Value> {
    if conversation.is_empty() || conversation == "pending" { return None; }
    let short: String = conversation.chars().take(8).collect();
    Some(json!({
        "name": format!("{}-conversation-{}", role, short),
        "label": format!("{} conversation {}", role, short),
        "comment": format!("The Claude Code transcript {} that {}'s run {} speaks in. #4342.", conversation, role, run),
        "ownedBy": format!("principal-{}", role),
        "conversationOf": run,
        "conversationId": conversation,
    }))
}

/// #4344 — the three credential files a role holds, as Credential rows: what
/// kind, where held, what it grants, when it last changed. Never a value: the
/// file is named, not read. `mtimes` is (file name, ISO mtime) for the files
/// that exist.
pub fn credential_rows(role: &str, identity_dir: &str, mtimes: &[(String, String)]) -> Vec<Value> {
    let kinds = [("cred.json", "css-client", "the CSS client it signs in with"),
                 ("nostr.json", "nostr-key", "its nostr keypair (the public half is a KeyRegistryEntry)"),
                 ("token.cache", "access-token", "the current 10-minute access token")];
    kinds.iter().filter_map(|(file, kind, what)| {
        let (_, at) = mtimes.iter().find(|(f, _)| f == file)?;
        Some(json!({
            "name": format!("{}-{}", role, kind),
            "label": format!("{} {}", role, kind),
            "comment": format!("{}'s {}: {}. Held in {}; the value never enters the store. #4344.", role, kind, what, file),
            "ownedBy": format!("principal-{}", role),
            "credentialKind": kind,
            "source": format!("{}/{}/{}", identity_dir, role, file),
            "scope": "urn:chorus:identity",
            "rotatedAt": at,
        }))
    }).collect()
}


/// A run that ended: `reason` is exit, logout, restart, refusal or crash
/// (the SessionRunShape pattern). None for any other word, so a typo cannot
/// reach the store as a row the shape refuses.
pub fn ended_run(mut run: Value, ended: &str, reason: &str) -> Option<Value> {
    if !matches!(reason, "exit" | "logout" | "restart" | "refusal" | "crash" | "revoked") { return None; }
    run.get("name")?;
    run["runEndedAt"] = Value::String(ended.into());
    run["endReason"] = Value::String(reason.into());
    Some(run)
}


/// A delivery landed: the presence is reachable, and says when.
pub fn delivered_presence(mut presence: Value, now: &str) -> Option<Value> {
    presence.get("name")?;
    presence["reachability"] = Value::String("reachable".into());
    presence["lastDeliveredAt"] = Value::String(now.into());
    Some(presence)
}

/// #4889 — the pane and tty tmux list-panes answered for the role's session, or why there is none:
/// an unreadable socket, an empty answer or something that is not a pane id (%N).
pub fn pane_read(answer: Result<String, String>) -> Result<(String, String), String> {
    let a = answer.map_err(|e| e.trim().to_string())?;
    // #4889 (code review, run 14) — the answer lists every pane of the role's session; a
    // session with more than one is refused, never guessed (the #4362 rule)
    let lines: Vec<&str> = a.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    if lines.len() > 1 { return Err(format!("session has {} panes; refusing to guess the role's", lines.len())); }
    let one = lines.first().copied().unwrap_or("");
    let (pane, tty) = one.split_once('|').unwrap_or((one, ""));
    if is_pane_id(pane) { Ok((pane.to_string(), tty.to_string())) } else { Err(format!("tmux answered no pane id: '{}'", a.trim())) }
}

/// A tmux pane id: `%` and digits. One definition for every reader and writer.
pub fn is_pane_id(pane: &str) -> bool {
    pane.len() > 1 && pane.starts_with('%') && pane[1..].chars().all(|c| c.is_ascii_digit())
}

/// #4925 round 5 (Silas 11-23 10:29) — the run a first message is due for. A Presence
/// starts reachability "unknown" and only a delivered turn makes it reachable; the sweep
/// (after it has checked the pane) sends the role one message from system, once per run.
/// Due when the Presence reads unknown (or no reachability) and `sent_for` (the address
/// the last first message went to) is not this one. The address is "<run> <pane>": a pane
/// move resets the Presence to unknown (repaned_presence), so the moved pane is due once
/// too (code review, run 0352eJJlAfE7t8yzRh328D). Pure.
pub fn first_message_due(presence: &Value, sent_for: Option<&str>) -> Option<String> {
    let reach = presence.get("reachability").and_then(|v| v.as_str()).unwrap_or("");
    if !(reach.is_empty() || reach == "unknown") { return None; }
    let run = presence.get("presenceOf").and_then(|v| v.as_str()).filter(|r| !r.is_empty())?;
    let pane = presence.get("pane").and_then(|v| v.as_str()).unwrap_or("");
    let key = format!("{run} {pane}").trim().to_string();
    if sent_for.map(str::trim) == Some(key.as_str()) { return None; }
    Some(key)
}

/// #4889 — the role's pane moved (a restarted tmux pane keeps the run alive): the
/// presence takes the pane the role's tmux session shows now. None when the pane is
/// not a tmux pane id (%N) or is already the one recorded. The principal stays the
/// only writer of a Presence; pulse only reads it, and a dead pane fails loudly there.
pub fn repaned_presence(mut presence: Value, pane: &str, tty: &str) -> Option<Value> {
    presence.get("name")?;
    if !is_pane_id(pane) || presence.get("pane").and_then(|p| p.as_str()) == Some(pane) { return None; }
    presence["pane"] = Value::String(pane.into());
    if !tty.is_empty() { presence["tty"] = Value::String(tty.into()); }
    // #4895 — a new pane has had no delivery yet: reachable only after one lands there
    presence["reachability"] = Value::String("unknown".into());
    Some(presence)
}

/// #4895 — a delivery to `pane` failed for good (the pane is gone): the presence is
/// unreachable at once, if it still names that pane. A presence the sweep already moved
/// to a new pane is left alone: the new pane has not been tried.
pub fn undelivered_presence(mut presence: Value, pane: &str) -> Option<Value> {
    presence.get("name")?;
    if presence.get("pane").and_then(|p| p.as_str()) != Some(pane) { return None; }
    if presence.get("reachability").and_then(|r| r.as_str()) == Some("unreachable") { return None; }
    presence["reachability"] = Value::String("unreachable".into());
    Some(presence)
}

/// #4895 — the cached Presence with the fields other writers move taken from the door's
/// row (pane, tty, reachability, lastDeliveredAt). None when the door's row is not an object.
pub fn with_door_presence(mut cached: Value, door: &Value) -> Option<Value> {
    let d = door.as_object()?;
    for k in ["pane", "tty", "reachability", "lastDeliveredAt"] {
        match d.get(k).and_then(|v| v.as_str()) {
            Some(v) if !v.is_empty() => { cached[k] = Value::String(v.into()); }
            _ => {}
        }
    }
    Some(cached)
}

/// A presence whose run ended can no longer be reached there.
pub fn gone_presence(mut presence: Value) -> Option<Value> {
    presence.get("name")?;
    presence["reachability"] = Value::String("unreachable".into());
    Some(presence)
}

/// The run with its real transcript id, once a turn has told us.
pub fn with_conversation(mut run: Value, conversation: &str) -> Option<Value> {
    if conversation.is_empty() || run.get("conversationId").and_then(|c| c.as_str()) == Some(conversation) { return None; }
    run["conversationId"] = Value::String(conversation.into());
    Some(run)
}

/// #4339 — what pulse typed into a pane for a nudge until #4362. Since #4362
/// pulse types the nudge's own words; this line still counts as a delivery
/// for a session that saw it before the change.
pub const WAKE_LINE: &str = "[chorus] a message is waiting in your context under Pending nudges";

/// pulse's messages.db — the same path rule as chorus-hooks' state_paths.
pub fn messages_db() -> String {
    if let Ok(p) = std::env::var("CHORUS_MESSAGES_DB") {
        if !p.is_empty() {
            return p;
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let root = std::env::var("CHORUS_ROOT").unwrap_or_else(|_| format!("{home}/CascadeProjects/chorus"));
    format!("{root}/platform/pulse/messages.db")
}

/// #4411 — was this prompt a delivery? The old wake line, or the exact words
/// of a nudge pulse marked delivered (the rule chorus-hooks' is_relay uses).
/// A "[nudge from" label typed by hand is in no delivered row, so it stays Jeff's.
pub fn is_delivery(prompt: &str) -> bool {
    let t = prompt.trim();
    t == WAKE_LINE || delivered_by_pulse(&messages_db(), t)
}

/// Read-only lookup through the sqlite3 CLI (this crate carries no sqlite
/// dependency). The text goes in as a hex blob, so no quoting can break the
/// query. Any failure answers false.
pub fn delivered_by_pulse(db: &str, prompt: &str) -> bool {
    let text = prompt.trim();
    // Only a headed nudge: messages.db also holds a bare "go" typed as a
    // nudge row, and Jeff typing "go" must never read as a delivery.
    if !text.starts_with("[nudge from ") || !std::path::Path::new(db).exists() {
        return false;
    }
    let hex: String = text.bytes().map(|b| format!("{b:02X}")).collect();
    let q = format!("SELECT 1 FROM messages WHERE type = 'nudge' AND delivery_status = 'delivered' AND trim(content) = CAST(X'{hex}' AS TEXT) LIMIT 1;");
    std::process::Command::new("sqlite3")
        .args(["-readonly", db, &q])
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "1")
        .unwrap_or(false)
}

/// What one UserPromptSubmit turn tells `seen`: the conversation id, and
/// whether the prompt WAS a delivered message. Since #4339 a nudge arrives as
/// pulse's wake line, never as its words, so a "[nudge from" label typed into
/// the pane is Jeff's text, not a delivery. A message that never arrived never
/// produces a turn, so it can never mark the presence reachable.
pub fn turn_facts(hook_input: &str) -> (String, bool) { turn_facts_on(hook_input, None) }

mod runtime_prompt { include!("../../shared/runtime_prompt.rs"); }

/// #4965 — the prompt read through the role's runtime row (`runtime_for`): agy's hook input
/// carries none, so a delivery to Abby or Borg Queen never read as one and their Presence
/// stayed "unknown". With no row, the input's own `prompt` field (Claude's hook input).
pub fn turn_facts_on(hook_input: &str, row: Option<&Value>) -> (String, bool) {
    let v: Value = serde_json::from_str(hook_input).unwrap_or(Value::Null);
    (conversation_of(&v), is_delivery(&prompt_on(hook_input, row)))
}

/// The turn's prompt: through the row when there is one (the row is the one reader, Silas
/// 07:39: no fallback to the input, so a row naming a transcript type never reads a stray
/// prompt field instead), else the input's own `prompt` field (Claude's hook input).
pub fn prompt_on(hook_input: &str, row: Option<&Value>) -> String {
    let v: Value = serde_json::from_str(hook_input).unwrap_or(Value::Null);
    match row {
        Some(r) => runtime_prompt::prompt(r, &v).unwrap_or_default(),
        None => v.get("prompt").and_then(|s| s.as_str()).unwrap_or("").to_string(),
    }
}

/// #4965 review fix — a before-prompt hook that fires once per model call (agy's
/// PreInvocation, the row's `fieldTurnStart`): every call after the first is not a turn.
/// The same rule chorus-hooks' row hook applies (runtime_rows::is_turn_start).
pub fn later_model_call(hook_input: &str, row: Option<&Value>) -> bool {
    let Some(field) = row.and_then(|r| r.get("fieldTurnStart")).and_then(Value::as_str) else { return false };
    let v: Value = serde_json::from_str(hook_input).unwrap_or(Value::Null);
    field.split('.').try_fold(&v, |cur, k| cur.get(k)).and_then(Value::as_i64).unwrap_or(0) != 0
}

/// #4895 — the conversation a turn belongs to, by the one rule chorus-hooks' shim also
/// includes (shared/conversation_id.rs, #4785): an agy turn sends "transcript" as its
/// session_id and its id is the brain folder in `transcript_path`. Abby's and BQ's runs
/// read "pending" from 11-05 16:19 on because only `session_id` was read.
mod conv_id { include!("../../shared/conversation_id.rs"); }
pub fn conversation_of(v: &Value) -> String {
    conv_id::conversation_id(
        v.get("chorus_session_id").or_else(|| v.get("session_id")).and_then(|s| s.as_str()),
        v.get("transcript_path").and_then(|s| s.as_str()),
    ).unwrap_or_default()
}

/// #4895 — the hook input is a turn's end (Claude's Stop, Gemini's AfterAgent).
pub fn is_turn_end(hook_input: &str) -> bool {
    let v: Value = serde_json::from_str(hook_input).unwrap_or(Value::Null);
    matches!(v.get("hook_event_name").and_then(|e| e.as_str()), Some("Stop" | "SubagentStop" | "AfterAgent"))
}

/// #4339 — who a prompt is from. pulse types only WAKE_LINE for a nudge, and
/// the harness hands the role its own notices (task results, stop-hook
/// feedback, reminders) as prompts too. Everything else was typed into the
/// pane, and only Jeff types there: the Clearing types his Clearing words, his
/// terminal types the rest.
#[derive(Debug, PartialEq, Eq)]
pub enum Speaker { Delivery, Harness, Jeff }

pub fn speaker(hook_input: &str) -> Speaker { speaker_of(&prompt_on(hook_input, None)) }

/// Who a prompt is from, given the prompt itself (read through the row by `prompt_on`).
pub fn speaker_of(prompt: &str) -> Speaker {
    let p = prompt.trim();
    if is_delivery(p) { return Speaker::Delivery; }
    if p.is_empty() || p.starts_with('<') || p.starts_with("Stop hook feedback:") || p.contains("[SYSTEM NOTIFICATION") { return Speaker::Harness; }
    Speaker::Jeff
}


/// Is a human terminal showing `pane` right now? `clients` is
/// `tmux list-clients -F '#{client_flags}|#{pane_id}'`: one line per attached
/// terminal, naming the pane it shows. tmux's own "focused" flag is not used:
/// on 2026-09-26 all three clients carried it at once.
pub fn pane_shown(clients: &str, pane: &str) -> bool {
    !pane.is_empty() && clients.lines().any(|l| {
        let mut it = l.split('|');
        let flags = it.next().unwrap_or("");
        flags.split(',').any(|f| f == "attached") && it.next() == Some(pane)
    })
}

/// The presence with this reading of whether his terminal is on its pane.
/// None when nothing changed, so a quiet turn is not a PUT.
pub fn focused_presence(mut presence: Value, shown: bool, now: &str) -> Option<Value> {
    presence.get("name")?;
    let want = if shown { "true" } else { "false" };
    // #4377 — unchanged focus is still re-checked every 10 minutes, so checkedAt
    // stays the last check (16h stale on 09-27, while status said "here now").
    let checked = presence.get("checkedAt").and_then(|c| c.as_str()).unwrap_or("").to_string();
    let recheck_due = !checked.is_empty() && { let cut = secs_before(now, 600); !cut.is_empty() && checked.as_str() <= cut.as_str() };
    if presence.get("focusedNow").and_then(|f| f.as_str()) == Some(want) && !recheck_due { return None; }
    presence["focusedNow"] = Value::String(want.into());
    presence["checkedAt"] = Value::String(now.into());
    Some(presence)
}

/// "jeff: here now · last spoke 2026-09-26T18:40:00Z" — the room as the
/// store has it, for `status`. Unknown is said as unknown, never as "not here".
pub fn room_line(session: Option<&Value>, presence: Option<&Value>) -> String {
    let f = |v: Option<&Value>, k: &str| v.and_then(|r| r.get(k)).and_then(|x| x.as_str()).filter(|x| !x.is_empty()).map(String::from);
    let here = match (f(presence, "focusedNow").as_deref(), f(presence, "checkedAt")) {
        (Some("true"), Some(at)) => format!("here now (checked {at})"),
        (Some("false"), Some(at)) => format!("not on this pane (checked {at})"),
        _ => "presence unknown".to_string(),
    };
    let spoke = match (f(session, "attendedBy"), f(session, "lastAttendedAt")) {
        (Some(_), Some(at)) => format!("last spoke {at}"),
        _ => "has not spoken to this session".to_string(),
    };
    format!("jeff: {here} · {spoke}")
}

/// Is a last-seen write due? One every `every_secs`, so a fast back-and-forth
/// is not a PUT per keystroke; a delivery always writes.
pub fn seen_due(last_write_secs: Option<u64>, now_secs: u64, every_secs: u64, delivered: bool) -> bool {
    delivered || last_write_secs.map(|l| now_secs.saturating_sub(l) >= every_secs).unwrap_or(true)
}

/// #4343 — actsAs as the bare role name, whatever form a row was saved in. A
/// login saved before the fix carries "role-wren".
pub fn bare_role(mut row: Value) -> Value {
    if let Some(a) = row.get("actsAs").and_then(|a| a.as_str()).and_then(|a| a.strip_prefix("role-")).map(String::from) {
        row["actsAs"] = Value::String(a);
    }
    row
}


/// #4948 — the open runs a crash ended: (role, run name) for each open SessionRun owned
/// by an agent role with no live process in the registry, started more than `grace_secs`
/// ago (a run is written before its registry file exists; Silas, pair 4948). A crash
/// ends the RUN, never the session. An unreadable listing is an Err, never "no runs".
/// #4950 — the agent pane sessions a newer login superseded: for each agent role with
/// more than one open pane session, every one but the newest by issuedAt (required, one
/// per row; never lastSeenAt, which a seen-write keeps moving), except one an open run
/// still points at (`runOf`, minted `session-<name>` or bare). Returns the rows, for
/// session_close. A listing that cannot be read is an Err, never "nothing superseded".
pub fn superseded_pane_sessions(sessions_listing: &str, runs_listing: &str, agent_roles: &[String]) -> Result<Vec<Value>, String> {
    let rows = |body: &str, what: &str| -> Result<Vec<Value>, String> {
        let v: Value = serde_json::from_str(body).map_err(|_| format!("the {what} listing is not JSON"))?;
        v.get("data").and_then(|d| d.as_array()).cloned().ok_or_else(|| format!("the {what} listing has no data list"))
    };
    let sessions = rows(sessions_listing, "sessions")?;
    let runs = rows(runs_listing, "runs")?;
    let s = |r: &Value, k: &str| r.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let held: Vec<String> = runs.iter()
        .filter(|r| s(r, "runEndedAt").is_empty())
        .map(|r| { let of = s(r, "runOf"); of.strip_prefix("session-").map(str::to_string).unwrap_or(of) })
        .collect();
    let mut out = Vec::new();
    for role in agent_roles {
        let mut mine: Vec<&Value> = sessions.iter().filter(|r| {
            s(r, "ownedBy") == format!("principal-{role}") && s(r, "channel") == "pane"
                && s(r, "sessionState") != "closed" && !s(r, "name").is_empty() && !s(r, "issuedAt").is_empty()
        }).collect();
        if mine.len() < 2 { continue; }
        mine.sort_by_key(|r| s(r, "issuedAt"));
        mine.pop(); // the newest login's session stays
        out.extend(mine.into_iter().filter(|r| !held.contains(&s(r, "name"))).cloned());
    }
    Ok(out)
}

pub fn crashed_runs(runs_listing: &str, agent_roles: &[String], live_roles: &[String], now_secs: u64, grace_secs: u64) -> Result<Vec<(String, String)>, String> {
    let v: Value = serde_json::from_str(runs_listing).map_err(|_| "the runs listing is not JSON".to_string())?;
    let rows = v.get("data").and_then(|d| d.as_array()).ok_or_else(|| "the runs listing has no data list".to_string())?;
    let mut out = vec![];
    for r in rows {
        let s = |k: &str| r.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        if !s("runEndedAt").is_empty() || s("name").is_empty() { continue; }
        let Some(role) = s("ownedBy").strip_prefix("principal-").map(str::to_string) else { continue };
        if !agent_roles.contains(&role) || live_roles.contains(&role) { continue; }
        // an unreadable start is never old enough to end
        let Ok(started) = crate::chrono_secs(&s("startedAt")) else { continue };
        if now_secs.saturating_sub(started) <= grace_secs { continue; }
        out.push((role, s("name")));
    }
    Ok(out)
}


/// #4934 AC2 — the domains a login establishes: the role's Principal's Permission
/// rows (agent + accessTo + mode, #4183) from the door's listing, as
/// `<domain>:<mode>`, sorted. Another principal's row is never named; a listing
/// that cannot be read is an Err, never "no domains".
pub fn login_domains(listing: &str, role: &str) -> Result<Vec<String>, String> {
    let v: Value = serde_json::from_str(listing).map_err(|e| format!("not JSON: {e}"))?;
    let rows = v.get("data").and_then(|d| d.as_array()).ok_or_else(|| "no data in the permissions listing".to_string())?;
    let principal = format!("principal-{}", role.strip_prefix("principal-").unwrap_or(role));
    let last = |s: &str| s.rsplit([':', '#', '/']).next().unwrap_or(s).to_string();
    let mut out: Vec<String> = rows.iter()
        .filter(|r| r.get("agent").and_then(|a| a.as_str()) == Some(principal.as_str()))
        .filter_map(|r| {
            let to = r.get("accessTo").and_then(|a| a.as_str()).filter(|s| !s.is_empty())?;
            let mode = r.get("mode").and_then(|m| m.as_str()).filter(|s| !s.is_empty())?;
            Some(format!("{}:{}", last(to), last(mode)))
        })
        .collect();
    out.sort();
    out.dedup();
    Ok(out)
}

/// #4934 AC1 — a write of only the fields that changed: (row name, body). A listing
/// row put back whole carries what the listing adds — `status`, "" for absent
/// fields, and minted links (`runOf: session-…`, `presenceOf: session-run-…`) the
/// door refuses as double-prefix. Logout on 11-09 08:52:31 was 422 on the run and
/// the presence for exactly that; the demo door then refused `runOf` too.
pub fn patch_of(row: &Value, fields: &[&str]) -> Option<(String, Value)> {
    let name = row.get("name")?.as_str()?.to_string();
    let mut body = serde_json::Map::new();
    for f in fields { body.insert((*f).to_string(), row.get(*f)?.clone()); }
    Some((name, Value::Object(body)))
}

/// #4933/#4934 — the role's newest open row of `route` in a door listing, whose
/// name is `<role>-<kind>-…` (the names establish mints) or the store's
/// `<class>-<role>-<kind>-…`. `open_field` empty means "any row not unreachable".
/// The row is as the listing returns it: write back only with `patch_of`.
pub fn open_row_from_listing(listing: &str, role: &str, route: &str, kind: &str, open_field: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(listing).ok()?;
    let name = |r: &Value| r.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
    let prefix = format!("{}-{}-", role, kind);
    let stored = format!("{}-{}", route.rsplit('/').next().unwrap_or(route).trim_end_matches('s'), prefix);
    v.get("data").and_then(|d| d.as_array()).into_iter().flatten()
        .filter(|r| { let n = name(r); n.starts_with(&prefix) || n.starts_with(&stored) })
        .filter(|r| open_field.is_empty() || r.get(open_field).and_then(|x| x.as_str()).unwrap_or("").is_empty())
        .filter(|r| r.get("reachability").and_then(|x| x.as_str()) != Some("unreachable"))
        .max_by_key(|r| name(r))
        .cloned()
}

/// `iso` minus `back` seconds, same YYYY-MM-DDTHH:MM:SSZ form; "" if malformed.
fn secs_before(iso: &str, back: i64) -> String {
    let p = |a: usize, b: usize| iso.get(a..b).and_then(|x| x.parse::<i64>().ok());
    let (Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(s)) = (p(0,4), p(5,7), p(8,10), p(11,13), p(14,16), p(17,19)) else { return String::new() };
    // days from civil (Howard Hinnant), then back
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400); let yoe = y2 - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    let secs = days * 86400 + h * 3600 + mi * 60 + s - back;
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let z = days + 719468; let era = z.div_euclid(146097); let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let yy = yoe + era * 400; let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153; let dd = doy - (153 * mp + 2) / 5 + 1;
    let mm = if mp < 10 { mp + 3 } else { mp - 9 }; let yy = if mm <= 2 { yy + 1 } else { yy };
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", yy, mm, dd, rem / 3600, (rem % 3600) / 60, rem % 60)
}

#[cfg(test)]
mod first_message_4925 {
    use super::first_message_due;
    use serde_json::json;

    #[test]
    fn an_unknown_presence_is_due_once_per_run() {
        let p = json!({"presenceOf": "run-a", "pane": "%1", "reachability": "unknown"});
        assert_eq!(first_message_due(&p, None), Some("run-a %1".into()));
        assert_eq!(first_message_due(&json!({"presenceOf": "run-a"}), None), Some("run-a".into()), "no reachability or pane yet");
        // NEGATIVE: the address it already went to is never sent again
        assert_eq!(first_message_due(&p, Some("run-a %1")), None);
        assert_eq!(first_message_due(&p, Some("run-a %1\n")), None, "a marker's trailing newline is the same address");
        // a new run is due again, and so is a moved pane in the same run (repane resets it to unknown)
        assert_eq!(first_message_due(&json!({"presenceOf": "run-b", "pane": "%1", "reachability": "unknown"}), Some("run-a %1")), Some("run-b %1".into()));
        assert_eq!(first_message_due(&json!({"presenceOf": "run-a", "pane": "%2", "reachability": "unknown"}), Some("run-a %1")), Some("run-a %2".into()));
    }

    #[test]
    fn negative_proof_a_reached_or_runless_presence_is_never_due() {
        for r in ["reachable", "unreachable", "dead"] {
            assert_eq!(first_message_due(&json!({"presenceOf": "run-a", "reachability": r}), None), None, "{r}");
        }
        assert_eq!(first_message_due(&json!({"reachability": "unknown"}), None), None, "no run named, nothing to send for");
        assert_eq!(first_message_due(&json!({"presenceOf": "", "reachability": "unknown"}), None), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn an_hour_before_crosses_midnight() { assert_eq!(secs_before("2026-09-26T00:30:00Z", 3600), "2026-09-25T23:30:00Z"); assert_eq!(secs_before("2026-03-01T00:10:00Z", 3600), "2026-02-28T23:10:00Z"); }
}

/// One variable from `ps eww` output ("... KEY=value ..."). None when absent.
pub fn env_value(ps_eww: &str, key: &str) -> Option<String> {
    let want = format!("{}=", key);
    // the LAST match: ps prints the environment after argv, so a readable env wins over the launch line
    ps_eww.split_whitespace().rfind(|w| w.starts_with(&want)).map(|w| unquote(&w[want.len()..]).to_string()).filter(|v| !v.is_empty())
}

/// #4807 AC6 — a role account's pane is launched by a shell line (`CHORUS_ROLE='silas'`), and
/// another account's environment can't be read, so `ps eww` shows only that line: one matched
/// pair of quotes is the shell's, not the value's.
fn unquote(v: &str) -> &str {
    for q in ['\'', '"'] {
        if v.len() >= 2 && v.starts_with(q) && v.ends_with(q) {
            return &v[1..v.len() - 1];
        }
    }
    v
}

/// #4345 — why the API refused a row, in one short line for the spine. On
/// 2026-09-26 every role's session updates were refused (422) for hours and the
/// log said only "http=422"; the reason was in the reply and thrown away.
/// message / detail / title from the JSON reply, else the raw text; one line,
/// at most 160 chars, and a token-shaped word (eyJ…) never leaves.
pub fn refusal_reason(reply: &str) -> String {
    let v: Value = serde_json::from_str(reply).unwrap_or(Value::Null);
    let pick = |k: &str| v.get(k).and_then(|x| x.as_str()).map(String::from)
        .or_else(|| v.get("data").and_then(|d| d.get(k)).and_then(|x| x.as_str()).map(String::from));
    let raw = pick("message").or_else(|| pick("detail")).or_else(|| pick("title")).unwrap_or_else(|| reply.to_string());
    let one: String = raw.split_whitespace()
        .map(|w| if w.contains("eyJ") { "[token]" } else { w })
        .collect::<Vec<_>>().join(" ");
    one.chars().take(160).collect()
}

/// #4925 round 4 — is this principal reply (curl's body, then "\n<http code>") a 200 for a
/// person? Parsed, never substring-matched: the door pretty-prints `"principalKind": "person"`
/// with a space, so person_signed_in's text match never matched and no browser sign-in
/// counted (Silas, 11-22 16:50: logout refused with Jeff signed in). Pure.
pub fn is_person_reply(answer: &str) -> bool {
    let (body, code) = answer.trim_end().rsplit_once('\n').unwrap_or(("", answer.trim()));
    code.trim() == "200"
        && serde_json::from_str::<Value>(body).ok()
            .is_some_and(|v| v["data"]["principalKind"].as_str() == Some("person"))
}

/// #5055 — true only when `body` is the door's Principal row for `name`: kind
/// "Principal" and an id naming `name` ("chorus:kade"). On 2026-11-29 the door answered
/// 200 with its Discovery index and all five roles were marked revoked from it;
/// anything else is an answer that was not read, never a decision.
pub fn is_principal_row(name: &str, body: &str) -> bool {
    let row = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
    let id = row["id"].as_str().unwrap_or_default();
    row["kind"].as_str() == Some("Principal") && id.rsplit([':', '#', '/']).next() == Some(name)
}

/// #4368 — the login decision from the identity API's answer for one
/// principal: `code` is the HTTP status, `body` the JSON it returned.
pub fn login_verdict(name: &str, code: &str, body: &str, api: &str) -> Result<Option<String>, String> {
    match code {
        "200" => {
            let row = serde_json::from_str::<Value>(body).unwrap_or(Value::Null);
            let kind = row["data"]["principalKind"].as_str().unwrap_or_default().to_string();
            match kind.as_str() {
                "agent" => Ok(row["data"]["hostAccount"].as_str().map(str::to_string)),
                "service" => Err(format!("{} is a service principal; it acts with its credential, it does not log in", name)),
                "person" => Err(format!("{} is a person; a person attends a role's session and never logs in", name)),
                "" => Err(format!("{}'s Principal row has no principalKind (agent | service | person); nothing was decided", name)),
                k => Err(format!("{}'s Principal row says principalKind '{}', which is not agent | service | person", name, k)),
            }
        }
        "404" => Err(format!("no Principal row named {}. Who exists: chorus-principal census", name)),
        c => Err(format!("could not read {}'s Principal row: the identity API at {} answered {}. Next: agent-state.sh restart athena-make",
            name, api, if c.is_empty() || c == "000" { "nothing".to_string() } else { format!("HTTP {}", c) })),
    }
}

/// #4845 AC2 — a Claude role's MCP servers come from its role dir's `.mcp.json`;
/// without one naming chorus-api the role boots with no tools (10-31). Named, never silent.
pub fn mcp_config_ok(role_dir: &std::path::Path) -> Result<(), String> {
    let f = role_dir.join(".mcp.json");
    let txt = std::fs::read_to_string(&f).map_err(|_| format!("no MCP config at {}", f.display()))?;
    let v: Value = serde_json::from_str(&txt).map_err(|_| format!("MCP config at {} is not JSON", f.display()))?;
    if v.get("mcpServers").and_then(|m| m.get("chorus-api")).is_none() {
        return Err(format!("MCP config at {} has no chorus-api server", f.display()));
    }
    Ok(())
}

/// #4432 — the agent roles, from the roles door (`/v1/roles/roles`): every row
/// whose roleKind is "agent", by name. Abby Normal is the fourth; nothing in
/// this crate lists the roles by hand any more. An unreadable reply is an
/// error, never "the usual three": a principal the door cannot name is not a
/// role this command may act for.
pub fn agent_roles(body: &str) -> Result<Vec<String>, String> {
    let v: Value = serde_json::from_str(body).map_err(|_| "the roles door answered with something that is not JSON".to_string())?;
    let rows = v.get("data").and_then(|d| d.as_array()).ok_or_else(|| "the roles door answered with no data list".to_string())?;
    let mut names: Vec<String> = rows.iter()
        .filter(|r| r.get("roleKind").and_then(|k| k.as_str()) == Some("agent"))
        .filter_map(|r| r.get("name").and_then(|n| n.as_str()).map(str::to_string))
        .collect();
    names.sort();
    if names.is_empty() { return Err("the roles door lists no agent role".to_string()); }
    Ok(names)
}

/// #4412 — the owners of the open, unexpired browser Sessions in a
/// `/v1/identity/sessions?channel=browser` reply: who may be signed in. The
/// caller still asks each owner's Principal row whether it is a person.
pub fn signed_in_owners(body: &str, now_iso: &str) -> Vec<String> {
    let rows = serde_json::from_str::<Value>(body).ok()
        .and_then(|v| v.get("data").cloned()).and_then(|d| d.as_array().cloned()).unwrap_or_default();
    rows.iter().filter_map(|r| {
        let f = |k: &str| r.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        if f("channel") != "browser" || f("sessionState") == "closed" { return None; }
        let exp = f("expiresAt");
        if !exp.is_empty() && exp.as_str() <= now_iso { return None; }
        let who = f("ownedBy");
        let who = who.strip_prefix("principal-").unwrap_or(&who).to_string();
        (!who.is_empty()).then_some(who)
    }).collect()
}

/// #4445 — the role's other open sessions on this channel: rows an interrupted
/// login wrote and never recorded (Jeff ran `on abby-normal` twice, 2026-10-08,
/// and her tile showed 2 sessions). A role has one session, login to logout.
pub fn superseded_sessions(body: &str, role: &str, channel: &str, keep: &str) -> Vec<String> {
    let rows = serde_json::from_str::<Value>(body).ok()
        .and_then(|v| v.get("data").cloned()).and_then(|d| d.as_array().cloned()).unwrap_or_default();
    rows.iter().filter_map(|r| {
        let f = |k: &str| r.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        // the store names the role "role-<name>" (measured 2026-10-08); a bare name is accepted too
        let acts = f("actsAs");
        let mine = (acts == role || acts == format!("role-{}", role)) && f("ownedBy") == format!("principal-{}", role);
        (mine && f("channel") == channel && f("sessionState") != "closed" && f("name") != keep && !f("name").is_empty())
            .then(|| f("name"))
    }).collect()
}

#[cfg(test)]
mod signed_in_owners_4412 {
    use super::signed_in_owners;
    const NOW: &str = "2026-10-01T08:00:00Z";

    #[test]
    fn an_open_unexpired_browser_session_names_its_owner() {
        let b = r#"{"data":[{"ownedBy":"principal-jeff","channel":"browser","sessionState":"open","expiresAt":"2026-10-30T00:00:00Z"},{"ownedBy":"anne","channel":"browser","sessionState":"open"}]}"#;
        assert_eq!(signed_in_owners(b, NOW), vec!["jeff", "anne"]);
    }

    #[test]
    fn negative_proof_closed_expired_pane_and_ownerless_rows_name_nobody() {
        let b = r#"{"data":[
            {"ownedBy":"jeff","channel":"browser","sessionState":"closed","expiresAt":"2026-10-30T00:00:00Z"},
            {"ownedBy":"jeff","channel":"browser","sessionState":"open","expiresAt":"2026-10-01T07:59:59Z"},
            {"ownedBy":"principal-silas","channel":"pane","sessionState":"open"},
            {"channel":"browser","sessionState":"open"}]}"#;
        assert!(signed_in_owners(b, NOW).is_empty());
        assert!(signed_in_owners("not json", NOW).is_empty());
    }
}

/// #4412 — the person principal whose hostAccount is `account`, from a
/// `/v1/identity/principals` list reply. Agents and services never match.
pub fn person_for_account(body: &str, account: &str) -> Option<String> {
    if account.is_empty() { return None; }
    let rows = serde_json::from_str::<Value>(body).ok()?.get("data")?.as_array()?.clone();
    rows.iter().find_map(|r| {
        let f = |k: &str| r.get(k).and_then(|x| x.as_str()).unwrap_or("");
        (f("principalKind") == "person" && f("hostAccount") == account)
            .then(|| f("name").strip_prefix("principal-").unwrap_or(f("name")).to_string())
            .filter(|n| !n.is_empty())
    })
}

#[cfg(test)]
mod person_for_account_4412 {
    use super::person_for_account;
    const LIST: &str = r#"{"data":[{"name":"jeff","principalKind":"person","hostAccount":"jeffbridwell"},{"name":"silas","principalKind":"agent","hostAccount":"chorus-silas"},{"name":"anne","principalKind":"person","hostAccount":""}]}"#;

    #[test]
    fn the_account_names_its_person() {
        assert_eq!(person_for_account(LIST, "jeffbridwell").as_deref(), Some("jeff"));
    }

    #[test]
    fn negative_proof_an_agent_account_an_unknown_account_and_an_empty_one_name_nobody() {
        assert_eq!(person_for_account(LIST, "chorus-silas"), None);
        assert_eq!(person_for_account(LIST, "someone"), None);
        assert_eq!(person_for_account(LIST, ""), None);
        assert_eq!(person_for_account("nope", "jeffbridwell"), None);
    }
}

#[cfg(test)]
mod channel_tests_4424 {
    use super::*;
    #[test] fn a_moved_pane_is_taken_4889_read() {
        assert_eq!(pane_read(Ok("%31|/dev/ttys020\n".into())), Ok(("%31".into(), "/dev/ttys020".into())));
        // negative proofs: an account that cannot read the socket, an empty or odd answer — each says why
        assert!(pane_read(Err("error connecting to /private/tmp/tmux-502/default (Permission denied)".into())).unwrap_err().contains("Permission denied"));
        assert!(pane_read(Ok("".into())).unwrap_err().contains("no pane id"));
        assert!(pane_read(Ok("-|/dev/ttys001".into())).unwrap_err().contains("no pane id"));
        // NEGATIVE PROOF (#4889 code review, run 14): two panes is refused, never the first one taken
        assert!(pane_read(Ok("%31|/dev/ttys020\n%32|/dev/ttys021\n".into())).unwrap_err().contains("2 panes"));
    }
    #[test] fn a_moved_pane_is_taken_4889() {
        let p = presence_row("abby-normal", "p", "r", "%12", "/dev/ttys013", "chorus-abby-normal", "pane");
        let v = repaned_presence(p.clone(), "%31", "/dev/ttys020").expect("moved");
        assert_eq!((v["pane"].as_str(), v["tty"].as_str()), (Some("%31"), Some("/dev/ttys020")));
        // negative proofs: the same pane, not a pane id, an empty answer — nothing to write
        assert!(repaned_presence(p.clone(), "%12", "/dev/ttys013").is_none());
        assert!(repaned_presence(p.clone(), "-", "").is_none());
        assert!(repaned_presence(p.clone(), "", "").is_none());
        assert!(repaned_presence(p, "%", "").is_none());
        assert!(repaned_presence(serde_json::json!({}), "%3", "").is_none());
    }
    #[test] fn unset_channel_is_pane() { assert_eq!(session_channel(None).unwrap(), "pane"); assert_eq!(session_channel(Some("")).unwrap(), "pane"); }
    #[test] fn agent_channel_is_accepted() { assert_eq!(session_channel(Some("agent")).unwrap(), "agent"); }
    // Negative proof: anything else is refused, never quietly read as pane.
    #[test] fn unknown_channel_is_refused() { for bad in ["browser", "Agent", "tmux", "pane "] { assert!(session_channel(Some(bad)).is_err(), "{bad}"); } }
    #[test] fn agent_presence_is_reached_over_agent() {
        let v = presence_row("wren", "p", "r", "", "", "chorus-wren", "agent");
        assert_eq!(v["reachableOver"], "agent");
        assert!(v.get("pane").is_none() && v.get("tty").is_none());
    }
    #[test] fn pane_presence_is_still_reached_over_nudge() {
        let v = presence_row("wren", "p", "r", "%3", "/dev/ttys003", "chorus-wren", "pane");
        assert_eq!(v["reachableOver"], "nudge");
        assert_eq!(v["pane"], "%3");
    }
}

/// #4424 — the pane line that starts the supervisor's runner bound to the
/// SessionRun login just wrote. The run name must be a plain row name.
pub fn agent_launch_cmd_checked(agent_bin: &str, role: &str, run: &str) -> Result<String, String> {
    if run.is_empty() || !run.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(format!("refusing to launch on run name {:?}", run));
    }
    Ok(agent_launch_cmd(agent_bin, role, run))
}
pub fn agent_launch_cmd(agent_bin: &str, role: &str, run: &str) -> String {
    // #4432 — the workspace is the role home the pane was just cd'd into
    // (launch_line), so the supervisor never needs a second copy of where a
    // role lives; a role_workspaces entry pointing elsewhere can't win.
    format!("CHORUS_SESSION_RUN='{}' '{}' launch {} --cwd \"$PWD\"", run, agent_bin, role)
}
/// #4444 — which program a role's pane runs. A role home that carries Gemini's
/// settings and no Claude settings is a Gemini role (Abby); every other role
/// home starts Claude, as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneRuntime { Claude, Gemini }

pub fn pane_runtime(role_dir: &std::path::Path) -> PaneRuntime {
    if role_dir.join(".gemini").is_dir() && !role_dir.join(".claude").is_dir() { PaneRuntime::Gemini } else { PaneRuntime::Claude }
}

/// #4444 — Abby runs as her own account, so git refuses Jeff's repos ("dubious
/// ownership") unless told they are safe. Passing `-c safe.directory=*` on each call
/// made Gemini ask Jeff every time: its policy engine treats any `git -c` as
/// dangerous whatever the policy allows. Her own ~/.gitconfig does not reach
/// either: Gemini's shell sets GIT_CONFIG_GLOBAL=/dev/null (gemini-cli
/// getSafeGitEnv), so the 10-07 fix wrote a file git never read (measured
/// 10-12 16:5x: her pane waiting on `git -c safe.directory=* status`). It does
/// keep GIT_CONFIG_KEY_n/VALUE_n it inherits and numbers its own after them,
/// so the setting rides in her environment.
pub const GEMINI_GIT_ENV: [(&str, &str); 3] = [
    ("GIT_CONFIG_COUNT", "1"),
    ("GIT_CONFIG_KEY_0", "safe.directory"),
    ("GIT_CONFIG_VALUE_0", "*"),
];

fn gemini_git_exports() -> String {
    GEMINI_GIT_ENV.iter().map(|(k, v)| format!("{k}='{v}'")).collect::<Vec<_>>().join(" ")
}

/// #4444 reopen 4 — Jeff, 10-12 17:33: "much noisier", "hard for me to process
/// signal vs noise". Gemini's own quiet settings, merged into her settings file
/// at each login (keeps every other key, e.g. her model). Tool output is
/// already compact by default (gemini-cli schema: compactToolOutput default true).
pub const GEMINI_QUIET_UI: [&str; 3] = ["hideTips", "hideBanner", "hideContextSummary"];

pub fn gemini_quiet_ui_setup() -> String {
    let keys = GEMINI_QUIET_UI.iter().map(|k| format!("'{k}'")).collect::<Vec<_>>().join(",");
    format!(
        "/usr/bin/python3 -c \"import json,os;p=os.path.expanduser('~/.gemini/settings.json');d=json.load(open(p)) if os.path.exists(p) else {{}};u=d.setdefault('ui',{{}});[u.__setitem__(k,True) for k in ({keys},)];os.makedirs(os.path.dirname(p),exist_ok=True);open(p,'w').write(json.dumps(d,indent=2))\""
    )
}

/// #4444 — the command typed into a Gemini role's pane (it runs as the role's
/// own account, inside launch_line). Node goes on PATH (launchd and sudo give a
/// PATH without it — measured 10-06 18:16: "env: node: No such file or
/// directory"), the key is the account's own, and the allowed tools are written
/// from the Claude roles' rules before Gemini starts, so Jeff is not asked to
/// approve every tool. Interactive: Jeff watches and types in that screen.
/// The login's run is the session our guard hook names every tool call by
/// (CHORUS_SESSION_ID — without it the hook refuses every tool, measured 18:40).
pub fn gemini_pane_cmd(agent_bin: &str, gemini_bin: &str, allow_rules: &str, run: &str) -> Result<String, String> {
    if run.is_empty() || !run.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(format!("refusing to launch on run name {:?}", run));
    }
    // the chorus binaries (chorus-hook-shim, chorus-agent) sit beside chorus-agent;
    // her AGENTS.md calls them by bare name, so their dir goes on her PATH
    let bin_dir = std::path::Path::new(agent_bin).parent().and_then(|d| d.to_str()).unwrap_or("");
    if bin_dir.contains('\'') {
        return Err(format!("refusing to launch with a quote in the bin dir {:?}", bin_dir));
    }
    Ok(format!(
        "export PATH='{}':/opt/homebrew/bin:$PATH CHORUS_SESSION_ID='{}' && {{ [ ! -f ~/.chorus/secrets/gemini.key ] || export GEMINI_API_KEY=\"$(cat ~/.chorus/secrets/gemini.key)\"; }} && {} && {} && CHORUS_ALLOW_RULES_FILE='{}' '{}' allowed-tools >/dev/null && '{}' --policy ~/.chorus/gemini-allowed.toml",
        bin_dir, run, gemini_git_exports(), gemini_quiet_ui_setup(), allow_rules, agent_bin, gemini_bin
    ))
}

/// #4444 reopen 1 — Abby signs in with Jeff's Google login (his Pro plan,
/// 2026-10-14), not a prepaid API key: the workspace settings Gemini reads
/// win over her account's, so they must say oauth-personal.
pub fn gemini_auth_is_google(settings_json: &str) -> Result<(), String> {
    let v: Value = serde_json::from_str(settings_json).map_err(|e| format!("Gemini settings are not JSON: {e}"))?;
    match v.pointer("/security/auth/selectedType").and_then(|s| s.as_str()) {
        Some("oauth-personal") => Ok(()),
        other => Err(format!("Gemini signs in with {:?}, not Google login (oauth-personal)", other.unwrap_or("nothing"))),
    }
}

/// #4929 — sudo, launchctl and shells sit between the pane and the session in an
/// own-account start; none of them is the session.
pub fn is_launch_wrapper(command: &str) -> bool {
    let prog = command.split_whitespace().next().unwrap_or("");
    matches!(prog.rsplit('/').next().unwrap_or(""), "sudo" | "launchctl" | "bash" | "sh" | "zsh")
}

/// #4444 — does a process in the role's pane run the program that was started?
pub fn pane_process_is(command: &str, runtime: PaneRuntime) -> bool {
    match runtime {
        // #4929 — the program itself must be claude. A wrapper whose arguments
        // mention claude (`sudo -n /bin/launchctl asuser … bash -c "… claude -c"`)
        // was registered as the session, so every own-account role counted two.
        PaneRuntime::Claude => command.split_whitespace().next()
            .map(|p| p.rsplit('/').next() == Some("claude")).unwrap_or(false),
        PaneRuntime::Gemini => command.contains("gemini"),
    }
}

/// #4432 — where a principal's own supervisor listens: an agent that runs as
/// its own Mac account (#4383) has its chorus-agentd in that account's home,
/// so the launcher's enrollment check must ask THAT socket, not its own.
/// None = the launcher's own account (the supervisor's default socket).
pub fn agent_socket_for(account_homes: &str, run_as: Option<&str>) -> Option<String> {
    run_as.filter(|a| !a.is_empty()).map(|a| format!("{}/{}/.chorus/run/chorus-agent.sock", account_homes.trim_end_matches('/'), a))
}
/// Enrolled = the supervisor's status for this run names this run.
pub fn agent_enrolled(status_json: &str, run: &str) -> bool {
    serde_json::from_str::<Value>(status_json).ok()
        .and_then(|v| v.get("session_id").and_then(|s| s.as_str()).map(|s| s == run))
        .unwrap_or(false)
}

// #4424 — a role started on another runtime: login writes the run first, then
// the pane runs the supervisor's launch bound to that run, and enrollment is
// proven by the supervisor answering for exactly that run.
#[cfg(test)]
mod agent_launch_tests_4424 {
    use super::*;
    #[test]
    fn launch_binds_the_runner_to_the_login_run() {
        let cmd = agent_launch_cmd("/x/chorus-agent", "wren", "wren-run-1a2b");
        // #4432 — and to the role home the pane is in, never a second workspace map
        assert_eq!(cmd, "CHORUS_SESSION_RUN='wren-run-1a2b' '/x/chorus-agent' launch wren --cwd \"$PWD\"");
    }
    #[test]
    fn a_run_name_that_could_break_the_shell_is_refused() {
        assert!(agent_launch_cmd_checked("/x/chorus-agent", "wren", "wren-run-1;rm -rf ~").is_err());
        assert!(agent_launch_cmd_checked("/x/chorus-agent", "wren", "").is_err());
        assert!(agent_launch_cmd_checked("/x/chorus-agent", "wren", "wren-run-1a2b").is_ok());
    }
    #[test]
    fn enrolled_only_when_the_supervisor_answers_for_that_run() {
        assert!(agent_enrolled(r#"{"session_id":"wren-run-1a2b","state":"idle"}"#, "wren-run-1a2b"));
        assert!(!agent_enrolled(r#"{"session_id":"wren-run-9999","state":"idle"}"#, "wren-run-1a2b"));
        assert!(!agent_enrolled(r#"{"error":{"message":"unknown session"}}"#, "wren-run-1a2b"));
        assert!(!agent_enrolled("not json", "wren-run-1a2b"));
    }
}

// ------------------------------------------- #4444 reopen 2: runtimes from the model

/// The runtime table athena-gen writes from the AgentRuntime rows (Jeff,
/// 2026-10-14 08:15: "generating properties on agent config rather than hard
/// coding"). Which runtime a principal runs on, and everything about starting
/// it, is read here; no runtime, event or file name is typed below.
const RUNTIMES: &str = include_str!("../../shared/agent_runtimes.json");

pub fn runtime_table() -> Value { serde_json::from_str(RUNTIMES).unwrap_or(Value::Null) }

/// The principal's runtime: (name, row), when the model assigns one.
pub fn runtime_for(table: &Value, role: &str) -> Option<(String, Value)> {
    let name = table.get("runsOn")?.get(role)?.as_str()?.to_string();
    let row = table.get("runtimes")?.get(&name)?.clone();
    Some((name, row))
}

fn rs<'a>(row: &'a Value, k: &str) -> Option<&'a str> { row.get(k).and_then(|v| v.as_str()) }

fn rlist(row: &Value, k: &str) -> Vec<String> {
    match row.get(k) {
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str()).map(String::from).collect(),
        Some(Value::String(s)) => vec![s.clone()],
        _ => Vec::new(),
    }
}

fn b64(bytes: &[u8]) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 { s.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' }); }
    }
    s
}

/// The hooks file for a principal on this runtime: every one of our moments the
/// row names, wired to the hook adapter under the row's native event name; the
/// before-prompt moment also stamps the session seen. Supports `named-hooks`
/// (`{"chorus": ...}`) and `claude-settings` (`{"hooks": ...}`, #4777); any
/// other layout is refused by name.
pub fn runtime_hooks_file(row: &Value, runtime: &str, role: &str, shim: &str, principal: &str) -> Result<Value, String> {
    let layout = rs(row, "runtimeHooksLayout").unwrap_or("");
    if layout != "named-hooks" && layout != "claude-settings" {
        return Err(format!("{runtime}: hooks layout {layout:?} is not rendered yet"));
    }
    let hook = |native: &str| json!({"type": "command", "command": format!("{shim} runtime-hook {runtime} {native}")});
    let mut events = serde_json::Map::new();
    for (ours, tool) in [("eventSessionStart", false), ("eventBeforePrompt", false), ("eventBeforeTool", true), ("eventAfterTool", true), ("eventOnStop", false)] {
        let Some(native) = rs(row, ours) else { continue };
        let mut handlers = vec![hook(native)];
        // #4895 — the turn's end stamps it too: a long turn of tool calls sends no prompt,
        // and Kade's and Wren's lastSeenAt sat 10-16 minutes old while both worked (11-06)
        if ours == "eventBeforePrompt" || ours == "eventOnStop" { handlers.insert(0, json!({"type": "command", "command": format!("{principal} seen {role}")})); }
        let entry = if tool || layout == "claude-settings" { json!([{"matcher": "*", "hooks": handlers}]) } else { Value::Array(handlers) };
        events.insert(native.to_string(), entry);
    }
    let top = if layout == "claude-settings" { "hooks" } else { "chorus" };
    Ok(json!({ top: Value::Object(events) }))
}

/// The tools file: Chorus's tools through the runner, signed as the principal (#4515).
pub fn runtime_mcp_file(runner: &str, role: &str, chorus_home: &str) -> Value {
    json!({"mcpServers": {"chorus-api": {"command": runner, "args": ["stdio"], "env": {"CHORUS_ROLE": role, "CHORUS_HOME": chorus_home}}}})
}

/// The command typed into the principal's pane (inside launch_line, as its own
/// account): PATH, the run as the session id, the key only when the row signs in
/// by key and the key file exists, the hooks and tools files written from the
/// row, then the row's binary and arguments. A retired runtime is refused with
/// the row's own reason.
/// `hooks_run_dir` is where the guard daemon's socket for agent accounts lives
/// (the launcher's ~/.chorus/run-agents): without it a hook running as the
/// principal's own account finds no daemon and refuses every tool (measured
/// 2026-10-14 09:05, Abby's first agy login: "chorus-hooks daemon unreachable").
pub fn runtime_pane_cmd(row: &Value, runtime: &str, bin_dir: &str, hooks_run_dir: &str, run: &str, hooks: &Value, mcp: &Value) -> Result<String, String> {
    if let Some(why) = rs(row, "runtimeRetired") { return Err(format!("{runtime} is retired: {why}")); }
    if run.is_empty() || !run.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(format!("refusing to launch on run name {:?}", run));
    }
    if bin_dir.contains('\'') || hooks_run_dir.contains('\'') { return Err(format!("refusing to launch with a quote in {:?} or {:?}", bin_dir, hooks_run_dir)); }
    let safe = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b));
    let binary = rs(row, "runtimeBinary").filter(|b| safe(b)).ok_or(format!("{runtime}: no usable runtimeBinary"))?;
    let mut parts = vec![format!("export PATH='{bin_dir}':/opt/homebrew/bin:$PATH CHORUS_SESSION_ID='{run}' CHORUS_HOOKS_RUN_DIR='{hooks_run_dir}' {}", gemini_git_exports())];
    if rs(row, "runtimeAuth") == Some("api-key") {
        let var = rs(row, "runtimeKeyEnv").filter(|v| v.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')).ok_or(format!("{runtime}: api-key sign-in needs runtimeKeyEnv"))?;
        parts.push(format!("{{ [ ! -f ~/.chorus/secrets/{binary}.key ] || export {var}=\"$(cat ~/.chorus/secrets/{binary}.key)\"; }}"));
    }
    // #4931 — no claude.key override: on 2026-11-08 a revoked Oct-28 token in that file
    // beat every fresh /login ("OAuth token revoked"). Claude reads its own saved login,
    // which #4924/#4928 now save in the role's account.
    // #4544 — variables the row says this runtime starts with (agy: SSH_CONNECTION,
    // so it keeps its token in a file, not a keychain her account cannot open).
    for pair in rlist(row, "runtimeEnv") {
        let (k, v) = pair.split_once('=').filter(|(k, v)| {
            !k.is_empty() && k.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                && v.bytes().all(|b| b.is_ascii_alphanumeric() || b" ._-/:".contains(&b))
        }).ok_or(format!("{runtime}: runtimeEnv entry {pair:?} is not NAME=value with a safe name and value"))?;
        parts.push(format!("export {k}='{v}'"));
    }
    for (file_key, content) in [("runtimeHooksFile", hooks), ("runtimeMcpFile", mcp)] {
        let rel = rs(row, file_key).filter(|p| safe(p) && !p.contains("..")).ok_or(format!("{runtime}: no usable {file_key}"))?;
        parts.push(format!("mkdir -p \"$(dirname ~/{rel})\" && echo {} | base64 -d > ~/{rel}", b64(content.to_string().as_bytes())));
    }
    let args: Vec<String> = rlist(row, "runtimeLaunchArg");
    if args.iter().any(|a| a.contains('\'')) { return Err(format!("{runtime}: a launch argument holds a quote")); }
    parts.push(std::iter::once(format!("'{binary}'")).chain(args.iter().map(|a| format!("'{a}'"))).collect::<Vec<_>>().join(" "));
    Ok(parts.join(" && "))
}

#[cfg(test)]
mod claude_settings_tests_4777 {
    use super::*;

    #[test]
    fn claude_settings_layout_renders_hooks_and_refuses_unknown() {
        let table = runtime_table();
        let row = &table["runtimes"]["claude-code"];
        let h = runtime_hooks_file(row, "claude-code", "silas", "/b/shim", "/b/principal").unwrap();
        assert_eq!(h["hooks"]["UserPromptSubmit"][0]["hooks"][0]["command"], "/b/principal seen silas");
        assert_eq!(h["hooks"]["PreToolUse"][0]["matcher"], "*");

        let mut bad = row.clone();
        bad["runtimeHooksLayout"] = json!("unknown-layout");
        assert!(runtime_hooks_file(&bad, "claude-code", "silas", "/b/shim", "/b/principal").is_err());
    }
}
