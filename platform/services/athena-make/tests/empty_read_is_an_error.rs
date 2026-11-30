// @test-type: integration — hermetic: the real serve loop on a free port, the store on a dead port.
// @domain: domains
// @card: #5055
// @owner: kade
//! #5055 AC1 — a connection that sends no request line is answered with a non-200
//! status and never with the Discovery index; a real GET of "/" still answers 200
//! with Discovery. On 2026-11-29 the door answered empty reads 200 + Discovery and
//! every reader took the index for the row it asked for.
//!
//! NEGATIVE PROOF (#3734): restore the old fall-through in `serve` (route an empty
//! read to "/") and `an_empty_read_is_not_answered_with_discovery` goes red.
use athena_make::{empty_read_response, serve, RouteTable};
use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::{Duration, Instant};

fn table() -> RouteTable {
    RouteTable { iri_fields: vec![], unbounded: vec![], write_authority: String::new(), domain: String::new(), base_path: "/identity/principals".into(),
        class: "https://jeffbridwell.com/chorus#Principal".into(),
        fields: vec!["comment|datatype:string".into()],
        routes: vec!["GET /principals".into()],
        secured: vec![], mandatory: vec![], write_required: vec![],
        allowed_values: vec![], repo_target: "generated/principal".into(), exposure: vec![],
        instances_graph: "urn:chorus:identity".into(), tree_edges: vec![], tree_order: None, model_version: "v2".to_string(),
    }
}

/// Starts the real serve loop once per test binary; every boot read points at the
/// discard port so nothing on the machine is touched.
fn door() -> u16 {
    static PORT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    *PORT.get_or_init(|| {
        std::env::set_var("CHORUS_FUSEKI", "http://127.0.0.1:9/pods");
        std::env::set_var("CSS_ISSUER", "http://127.0.0.1:9/");
        let port = std::net::TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).expect("a free port").port();
        std::thread::spawn(move || { let _ = serve(port, &[table()]); });
        let until = Instant::now() + Duration::from_secs(30);
        while TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(Instant::now() < until, "the door did not come up on {port}");
            std::thread::sleep(Duration::from_millis(50));
        }
        port
    })
}

/// Sends `bytes`, closes the write side, returns everything the door answered.
fn exchange(bytes: &[u8]) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", door())).expect("connect");
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    s.write_all(bytes).unwrap();
    s.shutdown(Shutdown::Write).unwrap();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}

fn status(resp: &str) -> u16 {
    resp.lines().next().and_then(|l| l.split_whitespace().nth(1)).and_then(|c| c.parse().ok()).unwrap_or(0)
}

#[test]
fn an_empty_read_is_not_answered_with_discovery() {
    for sent in [&b""[..], b"GET", b"\r\n"] {
        let resp = exchange(sent);
        let code = status(&resp);
        assert!(code != 200 && code != 0, "sent {:?}: expected a non-200 status, got {resp:?}", String::from_utf8_lossy(sent));
        assert!(!resp.contains("\"Discovery\""), "sent {:?}: the Discovery index must never answer an unread request: {resp}", String::from_utf8_lossy(sent));
        assert!(resp.contains("unread"), "the answer names why: {resp}");
    }
}

#[test]
fn a_real_get_of_the_root_still_answers_discovery() {
    let resp = exchange(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
    assert_eq!(status(&resp), 200, "{resp}");
    assert!(resp.contains("\"kind\": \"Discovery\""), "{resp}");
}

#[test]
fn the_empty_read_answer_is_400_and_names_unread() {
    let r = empty_read_response();
    assert!(r.starts_with("HTTP/1.1 400 "), "{r}");
    assert!(r.contains("\"error\": \"unread\"") && !r.contains("Discovery"), "{r}");
}
