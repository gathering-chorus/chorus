// @test-type: unit — hermetic: serve::handle on a loopback port, a scratch go store, a software P-256 key for the phone, a stand-in share script that only logs; no AWS.
// @domain: security
// @card: #5123, #5143
// @owner: wren
//! #5123 R2 — the AWS box starts and stops only on Jeff's passkey, the same check as a go: the
//! challenge is one-use and bound to one op. Silas 17:47/17:49: every refusal must leave the box
//! UNTOUCHED (the stand-in share script logged nothing), and the valid case must log exactly one call,
//! so an empty log on a refusal means something (#3734).
use chorus_go::*;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::EncodePublicKey;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};

const RP: &str = "go.example.test";
const ORIGIN: &str = "https://go.example.test";

struct Phone { key: SigningKey, counter: u32, zero: bool }
impl Phone {
    fn new() -> Phone { Phone { key: SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng), counter: 0, zero: false } }
    fn spki(&self) -> String { b64url(self.key.verifying_key().to_public_key_der().unwrap().as_bytes()) }
    fn client_data(kind: &str, challenge: &[u8]) -> Vec<u8> {
        format!(r#"{{"type":"{kind}","challenge":"{}","origin":"{ORIGIN}","crossOrigin":false}}"#, b64url(challenge)).into_bytes()
    }
    fn sign(&mut self, challenge: &[u8]) -> (String, String, String) {
        // #5143: a synced passkey (iCloud) always reports 0; a hardware key counts up
        if !self.zero { self.counter += 1; }
        let mut ad: Vec<u8> = Sha256::digest(RP.as_bytes()).to_vec();
        ad.push(0x05);
        ad.extend_from_slice(&self.counter.to_be_bytes());
        let cd = Phone::client_data("webauthn.get", challenge);
        let mut msg = ad.clone();
        msg.extend_from_slice(&Sha256::digest(&cd));
        let sig: Signature = self.key.sign(&msg);
        (b64url(&ad), b64url(&cd), b64url(sig.to_der().as_bytes()))
    }
}

fn post(addr: &str, path: &str, body: &Value) -> (u16, Value) {
    let b = body.to_string();
    let mut s = TcpStream::connect(addr).unwrap();
    write!(s, "POST {path} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len()).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    (out.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0),
     out.split_once("\r\n\r\n").and_then(|(_, b)| serde_json::from_str(b).ok()).unwrap_or(Value::Null))
}

