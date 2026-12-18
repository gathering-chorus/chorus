// @test-type: unit — hermetic: serve::handle on a loopback port, a scratch go store, stand-in release and share scripts; no AWS.
// @domain: security
// @card: #5123
// @owner: wren
//! #5123 R5 — GET /go/api/ops/wine-diary reads its state live on each request: Library's release
//! (a stand-in for aws-wine-diary-release.sh), the parity record in this server's own store, and the
//! box's state (a stand-in for `aws-wine-diary-share.sh status`). The page itself is served too.
use chorus_go::Store;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};

const A: &str = "c21ca26b2f35a371f1056553452ca97dcec6f74f";

fn sh(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn get(addr: &str, path: &str) -> (u16, String) {
    let mut s = TcpStream::connect(addr).unwrap();
    write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    (out.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0), out.split_once("\r\n\r\n").map(|(_, b)| b.to_string()).unwrap_or_default())
}

// one test: the stand-in script paths are process-wide env
#[test]
fn the_ops_route_reads_library_the_record_and_the_box_live_and_flags_drift() {
    let d = std::env::temp_dir().join(format!("chorus-go-ops-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("go/ops")).unwrap();
    sh(&d.join("release.sh"), &format!("#!/bin/sh\nprintf 'id\\t1-x\\ncommit\\t{A}\\npage\\tp\\n'\n"));
    sh(&d.join("share.sh"), "#!/bin/sh\n[ \"$1\" = status ] && cat \"$(dirname \"$0\")/box-state\"\n");
    std::fs::write(d.join("box-state"), "stopped\n").unwrap();
    std::env::set_var("CHORUS_GO_OPS_RELEASE", d.join("release.sh"));
    std::env::set_var("CHORUS_GO_OPS_SHARE", d.join("share.sh"));
    let store = Store::open(&d.join("go")).unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let rec = |lines: &str| json!({"schema": 1, "library_commit": A, "aws_commit": A, "at": now - 60, "lines": lines}).to_string();
    std::fs::write(d.join("go/ops/wine-diary-parity.json"), rec("/\t200\t200\tsame\n")).unwrap();
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    std::thread::spawn(move || { for s in l.incoming().flatten() { let _ = chorus_go::serve::handle(&store, s); } });

    let (c, page) = get(&addr, "/go/ops/wine-diary");
    assert_eq!(c, 200);
    assert!(page.contains("Wine Diary · Library and AWS"), "{page}");

    let (c, b) = get(&addr, "/go/api/ops/wine-diary");
    assert_eq!(c, 200, "{b}");
    let v: Value = serde_json::from_str(&b).unwrap();
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["aws"]["box"], "stopped");
    assert_eq!(v["library"]["version"], A);

    // read live, never cached: the record changes to drift and the box starts → the next load says so
    std::fs::write(d.join("go/ops/wine-diary-parity.json"), rec("wd/photos\t401\t404\tdrift\n")).unwrap();
    std::fs::write(d.join("box-state"), "running\n").unwrap();
    let v: Value = serde_json::from_str(&get(&addr, "/go/api/ops/wine-diary").1).unwrap();
    assert_eq!(v["ok"], false, "{v}");
    assert_eq!(v["aws"]["box"], "running");
    assert!(v["flags"].to_string().contains("wd/photos — Library 401, AWS 404 (drift)"), "{v}");

    // NEGATIVE PROOF: a share script that cannot ask AWS reads as unknown, never as stopped or running
    std::fs::write(d.join("box-state"), "").unwrap();
    sh(&d.join("share.sh"), "#!/bin/sh\necho unknown; exit 1\n");
    let v: Value = serde_json::from_str(&get(&addr, "/go/api/ops/wine-diary").1).unwrap();
    assert_eq!(v["aws"]["box"], "unknown", "{v}");
}
