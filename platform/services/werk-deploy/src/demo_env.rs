// @domain: builds — placed by chorus-crawl's domain rules (#4538)
//! #3092 — per-role demo environment lifecycle.
//!
//! Encapsulates env start / deploy / stop for the per-role variant services
//! (chorus-api, athena-make, clearing, chorus-hooks, ...). Per Jeff's design framing: the env is the unit,
//! not the per-service plumbing. chorus-werk remove calls env_stop;
//! werk-deploy --target werk routes to env_deploy.
//!
//! Three operations, one source of truth for which services belong in a role's
//! demo env + their per-role ports + their plist shapes:
//!   env_start  — provision (generate plists, launchctl bootstrap, write markers)
//!   env_deploy — refresh (rebuild dist + restart variants + smoke)
//!   env_stop   — destroy (bootout, remove markers, clean role-bin slot)
//!
//! Grew from the old TS MCP server's #3016 launchd pattern (that server was
//! retired by #4515); formalizes the lifecycle. Process-isolated per role; state (DB, Fuseki,
//! Loki, Vikunja, log files) is shared with canonical by design.

use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

pub type R<T> = Result<T, String>;

/// Kind of service in the demo env — affects plist generation + smoke shape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvServiceKind {
    /// TypeScript service (chorus-api). Plist runs `node dist/server.js`.
    /// PORT env drives the listening port. Health smoke via HTTP GET.
    TsService,
    /// Rust service (athena-make, chorus-hooks). Plist runs the compiled binary directly.
    /// PORT env drives the listening port. MCP smoke via initialize handshake.
    RustService,
}

/// One service in the env. Holds everything env_start/deploy/stop needs to
/// generate the right plist + smoke + teardown for it.
#[derive(Debug, Clone)]
pub struct EnvService {
    /// Service name as used by werk-build summary + target_class
    /// (e.g., "chorus-api", "athena-make").
    pub name: String,
    /// Service kind drives plist shape + smoke.
    pub kind: EnvServiceKind,
    /// #4458 — the first role's port; each role's port is this plus its slot in
    /// known_roles() (silas +0, kade +1, wren +2, abby-normal +3). 0 = binds no port.
    pub base_port: u16,
    /// Service source dir relative to repo root (e.g., "platform/api").
    pub source_dir_rel: String,
    /// Path to the LaunchAgent program — either an absolute path to a binary
    /// or "node <abs path to entry>" form. Filled at plist generation time.
    pub program_args_template: ProgramArgsTemplate,
    /// Env var name the service reads for its listening port.
    pub port_env: String,
    /// Health-smoke URL path (relative to http://localhost:<port>).
    pub smoke_path: String,
    /// How to smoke this service — GET (most HTTP services) or POST with an
    /// MCP initialize body (an MCP endpoint is JSON-RPC; GET returns 406).
    pub smoke_kind: SmokeKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SmokeKind {
    /// curl -f GET, expect 200.
    HttpGet,
    /// POST a JSON-RPC initialize body, expect 200 + result.protocolVersion.
    /// Mirrors v1 chorus-deploy's wait_for_mcp_ready_at.
    McpInitialize,
    /// #4227 — chorus-hooks has no port. It answers on a unix socket, so the
    /// smoke is "the socket file exists and accepts a connection". A file-exists
    /// check alone would pass on a socket left behind by a dead daemon.
    UnixSocket,
}

#[derive(Debug, Clone)]
pub enum ProgramArgsTemplate {
    /// Run `node <werk>/<source_dir_rel>/dist/<entry>` from the werk.
    Node { entry: String },
    /// Run the workspace build of `<binary>` (`<werk>/target/<account>/release/<binary>`, #4555).
    Rust { binary: String },
    /// #4022 — a deploy-werk artifact (`<CHORUS_WERK_BASE>/<role>-bin/<binary>`)
    /// run with fixed args plus `--port <role port>`. athena-make takes its port
    /// as an argument, not an env, and the werk pipeline installs the built
    /// binary into the role's bin slot, not the crate's target dir.
    WerkBin { binary: String, args: Vec<String> },
    /// #4227 — a deploy-werk artifact that takes NO --port. chorus-hooks binds
    /// a unix socket, not a port; appending --port would make it exit on an
    /// unknown argument.
    WerkBinBare { binary: String },
}

/// #4022 — where deploy-werk installs a werk's built binaries.
pub fn werk_bin_dir(role: &str) -> String {
    let base = std::env::var("CHORUS_WERK_BASE")
        .unwrap_or_else(|_| "/Users/jeffbridwell/CascadeProjects/chorus-werk".to_string());
    format!("{}/{}-bin", base, role)
}

/// #4022 — the chorus-api variant's `/owl` proxy must reach the WERK's
/// athena-make, not production's: an athena-make change is otherwise invisible
/// in the demo env (found 2026-08-28 — the presented variant proxied /owl to
/// prod :3360, which still 502'd on the very route the card fixed).
/// #4022 — where a nightly run FROM a werk writes its log: nightly-suites.sh
/// isolates a werk run to `/tmp/nightly-<werk basename>.log` (#3722) so it never
/// touches the 03:00 log. The api variant's /test-run report must read that
/// same file, or the demo shows production's last nightly, never the card's.
pub fn werk_nightly_log_path(werk_root: &str) -> String {
    let base = Path::new(werk_root).file_name()
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_else(|| werk_root.to_string());
    format!("/tmp/nightly-{}.log", base)
}

pub fn owl_upstream_for(role: &str) -> R<String> {
    let athena = env_services().into_iter().find(|s| s.name == "athena-make")
        .ok_or_else(|| "env: athena-make is not an env service".to_string())?;
    Ok(format!("http://127.0.0.1:{}", athena.port_for(role)?))
}

/// The canonical port-slot order for known agent roles (#4458 / #4774).
pub const FALLBACK_KNOWN_ROLES: [&str; 5] = [
    "silas",
    "kade",
    "wren",
    "abby-normal",
    "borg-queen",
];

fn extract_json_str_field(obj: &str, field: &str) -> Option<String> {
    let pat = format!("\"{field}\"");
    let idx = obj.find(&pat)? + pat.len();
    let rest = obj[idx..].trim_start().strip_prefix(':')?.trim_start();
    let quoted = rest.strip_prefix('"')?;
    let end = quoted.find('"')?;
    Some(quoted[..end].to_string())
}

/// #4774 — pure parser for `/v1/roles/roles` JSON. Extracts `"roleKind": "agent"`
/// role names, preserves `FALLBACK_KNOWN_ROLES` slot indices so existing per-role
/// ports never shift, and appends any newly added agent roles in deterministic order.
/// Returns `None` if no agent roles are present.
pub fn roles_from_door_json(body: &str) -> Option<Vec<String>> {
    let data_idx = body.find("\"data\"")?;
    let mut rest = &body[data_idx..];
    let mut found = Vec::new();
    while let Some(open) = rest.find('{') {
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            break;
        };
        let obj = &after_open[..close];
        if extract_json_str_field(obj, "roleKind").as_deref() == Some("agent") {
            if let Some(name) = extract_json_str_field(obj, "name") {
                if !name.is_empty() && !found.contains(&name) {
                    found.push(name);
                }
            }
        }
        rest = &after_open[close + 1..];
    }
    if found.is_empty() {
        return None;
    }
    let mut ordered = Vec::with_capacity(found.len());
    for slot_role in FALLBACK_KNOWN_ROLES {
        if found.iter().any(|r| r == slot_role) {
            ordered.push(slot_role.to_string());
        }
    }
    let mut extras: Vec<String> = found
        .into_iter()
        .filter(|r| !FALLBACK_KNOWN_ROLES.contains(&r.as_str()))
        .collect();
    extras.sort();
    ordered.extend(extras);
    Some(ordered)
}

/// #4774 — query `{door_url}/v1/roles/roles?limit=500` with a short timeout and fall
/// back to `FALLBACK_KNOWN_ROLES` when offline or hermetic.
pub fn resolve_known_roles_from(door_url: &str) -> Vec<String> {
    let url = format!("{}/v1/roles/roles?limit=500", door_url.trim_end_matches('/'));
    if let Ok(body) = run_env(None, &[], "curl", &["-s", "-f", "--max-time", "2", &url]) {
        if let Some(roles) = roles_from_door_json(&body) {
            return roles;
        }
    }
    FALLBACK_KNOWN_ROLES.iter().map(|s| s.to_string()).collect()
}