/// What the stand-in share script was asked to do (waits briefly: the server starts it detached).
fn calls(log: &Path, want: usize) -> Vec<String> {
    for _ in 0..40 {
        let l: Vec<String> = std::fs::read_to_string(log).unwrap_or_default().lines().map(str::to_string).collect();
        if l.len() >= want { return l; }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    std::fs::read_to_string(log).unwrap_or_default().lines().map(str::to_string).collect()
}

fn world(tag: &str, phone: &Phone) -> (String, PathBuf) {
    let d = std::env::temp_dir().join(format!("chorus-go-box-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let share = d.join("share.sh");
    std::fs::write(&share, format!("#!/bin/sh\necho \"$1\" >> {}\n", d.join("aws.log").display())).unwrap();
    std::env::set_var("CHORUS_GO_OPS_SHARE", &share);
    std::env::set_var("CHORUS_GO_RP_ID", RP);
    std::env::set_var("CHORUS_GO_ORIGIN", ORIGIN);
    let store = Store::open(&d.join("go")).unwrap();
    let reg = store.mint_register_token().unwrap();
    register(&store, &reg, "cred-1", &phone.spki(), &Phone::client_data("webauthn.create", &register_challenge(&reg)), RP, ORIGIN).unwrap();
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    std::thread::spawn(move || { for s in l.incoming().flatten() { let _ = chorus_go::serve::handle(&store, s); } });
    (addr, d.join("aws.log"))
}

/// #5143: run_box keeps each op's exit code; wait until the last op has finished, so the next op is
/// not refused as "still running" by a race in the test itself.
fn settled(log: &Path) {
    let exit = log.parent().unwrap().join("go/ops/box-op.exit");
    for _ in 0..200 {
        if std::fs::read_to_string(&exit).map(|c| !c.trim().is_empty()).unwrap_or(false) { return; }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("the box op never recorded its exit at {}", exit.display());
}

/// The exit code run_box kept for the last op.
fn exit_code(log: &Path) -> String {
    std::fs::read_to_string(log.parent().unwrap().join("go/ops/box-op.exit")).unwrap_or_default().trim().to_string()
}

fn challenge(addr: &str, op: &str) -> Value {
    let (c, ch) = post(addr, "/go/api/box/challenge", &json!({"op": op}));
    assert_eq!(c, 200, "{ch}");
    ch
}
fn decide(addr: &str, phone: &mut Phone, ch: &Value, op: &str) -> (u16, Value) {
    let (ad, cd, sig) = phone.sign(&unb64(ch["challenge"].as_str().unwrap()).unwrap());
    post(addr, "/go/api/box/decide", &json!({"op": op, "nonce": ch["nonce"], "authData": ad, "clientDataJSON": cd, "signature": sig}))
}

// one test: the stand-in script path is process-wide env
#[test]
fn the_box_moves_only_on_jeffs_signed_op_and_every_refusal_leaves_it_untouched() {
    let mut p = Phone::new();
    let (addr, log) = world("all", &p);

    // the log CAN fill: a valid signed up drives exactly one call, then a valid down one more
    let ch = challenge(&addr, "up");
    let (c, b) = decide(&addr, &mut p, &ch, "up");
    assert_eq!(c, 200, "{b}");
    assert_eq!(calls(&log, 1), vec!["up"]);
    settled(&log);
    assert_eq!(exit_code(&log), "0", "a start that succeeded is kept as exit 0 (the page says finished)");
    let ch = challenge(&addr, "down");
    assert_eq!(decide(&addr, &mut p, &ch, "down").0, 200);
    assert_eq!(calls(&log, 2), vec!["up", "down"]);
    settled(&log);
    std::fs::remove_file(&log).unwrap();

    // #5143 AC3 — passkey counter replay. A signature whose counter is not above the last one seen
    // is a replayed or copied key: refused. Rewind the phone's counter to replay an old count.
    // The store last accepted count 2 (the up and the down above); sign() adds one, so from 0 the
    // replay carries count 1, a count already passed.
    let seen = p.counter;
    p.counter = 0;
    let ch = challenge(&addr, "up");
    let (c, b) = decide(&addr, &mut p, &ch, "up");
    assert_eq!(c, 403, "a replayed counter was accepted: {b}");
    assert!(b["text"].as_str().unwrap().contains("counter went backwards"), "{b}");
    // and the counter moving on again is accepted (the refusal did not wedge the passkey)
    p.counter = seen;
    let ch = challenge(&addr, "up");
    assert_eq!(decide(&addr, &mut p, &ch, "up").0, 200);
    assert_eq!(calls(&log, 1), vec!["up"]);
    settled(&log);
    std::fs::remove_file(&log).unwrap();

    // NEGATIVE PROOFS — each refused, and the box never touched
    // an `up` signature cannot drive `down`
    let ch = challenge(&addr, "up");
    let (c, b) = decide(&addr, &mut p, &ch, "down");
    assert_eq!(c, 403, "{b}");
    assert!(b["text"].as_str().unwrap().contains("was for 'up', not 'down'"), "{b}");
    // that nonce is spent: replaying it, even as the right op, is refused
    let (c, _) = decide(&addr, &mut p, &ch, "up");
    assert_eq!(c, 403);
    // a phone that is not Jeff's
    let mut other = Phone::new();
    let ch = challenge(&addr, "up");
    let (c, b) = decide(&addr, &mut other, &ch, "up");
    assert_eq!(c, 403, "{b}");
    // unsigned: no signature at all
    let ch = challenge(&addr, "down");
    let (c, _) = post(&addr, "/go/api/box/decide", &json!({"op": "down", "nonce": ch["nonce"]}));
    assert_eq!(c, 403);
    // an op that is not up or down never gets a challenge, nor a decide
    assert_eq!(post(&addr, "/go/api/box/challenge", &json!({"op": "terminate"})).0, 403);
    assert_eq!(post(&addr, "/go/api/box/decide", &json!({"op": "terminate", "nonce": "x"})).0, 403);
    // the box was never touched by any of the six refusals
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!log.exists(), "a refused op reached the box: {:?}", std::fs::read_to_string(&log));

    // #5143 AC1 — a start that FAILS is kept as its own non-zero code, never 0 (the page says failed)
    let share = log.parent().unwrap().join("share.sh");
    std::fs::write(&share, format!("#!/bin/sh\necho \"$1\" >> {}\necho 'no wine-diary-test box found'\nexit 3\n", log.display())).unwrap();
    let _ = std::fs::remove_file(&log);
    let ch = challenge(&addr, "up");
    assert_eq!(decide(&addr, &mut p, &ch, "up").0, 200);
    assert_eq!(calls(&log, 1), vec!["up"]);
    settled(&log);
    assert_eq!(exit_code(&log), "3");
    let kept = std::fs::read_to_string(log.parent().unwrap().join("go/ops/box-op.log")).unwrap_or_default();
    assert!(kept.contains("no wine-diary-test box found"), "the failure's own words are kept: {kept}");
    let _ = std::fs::remove_file(&log);

    // #5143 AC1 — one op at a time: while a start is still running, a stop is refused and never runs
    std::fs::write(&share, format!("#!/bin/sh\necho \"$1\" >> {}\nsleep 2\n", log.display())).unwrap();
    let ch = challenge(&addr, "up");
    assert_eq!(decide(&addr, &mut p, &ch, "up").0, 200);
    assert_eq!(calls(&log, 1), vec!["up"]);
    let ch = challenge(&addr, "down");
    let (c, b) = decide(&addr, &mut p, &ch, "down");
    assert_eq!(c, 403, "a second op ran while the first was running: {b}");
    assert!(b["text"].as_str().unwrap().contains("still running"), "{b}");
    settled(&log);
    assert_eq!(calls(&log, 1), vec!["up"], "the refused stop reached the box");
    // NEGATIVE PROOF: once the start has finished, the same stop goes through
    let ch = challenge(&addr, "down");
    assert_eq!(decide(&addr, &mut p, &ch, "down").0, 200);
    assert_eq!(calls(&log, 2), vec!["up", "down"]);
    settled(&log);

    // #5143 AC3 — a synced passkey (iCloud Keychain) reports counter 0 on every signature. That is
    // not a replay: two ops in a row at 0 both go through. Its own store, so its counter stays 0.
    // (Here, not a second #[test]: the stand-in script path is process-wide env.)
    let mut z = Phone::new();
    z.zero = true;
    let (addr, log) = world("zero", &z);
    let ch = challenge(&addr, "up");
    assert_eq!(decide(&addr, &mut z, &ch, "up").0, 200);
    assert_eq!(calls(&log, 1), vec!["up"]);
    settled(&log);
    let ch = challenge(&addr, "down");
    let (c, b) = decide(&addr, &mut z, &ch, "down");
    assert_eq!(c, 200, "a zero counter read as a replay: {b}");
    assert_eq!(calls(&log, 2), vec!["up", "down"]);
}
