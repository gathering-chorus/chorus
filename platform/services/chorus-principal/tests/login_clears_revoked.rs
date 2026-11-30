// @test-type: integration — runs the built binary's establish and seen with a stub door and spine; no network
// @domain: identity
// @card: #5055
// @owner: kade
//! #5055 AC3 — after a good login the revoked mark in the role account's own
//! identity folder is gone and the next prompt is accepted. On 2026-11-29 the mark
//! sat in /Users/chorus-wren/.chorus/identity/wren/revoked while `start_role` cleared
//! only the launcher's copy, so `chorus-principal login wren` could never lift it.
//!
//! NEGATIVE PROOF (#3734): with the clear in `establish` removed the mark remains and
//! both clearing cases go red; with the row check before the clear removed (Silas's
//! review), a principal whose kind changed to person but kept its hostAccount clears
//! the mark and the two "stays" cases go red.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn me() -> String {
    String::from_utf8_lossy(&Command::new("id").arg("-un").output().unwrap().stdout).trim().to_string()
}

/// A home for fixture role `fx` already marked revoked, with a stub door (curl) and spine.
fn world(tag: &str, resumed: bool, kind: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!("login-clears-5055-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    let id = home.join("identity/fx");
    fs::create_dir_all(&id).unwrap();
    fs::write(id.join("revoked"), "fx's Principal row has no principalKind (agent | service | person); nothing was decided").unwrap();
    let log = home.join("chorus-log");
    fs::write(&log, format!("#!/bin/bash\necho \"$*\" >> '{}'\n", home.join("spine.log").display())).unwrap();
    let curl = home.join("curl");
    fs::write(&curl, format!(r#"#!/bin/bash
url="${{@: -1}}"; w=0; for a in "$@"; do [ "$a" = "-w" ] && w=1; done
case "$url" in
  */identity/principals/fx) body='{{"kind":"Principal","id":"chorus:fx","data":{{"name":"principal-fx","principalKind":"{kind}","hostAccount":"{me}"}}}}' ;;
  */security/permissions*) body='{{"data":[]}}' ;;
  *) body='{{}}' ;;
esac
if [ $w = 1 ]; then printf '%s\n200' "$body"; else printf '%s' "$body"; fi
"#, me = me(), kind = kind)).unwrap();
    let token = home.join("token");
    // a token whose claims name fx and expire in 2100
    fs::write(&token, "#!/bin/bash\necho e30.eyJ3ZWJpZCI6Imh0dHA6Ly9sb2NhbGhvc3Q6MzAwMS9meC9wcm9maWxlL2NhcmQjbWUiLCJleHAiOjQxMDI0NDQ4MDAsImp0aSI6InQ1MDU1In0.sig\n").unwrap();
    for f in [&log, &curl, &token] { Command::new("chmod").args(["+x", f.to_str().unwrap()]).status().unwrap(); }
    if resumed {
        fs::write(id.join("login.json"), r#"{"state":"recorded","session":"fx-s1-1a1","pid":null,"at":"2026-11-29T13:00:00Z"}"#).unwrap();
        fs::write(id.join("session.row.json"), r#"{"name":"fx-s1-1a1","sessionState":"open","actsAs":"fx"}"#).unwrap();
    }
    home
}

fn principal(home: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_chorus-principal"));
    c.args(args)
        .env("HOME", home).env("CHORUS_IDENTITY_DIR", home.join("identity"))
        .env("CHORUS_SESSIONS_DIR", home.join("sessions")).env("CHORUS_LOG_BIN", home.join("chorus-log"))
        .env("AWAKE_CURL", home.join("curl")).env("CHORUS_TOKEN_BIN", home.join("token")).env("CHORUS_API_URL", "http://door.invalid")
        .env("AWAKE_SEEN_SYNC", "0").env("AWAKE_RELAY_PROJECT", "none").env("TMUX_BIN", "/usr/bin/false")
        .env_remove("CHORUS_ROLE").env_remove("TMUX_PANE").env_remove("CHORUS_TRACE_ID");
    c
}

fn login_then_prompt(tag: &str, resumed: bool) {
    let home = world(tag, resumed, "agent");
    let o = principal(&home, &["establish", "fx"]).stdin(Stdio::null()).output().unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(0), "{tag}: the login succeeds: {err}");
    assert!(err.contains("establish: fx  session"), "{tag}: a session was recorded: {err}");
    assert!(!home.join("identity/fx/revoked").exists(), "{tag}: a good login must clear the role's own revoked mark");
    let mut seen = principal(&home, &["seen", "fx"]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    seen.stdin.take().unwrap().write_all(br#"{"prompt":"hello?"}"#).unwrap();
    assert_eq!(seen.wait().unwrap().code(), Some(0), "{tag}: the next prompt is accepted");
}

#[test]
fn a_fresh_login_clears_the_revoked_mark() { login_then_prompt("fresh", false); }

#[test]
fn a_resumed_login_clears_the_revoked_mark() { login_then_prompt("resumed", true); }

/// The guard the clear lifts: with the mark present and no login, the prompt is refused.
#[test]
fn without_a_login_the_mark_still_stops_the_prompt() {
    let home = world("no-login", true, "agent");
    let mut seen = principal(&home, &["seen", "fx"]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    seen.stdin.take().unwrap().write_all(br#"{"prompt":"hello?"}"#).unwrap();
    assert_eq!(seen.wait().unwrap().code(), Some(2));
    assert!(home.join("identity/fx/revoked").exists());
}

/// Silas's review: a principal that is no longer an agent (kind person, hostAccount still
/// bound) passes role_host_account and the token check, and a resumed login runs neither.
/// Whatever establish does with the session, the mark stays.
fn mark_stays(tag: &str, resumed: bool) {
    let home = world(tag, resumed, "person");
    let _ = principal(&home, &["establish", "fx"]).stdin(Stdio::null()).output().unwrap();
    assert!(home.join("identity/fx/revoked").exists(), "{tag}: a principal that may not log in must keep its revoked mark");
}

#[test]
fn a_fresh_login_of_a_principal_that_is_no_longer_an_agent_keeps_the_mark() { mark_stays("person-fresh", false); }

#[test]
fn a_resumed_login_of_a_principal_that_is_no_longer_an_agent_keeps_the_mark() { mark_stays("person-resumed", true); }