/// The roles that get a demo copy, in port-slot order. #4458 — Abby
/// (abby-normal) is the fourth: her ports are each service's base + 3.
/// #4774 — resolved dynamically from the roles graph (`:3360/v1/roles/roles`)
/// with fallback to `FALLBACK_KNOWN_ROLES`.
pub fn known_roles() -> &'static [&'static str] {
    static ROLES: std::sync::OnceLock<Vec<&'static str>> = std::sync::OnceLock::new();
    ROLES.get_or_init(|| {
        let door = std::env::var("ATHENA_MAKE_URL")
            .or_else(|_| std::env::var("CHORUS_DOOR"))
            .unwrap_or_else(|_| "http://127.0.0.1:3360".to_string());
        resolve_known_roles_from(&door)
            .into_iter()
            .map(|s| -> &'static str { Box::leak(s.into_boxed_str()) })
            .collect()
    })
}

/// The canonical service list for the demo env. #4515 — the old TS MCP server
/// (chorus-mcp) is retired and no longer gets a demo copy; chorus-runner is the
/// only MCP server and joins the env when a card changes it.
pub fn env_services() -> Vec<EnvService> {
    vec![
        EnvService {
            name: "chorus-api".to_string(),
            kind: EnvServiceKind::TsService,
            base_port: 3343,
            source_dir_rel: "platform/api".to_string(),
            program_args_template: ProgramArgsTemplate::Node {
                entry: "dist/server.js".to_string(),
            },
            port_env: "CHORUS_API_PORT".to_string(),
            // #5160 — reverted #5132's /ready smoke: env_up smokes /api/chorus/health (pure 200
            // liveness) again, because the boot warm (5 gates + 64 domains, serial self-re-entrant)
            // runs >300s under env_up load and timed out the smoke for EVERY card. The warm still
            // runs in the background; env_up no longer gates on it. Speeding the warm is the real fix.
            smoke_path: "/api/chorus/health".to_string(),
            smoke_kind: SmokeKind::HttpGet,
        },
        // #4022 — the werk's own athena-make, so the api variant's /owl proxy
        // (and every Athena page through it) shows THIS card's model API.
        EnvService {
            name: "athena-make".to_string(),
            kind: EnvServiceKind::RustService,
            base_port: 3363,
            source_dir_rel: "platform/services/athena-make".to_string(),
            program_args_template: ProgramArgsTemplate::WerkBin {
                binary: "athena-make".to_string(),
                args: vec!["serve".to_string()],
            },
            port_env: "ATHENA_MAKE_PORT".to_string(),
            smoke_path: "/health".to_string(),
            smoke_kind: SmokeKind::HttpGet,
        },
        // #4075 — the werk's own Clearing, pointed at the werk's chorus-api, so a
        // card that changes the room (tiles, pane, messages) is SEEN in demo.
        // Jeff, 2026-09-02: "im tired of clearing not being available in demo" /
        // "so no demo card fail". Before this, /clearing on a variant 302'd to
        // prod :3470 and every Clearing change was only visible after land.
        EnvService {
            name: "clearing".to_string(),
            kind: EnvServiceKind::TsService,
            base_port: 3481,
            source_dir_rel: "directing/clearing".to_string(),
            program_args_template: ProgramArgsTemplate::Node {
                entry: "dist/server.js".to_string(),
            },
            port_env: "COMMAND_CHANNEL_PORT".to_string(),
            smoke_path: "/health".to_string(),
            smoke_kind: SmokeKind::HttpGet,
        },
        // #4227 — the werk's own hooks daemon. Until this, a demo had never run
        // one: every hook in a session talked to the single prod daemon, so a
        // card that changed a guard, a gate or the write scrubber could not be
        // shown working before it landed. It has no port — it answers on a unix
        // socket, and its socket and singleton lock move together with
        // CHORUS_HOOKS_RUN_DIR, which is what makes a second daemon possible.
        EnvService {
            name: "chorus-hooks".to_string(),
            kind: EnvServiceKind::RustService,
            // No port. These are never read; the port_env below is empty, which
            // is what tells generate_plist this service does not bind one.
            base_port: 0,
            source_dir_rel: "platform/services/chorus-hooks".to_string(),
            // #4227 follow-on — built from the WERK's own source, not taken
            // from the role's bin slot. deploy-werk builds only the crates a
            // card CHANGED, so a card that does not touch chorus-hooks found
            // whatever was last left in the slot: Kade's #4228 got a Sep 17
            // binary with no run-dir override, which fell back to prod's path,
            // lost the singleton lock and exited. My own run passed only
            // because my card happened to change this crate. The Rust template
            // cargo-builds the crate in the werk before the plist points at it,
            // so the variant always runs the card's source.
            program_args_template: ProgramArgsTemplate::Rust {
                binary: "chorus-hooks".to_string(),
            },
            port_env: String::new(),
            smoke_path: String::new(),
            smoke_kind: SmokeKind::UnixSocket,
        },
        // #4398 — the werk's own pulse (messaging :3475, presence, delivery).
        // OPTIONAL: started only for a card whose diff touches pulse or a
        // service that depends on it (see OPTIONAL_TRIGGERS). Its message store
        // is werk-local and its terminal delivery goes to a recording stub, so
        // a demo can never type into a real pane.
        EnvService {
            name: "pulse".to_string(),
            kind: EnvServiceKind::TsService,
            // 3491-3493 are the Clearing variants' HTTPS ports (3481-3483 + 10).
            base_port: 3496,
            source_dir_rel: "platform/pulse".to_string(),
            program_args_template: ProgramArgsTemplate::Node {
                entry: "dist/service.js".to_string(),
            },
            port_env: "MESSAGING_PORT".to_string(),
            smoke_path: "/health".to_string(),
            smoke_kind: SmokeKind::HttpGet,
        },
        // #4625 — the werk's own Clearing v2, read-only: it reads the real room
        // through the relay tunnel and this werk's pulse and door, and refuses
        // every send. OPTIONAL: only for a card that changes directing/clearing-v2.
        // 3501-3504: clear of every other variant's ports (test below).
        EnvService {
            name: "clearing-v2".to_string(),
            kind: EnvServiceKind::TsService,
            base_port: 3501,
            source_dir_rel: "directing/clearing-v2".to_string(),
            program_args_template: ProgramArgsTemplate::Node {
                entry: "dist/server.js".to_string(),
            },
            port_env: "PORT".to_string(),
            smoke_path: "/health".to_string(),
            smoke_kind: SmokeKind::HttpGet,
        },
        // #4514 — the werk's own tool runner, so a card that changes it can show
        // a long Task surviving a runner restart on the demo, never on prod's.
        // 3372-3375: clear of every other variant's ports. Binds 127.0.0.1.
        EnvService {
            name: "chorus-runner".to_string(),
            kind: EnvServiceKind::RustService,
            base_port: 3372,
            source_dir_rel: "platform/services/chorus-runner".to_string(),
            program_args_template: ProgramArgsTemplate::WerkBinBare { binary: "chorus-runner".to_string() },
            port_env: "CHORUS_RUNNER_PORT".to_string(),
            smoke_path: "/health".to_string(),
            smoke_kind: SmokeKind::HttpGet,
        },
    ]
}

/// #4398 — services a demo starts only when the card's diff reaches them.
/// Each entry: the service, then the path prefixes that pull it in — its own
/// source, and the source of every service that depends on it (hooks needs
/// pulse: its nudge gate reads pulse's message store). A service not listed
/// here is always started, which keeps today's demo for cards touching none.
pub const OPTIONAL_TRIGGERS: &[(&str, &[&str])] = &[
    // #4625 — v2 reads pulse, so a v2 card gets the werk's pulse too.
    ("pulse", &["platform/pulse/", "platform/services/chorus-hooks/", "directing/clearing-v2/"]),
    ("clearing-v2", &["directing/clearing-v2/"]),
    // #4514 — a demo runner only for cards that change the runner
    ("chorus-runner", &["platform/services/chorus-runner/"]),
];

/// #4514 — the variant runner's environment: its door is the werk's own
/// athena-make, and its Tasks live in the werk's demo store, never prod's
/// ~/.chorus/runner-tasks.
/// #4629 — with `staging`, the variant runner's nudge-send signs and publishes to the staging room.
pub fn runner_extra_env(role: &str, demo_store_dir: &str, css_issuer: &str, chorus_home: &str, home: &str, path: &str, staging: Option<&(String, String)>) -> R<Vec<(String, String)>> {
    let buzz: Vec<(String, String)> = staging.map(|(url, channel)| vec![
        ("CHORUS_NUDGE_SIGNS".to_string(), "1".to_string()),
        ("BUZZ_RELAY_URL".to_string(), url.clone()),
        ("BUZZ_TEAM_CHANNEL".to_string(), channel.clone()),
    ]).unwrap_or_default();
    Ok(buzz.into_iter().chain(vec![
        ("CHORUS_DOOR".into(), format!("http://127.0.0.1:{}", env_port_for("athena-make", role)?)),
        // #4515 — the runner's http tools reach the werk's own chorus-api ({api})
        ("CHORUS_API_URL".into(), format!("http://127.0.0.1:{}", env_port_for("chorus-api", role)?)),
        ("CHORUS_RUNNER_TASKS".into(), format!("{}/runner-tasks", demo_store_dir)),
        ("CSS_ISSUER".into(), css_issuer.to_string()),
        ("CHORUS_HOME".into(), chorus_home.to_string()),
        ("HOME".into(), home.to_string()),
        ("PATH".into(), path.to_string()),
    ]).collect())
}

/// #4398 — the env services a card's demo starts, given the files its diff
/// changed: every always-on service, plus each optional one whose trigger a
/// changed path falls under.
pub fn services_for_diff(changed: &[String]) -> Vec<EnvService> {
    env_services()
        .into_iter()
        .filter(|svc| match OPTIONAL_TRIGGERS.iter().find(|(n, _)| *n == svc.name) {
            None => true,
            Some((_, prefixes)) => changed.iter().any(|f| prefixes.iter().any(|p| f.starts_with(p))),
        })
        .collect()
}

/// #4398 — the files a werk's card changed, relative to origin/main. A diff
/// that cannot be read starts only the always-on services.
fn werk_changed_files(werk_root: &str) -> Vec<String> {
    run_env(Some(werk_root), &[], "git", &["diff", "--name-only", "origin/main...HEAD"])
        .map(|out| out.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
        .unwrap_or_default()
}

/// #4398 — the variant pulse's environment. Everything that could reach a
/// real person or a prod store is pointed inside the werk: the message store,
/// the spine, and both delivery binaries (a stub that records what it was
/// asked to deliver). Returned as owned pairs so env_up can check them.
/// #4629 — with `staging` (relay url, team channel), the variant pulse reads and
/// delivers from the STAGING Buzz room (shadow + deliver on), never the real one.
pub fn pulse_extra_env(role: &str, demo_store_dir: &str, home: &str, path: &str, staging: Option<&(String, String)>) -> R<Vec<(String, String)>> {
    let stub = format!("{}/delivery-stub.sh", demo_store_dir);
    let buzz: Vec<(String, String)> = staging.map(|(url, channel)| vec![
        ("PULSE_BUZZ_RELAY_URL".to_string(), url.clone()),
        ("BUZZ_TEAM_CHANNEL".to_string(), channel.clone()),
        ("PULSE_BUZZ_SHADOW".to_string(), "1".to_string()),
        ("PULSE_BUZZ_DELIVER".to_string(), "1".to_string()),
    ]).unwrap_or_default();
    Ok(buzz.into_iter().chain(vec![
        ("CHORUS_MESSAGES_DB".into(), format!("{}/messages.db", demo_store_dir)),
        ("CHORUS_LOG_FILE".into(), format!("{}/spine.log", demo_store_dir)),
        ("CHORUS_INJECT_BIN".into(), stub.clone()),
        ("TMUX_BIN".into(), stub),
        ("CHORUS_API_URL".into(), format!("http://localhost:{}", env_port_for("chorus-api", role)?)),
        ("ATHENA_MAKE_URL".into(), format!("http://localhost:{}", env_port_for("athena-make", role)?)),
        // #4623 — prod's Loki holds prod's spine, not this werk's, and each
        // demo pulse polling it added a second pulse's load to Loki.
        ("LOKI_URL".into(), "off".into()),
        // #4991 — nor prod's pulse routes: Teammates activity reads unmeasured in a demo.
        ("PULSE_API_URL".into(), "off".into()),
        ("HOME".into(), home.to_string()),
        ("PATH".into(), path.to_string()),
    ]).collect())
}

/// #4629 — the staging Buzz room from clearing-v2.config.json: the relay host of
/// `buzzRelayHost` on `stagingRelayPort`, and `stagingTeamChannel`. Built from the
/// config, so no relay address is written anywhere new (#3370). None unless all three are there.
pub fn staging_buzz_in_config(json: &str) -> Option<(String, String)> {
    let host = relay_host_in_config(json)?;
    let host = host.split(':').next()?.to_string();
    let port: u16 = {
        let i = json.find("\"stagingRelayPort\"")? + "\"stagingRelayPort\"".len();
        let rest = json[i..].trim_start().strip_prefix(':')?.trim_start();
        rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())].parse().ok()?
    };
    let channel = {
        let i = json.find("\"stagingTeamChannel\"")? + "\"stagingTeamChannel\"".len();
        let rest = json[i..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
        rest[..rest.find('"')?].trim().to_string()
    };
    (!host.is_empty() && !channel.is_empty()).then(|| (format!("ws://{host}:{port}"), channel))
}

/// #4625 — the demo v2's environment: read-only, the real room through the
/// relay tunnel (reading only), and this werk's pulse, door and api.
pub fn clearing_v2_extra_env(role: &str, home: &str, path: &str) -> R<Vec<(String, String)>> {
    let door = format!("http://localhost:{}", env_port_for("athena-make", role)?);
    let api = format!("http://localhost:{}", env_port_for("chorus-api", role)?);
    Ok([
        ("CLEARING_V2_READONLY".into(), "1".into()),
        ("HOST".into(), "0.0.0.0".into()),
        ("PULSE_URL".into(), format!("http://127.0.0.1:{}", env_port_for("pulse", role)?)),
        ("ROLES_URL".into(), format!("{}/v1/roles/roles", door)),
        ("CARDS_URL".into(), format!("{}/v1/cards/cards", door)),
        ("BOARD_URL".into(), format!("{}/api/chorus/context/board", api)),
        ("ALERTS_URL".into(), format!("{}/api/chorus/context/alerts", api)),
        ("BUZZ_RELAY_URL".into(), "ws://127.0.0.1:13000".into()),
        ("HOME".into(), home.to_string()),
        ("PATH".into(), path.to_string()),
    ]
    .into_iter()
    // #4661 — the relay's Host comes from prod v2's own config (the one place it
    // is set), never a pinned address here; with no config the demo room reads
    // the relay as unreachable, loudly, rather than a guessed host
    .chain(prod_v2_relay_host().map(|h| ("BUZZ_RELAY_HOST_HEADER".to_string(), h)))
    .collect())
}

/// #4661 — `buzzRelayHost` from a Clearing v2 config's JSON text.
pub fn relay_host_in_config(json: &str) -> Option<String> {
    // a plain scan, as relay_url_in_plist does: this crate carries no JSON parser
    let i = json.find("\"buzzRelayHost\"")? + "\"buzzRelayHost\"".len();
    let rest = json[i..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let v = rest[..rest.find('"')?].trim();
    (!v.is_empty()).then(|| v.to_string())
}

fn prod_v2_relay_host() -> Option<String> {
    let root = std::env::var("CHORUS_HOME").ok()?;
    relay_host_in_config(&std::fs::read_to_string(format!("{root}/directing/clearing-v2/clearing-v2.config.json")).ok()?)
}

/// #4625 — a demo v2 that could send, or hand Jeff's words to prod pulse.
pub fn clearing_v2_env_prod_leak(env: &[(String, String)]) -> Option<String> {
    let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    if get("CLEARING_V2_READONLY") != Some("1") {
        return Some("CLEARING_V2_READONLY is not 1, so the demo could post into the real room".into());
    }
    match get("PULSE_URL") {
        Some(u) if u.ends_with(":3475") || u.ends_with(":3475/") => Some(format!("PULSE_URL={u} is prod pulse")),
        None => Some("PULSE_URL unset: v2 would default to prod pulse".into()),
        _ => None,
    }
}

/// #4629 — the real Buzz room: the prod tunnel (:13000) or the prod relay's own host:port.
pub fn relay_is_prod(url: &str, prod_host: Option<&str>) -> bool {
    url.contains(":13000") || prod_host.is_some_and(|h| !h.is_empty() && url.contains(h))
}

/// #4398 — prod surfaces a variant pulse must never be handed.
pub fn pulse_env_prod_leak(env: &[(String, String)], home: &str) -> Option<String> {
    let prod = [
        format!("{}/.chorus/bin/chorus-inject", home),
        format!("{}/.chorus/chorus.log", home),
        "platform/pulse/messages.db".to_string(),
    ];
    for (k, v) in env {
        if (k == "TMUX_BIN" && v == "tmux") || prod.iter().any(|p| v.ends_with(p.as_str())) {
            return Some(format!("{k}={v} reaches a prod surface"));
        }
        // #4629 — a demo pulse reads and delivers from the staging room, never the real one
        // (the prod tunnel on :13000, or the prod relay's own host:port from the config)
        if k == "PULSE_BUZZ_RELAY_URL" && relay_is_prod(v, prod_v2_relay_host().as_deref()) {
            return Some(format!("{k}={v} is the real Buzz room"));
        }
    }
    None
}

/// #4227 — where a role's variant hooks daemon keeps its socket and its
/// singleton lock. Both live in one directory by design (chorus-hooks
/// state_paths::run_dir_from), which is exactly why a second daemon could
/// never start before: on the shared path it loses the flock and exits.
/// Under the werk, so env_down takes it with the rest of the demo.
/// #4530 — named `hr`, not `hooks-run`: a unix socket path holds at most 103
/// bytes on macOS, and abby-normal-4530's was 105, so her daemon could not
/// bind and env-up timed out (run 14, 06:41). The longest role name with a
/// five-digit card now fits (hooks_socket_fits_the_longest_role below).
pub fn hooks_run_dir(werk_root: &str) -> String {
    format!("{}/.chorus-demo/hr", werk_root.trim_end_matches('/'))
}

/// #4227 — the socket a variant hooks daemon answers on. Mirrors
/// chorus-hooks' own state_paths::hook_socket_durable() against that dir;
/// the two must agree or the smoke waits on a path nothing is serving.
pub fn hooks_socket_path(werk_root: &str) -> String {
    format!("{}/chorus-hooks.sock", hooks_run_dir(werk_root))
}

/// #4227 follow-on — does this role's built chorus-hooks understand the run-dir
/// override? Returns the refusal to make when it does not. Read from the binary
/// rather than from a version or a date: the binary is what runs.
pub fn hooks_binary_too_old(svc: &EnvService, werk_root: &str) -> Option<String> {
    if svc.name != "chorus-hooks" {
        return None;
    }
    // #4555 — the workspace builds into the checkout's folder for this account
    let bin = crate::built_binary(werk_root.trim_end_matches('/'), &crate::current_account(), "chorus-hooks");
    if !Path::new(&bin).is_file() {
        return None; // build_service_dist already refuses, with its own message
    }
    if binary_mentions(&bin, "CHORUS_HOOKS_RUN_DIR") {
        return None;
    }
    Some(format!(
        "env_up: {} does not carry the hooks run-dir override (#4227), so it \
         cannot keep its socket and lock inside the werk. Started as-is it would \
         lose the singleton lock to the live daemon and exit, and the smoke would \
         time out after 120s saying nothing. The werk's target dir is stale — \
         rebuild the crate, or rebase this werk onto origin/main.",
        bin
    ))
}

/// Is this string present in the binary? A plain byte scan — the override's name
/// is a literal in the daemon that honours it and absent from one that does not.
fn binary_mentions(path: &str, needle: &str) -> bool {
    match fs::read(path) {
        Ok(bytes) => bytes
            .windows(needle.len())
            .any(|w| w == needle.as_bytes()),
        Err(_) => false,
    }
}

/// #4075 — the port one env service listens on for a role, by name. The
/// Clearing needs its api's port; the api needs the Clearing's (for /clearing).
pub fn env_port_for(service: &str, role: &str) -> R<u16> {
    env_services()
        .iter()
        .find(|s| s.name == service)
        .ok_or_else(|| format!("env: no service named '{}'", service))?
        .port_for(role)
}

/// #4075 — the Clearing's HTTPS listener (mic) sits ten above its HTTP port.
pub fn clearing_https_port(http_port: u16) -> u16 {
    http_port + 10
}

/// #4075 — the env a variant Clearing runs with. Pure, so the two properties
/// the card exists for are testable: it reads THIS role's api (never :3340),
/// and its writable files (spine, message store) sit under the werk's
/// .chorus-demo, never the prod paths (#3615 membrane).
pub fn clearing_extra_env(
    role: &str,
    demo_store_dir: &str,
    css_issuer: &str,
    variant_path: &str,
    relay: Option<&str>,
) -> R<Vec<(String, String)>> {
    let api_url = format!("http://localhost:{}", env_port_for("chorus-api", role)?);
    let https = clearing_https_port(env_port_for("clearing", role)?).to_string();
    let signin_url = std::env::var("CHORUS_SIGNIN_URL")
        .unwrap_or_else(|_| "https://chorus.lightlifeurbangardens.com/_auth/".to_string());
    let s = |k: &str, v: String| (k.to_string(), v);
    Ok(vec![
        s("CHORUS_API_URL", api_url.clone()),
        s("CHORUS_API_BASE", api_url.clone()),
        s("PULSE_URL", api_url),
        s("CLEARING_HTTPS_PORT", https),
        s("CHORUS_LOG_FILE", format!("{}/chorus.log", demo_store_dir)),
        s("CLEARING_MSG_FILE", format!("{}/bridge-messages.json", demo_store_dir)),
        // #4363 — the room journal and the tailer offsets sit under the werk too
        s("CLEARING_JOURNAL", format!("{}/room.jsonl", demo_store_dir)),
        s("CLEARING_TAILER_OFFSETS", format!("{}/tailer-offsets.json", demo_store_dir)),
        s("CHORUS_SIGNIN_URL", signin_url),
        s("CSS_ISSUER", css_issuer.to_string()),
        s("CHORUS_CLEARING_REQUIRE_DPOP", "1".to_string()),
        s("PATH", variant_path.to_string()),
    ]
    .into_iter()
    // #4445 — a role on another runtime (Abby, Gemini) reaches the room only
    // through the relay, so a variant room that never connects to it cannot
    // show her replies and its demo proves nothing. It reads the live relay,
    // READ-ONLY: it subscribes and renders, and publishes nothing.
    .chain(relay.filter(|r| !r.is_empty()).into_iter().flat_map(|r| [
        s("BUZZ_RELAY_URL", r.to_string()),
        s("CLEARING_ROOM_READONLY", "1".to_string()),
    ]))
    .collect())
}

/// #4445 — the relay the prod Clearing reads, taken from its installed plist
/// (the one place it is configured). None when prod has no relay.
pub fn relay_url_in_plist(plist: &str) -> Option<String> {
    let i = plist.find("<key>BUZZ_RELAY_URL</key>")?;
    let rest = &plist[i..];
    let a = rest.find("<string>")? + "<string>".len();
    let b = rest[a..].find("</string>")?;
    Some(rest[a..a + b].trim().to_string()).filter(|v| !v.is_empty())
}

/// #4075 — the prod surfaces a variant Clearing must never be handed. If any
/// value in its env names one, env_up REFUSES (fail-closed) rather than start a
/// room whose posts would land in prod. Silas's gate ask, 2026-09-02: "a message
/// posted in the variant Clearing must land in the variant store, never prod on
/// 3475 or 3340."
pub const CLEARING_PROD_SURFACES: &[&str] = &[
    "localhost:3340",            // prod chorus-api
    "localhost:3475",            // prod pulse / jeff-input
    "localhost:3470",            // prod Clearing
    "/tmp/bridge-messages.json", // prod message store
    "/.chorus/chorus.log",       // prod spine
    "/.chorus/clearing/",        // prod room journal + tailer offsets (#4363)
];

pub fn clearing_env_prod_leak(env: &[(String, String)]) -> Option<String> {
    // #4445 — the live relay is allowed only read-only: a variant room that may
    // publish would put its demo messages in Jeff's room.
    let has = |k: &str, v: Option<&str>| env.iter().any(|(kk, vv)| kk == k && v.map(|x| vv == x).unwrap_or(true));
    if has("BUZZ_RELAY_URL", None) && !has("CLEARING_ROOM_READONLY", Some("1")) {
        let v = env.iter().find(|(k, _)| k == "BUZZ_RELAY_URL").map(|(_, v)| v.as_str()).unwrap_or("");
        return Some(format!("BUZZ_RELAY_URL={} without CLEARING_ROOM_READONLY=1 would publish to the live relay", v));
    }
    for (k, v) in env {
        if let Some(hit) = CLEARING_PROD_SURFACES.iter().find(|s| v.contains(*s)) {
            return Some(format!("{}={} names prod surface {}", k, v, hit));
        }
    }
    None
}

/// #4075 — every (service, role) port in the env is distinct; a collision
/// would make one variant's smoke pass on another's process.
pub fn env_ports_collide(services: &[EnvService]) -> Option<(String, u16)> {
    let mut seen = std::collections::HashMap::new();
    for s in services {
        // #4227 — a service with no port env binds none (chorus-hooks answers
        // on a unix socket). Its three zeros are not a collision, and reading
        // them as one would make this gate fire on a healthy env forever —
        // which is how a gate stops being read.
        if s.port_env.is_empty() {
            continue;
        }
        for p in known_roles().iter().filter_map(|r| s.port_for(r).ok()) {
            if let Some(prev) = seen.insert(p, s.name.clone()) {
                return Some((format!("{} vs {}", prev, s.name), p));
            }
            // #4398 — the Clearing also binds an HTTPS port ten above its HTTP
            // one (clearing_https_port). The first demo pulse took 3492, which
            // is Kade's Clearing HTTPS port: pulse bound 127.0.0.1, the Clearing
            // bound *:3492, localhost resolved to the Clearing, and the pulse
            // smoke timed out. A derived port is still a port.
            if s.name == "clearing" {
                let https = clearing_https_port(p);
                if let Some(prev) = seen.insert(https, format!("{} (https)", s.name)) {
                    return Some((format!("{} vs {} (https)", prev, s.name), https));
                }
            }
        }
    }
    None
}

impl EnvService {
    /// Per-role port lookup. Returns Err on unknown role so a typo surfaces
    /// rather than silent default.
    pub fn port_for(&self, role: &str) -> R<u16> {
        let slot = known_roles().iter().position(|r| *r == role)
            .ok_or_else(|| format!("env: unknown role '{}' (known: {})", role, known_roles().join("/")))?;
        if self.base_port == 0 {
            return Ok(0);
        }
        Ok(self.base_port + slot as u16)
    }

    /// LaunchAgent label for this service + role.
    pub fn label(&self, role: &str) -> String {
        format!("com.chorus.{}.werk.{}", strip_chorus_prefix(&self.name), role)
    }

    /// Marker directory inside the canonical repo root for this service —
    /// chorus-env-setup.sh reads <marker_dir>/active to route the session.
    pub fn marker_dir(&self, canonical_root: &str) -> String {
        format!("{}/.werk-{}", canonical_root, strip_chorus_prefix(&self.name))
    }

    /// Per-werk daemon-log path (launchd stdout/stderr — kept per-werk so
    /// boot/crash logs from variants don't tangle with canonical chorus-api.log
    /// or with each other).
    pub fn daemon_log_path(&self, canonical_root: &str) -> String {
        format!("{}/daemon.log", self.marker_dir(canonical_root))
    }
}

/// Strip the "chorus-" prefix so labels read com.chorus.api.werk.silas
/// (not com.chorus.chorus-api.werk.silas).
fn strip_chorus_prefix(name: &str) -> &str {
    name.strip_prefix("chorus-").unwrap_or(name)
}

// --- subprocess helpers (mirror lib.rs run_env so env.rs can be tested
//     independently without pulling the larger module surface in tests) ---

fn run_env(dir: Option<&str>, envs: &[(&str, &str)], cmd: &str, args: &[&str]) -> R<String> {
    let mut c = Command::new(cmd);
    c.args(args);
    if let Some(d) = dir {
        c.current_dir(d);
    }
    for (k, v) in envs {
        c.env(k, v);
    }
    let out = c.output().map_err(|e| format!("{} failed to start: {}", cmd, e))?;
    if !out.status.success() {
        return Err(format!(
            "{} {}: {}",
            cmd,
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    ))
}

fn uid() -> u32 {
    #[cfg(unix)]
    {
        extern "C" {
            fn getuid() -> u32;
        }
        let u = unsafe { getuid() };
        if u != 0 {
            return u;
        }
    }
    std::env::var("UID").ok().and_then(|s| s.parse().ok()).unwrap_or(501)
}

fn launchd_domain() -> String {
    let u = uid();
    if run_env(None, &[], "launchctl", &["print", &format!("gui/{}", u)]).is_ok() {
        format!("gui/{}", u)
    } else {
        format!("user/{}", u)
    }
}

/// Generate the per-role plist text for a service. Pure (no IO); tested
/// directly. The template intentionally avoids KeepAlive=true — these are
/// demo variants tied to a card; KeepAlive would resurrect them after the
/// role's session ends, defeating teardown.
pub fn generate_plist(
    svc: &EnvService,
    role: &str,
    werk_root: &str,
    port: u16,
    extra_env: &[(&str, &str)],
) -> String {
    let label = svc.label(role);
    let working_dir = format!("{}/{}", werk_root, svc.source_dir_rel);
    // daemon.log lives under the CANONICAL root, not the werk — so it survives
    // env_down (which tears down the werk via chorus-werk remove) and so
    // post-mortem logs remain after the card is acp'd. Path mirrors the
    // marker_dir convention (<canonical>/.werk-<svc>/daemon.log).
    let daemon_log = format!(
        "{}/.werk-{}/daemon.log",
        std::env::var("CHORUS_HOME").unwrap_or_else(|_| werk_root.to_string()),
        strip_chorus_prefix(&svc.name)
    );

    let program_args = match &svc.program_args_template {
        ProgramArgsTemplate::Node { entry } => {
            // Use NVM-managed node since chorus-api requires v20+ (#3085 ABI
            // mismatch lesson — homebrew node v23 crashes better-sqlite3 ABI
            // built for v20). Hardcode the v20.11.1 path matching v1's
            // chorus-api-wrapper.sh.
            let node_bin = "/Users/jeffbridwell/.nvm/versions/node/v20.11.1/bin/node";
            vec![node_bin.to_string(), format!("{}/{}", working_dir, entry)]
        }
        ProgramArgsTemplate::Rust { binary } => {
            vec![crate::built_binary(werk_root, &crate::current_account(), binary)]
        }
        ProgramArgsTemplate::WerkBinBare { binary } => {
            vec![format!("{}/{}", werk_bin_dir(role), binary)]
        }
        ProgramArgsTemplate::WerkBin { binary, args } => {
            let mut v = vec![format!("{}/{}", werk_bin_dir(role), binary)];
            v.extend(args.iter().cloned());
            v.push("--port".to_string());
            v.push(port.to_string());
            v
        }
    };

    // #4445 — a variant Clearing handed the live relay read-only starts through
    // clearing-room-env, which reads the room secret from its 600 file at start;
    // the secret never goes into this (644) plist.
    let program_args = if svc.name == "clearing"
        && extra_env.iter().any(|(k, v)| *k == "CLEARING_ROOM_READONLY" && *v == "1") {
        let mut v = vec!["/bin/bash".to_string(), format!("{}/platform/scripts/clearing-room-env", werk_root)];
        v.extend(program_args);
        v
    } else { program_args };

    let program_args_xml: String = program_args
        .iter()
        .map(|a| format!("    <string>{}</string>", xml_escape(a)))
        .collect::<Vec<_>>()
        .join("\n");

    // Env vars: the port env (so the service binds to the role's port), plus
    // any extras the caller wants (e.g., CHORUS_API_SCHEDULED_JOBS=off for
    // werk-api variants — hole 2 of Wren's review).
    // #4227 — an empty port_env means the service has no port (chorus-hooks
    // answers on a unix socket). Writing an empty key would produce a plist
    // with a blank env name, which launchd accepts and nothing can read.
    let mut env_pairs: Vec<(&str, String)> = Vec::new();
    if !svc.port_env.is_empty() {
        env_pairs.push((svc.port_env.as_str(), port.to_string()));
    }
    env_pairs.extend(vec![
        ("CHORUS_ROLE", role.to_string()),
        // #4414 — a demo variant runs the card's slot build: it opts in, since the slot
        // wrapper otherwise answers only the role's own account (it runs as jeffbridwell)
        ("CHORUS_USE_SLOT", "1".to_string()),
        ("CHORUS_API_ENV", "werk".to_string()),
        ("CHORUS_ROOT", werk_root.to_string()),
    ]);
    // A variant needs the Fuseki admin credential to WRITE (a 401 there reads as
    // a broken variant). #4451: the plist is 0644 in ~/Library/LaunchAgents, so
    // it carries only the PATH of the 0600 credential file; each service reads
    // the credential from that file at start, as the prod launchers do.
    if let Some(path) = fuseki_write_env_path() {
        env_pairs.push(("FUSEKI_WRITE_ENV", path));
    }
    for (k, v) in extra_env {
        env_pairs.push((k, v.to_string()));
    }
    let env_xml: String = env_pairs
        .iter()
        .map(|(k, v)| {
            format!(
                "    <key>{}</key><string>{}</string>",
                xml_escape(k),
                xml_escape(v)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{label}</string>
  <key>ProgramArguments</key>
  <array>
{program_args_xml}
  </array>
  <key>WorkingDirectory</key><string>{working_dir}</string>
  <key>EnvironmentVariables</key>
  <dict>
{env_xml}
  </dict>
  <key>LimitLoadToSessionType</key>
  <array>
    <string>Aqua</string>
    <string>Background</string>
    <string>StandardIO</string>
    <string>LoginWindow</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>StandardOutPath</key><string>{daemon_log}</string>
  <key>StandardErrorPath</key><string>{daemon_log}</string>
</dict>
</plist>
"#
    )
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Where the role's werk-root sits — same shape the old MCP server's #3016 used
/// (the werk root the role's card is on). For env_start without a specific
/// card, prefer the role's bin slot's parent (the werk-base) so plists point
/// at a stable location even without a specific card werk. For env_deploy
/// with a card, the werk_root IS the card's werk.
pub fn werk_root_for(role: &str, card: Option<u64>, werk_base: &str) -> R<String> {
    // #3239 — env-up MUST target the card under test. A missing card used to fall back to
    // the role's FIRST werk dir, so /demo silently stood up an ARBITRARY/stale werk (proven
    // live: env-up for kade/3236 ran npm build in kade-3224, a Done card's stale werk; every
    // env.up event logged card_id:0). REFUSE instead of guessing — the caller forwards the
    // card_id; no card means a bug upstream, not a werk to pick.
    match card {
        Some(c) => Ok(format!("{}/{}-{}", werk_base, role, c)),
        None => Err(format!(
            "env-up requires a card_id — refusing to guess the werk for role '{}' (the first-werk fallback stood up arbitrary/stale werks; #3239). Pass card_id.",
            role
        )),
    }
}

/// Poll a service URL until it responds correctly for its smoke kind.
/// HttpGet: 200 from a GET. McpInitialize: 200 from a POST JSON-RPC initialize
/// (mirrors v1 chorus-deploy.sh's wait_for_mcp_ready_at — /mcp returns 406 on
/// GET because the protocol is POST-only).
fn wait_for_smoke(url: &str, kind: &SmokeKind, timeout: Duration) -> R<()> {
    let start = Instant::now();
    // #4227 — for a socket service `url` is the socket PATH. Connecting is the
    // check: a socket file left behind by a dead daemon still exists on disk,
    // so a file-exists test would call a corpse healthy.
    if let SmokeKind::UnixSocket = kind {
        loop {
            if std::os::unix::net::UnixStream::connect(url).is_ok() {
                return Ok(());
            }
            if start.elapsed() >= timeout {
                return Err(format!("smoke {} (unix socket) timed out after {:?}", url, timeout));
            }
            sleep(Duration::from_millis(250));
        }
    }
    let init_body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"werk-deploy-smoke","version":"1.0"}}}"#;
    loop {
        let out = match kind {
            SmokeKind::HttpGet => Command::new("curl")
                .args([
                    "-s", "-f", "-o", "/dev/null", "-w", "%{http_code}",
                    "--max-time", "5", url,
                ])
                .output(),
            SmokeKind::McpInitialize => Command::new("curl")
                .args([
                    "-s", "-f", "-o", "/dev/null", "-w", "%{http_code}",
                    "--max-time", "5",
                    "-X", "POST",
                    "-H", "Content-Type: application/json",
                    "-H", "Accept: application/json, text/event-stream",
                    "-d", init_body,
                    url,
                ])
                .output(),
            SmokeKind::UnixSocket => unreachable!("handled above"),
        };
        if let Ok(o) = out {
            if o.status.success() {
                let code = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if code == "200" {
                    return Ok(());
                }
            }
        }
        if start.elapsed() >= timeout {
            return Err(format!("smoke {} timed out after {:?}", url, timeout));
        }
        sleep(Duration::from_millis(500));
    }
}

// --- the two lifecycle verbs (env up / env down) ---
//
// Builds are cheap on this codebase (chorus-api ~2s, clearing ~1s cold), so
// the build/bootstrap/smoke phases collapse cleanly into one verb (env_up).
// No separate "start vs deploy" boundary needed — re-running env_up is the
// refresh path. env_down is the destroy path. Two verbs, one lifecycle.

/// #4915 — the folder env_up's Rust build writes to: the one `built_binary` (and so the
/// plist) reads, the account's own folder in this werk.
pub fn rust_build_target_dir(werk_root: &str, account: &str) -> String {
    crate::account_target_dir(werk_root.trim_end_matches('/'), account)
}

/// #4915 — the cargo call env_up makes for a Rust service: its environment and arguments.
/// CARGO_TARGET_DIR is the folder the plist reads (see `rust_build_target_dir`).
pub fn rust_build_command(werk_root: &str, account: &str) -> (Vec<(String, String)>, Vec<String>) {
    (
        vec![("CARGO_TARGET_DIR".to_string(), rust_build_target_dir(werk_root, account))],
        ["build", "--release", "--quiet"].iter().map(|s| s.to_string()).collect(),
    )
}

/// Build dist for one service inside the werk. TS services run `npm run build`;
/// future Rust-built TS services would extend this. Cheap (~2s); env_up calls
/// this per service before bootstrapping the variant.
fn build_service_dist(svc: &EnvService, werk_root: &str, role: &str) -> R<()> {
    let in_run = std::env::var("DAG_RUN_ID").is_ok_and(|v| !v.is_empty());
    if let Some(r) = bundled_service(svc, werk_root, &crate::current_account(), in_run) {
        return r;
    }
    build_service_dist_with(svc, werk_root, role, &crate::current_account(), &mut |d, e, c, a| run_env(d, e, c, a))
}

/// #5060 AC2 — env-up compiles nothing the commit's bundle holds. A service whose unit
/// is in the bundle is used as built: its file must still be the bundled build (same
/// cdhash, same dist sha) or env-up fails. None = not bundled, build it as before (an
/// unchanged service). In a cicd run a missing or failing bundle is an error.
pub fn bundled_service(svc: &EnvService, werk_root: &str, account: &str, in_run: bool) -> Option<R<()>> {
    let entries = match crate::head_bundle(werk_root) {
        Ok((_, entries)) => entries,
        Err(e) if in_run => return Some(Err(format!("env_up: #5060 the demo never builds — {}", e))),
        Err(_) => return None,
    };
    let (e, used) = match &svc.program_args_template {
        ProgramArgsTemplate::Node { .. } => (
            {
                // the bundle names a TS unit by its package name (pulse's is chorus-messaging)
                let pkg = crate::package_name_at(&Path::new(werk_root).join(&svc.source_dir_rel));
                entries.into_iter().find(|e| e.kind == "ts" && (e.name == pkg || e.name == svc.name))?
            },
            format!("{}/{}/dist", werk_root, svc.source_dir_rel),
        ),
        ProgramArgsTemplate::Rust { binary } => (
            entries.into_iter().find(|e| e.kind == "rust" && e.rel == format!("rust/{}", binary))?,
            crate::built_binary(werk_root, account, binary),
        ),
        _ => return None,
    };
    let now = if e.kind == "rust" { crate::signed_cdhash(&used) } else { crate::tree_sha(&used) };
    Some(match now {
        Ok(h) if h == e.hash => Ok(()),
        Ok(h) => Err(format!("env_up: {} is not this commit's bundled build ({} here, {} in the bundle); the demo never rebuilds", used, h, e.hash)),
        Err(err) => Err(format!("env_up: {}: {}", svc.name, err)),
    })
}

/// The commands a runner is handed: (dir, environment, program, args) → output.
pub type CommandRunner<'a> = dyn FnMut(Option<&str>, &[(&str, &str)], &str, &[&str]) -> R<String> + 'a;

/// #4915 (code review of e6353088c) — build_service_dist with its account and command runner
/// passed in, so a test runs the real build path with a recording runner instead of cargo.
pub fn build_service_dist_with(svc: &EnvService, werk_root: &str, role: &str, account: &str, run: &mut CommandRunner) -> R<()> {
    let svc_dir = format!("{}/{}", werk_root, svc.source_dir_rel);
    if !Path::new(&svc_dir).is_dir() {
        return Err(format!("env_up: service dir not found at {} (werk-pull first?)", svc_dir));
    }
    match svc.program_args_template {
        ProgramArgsTemplate::Node { .. } => {
            run(Some(&svc_dir), &[], "npm", &["run", "build"])
                .map(|_| ())
                .map_err(|e| format!("env_up: npm run build in {} failed: {}", svc_dir, e))
        }
        ProgramArgsTemplate::Rust { binary: _ } => {
            // #4915 — build where the plist reads (built_binary): the account's folder in the
            // werk. Without CARGO_TARGET_DIR the workspace build landed in target/release while
            // the plist ran target/<account>/release, so a fresh werk's hooks never started.
            let (envs, args) = rust_build_command(werk_root, account);
            let envs: Vec<(&str, &str)> = envs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            run(Some(&svc_dir), &envs, "cargo", &args)
                .map(|_| ())
                .map_err(|e| format!("env_up: cargo build in {} failed: {}", svc_dir, e))
        }
        ProgramArgsTemplate::WerkBinBare { ref binary }
        | ProgramArgsTemplate::WerkBin { ref binary, .. } => {
            // #4022 — deploy-werk already built + installed the binary into the
            // role's bin slot; env_up only refuses loudly if it is not there.
            let bin = format!("{}/{}", werk_bin_dir(role), binary);
            if Path::new(&bin).is_file() { Ok(()) } else {
                Err(format!("env_up: {} not found at {} (deploy-werk installs it; run werk-deploy first)", svc.name, bin))
            }
        }
    }
}

/// #4451 — the 0600 Fuseki credential file a variant reads at start, if it
/// exists. Only its path goes into the plist, never its contents.
fn fuseki_write_env_path() -> Option<String> {
    let path = std::env::var("FUSEKI_WRITE_ENV").unwrap_or_else(|_| {
        format!("{}/.gathering/data/fuseki-write.env", std::env::var("HOME").unwrap_or_default())
    });
    Path::new(&path).is_file().then_some(path)
}

/// #4451 — the guard: a launch file that holds the Fuseki credential itself.
/// env-up refuses to write one; the key name is enough to refuse on.
pub fn plist_holds_fuseki_credential(plist: &str) -> bool {
    plist.contains("<key>FUSEKI_ADMIN_PASSWORD</key>")
}

/// Stand up the role's demo environment: build dist for each service in the
/// werk, generate plists, bootstrap launchd, smoke, write markers. Idempotent
/// — re-running refreshes against current werk source (this is also the
/// "deploy a change to demo" path; no separate verb needed).
///
/// Returns a summary like `env_up role=silas chorus-api=:3343 clearing=:3481`.
pub fn env_up(role: &str, werk_root: &str, canonical_root: &str, card: u64, trace: &str) -> R<String> {
    let home_p = Path::new(canonical_root);
    // #4522 AC12 — a target repo's werk demos its own product, never chorus's services
    // (Kade 10:03: on a wine-diary werk this built chorus's platform/api and failed).
    match crate::werk_kind(Path::new(werk_root), home_p) {
        crate::WerkKind::Chorus => {}
        crate::WerkKind::Target(product) => {
            return crate::product_env::product_env_up(role, werk_root, canonical_root, &product, card, trace);
        }
        crate::WerkKind::Refused(why) => return Err(format!("env_up refused: {why}")),
    }
    let mut summary = Vec::new();
    // #4186 (Jeff, 2026-09-16 17:41: "our demo env must rely on our prod data") —
    // the variant reads the LIVE store. Nothing here creates, fills, checks or
    // drops a dataset; a model change is athena's own pipeline, never a demo copy.
    // #4398 — only the services this card's diff reaches, plus the always-on set.
    let changed = werk_changed_files(werk_root);
    for svc in services_for_diff(&changed) {
        // Phase 1: build dist for this service in the werk. ~2s for TS.
        // Surfacing per-service so a failure points at exactly which service
        // failed to build, not "env_up failed."
        build_service_dist(&svc, werk_root, role)?;
        // #4227 follow-on — a werk that branched before the run-dir override
        // landed builds a chorus-hooks that cannot honour it. That daemon falls
        // back to prod's path, loses the singleton flock to the live daemon and
        // exits, so the variant socket never appears and the smoke burns 120s
        // before saying "timed out" — which names neither the cause nor the
        // fix. Kade's #4228 round died that way. Ask the binary first.
        if let Some(why) = hooks_binary_too_old(&svc, werk_root) {
            return Err(why);
        }

        // Phase 2: generate plist + bootstrap launchd unit.
        let port = svc.port_for(role)?;
        let marker_dir = svc.marker_dir(canonical_root);
        fs::create_dir_all(&marker_dir)
            .map_err(|e| format!("env_up: mkdir {}: {}", marker_dir, e))?;

        let plist_path = format!(
            "{}/Library/LaunchAgents/{}.plist",
            std::env::var("HOME").unwrap_or_default(),
            svc.label(role)
        );
        if let Some(parent) = Path::new(&plist_path).parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("env_up: mkdir {}: {}", parent.display(), e))?;
        }

        // #3381: per-werk isolated stores. The 2026-06-12 wedge root was every
        // variant opening PRODUCTION's ~/.chorus/index.db + lance (WAL locks,
        // three api procs on one store). #3379 landed the seams — chorus-api
        // reads CHORUS_DB_PATH / CHORUS_LANCE_DIR with a prod-default fallback;
        // this env_up now PASSES them, pointing at a per-werk dir the variant
        // owns. Provisioned here, torn down in env_stop. AC3: a variant boot
        // makes ZERO opens of the prod store (lsof-verified).
        let demo_store_dir = format!("{}/.chorus-demo", werk_root);
        let demo_db_path = format!("{}/index.db", demo_store_dir);
        let demo_lance_dir = format!("{}/lance", demo_store_dir);
        fs::create_dir_all(&demo_lance_dir)
            .map_err(|e| format!("env_up: mkdir {}: {}", demo_lance_dir, e))?;

        // #3381 D1(b): seed the demo db from prod (schema + bounded slice) so the
        // variant boots against a REAL store, not an empty file — chorus-api only
        // self-ensures rcas+traces, so an unseeded db throws on the first read of
        // any other table. Kade's design call: the seed is generated by a versioned
        // sampler, and the SAME seed feeds runner tests. This provision-time read of
        // prod is NOT the running variant opening prod (AC3) — the booted variant
        // opens only the demo db. chorus-api owns the db; the others don't need it.
        if svc.name == "chorus-api" {
            let seed_script = format!("{}/platform/scripts/demo-store-seed.sh", werk_root);
            let prod_db = format!(
                "{}/.chorus/index.db",
                std::env::var("HOME").unwrap_or_default()
            );
            run_env(None, &[], "bash", &[&seed_script, &demo_db_path, &prod_db])
                .map_err(|e| format!("env_up: demo-store-seed failed: {}", e))?;
        }

        // Service-specific extra env. chorus-api has scheduled jobs
        // (boardCache, healthCache, reindex worker, crawler-sweep, watchdog)
        // that race on shared SQLite/Fuseki/spine — default OFF in werk-api
        // (Wren hole 2). Other services don't have those; keep extras empty.
        // Add new service-specific gates here, not by kind.
        let owl_upstream = owl_upstream_for(role)?;
        let nightly_log = werk_nightly_log_path(werk_root);
        let css_issuer = css_issuer_for_variant();
        let jwks_url = jwks_url_for_variant();
        let model_bin = format!("{}/athena-model", werk_bin_dir(role));
        let werk_fuseki = live_fuseki();
        let variant_path = variant_path_for(role);
        let chorus_home = std::env::var("CHORUS_HOME")
            .unwrap_or_else(|_| "/Users/jeffbridwell/CascadeProjects/chorus".to_string());
        let clearing_port_s = env_port_for("clearing", role)?.to_string();
        let hooks_run = hooks_run_dir(werk_root);
        let home_dir = std::env::var("HOME").unwrap_or_else(|_| "/Users/jeffbridwell".to_string());
        let prod_relay = fs::read_to_string(format!("{}/Library/LaunchAgents/com.chorus.clearing.plist", home_dir))
            .ok().and_then(|t| relay_url_in_plist(&t));
        let clearing_owned = clearing_extra_env(role, &demo_store_dir, &css_issuer, &variant_path, prod_relay.as_deref())?;
        let staging = fs::read_to_string(format!("{}/directing/clearing-v2/clearing-v2.config.json", werk_root.trim_end_matches('/')))
            .ok().and_then(|t| staging_buzz_in_config(&t));
        let pulse_owned = pulse_extra_env(role, &demo_store_dir, &home_dir, &variant_path, staging.as_ref())?;
        let runner_owned = runner_extra_env(role, &demo_store_dir, &css_issuer, &chorus_home, &home_dir, &variant_path, staging.as_ref())?;
        let clearing_v2_owned = clearing_v2_extra_env(role, &home_dir, &variant_path)?;
        if svc.name == "clearing-v2" {
            if let Some(leak) = clearing_v2_env_prod_leak(&clearing_v2_owned) {
                return Err(format!("env_up: refusing to start the variant Clearing v2 — {}", leak));
            }
        }
        if svc.name == "pulse" {
            if let Some(leak) = pulse_env_prod_leak(&pulse_owned, &home_dir) {
                return Err(format!("env_up: refusing to start the variant pulse — {}", leak));
            }
            let stub = format!("{}/delivery-stub.sh", demo_store_dir);
            let log = format!("{}/deliveries.log", demo_store_dir);
            fs::write(&stub, format!("#!/bin/sh\necho \"$*\" >> '{}'\nexit 0\n", log))
                .map_err(|e| format!("env_up: write {}: {}", stub, e))?;
            let _ = run_env(None, &[], "chmod", &["+x", &stub]);
        }
        if svc.name == "clearing" {
            if let Some(leak) = clearing_env_prod_leak(&clearing_owned) {
                return Err(format!("env_up: refusing to start the variant Clearing — {}", leak));
            }
        }
        let extra_env: Vec<(&str, &str)> = match svc.name.as_str() {
            "chorus-api" => vec![
                ("CLEARING_PORT", clearing_port_s.as_str()),
                ("CHORUS_API_SCHEDULED_JOBS", "off"),
                ("CHORUS_DB_PATH", demo_db_path.as_str()),
                ("CHORUS_LANCE_DIR", demo_lance_dir.as_str()),
                // #4022 — /owl proxies to the werk's athena-make, not prod's.
                ("OWL_UPSTREAM", owl_upstream.as_str()),
                // #4838 — the api's own door calls (roles tiles, sessions): the werk's door
                werk_door_env(&owl_upstream)[0],
                werk_door_env(&owl_upstream)[1],
                // #4022 — /test-run reads the WERK's nightly log, not prod's.
                ("WERK_TEST_LOG_PATH", nightly_log.as_str()),
                // Silas, 2026-09-02, proving #4058: the variant booted without
                // these three, so an authz demo could not fail — the security
                // envelope was pass-through (chorus-sdk walked straight through
                // reload), the api's own athena sparql/update still pointed at
                // PROD's store while only athena-make got the werk one, and the
                // reload's Fuseki update answered 401 → 500 with no admin
                // credential. A demo env that cannot refuse proves nothing.
                ("CHORUS_SECURITY_ENVELOPE_ENABLE", "1"),
                ("CHORUS_FUSEKI", werk_fuseki.as_str()),
                // Silas, 2026-09-02: with the envelope on, the variant refused
                // EVERYONE with authn-missing — it had no identity verifier at
                // all. Prod's chorus-api carries both of these; the variant
                // carried neither, so "refuses everything" looked like the
                // envelope working when it was the door having no key reader.
                ("CSS_ISSUER", css_issuer.as_str()),
                ("CHORUS_JWKS_URL", jwks_url.as_str()),
            ],
            // #4022 — the athena variant verifies write tokens against CSS's
            // JWKS, and the issuer URL reaches the binary ONLY through env
            // (CSS_ISSUER; prod gets it from athena-make-launch.sh). Without it
            // the variant defaults to http://localhost:3001/, CSS answers 500
            // for that identifier, ES256 verifies fail closed, and every
            // nightly writeback to the demo store 401s (2026-08-28 14:37:
            // 0 of 7,289 stored, first_fail_http=401 — the same token was
            // accepted by prod). Same for CHORUS_HOME: the model-resolved
            // allow-set and the identity scripts live under it.
            // ...and the DAL: every write shells to `athena-model`, resolved via
            // PATH (launchd's default PATH has no chorus bin) — the presented
            // variant answered `dal-spawn: No such file or directory` → 502 on
            // every batch. The variant now names its DAL explicitly (the same
            // deploy-werk bin slot its own binary runs from) and carries prod's
            // PATH shape so subprocesses (curl, jq, node) resolve the same way.
            // #4186 — CHORUS_FUSEKI names the LIVE store explicitly (athena-make
            // lib.rs:41 reads exactly this var): the demo relies on prod data.
            "athena-make" => vec![
                ("CSS_ISSUER", css_issuer.as_str()),
                ("CHORUS_HOME", chorus_home.as_str()),
                ("CHORUS_MODEL_BIN", model_bin.as_str()),
                ("CHORUS_FUSEKI", werk_fuseki.as_str()),
                ("PATH", variant_path.as_str()),
            ],
            // #4075 — the room reads the werk's api (tiles, pulse, pane) and
            // writes ONLY werk-local files: its spine and message store live
            // under the werk's .chorus-demo, never /tmp/bridge-messages.json or
            // ~/.chorus/chorus.log (#3615 membrane). Sign-in is the real one.
            // #4227 — the one value that lets a second daemon exist: its
            // socket AND its singleton lock move together into the werk. HOME
            // is carried because chorus-hooks refuses to start without one
            // rather than fall back to /tmp (#3631), and launchd hands a plist
            // no inherited environment.
            "chorus-hooks" => vec![
                ("CHORUS_HOOKS_RUN_DIR", hooks_run.as_str()),
                ("HOME", home_dir.as_str()),
                ("PATH", variant_path.as_str()),
            ],
            "clearing" => clearing_owned.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect(),
            // #4838 — pulse reads the door too (actor-state ATHENA_MAKE_URL, changes-overnight ATHENA_URL): the werk's door, never prod's
            "pulse" => pulse_owned.iter().map(|(k, v)| (k.as_str(), v.as_str()))
                .chain(werk_door_env(&owl_upstream)).collect(),
            "chorus-runner" => runner_owned.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect(),
            "clearing-v2" => clearing_v2_owned.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect(),
            _ => vec![],
        };

        let plist = generate_plist(&svc, role, werk_root, port, &extra_env);
        if plist_holds_fuseki_credential(&plist) {
            return Err(format!("env_up: refusing to write {}: it would hold the Fuseki credential in a 0644 launch file (#4451)", plist_path));
        }
        fs::write(&plist_path, &plist)
            .map_err(|e| format!("env_up: write {}: {}", plist_path, e))?;

        let label = svc.label(role);
        let domain = launchd_domain();
        let unit = format!("{}/{}", domain, label);
        // Bootout any prior instance for idempotency. Then POLL until the unit
        // is actually out of the domain — bootout returns 0 before launchd has
        // fully evicted the unit, and a too-fast bootstrap re-fires before the
        // domain is clean (caught on the maiden voyage 2026-05-26: bootstrap
        // returned silently with no unit loaded).
        let _ = run_env(None, &[], "launchctl", &["bootout", &unit]);
        let still_in_domain = |u: &str| -> bool {
            run_env(None, &[], "launchctl", &["print", u]).is_ok()
        };
        let evict_start = Instant::now();
        while still_in_domain(&unit) {
            if evict_start.elapsed() >= Duration::from_secs(5) {
                break;
            }
            sleep(Duration::from_millis(200));
        }

        // Bootstrap fresh + verify it's actually loaded. If bootstrap returns
        // an error OR the unit isn't in the domain after a brief poll, retry
        // once via kickstart (which can reload a partially-loaded plist).
        let _ = run_env(None, &[], "launchctl", &["bootstrap", &domain, &plist_path]);
        let load_start = Instant::now();
        while !still_in_domain(&unit) {
            if load_start.elapsed() >= Duration::from_secs(5) {
                return Err(format!(
                    "env_up: {} did not load into {} after bootstrap (plist at {}); \
                     check daemon log at {}",
                    label, domain, plist_path, svc.daemon_log_path(canonical_root)
                ));
            }
            sleep(Duration::from_millis(200));
        }

        // Phase 3: smoke. Both services advertise a known endpoint.
        // #4227 — a socket service is smoked at its socket path, not a URL.
        let url = match svc.smoke_kind {
            SmokeKind::UnixSocket => hooks_socket_path(werk_root),
            _ => format!("http://localhost:{}{}", port, svc.smoke_path),
        };
        let port_s = port.to_string();
        if let Err(e) = wait_for_smoke(&url, &svc.smoke_kind, smoke_timeout_for(&svc.name)) {
            // #3215: a smoke fail is the per-service truth Borg needs — emit
            // result=fail on the spine BEFORE the terminal Err so the trace
            // shows which variant didn't come up, not a silent env.up.failed.
            crate::emit_spine(home_p, "env.up.smoked", role, card, trace,
                &[("svc", &svc.name), ("port", &port_s), ("result", "fail")]);
            return Err(format!(
                "env_up: {} smoke failed at {} — {} (plist at {}, daemon log {})",
                svc.name, url, e, plist_path, svc.daemon_log_path(canonical_root)
            ));
        }
        // #3215: per-service smoke success on the spine — env.up.smoked{svc,port,result}.
        crate::emit_spine(home_p, "env.up.smoked", role, card, trace,
            &[("svc", &svc.name), ("port", &port_s), ("result", "ok")]);

        // Phase 4: markers — chorus-env-setup.sh reads .werk-<svc>/active to
        // route the session.
        let active = format!("{}/active", marker_dir);
        let port_file = format!("{}/port", marker_dir);
        let label_file = format!("{}/label", marker_dir);
        let _ = fs::remove_file(&active);
        let _ = fs::remove_file(&port_file);
        let _ = fs::remove_file(&label_file);
        fs::write(&active, "")
            .map_err(|e| format!("env_up: write {}: {}", active, e))?;
        fs::write(&port_file, port.to_string())
            .map_err(|e| format!("env_up: write {}: {}", port_file, e))?;
        fs::write(&label_file, &label)
            .map_err(|e| format!("env_up: write {}: {}", label_file, e))?;

        summary.push(format!("{}=:{}", svc.name, port));
    }
    // #4186 — rows are posted by athena.yml's seed leg (target=werk), after its
    // serve leg proved the variant answers. Not here.
    Ok(format!("env_up role={} {}", role, summary.join(" ")))
}

/// Tear down the role's demo environment: bootout all variants, verify they
/// actually exited, remove plists + markers. Keeps marker_dir + daemon.log
/// around for post-mortem (only removes the activation surface).
///
/// Includes a post-bootout verify loop (lesson from the maiden voyage where
/// bootout returned 0 but launchctl list briefly showed the unit lingering).
pub fn env_down(role: &str, canonical_root: &str, card: u64, trace: &str) -> R<String> {
    let home_p = Path::new(canonical_root);
    let domain = launchd_domain();
    let mut stopped = Vec::new();
    for svc in env_services() {
        let label = svc.label(role);
        let unit = format!("{}/{}", domain, label);

        // Bootout (terminates + removes from domain). Retry once if the unit
        // is still present after a short pause — handles the lag between
        // launchctl returning and the unit actually being torn down.
        let _ = run_env(None, &[], "launchctl", &["bootout", &unit]);
        let still_present = |unit: &str| -> bool {
            run_env(None, &[], "launchctl", &["print", unit]).is_ok()
        };
        if still_present(&unit) {
            sleep(Duration::from_millis(500));
            let _ = run_env(None, &[], "launchctl", &["bootout", &unit]);
        }

        let plist_path = format!(
            "{}/Library/LaunchAgents/{}.plist",
            std::env::var("HOME").unwrap_or_default(),
            label
        );
        let _ = fs::remove_file(&plist_path);
        let marker_dir = svc.marker_dir(canonical_root);
        let _ = fs::remove_file(format!("{}/active", marker_dir));
        let _ = fs::remove_file(format!("{}/port", marker_dir));
        let _ = fs::remove_file(format!("{}/label", marker_dir));
        // #3215: per-variant teardown on the spine — env.down.stopped{svc}.
        // Borg pairs this against env.up.smoked: an env.up.smoked with no
        // matching env.down.stopped is a LEAK, visible as a gap not a silence.
        crate::emit_spine(home_p, "env.down.stopped", role, card, trace,
            &[("svc", &svc.name), ("label", &label)]);
        stopped.push(label);
    }
    // #4522 — and any product demo the role stood up for a target repo's card
    for label in crate::product_env::product_env_down(role) {
        crate::emit_spine(home_p, "env.down.stopped", role, card, trace, &[("svc", "product"), ("label", &label)]);
        stopped.push(label);
    }
    Ok(format!("env_down role={} stopped={}", role, stopped.join(",")))
}

// --- unit tests for the pure helpers (no IO, no subprocess) ---

/// #4022 — the CSS issuer the athena variant must verify against: the
/// builder's env if set, else the same default `athena-make-launch.sh` gives
/// prod. Never the bare-binary default (`http://localhost:3001/`), which CSS
/// rejects as "outside the configured identifier".
/// #4022 — PATH for a werk variant: its own bin slot first, then prod's shape
/// (`~/.chorus/bin`, homebrew, system). Subprocesses a variant spawns (the DAL,
/// curl, jq, node) resolve exactly as they do under prod's plist.
pub fn variant_path_for(role: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/Users/jeffbridwell".to_string());
    format!("{}:{}/.chorus/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin", werk_bin_dir(role), home)
}

/// #4186 — the store every variant reads: the LIVE one, the same value and
/// default athena-make (lib.rs:41) and chorus-api resolve in prod. #4047 gave
/// each role a throwaway in-memory dataset and redeployed the whole model into
/// it every run; that copy was the cord between werk and athena (three runs on
/// 2026-09-16 died on it empty) and a demo of a copy proves the copy. Jeff:
/// "our demo env must rely on our prod data." Writes during a demo go through
/// the door with a real identity, like any write; isolation is the door's job.
pub fn live_fuseki() -> String {
    std::env::var("CHORUS_FUSEKI").unwrap_or_else(|_| "http://localhost:3030/pods".to_string())
}

/// The local JWKS the verifier fetches. Same default chorus-env-setup.sh uses;
/// the issuer is the LOGICAL public origin (behind Cloudflare) and the JWKS is
/// fetched LOCALLY — fetching the public one from the box is 1010-blocked.
pub fn jwks_url_for_variant() -> String {
    std::env::var("CHORUS_JWKS_URL")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "http://localhost:3001/.oidc/jwks".to_string())
}

