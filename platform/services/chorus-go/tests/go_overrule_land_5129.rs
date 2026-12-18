// @test-type: unit — a scratch go store + a software P-256 key for Jeff's phone; no network, no store.
// @domain: security
// @card: #5129
// @owner: kade
//! #5129 AC3 — Jeff's SIGNED overrule reaches his go end to end: a go carrying `waives` is signed by
//! his passkey (decide_approval), recorded with the waiver, and the land re-verifies that exact
//! signed action (check_go_decision) for the card+round. A go a role merely posted, unsigned, never
//! lands (DEC-048). This proves the overrule path, not just the pure parse (go_waives_5129).
use chorus_go::*;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::pkcs8::EncodePublicKey;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

const RP: &str = "lightlifeurbangardens.com";
const ORIGIN: &str = "https://lightlifeurbangardens.com";
const HEAD: &str = "5174a0592261bbd5b452ec1287cda4e5e2fda45a";

fn tmp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("chorus-go-5129-{tag}-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct Phone { key: SigningKey, counter: u32 }
impl Phone {
    fn new() -> Phone { Phone { key: SigningKey::random(&mut p256::elliptic_curve::rand_core::OsRng), counter: 0 } }
    fn spki(&self) -> String { b64url(self.key.verifying_key().to_public_key_der().unwrap().as_bytes()) }
    fn client_data(kind: &str, challenge: &[u8], origin: &str) -> Vec<u8> {
        format!(r#"{{"type":"{kind}","challenge":"{}","origin":"{origin}","crossOrigin":false}}"#, b64url(challenge)).into_bytes()
    }
    fn sign(&mut self, challenge: &[u8], rp: &str, origin: &str, flags: u8) -> (String, String, String) {
        self.counter += 1;
        let mut ad: Vec<u8> = Sha256::digest(rp.as_bytes()).to_vec();
        ad.push(flags);
        ad.extend_from_slice(&self.counter.to_be_bytes());
        let cd = Phone::client_data("webauthn.get", challenge, origin);
        let mut msg = ad.clone();
        msg.extend_from_slice(&Sha256::digest(&cd));
        let sig: Signature = self.key.sign(&msg);
        (b64url(&ad), b64url(&cd), b64url(sig.to_der().as_bytes()))
    }
}

fn registered(tag: &str) -> (Store, Phone) {
    let store = Store::open(&tmp(tag)).unwrap();
    let phone = Phone::new();
    let token = store.mint_register_token().unwrap();
    let cd = Phone::client_data("webauthn.create", &register_challenge(&token), ORIGIN);
    register(&store, &token, "cred-1", &phone.spki(), &cd, RP, ORIGIN).unwrap();
    (store, phone)
}

fn sign_row(store: &Store, phone: &mut Phone, row: &ApprovalRow, verdict: &str) -> (ApprovalDecision, serde_json::Value) {
    let sha = action_sha(&row.action);
    let nonce = store.mint_approval_challenge(&row.id, &sha).unwrap();
    let (ad, cd, sig) = phone.sign(&approval_challenge(&row.id, &sha, verdict, &nonce), RP, ORIGIN, 0x05);
    let d = decide_approval(store, &nonce, verdict, row, &ad, &cd, &sig).unwrap();
    (d, serde_json::json!({"nonce": nonce, "authData": ad, "clientDataJSON": cd, "signature": sig}))
}

#[test]
fn a_signed_go_carrying_a_waiver_reaches_the_go_and_the_land_honors_it() {
    let (store, mut phone) = registered("overrule");
    // a go that OVERRULES the quality review (waives it), signed by Jeff's passkey
    let action = format!(r#"{{"card":5129,"run":"034qFPOewc9praHJbg6SYH","round":"{HEAD}","waives":["quality"]}}"#);
    let row = ApprovalRow { id: "approval-go-5129".into(), state: "pending".into(), action: action.clone(), kind: "go".into(), round_now: Some(HEAD.into()) };
    let (d, proof) = sign_row(&store, &mut phone, &row, "approve");
    // the signed go carries the waiver and is a go (no cards-add replay)
    assert_eq!(d.go.as_ref().unwrap().waives, vec!["quality".to_string()], "the signed go carries the waiver");
    assert!(d.argv.is_empty(), "a go replays no cards add");
    // the LAND re-verifies Jeff's signature over this exact waiver-carrying action for the round
    let pk = store.passkey().unwrap().unwrap();
    check_go_decision(&pk, &row.id, &action, "approve", &proof, 5129, HEAD).unwrap();
}

#[test]
fn negative_proof_an_unsigned_waiver_go_does_not_land() {
    // a waiver go with NO passkey signature (a role posted it, nobody signed): the land has no proof
    // to re-verify → refused. The waiver never lands without Jeff's signature (DEC-048).
    let (store, _phone) = registered("overrule-unsigned");
    let action = format!(r#"{{"card":5129,"run":"034qFPOewc9praHJbg6SYH","round":"{HEAD}","waives":["quality"]}}"#);
    let pk = store.passkey().unwrap().unwrap();
    let empty = serde_json::json!({});
    assert!(check_go_decision(&pk, "approval-go-5129", &action, "approve", &empty, 5129, HEAD).is_err(),
        "a waiver go with no signature never lands");
}
