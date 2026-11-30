// @test-type: integration — runs the built binary's `seen` with a stub door and spine; no network
// @domain: identity
// @card: #5055
// @owner: kade
//! #5055 AC2 — `revoked_now` given HTTP 200 with a body that is not this role's
//! Principal row (the Discovery index, an empty body, another role's row) decides
//! nothing: the turn runs, no session is closed, no revoked file is written. A real
//! Principal row that no longer lets the role log in still ends the session.
//! On 2026-11-29 08:03 the door answered 200 + Discovery and all five roles were
//! marked revoked from it.
//!
//! NEGATIVE PROOF (#3734): with the kind check in `revoked_now` removed, the
//! Discovery body writes the revoked file and `a_wrong_shaped_200_decides_nothing` goes red.
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

struct Turn { code: i32, revoked: bool, spine: String, calls: String }

/// One prompt through `seen fx`, with a recorded (open) login and a door that answers
/// `principal_body` with 200 for fx's Principal row.
fn turn(tag: &str, principal_body: &str) -> Turn {
    let home = std::env::temp_dir().join(format!("wrong-answer-5055-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    let id = home.join("identity/fx");
    fs::create_dir_all(&id).unwrap();
    fs::write(id.join("login.json"), r#"{"state":"recorded","session":"fx-s1-1a1","pid":null,"at":"2026-11-29T13:00:00Z"}"#).unwrap();
    fs::write(home.join("principal.json"), principal_body).unwrap();
    let (spine, calls) = (home.join("spine.log"), home.join("calls.log"));
    let log = home.join("chorus-log");
    fs::write(&log, format!("#!/bin/bash\necho \"$*\" >> '{}'\n", spine.display())).unwrap();
    let curl = home.join("curl");
    fs::write(&curl, format!(r#"#!/bin/bash
url="${{@: -1}}"; w=0; m=GET
for a in "$@"; do [ "$a" = "-w" ] && w=1; done
for ((i=1;i<=$#;i++)); do [ "${{!i}}" = "-X" ] && j=$((i+1)) && m="${{!j}}"; done
[ "$m" != GET ] && echo "$m $url $*" >> '{calls}'
case "$url" in
  */identity/principals/fx) body=$(cat '{principal}') ;;
  *) body='{{}}' ;;
esac
if [ $w = 1 ]; then printf '%s\n200' "$body"; else printf '%s' "$body"; fi
"#, calls = calls.display(), principal = home.join("principal.json").display())).unwrap();
    let token = home.join("token");
    fs::write(&token, "#!/bin/bash\nexit 1\n").unwrap();
    for f in [&log, &curl, &token] { Command::new("chmod").args(["+x", f.to_str().unwrap()]).status().unwrap(); }
    let mut child = Command::new(env!("CARGO_BIN_EXE_chorus-principal")).args(["seen", "fx"])
        .env("HOME", &home).env("CHORUS_IDENTITY_DIR", home.join("identity"))
        .env("CHORUS_SESSIONS_DIR", home.join("sessions")).env("CHORUS_LOG_BIN", &log)
        .env("AWAKE_CURL", &curl).env("CHORUS_TOKEN_BIN", &token).env("CHORUS_API_URL", "http://door.invalid")
        .env("AWAKE_SEEN_SYNC", "0").env("AWAKE_RELAY_PROJECT", "none").env("TMUX_BIN", "/usr/bin/false")
        .env_remove("CHORUS_ROLE").env_remove("TMUX_PANE").env_remove("CHORUS_TRACE_ID")
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn().unwrap();
    child.stdin.take().unwrap().write_all(br#"{"prompt":"hello"}"#).unwrap();
    let code = child.wait().unwrap().code().unwrap_or(-1);
    Turn { code, revoked: id.join("revoked").exists(), spine: read(&spine), calls: read(&calls) }
}

fn read(p: &Path) -> String { fs::read_to_string(p).unwrap_or_default() }

const DISCOVERY: &str = r#"{ "apiVersion": "v1", "service": "athena-make", "kind": "Discovery", "count": 1, "primitives": [{ "kind": "Principal", "collection": "/v1/identity/principals" }] }"#;

#[test]
fn a_wrong_shaped_200_decides_nothing() {
    let other = r#"{"kind":"Principal","id":"chorus:kade","data":{"principalKind":"service"}}"#;
    for (tag, body) in [("discovery", DISCOVERY), ("empty", ""), ("other-role", other)] {
        let t = turn(tag, body);
        assert_eq!(t.code, 0, "{tag}: the turn must run: {}", t.spine);
        assert!(!t.revoked, "{tag}: no revoked file may be written from an answer that is not fx's row");
        assert!(!t.spine.contains("session.revoked"), "{tag}: {}", t.spine);
        assert!(!t.calls.contains("closed"), "{tag}: no session closed: {}", t.calls);
    }
}

#[test]
fn a_real_principal_row_that_is_no_longer_an_agent_still_ends_the_session() {
    let t = turn("real-revoked", r#"{"kind":"Principal","id":"chorus:fx","self":"/v1/identity/principals/fx","data":{"principalKind":"service"}}"#);
    assert_eq!(t.code, 2, "a revoked principal's turn is stopped");
    assert!(t.revoked, "the revoked mark is written");
    assert!(t.spine.contains("session.revoked fx"), "{}", t.spine);
}

#[test]
fn a_real_agent_row_is_not_revoked() {
    let t = turn("real-agent", r#"{"kind":"Principal","id":"chorus:fx","data":{"principalKind":"agent","hostAccount":"nobody"}}"#);
    assert_eq!(t.code, 0);
    assert!(!t.revoked);
}

#[test]
fn the_row_check_reads_kind_and_id() {
    use chorus_principal::rows::is_principal_row;
    assert!(is_principal_row("fx", r#"{"kind":"Principal","id":"chorus:fx"}"#));
    assert!(!is_principal_row("fx", DISCOVERY));
    assert!(!is_principal_row("fx", ""));
    assert!(!is_principal_row("fx", r#"{"kind":"Principal","id":"chorus:kade"}"#));
    assert!(!is_principal_row("fx", r#"{"kind":"Session","id":"chorus:fx"}"#));
}