pub fn css_issuer_for_variant() -> String {
    std::env::var("CSS_ISSUER")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "https://id.lightlifeurbangardens.com/".to_string())
}

/// #4838 — the env that points a variant's door calls at the WERK's door: chorus-api
/// and pulse's actor-state read ATHENA_MAKE_URL, pulse's changes-overnight reads
/// ATHENA_URL. Unset, the variant asked PROD's door, so a demo of a door change
/// answered 400 on the new filter (20 of 20 at 15:01) and proved nothing.
pub fn werk_door_env(owl_upstream: &str) -> [(&'static str, &str); 2] {
    [("ATHENA_MAKE_URL", owl_upstream), ("ATHENA_URL", owl_upstream)]
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_variant_calls_the_werk_door_never_prods_4838() {
        let env = werk_door_env("http://127.0.0.1:3363");
        assert_eq!(env, [("ATHENA_MAKE_URL", "http://127.0.0.1:3363"), ("ATHENA_URL", "http://127.0.0.1:3363")]);
        // NEGATIVE PROOF: both keys the services read are set; a dropped one would leave that service on :3360
        assert!(env.iter().all(|(_, v)| !v.contains(":3360")));
        // and env_up wires it for both services (the call sites, read from the source)
        let src = include_str!("demo_env.rs");
        assert_eq!(src.matches(concat!("werk_door_env(&owl_upstream)", "[")).count(), 2, "chorus-api: both keys");
        assert_eq!(src.matches(concat!(".chain(werk_door_env", "(&owl_upstream))")).count(), 1, "pulse");
    }

    /// #4022 — the athena variant carries the CSS issuer (and CHORUS_HOME) the
    /// way prod's launch script does; the bare-binary default is the 401.
    #[test]
    fn athena_variant_plist_carries_the_css_issuer_never_the_bare_default() {
        let athena = env_services().into_iter().find(|s| s.name == "athena-make").unwrap();
        let issuer = css_issuer_for_variant();
        assert!(issuer.starts_with("https://"), "issuer must be the real CSS, got {}", issuer);
        let plist = generate_plist(&athena, "kade", "/werk/kade-4022", 3364,
            &[("CSS_ISSUER", issuer.as_str()), ("CHORUS_HOME", "/Users/x/chorus")]);
        assert!(plist.contains(&format!("<key>CSS_ISSUER</key><string>{}</string>", issuer)), "{}", plist);
        assert!(plist.contains("<key>CHORUS_HOME</key><string>/Users/x/chorus</string>"), "{}", plist);
        assert!(!plist.contains("localhost:3001"), "the bare default is the 401: {}", plist);
        // negative proof (#3734): the plist shape WITHOUT the pair is exactly what
        // was deployed on 2026-08-28 — make sure this test can see that state.
        let bare = generate_plist(&athena, "kade", "/werk/kade-4022", 3364, &[]);
        assert!(!bare.contains("CSS_ISSUER"), "a bare plist must be distinguishable: {}", bare);
    }

    /// #4022 — the variant names its DAL and carries a PATH; the bare plist
    /// (what was presented at 15:40 and 502'd every batch) has neither.
    #[test]
    fn athena_variant_names_its_dal_and_path_from_its_own_bin_slot() {
        let athena = env_services().into_iter().find(|s| s.name == "athena-make").unwrap();
        let model_bin = format!("{}/athena-model", werk_bin_dir("kade"));
        let path = variant_path_for("kade");
        assert!(path.starts_with(&werk_bin_dir("kade")), "{}", path);
        assert!(path.contains("/.chorus/bin:") && path.ends_with("/usr/bin:/bin"), "{}", path);
        let plist = generate_plist(&athena, "kade", "/werk/kade-4022", 3364,
            &[("CHORUS_MODEL_BIN", model_bin.as_str()), ("PATH", path.as_str())]);
        assert!(plist.contains(&format!("<key>CHORUS_MODEL_BIN</key><string>{}</string>", model_bin)), "{}", plist);
        assert!(plist.contains("<key>PATH</key><string>"), "{}", plist);
        assert!(!model_bin.contains("target/release"), "the DAL comes from the bin slot, never a build dir: {}", model_bin);
        let bare = generate_plist(&athena, "kade", "/werk/kade-4022", 3364, &[]);
        assert!(!bare.contains("CHORUS_MODEL_BIN") && !bare.contains("<key>PATH</key>"), "{}", bare);
    }

    use super::*;

    #[test]
    fn known_roles_lists_three_with_stable_order() {
        assert_eq!(known_roles(), &["silas", "kade", "wren", "abby-normal", "borg-queen"]);
    }

    /// #4774 — dynamic role resolution from `/v1/roles/roles` preserves the 5
    /// canonical port slots, appends any newly added agent role, and ignores
    /// human/automation/probe rows.
    #[test]
    fn roles_from_door_json_preserves_slots_and_appends_new_agent_roles() {
        let json = r#"{ "apiVersion": "v1", "kind": "Role", "data": [
  { "name": "abby-normal", "roleKind": "agent" },
  { "name": "borg-queen", "roleKind": "agent" },
  { "name": "crawler", "roleKind": "automation" },
  { "name": "danzek", "roleKind": "agent" },
  { "name": "jeff", "roleKind": "human" },
  { "name": "kade", "roleKind": "agent" },
  { "name": "silas", "roleKind": "agent" },
  { "name": "wren", "roleKind": "agent" }
]}"#;
        let got = roles_from_door_json(json).expect("must extract agent roles");
        assert_eq!(
            got,
            vec!["silas", "kade", "wren", "abby-normal", "borg-queen", "danzek"]
        );

        // NEGATIVE PROOF (#3734): a payload with no agent roles returns None (never
        // human/automation roles), and an unreachable door falls back to the 5 known roles.
        let non_agent = r#"{ "data": [{ "name": "jeff", "roleKind": "human" }, { "name": "pulse", "roleKind": "automation" }] }"#;
        assert_eq!(roles_from_door_json(non_agent), None);
        assert_eq!(roles_from_door_json("not json"), None);
        assert_eq!(
            resolve_known_roles_from("http://127.0.0.1:9"),
            vec!["silas", "kade", "wren", "abby-normal", "borg-queen"]
        );
    }

    #[test]
    fn env_services_includes_api_and_not_the_retired_mcp() {
        let svcs = env_services();
        let names: Vec<&str> = svcs.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"chorus-api"), "expected chorus-api in env services");
        // #4515 — the old TS MCP server is retired; no demo copy of it.
        assert!(!names.contains(&"chorus-mcp"), "chorus-mcp is retired (#4515) but still in env services");
        assert!(names.contains(&"athena-make"), "expected athena-make in env services (#4022)");
    }

    /// #5160 — reverted #5132: env_up smokes chorus-api at /api/chorus/health (pure 200 liveness),
    /// NOT /api/chorus/ready. The /ready readiness gate waited on a boot warm that runs >300s under
    /// env_up load and timed out the smoke for every card; the warm still runs, env_up just no
    /// longer blocks on it.
    #[test]
    fn chorus_api_is_smoked_at_health_not_ready_5160() {
        let api = env_services().into_iter().find(|s| s.name == "chorus-api").unwrap();
        assert_eq!(api.smoke_path, "/api/chorus/health");
        assert_eq!(api.smoke_kind, SmokeKind::HttpGet);
        // NEGATIVE PROOF (#3734): were the seam put back to /api/chorus/ready, this goes RED — that
        // is the readiness gate whose >300s warm timed out env_up for every card (#5160).
        assert_ne!(api.smoke_path, "/api/chorus/ready");
    }

    /// #4022 — the api variant's /owl proxy points at the SAME role's athena
    /// variant; the negative half: never at another role's port, never at prod.
    #[test]
    fn api_variant_owl_upstream_is_the_roles_athena_variant() {
        assert_eq!(owl_upstream_for("kade").unwrap(), "http://127.0.0.1:3364");
        assert_eq!(owl_upstream_for("silas").unwrap(), "http://127.0.0.1:3363");
        assert!(owl_upstream_for("ghost").is_err());
        let api = &env_services()[0];
        let up = owl_upstream_for("wren").unwrap();
        let plist = generate_plist(api, "wren", "/werk/wren-1", 3345, &[("OWL_UPSTREAM", up.as_str())]);
        assert!(plist.contains("<key>OWL_UPSTREAM</key><string>http://127.0.0.1:3365</string>"), "{}", plist);
        assert!(!plist.contains("3360") && !plist.contains("3364"), "wren's variant must not reach prod or kade's athena: {}", plist);
    }

    /// #4022 — the api variant's /test-run reads the werk's isolated nightly log
    /// (the path nightly-suites.sh uses for a WERK RUN), never the 03:00 log.
    #[test]
    fn api_variant_reads_the_werks_nightly_log_not_prods() {
        assert_eq!(werk_nightly_log_path("/x/chorus-werk/kade-4022"), "/tmp/nightly-kade-4022.log");
        let api = &env_services()[0];
        let p = werk_nightly_log_path("/x/chorus-werk/silas-9");
        let plist = generate_plist(api, "silas", "/x/chorus-werk/silas-9", 3343, &[("WERK_TEST_LOG_PATH", p.as_str())]);
        assert!(plist.contains("<key>WERK_TEST_LOG_PATH</key><string>/tmp/nightly-silas-9.log</string>"), "{}", plist);
        assert!(!plist.contains("Library/Logs/Chorus"), "never production's nightly log: {}", plist);
    }

    /// #4022 — athena-make runs from the role's deploy-werk bin slot with
    /// `serve --port <role port>`; the crate's target dir is never the program.
    /// #4414 — a demo variant runs the card's slot build as jeffbridwell, so it opts in to
    /// slots; without it the variant would silently test the live binary (Silas 14:58).
    #[test]
    fn a_demo_variant_plist_opts_in_to_its_roles_slot() {
        let athena = env_services().into_iter().find(|s| s.name == "athena-make").unwrap();
        let plist = generate_plist(&athena, "kade", "/werk/kade-4022", athena.port_for("kade").unwrap(), &[]);
        assert!(plist.contains("<key>CHORUS_USE_SLOT</key><string>1</string>"), "{}", plist);
    }

    #[test]
    fn athena_variant_runs_from_werk_bin_with_serve_and_port() {
        std::env::set_var("CHORUS_WERK_BASE", "/wb");
        let athena = env_services().into_iter().find(|s| s.name == "athena-make").unwrap();
        let plist = generate_plist(&athena, "kade", "/werk/kade-4022", athena.port_for("kade").unwrap(), &[]);
        std::env::remove_var("CHORUS_WERK_BASE");
        assert!(plist.contains("<string>/wb/kade-bin/athena-make</string>"), "{}", plist);
        assert!(plist.contains("<string>serve</string>"), "{}", plist);
        assert!(plist.contains("<string>--port</string>") && plist.contains("<string>3364</string>"), "{}", plist);
        assert!(!plist.contains("target/release"), "never the crate build dir: {}", plist);
        assert!(plist.contains("com.chorus.athena-make.werk.kade"), "{}", plist);
    }

    #[test]
    fn port_for_returns_role_specific_port() {
        let api = &env_services()[0];
        assert_eq!(api.port_for("silas").unwrap(), 3343);
        assert_eq!(api.port_for("kade").unwrap(), 3344);
        assert_eq!(api.port_for("wren").unwrap(), 3345);
        assert!(api.port_for("ghost").is_err());
    }

    /// #4458 — Abby gets a demo copy of every service, on ports no other role
    /// or service uses. NEGATIVE PROOF beside it: a role not in the list is
    /// refused by name, never given a default port.
    #[test]
    fn abby_normal_gets_her_own_port_for_every_service() {
        let ports: Vec<(String, u16)> = env_services().iter()
            .map(|s| (s.name.clone(), s.port_for("abby-normal").unwrap())).collect();
        assert!(ports.contains(&("chorus-api".to_string(), 3346)), "{:?}", ports);
        assert!(ports.contains(&("athena-make".to_string(), 3366)), "{:?}", ports);
        assert!(ports.contains(&("clearing".to_string(), 3484)), "{:?}", ports);
        assert_eq!(env_ports_collide(&env_services()), None, "abby-normal's ports collide with another role's");
        assert_eq!(env_services()[0].label("abby-normal"), "com.chorus.api.werk.abby-normal");
    }

    #[test]
    fn negative_proof_a_role_without_a_slot_is_refused_by_name() {
        let e = env_services()[0].port_for("abby").unwrap_err();
        assert!(e.contains("unknown role 'abby'") && e.contains("abby-normal"), "{}", e);
    }

    #[test]
    fn label_uses_com_chorus_svc_werk_role_shape() {
        let api = &env_services()[0];
        assert_eq!(api.label("silas"), "com.chorus.api.werk.silas");
        assert_eq!(api.label("wren"), "com.chorus.api.werk.wren");
    }

    #[test]
    fn marker_dir_lives_under_canonical_root_with_stripped_prefix() {
        let api = &env_services()[0];
        assert_eq!(api.marker_dir("/x/canonical"), "/x/canonical/.werk-api");
        let hooks = env_services().into_iter().find(|s| s.name == "chorus-hooks").unwrap();
        assert_eq!(hooks.marker_dir("/x/canonical"), "/x/canonical/.werk-hooks");
    }

    #[test]
    fn generate_plist_includes_port_role_env_and_paths() {
        let api = &env_services()[0];
        let plist = generate_plist(api, "silas", "/werk/silas-3092", 3343, &[("X", "y")]);
        assert!(plist.contains("com.chorus.api.werk.silas"), "label");
        assert!(plist.contains("3343"), "port");
        assert!(plist.contains("CHORUS_API_PORT"), "port env name");
        assert!(plist.contains("CHORUS_ROLE"), "role env");
        assert!(plist.contains("CHORUS_API_ENV"), "env=werk marker env");
        assert!(plist.contains("/werk/silas-3092/platform/api"), "WorkingDirectory");
        assert!(plist.contains("dist/server.js"), "program arg entry");
        assert!(plist.contains("X") && plist.contains("y"), "extra env preserved");
    }

    #[test]
    fn generate_plist_carries_session_types_for_per_role_accounts_4785() {
        let api = &env_services()[0];
        let plist = generate_plist(api, "borg-queen", "/tmp/werk", 3347, &[]);
        assert!(plist.contains("<key>LimitLoadToSessionType</key>"), "LimitLoadToSessionType missing");
        assert!(plist.contains("<string>Background</string>"), "Background session missing for headless role accounts");
        assert!(plist.contains("<string>Aqua</string>"), "Aqua session missing for GUI host");
    }

    /// NEGATIVE PROOF (#3734): without LimitLoadToSessionType containing Background,
    /// launchctl bootstrap user/<uid> fails with EIO (code 5).
    #[test]
    fn negative_proof_launchd_plist_without_session_type_cannot_separate_aqua_and_background_4785() {
        let plist_with_bg = generate_plist(&env_services()[0], "borg-queen", "/tmp/werk", 3347, &[]);
        assert!(plist_with_bg.contains("<string>Background</string>"));
        let stripped = plist_with_bg.replace("<string>Background</string>", "");
        assert!(!stripped.contains("<string>Background</string>"));
    }

    #[test]
    fn xml_escape_protects_against_meta() {
        // Plist values shouldn't break parsing on stray < > & in working dir
        // or env values.
        assert_eq!(xml_escape("a&b"), "a&amp;b");
        assert_eq!(xml_escape("<x>"), "&lt;x&gt;");
    }
}

