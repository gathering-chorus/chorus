// @test-type: integration
// @domain: security
//! #5129 AC8 — Abby's and Borg Queen's tool calls answered 404 from 12-16 on: the HTTP runner
//! answers 404 to an Mcp-Session-Id it no longer holds (expired, or after a restart), and the stdio
//! forwarder only re-minted on 401/403. It now reopens the session once on a 404 and resends.
use chorus_runner::forward::{call_with, Forwarder};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("reinit-5129-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A stand-in runner. mode "restart": the first tools/call finds the runner restarted (every
/// session forgotten, 404); a fresh initialize then works. mode "always404": every tools/call
/// is 404, whatever the session. Logs every method with the session it carried.
fn stub(dir: &Path, mode: &str) -> (std::process::Child, u16) {
    let script = dir.join("stub.py");
    std::fs::write(&script, r#"
import http.server, json, os, sys, socketserver
D, MODE = sys.argv[1], sys.argv[2]
st = {'gen': 0, 'valid': set(), 'restarted': False}
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_POST(self):
        msg = json.loads(self.rfile.read(int(self.headers.get('Content-Length', 0))).decode())
        sid = self.headers.get('Mcp-Session-Id', '')
        with open(os.path.join(D, 'seen.log'), 'a') as f: f.write(msg.get('method', '') + ' ' + sid + '\n')
        m = msg.get('method')
        if m == 'initialize':
            st['gen'] += 1; new = 's-%d' % st['gen']; st['valid'].add(new)
            res = {'protocolVersion': '2025-06-18', 'capabilities': {}, 'serverInfo': {'name': 'stub', 'version': '1'}}
            body = json.dumps({'jsonrpc': '2.0', 'id': msg['id'], 'result': res})
            self.send_response(200); self.send_header('Content-Type', 'application/json'); self.send_header('Mcp-Session-Id', new); self.end_headers()
            self.wfile.write(body.encode()); return
        if 'id' not in msg:
            if MODE == 'notifyfail' and st['restarted']:
                self.send_response(500); self.end_headers(); return
            self.send_response(202); self.end_headers(); return
        if MODE in ('restart', 'notifyfail') and not st['restarted']:
            st['restarted'] = True; st['valid'].clear()
        if MODE == 'always404' or sid not in st['valid']:
            # The real runner: 422 to a request carrying no session, 404 to an unknown one.
            self.send_response(404 if (sid or MODE == 'always404') else 422); self.end_headers(); return
        body = json.dumps({'jsonrpc': '2.0', 'id': msg['id'], 'result': {'content': [{'type': 'text', 'text': 'ok'}]}})
        self.send_response(200); self.send_header('Content-Type', 'application/json'); self.end_headers()
        self.wfile.write(body.encode())
s = socketserver.TCPServer(('127.0.0.1', 0), H)
open(os.path.join(D, 'port'), 'w').write(str(s.server_address[1]))
s.serve_forever()
"#).unwrap();
    let child = Command::new("python3").arg(&script).arg(dir).arg(mode).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    for _ in 0..100 {
        if let Ok(p) = std::fs::read_to_string(dir.join("port")) {
            if let Ok(port) = p.trim().parse() { return (child, port); }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("stub runner never came up");
}

fn helper(dir: &Path) -> PathBuf {
    let h = dir.join("headers");
    std::fs::write(&h, "#!/bin/sh\necho '{\"Authorization\": \"Bearer t\"}'\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&h, std::fs::Permissions::from_mode(0o755)).unwrap();
    h
}

fn run(role: &str, mode: &str) -> (i32, String, Option<String>) {
    let d = tmp(&format!("{role}-{mode}"));
    let (mut s, port) = stub(&d, mode);
    let h = helper(&d);
    std::env::set_var("CHORUS_RUNNER_URL", format!("http://127.0.0.1:{port}/mcp"));
    std::env::set_var("CHORUS_MCP_HEADERS_BIN", &h);
    let (mut f, dir) = Forwarder::for_role(role, mode).unwrap();
    let code = call_with(&mut f, "task_status", &serde_json::json!({"id": "probe"}), std::time::Duration::from_millis(10));
    let held = f.session().map(str::to_string);
    let _ = s.kill();
    let _ = std::fs::remove_dir_all(dir);
    let seen = std::fs::read_to_string(d.join("seen.log")).unwrap_or_default();
    (code, seen, held)
}

// One test drives both cases: they share the process env (CHORUS_RUNNER_URL), so they never run in parallel.
#[test]
fn a_runner_restart_no_longer_wedges_a_role_and_a_real_404_still_fails() {
    // AC8 names both accounts: Abby's and Borg Queen's sessions were the ones wedged.
    for role in ["abby-normal", "borg-queen"] {
        // AC8: the runner restarted between the session's start and the call; the forwarder
        // reopens the session once and the call goes through on the new one.
        let (code, seen, _) = run(role, "restart");
        assert_eq!(code, 0, "the call succeeds after one reopen ({role}):\n{seen}");
        assert!(seen.contains("tools/call s-1") && seen.contains("tools/call s-2"), "it retried on the fresh session ({role}):\n{seen}");
        assert_eq!(seen.matches("initialize ").count(), 2, "exactly one reopen ({role}):\n{seen}");
        // The reopen must go out WITHOUT the stale session: an initialize carrying the old s-1
        // (`initialize s-1`) would be the runner refusing the same dead session again.
        assert!(seen.lines().filter(|l| l.starts_with("initialize")).all(|l| l == "initialize "),
            "every initialize is sent with no session header ({role}):\n{seen}");

        // Negative proof: a runner that answers 404 whatever the session is still an error,
        // and the forwarder reopens once, never in a loop.
        let (code, seen, _) = run(role, "always404");
        assert_ne!(code, 0, "a real 404 is not swallowed ({role}):\n{seen}");
        assert_eq!(seen.matches("initialize ").count(), 2, "one reopen, no loop ({role}):\n{seen}");

        // Negative proof: the reopen's initialize works but the runner refuses the initialized
        // notification. That reopen is not good: the call fails, and the resend never goes out on
        // a half-opened session (no `tools/call s-2`). Treating the notification as optional reddens here.
        let (code, seen, held) = run(role, "notifyfail");
        assert_ne!(code, 0, "a refused notification fails the reopen ({role}):\n{seen}");
        assert!(!seen.contains("tools/call s-2"), "nothing is sent on a half-opened session ({role}):\n{seen}");
        assert_eq!(held, None, "the half-opened session s-2 is closed, not kept ({role}):\n{seen}");
    }
    std::env::remove_var("CHORUS_RUNNER_URL");
    std::env::remove_var("CHORUS_MCP_HEADERS_BIN");
}
