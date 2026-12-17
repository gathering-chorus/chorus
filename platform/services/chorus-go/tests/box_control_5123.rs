// @test-type: unit — hermetic: serve::handle on a loopback port, a scratch go store, a software P-256
// key for the phone, and a stub aws-wine-diary-share.sh that only logs its op; no AWS, no real box.
// @domain: security
// @card: #5123
// @owner: silas
//! #5123 — Jeff starts/stops the on-demand AWS diary box from his phone, gated by his passkey (the
//! same gate a go uses). A valid signature over the op runs share.sh; an unsigned, forged, wrong-op,
//! replayed, or unknown-op request is refused and the box is never touched. The box control runs as
//! this process (jeffbridwell) with his AWS profile — no bot is granted EC2 rights.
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

/// A software passkey: the P-256 key the real phone would hold. A different Phone is "not Jeff".
struct Phone { key: SigningKey, counter: u32 }
impl Phone {
    fn new() -> Phone { Phone { key: SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng), counter: 0 } }
    fn spki(&self) -> String { b64url(self.key.verifying_key().to_public_key_der().unwrap().as_bytes()) }
    fn client_data(kind: &str, challenge: &[u8]) -> Vec<u8> {
        format!(r#"{{"type":"{kind}","challenge":"{}","origin":"{ORIGIN}","crossOrigin":false}}"#, b64url(challenge)).into_bytes()
    }
    fn sign(&mut self, challenge: &[u8]) -> (String, String, String) {
        self.counter += 1;
        let mut ad: Vec<u8> = Sha256::digest(RP.as_bytes()).to_vec();
        ad.push(0x05); // user present + verified
        ad.extend_from_slice(&self.counter.to_be_bytes());
        let cd = Phone::client_data("webauthn.get", challenge);
        let mut msg = ad.clone();
        msg.extend_from_slice(&Sha256::digest(&cd));
        let sig: Signature = self.key.sign(&msg);
        (b64url(&ad), b64url(&cd), b64url(sig.to_der().as_bytes()))
    }
}