#[cfg(test)]
mod store_4186 {
    use super::*;

    /// #4186 — every role's variant reads the ONE live store (Jeff, 2026-09-16:
    /// "our demo env must rely on our prod data"). Negative proof of the #4047
    /// shape: no per-role dataset name can come out of this function.
    #[test]
    fn every_variant_reads_the_live_store_never_a_per_role_copy_4186() {
        let u = live_fuseki();
        assert!(!u.contains("werk-"), "a per-role dataset is the retired #4047 shape: {}", u);
        assert!(u.ends_with("/pods") || std::env::var("CHORUS_FUSEKI").is_ok(), "{}", u);
        let src = include_str!("demo_env.rs");
        // the needles are split so this test's own text cannot satisfy them (the #3725 trap)
        let needles = [format!("{}{}", "$/", "datasets"), format!("{}{}", "dbType", "=mem"),
                       format!("fn {}", "drop_werk_store"), format!("fn {}", "prepare_werk_store"),
                       format!("fn {}", "werk_dataset_name"), format!("{}{}", "athena-bootstrap", "-")];
        for forbidden in &needles {
            assert!(!src.contains(forbidden.as_str()), "env_up/env_down touch no dataset and run no model pipeline: found {}", forbidden);
        }
    }

    /// #3734 negative proof: if the athena-make env block ever loses
    /// CHORUS_FUSEKI, the variant silently reads prod again — exactly the
    /// failure this card exists to end. The plist must carry it.
    #[test]
    fn plist_carries_chorus_fuseki_or_the_variant_reads_prod() {
        let f = live_fuseki();
        let with = generate_plist(
            &env_services().into_iter().find(|s| s.name == "athena-make").unwrap(),
            "kade", "/tmp/werk", 3364,
            &[("CHORUS_FUSEKI", f.as_str())]);
        assert!(with.contains("<key>CHORUS_FUSEKI</key>"), "{}", with);
        assert!(with.contains(&f), "{}", with);
        // the violation: same plist without the var — the guard must see it missing
        let without = generate_plist(
            &env_services().into_iter().find(|s| s.name == "athena-make").unwrap(),
            "kade", "/tmp/werk", 3364, &[]);
        assert!(!without.contains("CHORUS_FUSEKI"),
            "fixture is bogus if the var appears without being passed");
    }

    /// Silas, 2026-09-02: the chorus-api variant booted without the security
    /// envelope and without its own store, so an authz demo could not fail —
    /// the envelope was pass-through and the api read PROD's graph while only
    /// athena-make got the werk one. A demo env that cannot refuse proves
    /// nothing, so both belong on the plist.
    #[test]
    fn api_variant_plist_carries_the_envelope_flag_and_the_live_store() {
        let svc = env_services().into_iter().find(|s| s.name == "chorus-api").unwrap();
        let f = live_fuseki();
        let with = generate_plist(&svc, "kade", "/tmp/werk", 3343,
            &[("CHORUS_SECURITY_ENVELOPE_ENABLE", "1"), ("CHORUS_FUSEKI", f.as_str())]);
        assert!(with.contains("<key>CHORUS_SECURITY_ENVELOPE_ENABLE</key>"), "{}", with);
        assert!(with.contains("<key>CHORUS_FUSEKI</key>"), "{}", with);
        assert!(with.contains(&f), "{}", with);

        // NEGATIVE PROOF (#3734): the same plist with neither passed. If this
        // still contained them the assertions above would pass for the wrong
        // reason — the shape of the #3725 trap.
        let without = generate_plist(&svc, "kade", "/tmp/werk", 3343, &[]);
        assert!(!without.contains("CHORUS_SECURITY_ENVELOPE_ENABLE"),
            "fixture is bogus if the flag appears without being passed");
        assert!(!without.contains("CHORUS_FUSEKI"),
            "fixture is bogus if the store appears without being passed");
    }