fn sh(p: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

struct World { root: PathBuf }
fn world(tag: &str) -> World {
    let root = std::env::temp_dir().join(format!("chorus-go-box-5123-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let r = root.display();
    // the stub share.sh records the op it was asked for and exits 0 — no AWS is touched in a test
    sh(&root.join("platform/scripts/aws-wine-diary-share.sh"), &format!("#!/bin/sh\necho \"$1\" >> {r}/box.log\n"));
    World { root }
}
impl World { fn read(&self, f: &str) -> String { std::fs::read_to_string(self.root.join(f)).unwrap_or_default() } }

static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());
struct Server { addr: String, _env: std::sync::MutexGuard<'static, ()> }

fn serve(w: &World, phone: &Phone) -> Server {
    let guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("CHORUS_HOME", &w.root); // box_decide runs <CHORUS_HOME>/platform/scripts/aws-wine-diary-share.sh
    std::env::set_var("CHORUS_GO_RP_ID", RP);
    std::env::set_var("CHORUS_GO_ORIGIN", ORIGIN);
    let store = Store::open(&w.root.join("go")).unwrap();
    let reg = store.mint_register_token().unwrap();
    let cd = Phone::client_data("webauthn.create", &register_challenge(&reg));
    register(&store, &reg, "cred-1", &phone.spki(), &cd, RP, ORIGIN).unwrap();
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    std::thread::spawn(move || { for s in l.incoming().flatten() { let _ = chorus_go::serve::handle(&store, s); } });
    Server { addr, _env: guard }
}

fn http(addr: &str, method: &str, path: &str, body: &str) -> (u16, Value) {
    let mut s = TcpStream::connect(addr).unwrap();
    write!(s, "{method} {path} HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    let code = out.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    (code, out.split_once("\r\n\r\n").and_then(|(_, b)| serde_json::from_str(b).ok()).unwrap_or(Value::Null))
}

fn challenge(srv: &Server, op: &str) -> Value {
    let (c, ch) = http(&srv.addr, "POST", "/go/api/box/challenge", &json!({"op": op}).to_string());
    assert_eq!(c, 200, "challenge({op}): {ch}");
    ch
}
fn decide_with(srv: &Server, op: &str, nonce: &Value, ad: &str, cd: &str, sig: &str) -> (u16, Value) {
    http(&srv.addr, "POST", "/go/api/box/decide", &json!({"op": op, "nonce": nonce,
        "authData": ad, "clientDataJSON": cd, "signature": sig}).to_string())
}

/// The positive control: Jeff's passkey signature over each op runs share.sh, in order.
#[test]
fn jeffs_passkey_signature_starts_and_stops_the_box() {
    let w = world("ok"); let mut p = Phone::new(); let srv = serve(&w, &p);
    for op in ["up", "down"] {
        let ch = challenge(&srv, op);
        let (ad, cd, sig) = p.sign(&unb64(ch["challenge"].as_str().unwrap()).unwrap());
        let (c, b) = decide_with(&srv, op, &ch["nonce"], &ad, &cd, &sig);
        assert_eq!(c, 200, "{op}: {b}");
    }
    assert_eq!(w.read("box.log"), "up\ndown\n", "both ops ran share.sh, in order");
}

/// NEGATIVE PROOF: a signature from any key that is not the registered passkey is refused, and the
/// box is never touched. (A role/agent has no passkey, so this is exactly its path.)
#[test]
fn negative_proof_no_valid_signature_does_not_touch_the_box() {
    let w = world("unsigned"); let p = Phone::new(); let srv = serve(&w, &p);
    let mut other = Phone::new(); // a different key: not Jeff's passkey
    let ch = challenge(&srv, "up");
    let (ad, cd, sig) = other.sign(&unb64(ch["challenge"].as_str().unwrap()).unwrap());
    let (c, b) = decide_with(&srv, "up", &ch["nonce"], &ad, &cd, &sig);
    assert_eq!(c, 403, "{b}");
    assert_eq!(w.read("box.log"), "", "the box was never touched");
}

/// NEGATIVE PROOF: a challenge+signature minted for `up` cannot drive `down` — the nonce is bound to
/// the op, so a replay across ops is refused and the box is never touched.
#[test]
fn negative_proof_an_up_signature_cannot_drive_down() {
    let w = world("wrongop"); let mut p = Phone::new(); let srv = serve(&w, &p);
    let ch = challenge(&srv, "up"); // a challenge + nonce minted for UP
    let (ad, cd, sig) = p.sign(&unb64(ch["challenge"].as_str().unwrap()).unwrap());
    let (c, b) = decide_with(&srv, "down", &ch["nonce"], &ad, &cd, &sig); // presented as DOWN
    assert_eq!(c, 403, "{b}");
    assert!(b["text"].as_str().unwrap_or("").contains("different action"), "{b}");
    assert_eq!(w.read("box.log"), "", "the box was never touched");
}

/// NEGATIVE PROOF: the nonce is one-use — a replay of the same valid signature runs the box at most once.
#[test]
fn negative_proof_a_nonce_cannot_be_replayed() {
    let w = world("replay"); let mut p = Phone::new(); let srv = serve(&w, &p);
    let ch = challenge(&srv, "up");
    let (ad, cd, sig) = p.sign(&unb64(ch["challenge"].as_str().unwrap()).unwrap());
    let first = decide_with(&srv, "up", &ch["nonce"], &ad, &cd, &sig);
    assert_eq!(first.0, 200, "{:?}", first.1);
    let (c, b) = decide_with(&srv, "up", &ch["nonce"], &ad, &cd, &sig); // same nonce again
    assert_eq!(c, 403, "{b}");
    assert_eq!(w.read("box.log"), "up\n", "the box ran exactly once");
}

/// NEGATIVE PROOF: an unknown op is refused before any challenge is minted, so a signature can only
/// ever be asked for a real op.
#[test]
fn negative_proof_an_unknown_op_is_refused_before_any_challenge() {
    let w = world("badop"); let p = Phone::new(); let srv = serve(&w, &p);
    let (c, b) = http(&srv.addr, "POST", "/go/api/box/challenge", &json!({"op": "delete"}).to_string());
    assert_eq!(c, 403, "{b}");
    let t = b["text"].as_str().unwrap_or("");
    assert!(t.contains("up") && t.contains("down"), "{b}");
    assert_eq!(w.read("box.log"), "");
}