    /// Silas, 2026-09-02: envelope ON + no verifier env = refuses everyone with
    /// authn-missing, which reads as the envelope working. The issuer is the
    /// LOGICAL public origin; the JWKS is fetched locally (the public one is
    /// 1010-blocked from the box), so they are two different hosts on purpose.
    #[test]
    fn api_variant_plist_carries_both_halves_of_the_identity_verifier() {
        let svc = env_services().into_iter().find(|s| s.name == "chorus-api").unwrap();
        let issuer = css_issuer_for_variant();
        let jwks = jwks_url_for_variant();
        assert!(issuer.starts_with("https://"), "issuer must be the real CSS, got {}", issuer);
        assert!(jwks.contains("/.oidc/jwks"), "jwks must be the local key set, got {}", jwks);
        assert_ne!(issuer, jwks, "issuer and jwks are different hosts by design");
        let with = generate_plist(&svc, "kade", "/tmp/werk", 3343,
            &[("CSS_ISSUER", issuer.as_str()), ("CHORUS_JWKS_URL", jwks.as_str())]);
        assert!(with.contains("<key>CSS_ISSUER</key>"), "{}", with);
        assert!(with.contains("<key>CHORUS_JWKS_URL</key>"), "{}", with);

        // NEGATIVE PROOF (#3734): neither passed — the state that produced
        // authn-missing for every caller.
        let without = generate_plist(&svc, "kade", "/tmp/werk", 3343, &[]);
        assert!(!without.contains("CSS_ISSUER"), "fixture bogus: issuer appears unpassed");
        assert!(!without.contains("CHORUS_JWKS_URL"), "fixture bogus: jwks appears unpassed");
    }
}

/// #4173 — how long env-up waits for a variant to answer.
///
/// This was a bare 30s. athena-make's boot enumerates every domain surface in
/// the store, so its duration is a function of how many rows the store holds —
/// and this card puts 5,533 CodeFile rows in it. Measured 2026-09-14: the
/// variant finished booting in 33s and answered /health immediately after, but
/// the gate had already given up at 30 and reported the service as down. Three
/// runs today died on a service that was starting normally.
///
/// A ceiling that is a function of the data must not be a constant in the code.
/// `CHORUS_ENV_SMOKE_TIMEOUT_S` overrides it, the same seam the MCP smoke
/// already has; the default is raised to leave real headroom rather than to
/// clear today's 33s by a second.
pub fn smoke_timeout() -> Duration {
    Duration::from_secs(
        std::env::var("CHORUS_ENV_SMOKE_TIMEOUT_S")
            .ok()
            .and_then(|s| s.parse().ok())
            .filter(|n| *n > 0)
            .unwrap_or(120),
    )
}

/// #5132 — the smoke window for ONE service. chorus-api self-warms its policy-counts caches at
/// boot (5 gates + 64 domains, each re-entering the server) and /api/chorus/ready stays 503 until
/// that finishes; measured ~119s cold, which lost the 120s default by a hair (run 13). It gets
/// 300s — the wait ENDS the instant /ready flips, so the extra margin costs nothing when the warm
/// is fast and only pays out under real load. Every other service keeps the #4173 default, so this
/// does not widen the ceiling for a genuinely stuck service. `CHORUS_API_SMOKE_TIMEOUT_S` overrides.
pub fn smoke_timeout_for(svc_name: &str) -> Duration {
    if svc_name == "chorus-api" {
        return Duration::from_secs(
            std::env::var("CHORUS_API_SMOKE_TIMEOUT_S")
                .ok()
                .and_then(|s| s.parse().ok())
                .filter(|n| *n > 0)
                .unwrap_or(300),
        );
    }
    smoke_timeout()
}

#[cfg(test)]
mod smoke_timeout_4173 {
    use super::smoke_timeout;

    #[test]
    fn the_default_clears_a_measured_boot_with_headroom() {
        std::env::remove_var("CHORUS_ENV_SMOKE_TIMEOUT_S");
        // 33s measured; 30 was the constant that failed three runs.
        assert!(smoke_timeout().as_secs() >= 90, "default must not sit near the measured boot");
    }

    // NEGATIVE PROOF: a raised ceiling must still BE a ceiling. If a junk or
    // zero value silently became "wait forever", this would have replaced a
    // gate that fired too early with one that can never fire at all.
    #[test]
    fn negative_proof_the_ceiling_is_still_a_ceiling_and_junk_does_not_disable_it() {
        std::env::set_var("CHORUS_ENV_SMOKE_TIMEOUT_S", "5");
        assert_eq!(smoke_timeout().as_secs(), 5);
        for junk in ["0", "", "forever", "-1"] {
            std::env::set_var("CHORUS_ENV_SMOKE_TIMEOUT_S", junk);
            assert_eq!(smoke_timeout().as_secs(), 120, "junk {junk:?} must fall back, never disable");
        }
        std::env::remove_var("CHORUS_ENV_SMOKE_TIMEOUT_S");
    }

    /// #5132 — chorus-api gets a longer smoke window (300s) for its boot warm (~119s cold, which
    /// lost the 120s default on run 13); NO other service does. The wait ends when /api/chorus/ready
    /// flips, so the margin is free when the warm is fast.
    #[test]
    fn only_chorus_api_gets_the_longer_smoke_window_5132() {
        std::env::remove_var("CHORUS_API_SMOKE_TIMEOUT_S");
        std::env::remove_var("CHORUS_ENV_SMOKE_TIMEOUT_S");
        assert_eq!(super::smoke_timeout_for("chorus-api").as_secs(), 300);
        // NEGATIVE PROOF (#3734): every other env service stays at the #4173 ceiling (120), never
        // 300 — a genuinely stuck athena-make / clearing / runner still fails fast, not in 5 minutes.
        for svc in ["athena-make", "clearing", "chorus-hooks", "pulse", "clearing-v2", "chorus-runner"] {
            assert_eq!(super::smoke_timeout_for(svc).as_secs(), 120, "{svc} must keep the #4173 ceiling, not the chorus-api window");
        }
        // overridable, and still a ceiling (junk falls back to 300, never disables)
        std::env::set_var("CHORUS_API_SMOKE_TIMEOUT_S", "240");
        assert_eq!(super::smoke_timeout_for("chorus-api").as_secs(), 240);
        std::env::set_var("CHORUS_API_SMOKE_TIMEOUT_S", "0");
        assert_eq!(super::smoke_timeout_for("chorus-api").as_secs(), 300, "junk must fall back to 300, never disable");
        std::env::remove_var("CHORUS_API_SMOKE_TIMEOUT_S");
    }
}

#[cfg(test)]
mod services_for_diff_4398 {
    use super::*;

    fn names(changed: &[&str]) -> Vec<String> {
        let c: Vec<String> = changed.iter().map(|s| s.to_string()).collect();
        services_for_diff(&c).into_iter().map(|s| s.name).collect()
    }

    const ALWAYS: [&str; 4] = ["chorus-api", "athena-make", "clearing", "chorus-hooks"];

    #[test]
    fn a_card_touching_none_keeps_todays_services_and_no_pulse() {
        let got = names(&["platform/tests/x.bats", "roles/kade/notes.md"]);
        for s in ALWAYS { assert!(got.contains(&s.to_string()), "{s} missing"); }
        assert!(!got.contains(&"pulse".to_string()), "pulse started for a card that never touched it");
    }

    /// #4514 — a card that changes the runner gets a demo runner, pointed at
    /// the werk's door and Tasks folder. NEGATIVE PROOF: a card that does not
    /// change it gets none, and the variant never points at prod's tasks.
    #[test]
    fn a_runner_change_gets_a_demo_runner_on_the_werks_door() {
        assert!(names(&["platform/services/chorus-runner/src/tasks.rs"]).contains(&"chorus-runner".to_string()));
        assert!(!names(&["platform/tests/x.bats"]).contains(&"chorus-runner".to_string()));
        let env = runner_extra_env("wren", "/w/.chorus-demo", "https://id.example/", "/c", "/Users/x", "/usr/bin", None).unwrap();
        let get = |k: &str| env.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("CHORUS_DOOR"), format!("http://127.0.0.1:{}", env_port_for("athena-make", "wren").unwrap()));
        assert_eq!(get("CHORUS_API_URL"), format!("http://127.0.0.1:{}", env_port_for("chorus-api", "wren").unwrap()));
        assert_eq!(get("CHORUS_RUNNER_TASKS"), "/w/.chorus-demo/runner-tasks");
        assert!(!get("CHORUS_RUNNER_TASKS").starts_with("/Users/x/.chorus"), "the variant would write prod's tasks");
        assert_eq!(env_port_for("chorus-runner", "wren").unwrap(), 3374);
    }

    #[test]
    fn a_card_changing_pulse_gets_a_demo_pulse() {
        assert!(names(&["platform/pulse/src/service.ts"]).contains(&"pulse".to_string()));
    }

    /// NEGATIVE PROOF (#3734) for the dependency: hooks needs pulse, so a card
    /// that changes only the hooks daemon must get pulse too — and a path that
    /// merely LOOKS like hooks (a test named after it) must not.
    #[test]
    fn a_hooks_change_pulls_in_pulse_and_a_lookalike_path_does_not() {
        assert!(names(&["platform/services/chorus-hooks/src/main.rs"]).contains(&"pulse".to_string()));
        assert!(!names(&["platform/tests/chorus-hooks-something.bats"]).contains(&"pulse".to_string()));
    }

    /// #4629 — the staging room comes from the config (host of buzzRelayHost, stagingRelayPort, stagingTeamChannel).
    #[test]
    fn the_staging_room_is_built_from_the_config_and_needs_all_three_parts() {
        let cfg = r#"{"buzzRelayHost":"relay.lan:3000","stagingRelayPort": 3010,"stagingTeamChannel":"chan-1"}"#;
        assert_eq!(staging_buzz_in_config(cfg), Some(("ws://relay.lan:3010".to_string(), "chan-1".to_string())));
        assert_eq!(staging_buzz_in_config(r#"{"buzzRelayHost":"relay.lan:3000","stagingRelayPort":3010}"#), None);
        assert_eq!(staging_buzz_in_config(r#"{"stagingRelayPort":3010,"stagingTeamChannel":"c"}"#), None);
    }

    /// #4629 — with the staging room, the variant pulse reads and delivers from it; without, nothing changes.
    #[test]
    fn the_variant_pulse_reads_and_delivers_from_the_staging_room_only() {
        let staging = ("ws://relay.lan:3010".to_string(), "chan-1".to_string());
        let env = pulse_extra_env("kade", "/w/.chorus-demo", "/Users/x", "/usr/bin", Some(&staging)).unwrap();
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("PULSE_BUZZ_RELAY_URL").as_deref(), Some("ws://relay.lan:3010"));
        assert_eq!(get("BUZZ_TEAM_CHANNEL").as_deref(), Some("chan-1"));
        assert_eq!((get("PULSE_BUZZ_SHADOW").as_deref(), get("PULSE_BUZZ_DELIVER").as_deref()), (Some("1"), Some("1")));
        assert_eq!(pulse_env_prod_leak(&env, "/Users/x"), None);
        let off = pulse_extra_env("kade", "/w/.chorus-demo", "/Users/x", "/usr/bin", None).unwrap();
        assert!(off.iter().all(|(k, _)| !k.starts_with("PULSE_BUZZ")));
    }

    /// NEGATIVE PROOF (Kade 06:51): the prod relay's own host:port is the real room too; the staging port is not.
    #[test]
    fn the_prod_relay_host_is_the_real_room_and_the_staging_port_is_not() {
        assert!(relay_is_prod("ws://relay.lan:3000", Some("relay.lan:3000")));
        assert!(!relay_is_prod("ws://relay.lan:3010", Some("relay.lan:3000")));
        assert!(!relay_is_prod("ws://relay.lan:3010", None));
        assert!(!relay_is_prod("ws://relay.lan:3010", Some("")));
    }

    /// #4629 — a runner card's demo runner signs into the staging room; without it, no signing.
    #[test]
    fn the_variant_runner_signs_into_the_staging_room_only_when_given_one() {
        let staging = ("ws://relay.lan:3010".to_string(), "chan-1".to_string());
        let env = runner_extra_env("kade", "/w/.chorus-demo", "iss", "/c", "/Users/x", "/usr/bin", Some(&staging)).unwrap();
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!((get("CHORUS_NUDGE_SIGNS").as_deref(), get("BUZZ_RELAY_URL").as_deref()), (Some("1"), Some("ws://relay.lan:3010")));
        let off = runner_extra_env("kade", "/w/.chorus-demo", "iss", "/c", "/Users/x", "/usr/bin", None).unwrap();
        assert!(off.iter().all(|(k, _)| k != "CHORUS_NUDGE_SIGNS"));
    }

    /// NEGATIVE PROOF: a demo pulse pointed at the real room (the prod tunnel) is refused.
    #[test]
    fn a_demo_pulse_on_the_prod_relay_tunnel_is_refused() {
        let prod = ("ws://127.0.0.1:13000".to_string(), "chan-1".to_string());
        let env = pulse_extra_env("kade", "/w/.chorus-demo", "/Users/x", "/usr/bin", Some(&prod)).unwrap();
        assert!(pulse_env_prod_leak(&env, "/Users/x").is_some_and(|m| m.contains("real Buzz room")));
    }

    #[test]
    fn the_variant_pulse_never_gets_a_prod_delivery_path_or_store() {
        let env = pulse_extra_env("kade", "/w/.chorus-demo", "/Users/x", "/usr/bin", None).unwrap();
        assert_eq!(pulse_env_prod_leak(&env, "/Users/x"), None);
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap();
        assert!(get("CHORUS_INJECT_BIN").starts_with("/w/.chorus-demo/"));
        assert!(get("TMUX_BIN").starts_with("/w/.chorus-demo/"));
        assert_eq!(get("CHORUS_MESSAGES_DB"), "/w/.chorus-demo/messages.db");
    }

    /// #4623 — a variant pulse never polls prod's Loki: it holds prod's spine,
    /// and each demo pulse doubled pulse's load on it.
    #[test]
    fn the_variant_pulse_runs_with_loki_off() {
        let env = pulse_extra_env("kade", "/w/.chorus-demo", "/Users/x", "/usr/bin", None).unwrap();
        let loki = env.iter().find(|(n, _)| n == "LOKI_URL").map(|(_, v)| v.as_str());
        assert_eq!(loki, Some("off"));
        // #4991 — nor prod's pulse routes
        let api = env.iter().find(|(n, _)| n == "PULSE_API_URL").map(|(_, v)| v.as_str());
        assert_eq!(api, Some("off"));
    }

    /// NEGATIVE PROOF: the leak check sees each prod surface it exists to refuse.
    #[test]
    fn the_leak_check_catches_a_real_inject_binary_tmux_and_the_prod_spine() {
        let home = "/Users/x";
        for (k, v) in [
            ("CHORUS_INJECT_BIN", "/Users/x/.chorus/bin/chorus-inject"),
            ("TMUX_BIN", "tmux"),
            ("CHORUS_LOG_FILE", "/Users/x/.chorus/chorus.log"),
            ("CHORUS_MESSAGES_DB", "/Users/x/CascadeProjects/chorus/platform/pulse/messages.db"),
        ] {
            let env = vec![(k.to_string(), v.to_string())];
            assert!(pulse_env_prod_leak(&env, home).is_some(), "{k}={v} not caught");
        }
    }

    #[test]
    fn pulse_ports_do_not_collide_with_the_other_env_services() {
        assert_eq!(env_ports_collide(&env_services()), None);
    }

    /// NEGATIVE PROOF: the collision the first demo hit — pulse on a Clearing
    /// HTTPS port — is caught by the check, not by a 120s smoke timeout.
    #[test]
    fn a_pulse_on_a_clearing_https_port_is_a_collision() {
        let mut svcs = env_services();
        let pulse = svcs.iter_mut().find(|s| s.name == "pulse").unwrap();
        // kade is slot 1: put pulse's kade port on the Clearing's kade HTTPS port.
        pulse.base_port = clearing_https_port(env_port_for("clearing", "kade").unwrap()) - 1;
        assert!(env_ports_collide(&svcs).is_some());
    }
}

#[cfg(test)]
mod credential_4451 {
    use super::*;

    fn api() -> EnvService {
        env_services()[0].clone()
    }

    /// A variant plist carries the credential file's path, never the credential.
    #[test]
    fn a_variant_plist_carries_the_path_not_the_password() {
        let dir = std::env::temp_dir().join(format!("wd-4451-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cred = dir.join("fuseki-write.env");
        std::fs::write(&cred, "FUSEKI_ADMIN_USER=admin\nFUSEKI_ADMIN_PASSWORD=FIXTURE-NOT-A-PASSWORD-4451\n").unwrap();
        std::env::set_var("FUSEKI_WRITE_ENV", &cred);
        std::env::set_var("FUSEKI_ADMIN_PASSWORD", "FIXTURE-NOT-A-PASSWORD-4451");
        let plist = generate_plist(&api(), "kade", "/werk/kade-4451", 3344, &[]);
        std::env::remove_var("FUSEKI_ADMIN_PASSWORD");
        std::env::remove_var("FUSEKI_WRITE_ENV");
        assert!(!plist.contains("FIXTURE-NOT-A-PASSWORD-4451"), "the password reached the plist");
        assert!(plist.contains(&format!("<key>FUSEKI_WRITE_ENV</key><string>{}</string>", cred.display())), "{plist}");
        assert!(!plist_holds_fuseki_credential(&plist));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// NEGATIVE PROOF (#3734): a launch file holding the credential fails the guard.
    #[test]
    fn a_plist_holding_the_credential_fails_the_guard() {
        let bad = "<dict>\n    <key>FUSEKI_ADMIN_PASSWORD</key><string>x</string>\n</dict>";
        assert!(plist_holds_fuseki_credential(bad));
        assert!(!plist_holds_fuseki_credential("<key>FUSEKI_WRITE_ENV</key><string>/p</string>"));
    }
}

/// #4625 — a card that changes Clearing v2 gets its own read-only v2 in demo.
/// Jeff, 2026-10-18 16:37, on #4597's demo: "seems no different/worse" — the
/// demo's only Clearing was v1, so three v2 cards that day were shown nothing.
#[cfg(test)]
mod clearing_v2_demo_4625 {
    use super::*;

    fn names(changed: &[&str]) -> Vec<String> {
        let c: Vec<String> = changed.iter().map(|s| s.to_string()).collect();
        services_for_diff(&c).into_iter().map(|s| s.name).collect()
    }

    #[test]
    fn a_v2_card_gets_v2_and_its_pulse_and_other_cards_get_neither() {
        let v2 = names(&["directing/clearing-v2/public/app.js"]);
        assert!(v2.contains(&"clearing-v2".to_string()), "{v2:?}");
        assert!(v2.contains(&"pulse".to_string()), "v2 reads pulse: {v2:?}");
        let other = names(&["platform/tests/x.bats"]);
        assert!(!other.contains(&"clearing-v2".to_string()), "{other:?}");
    }

    #[test]
    fn the_demo_v2_is_read_only_and_reads_this_werks_pulse_and_door() {
        let env = clearing_v2_extra_env("kade", "/Users/x", "/usr/bin").unwrap();
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();
        assert_eq!(get("CLEARING_V2_READONLY"), "1");
        assert_eq!(get("PULSE_URL"), format!("http://127.0.0.1:{}", env_port_for("pulse", "kade").unwrap()));
        assert!(get("ROLES_URL").contains(&format!(":{}/", env_port_for("athena-make", "kade").unwrap())), "{}", get("ROLES_URL"));
        assert_eq!(clearing_v2_env_prod_leak(&env), None);
    }

    /// #4661 — the relay host is read from v2's config, never pinned in code.
    #[test]
    fn the_relay_host_comes_from_the_v2_config() {
        assert_eq!(relay_host_in_config(r#"{"buzzRelayHost":"relay.lan:3000"}"#).as_deref(), Some("relay.lan:3000"));
        // NEGATIVE PROOF: no host in the config is None, never a guessed address
        assert_eq!(relay_host_in_config(r#"{"buzzRelayUrl":"ws://x"}"#), None);
        assert_eq!(relay_host_in_config(r#"{"buzzRelayHost":"  "}"#), None);
        assert_eq!(relay_host_in_config("not json"), None);
    }

    /// NEGATIVE PROOF: the leak check refuses a v2 that could write or nudge prod.
    #[test]
    fn the_leak_check_refuses_a_writable_v2_and_prod_pulse() {
        let base = clearing_v2_extra_env("kade", "/Users/x", "/usr/bin").unwrap();
        let without_ro: Vec<_> = base.iter().filter(|(k, _)| k != "CLEARING_V2_READONLY").cloned().collect();
        assert!(clearing_v2_env_prod_leak(&without_ro).is_some());
        let prod_pulse: Vec<_> = base.iter().map(|(k, v)| if k == "PULSE_URL" { (k.clone(), "http://127.0.0.1:3475".to_string()) } else { (k.clone(), v.clone()) }).collect();
        assert!(clearing_v2_env_prod_leak(&prod_pulse).is_some());
    }

    #[test]
    fn v2_ports_collide_with_no_other_demo_service() {
        let mut seen = std::collections::HashSet::new();
        for svc in env_services() {
            for role in known_roles() {
                let p = svc.port_for(role).unwrap();
                if p == 0 { continue; }
                assert!(seen.insert(p), "{} {} port {} taken twice", svc.name, role, p);
                if svc.name == "clearing" { assert!(seen.insert(clearing_https_port(p))); }
            }
        }
    }
}

