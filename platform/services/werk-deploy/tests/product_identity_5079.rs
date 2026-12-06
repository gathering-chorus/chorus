// @test-type: unit — pure ingress edits and fixture generated models; the real tunnel is never touched
// @domain: builds
// @card: #5079
//! #5079 AC1 — a product's own sign-in host comes from its model (identity.issuer's host,
//! identity.bind's port) and is written into the tunnel's ingress as a whole-host rule, the same
//! way as #5078's public route: added, replaced when stale, left alone when equal, rolled back on
//! a failed validate. NEGATIVE PROOFS: a sign-in host on another site's domain
//! (lightlifeurbangardens.com), the API's own port, and a port another chorus product binds are
//! all refused before anything ships.
use std::cell::Cell;
use std::fs;
use werk_deploy::product_release::{apply_ingress, chorus_ports, identity_route, route_port_refused, with_ingress, PublicRoute, TunnelOps};

const CONFIG: &str = "tunnel: x\ningress:\n  - hostname: chorusconsulting.ai\n    path: ^/wine-diary(/.*)?$\n    service: http://127.0.0.1:3510\n  - hostname: chorusconsulting.ai\n    service: http://localhost:3520\n  - service: http_status:404\n";

fn id(port: u16) -> PublicRoute { PublicRoute { host: "wine-diary-id.chorusconsulting.ai".into(), path: String::new(), port } }

fn model(tag: &str, issuer: &str, ibind: Option<&str>) -> String {
    let d = std::env::temp_dir().join(format!("wd-5079-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("api/src")).unwrap();
    let ib = ibind.map(|b| format!("    (\"identity.bind\", \"{b}\"),\n")).unwrap_or_default();
    fs::write(d.join("api/src/model.rs"), format!(
        "pub const SETTINGS: &[(&str, &str)] = &[\n{ib}    (\"identity.issuer\", \"{issuer}\"),\n    (\"public.host\", \"chorusconsulting.ai\"),\n    (\"public.path\", \"/wine-diary\"),\n    (\"server.bind\", \"127.0.0.1:3510\"),\n];\n")).unwrap();
    d.to_string_lossy().into_owned()
}

#[test]
fn the_sign_in_host_comes_from_the_model_5079() {
    let w = model("ok", "https://wine-diary-id.chorusconsulting.ai/", Some("127.0.0.1:3011"));
    assert_eq!(identity_route(&w).unwrap(), Some(id(3011)));
    // a model with no sign-in server of its own declares no identity row
    let none = model("none", "https://wine-diary-id.chorusconsulting.ai/", None);
    assert_eq!(identity_route(&none).unwrap(), None);
    let _ = fs::remove_dir_all(&w); let _ = fs::remove_dir_all(&none);
}

/// NEGATIVE PROOF: a sign-in host on lightlifeurbangardens.com (today's issuer), the bare public
/// host, a non-https issuer, and the API's own port are refused by name.
#[test]
fn negative_proof_a_sign_in_host_off_the_public_host_is_refused_5079() {
    for (issuer, want) in [
        ("https://wine-diary-id.lightlifeurbangardens.com/", "not a subdomain of the product's public host chorusconsulting.ai"),
        ("https://chorusconsulting.ai/", "not a subdomain"),
        ("https://evilchorusconsulting.ai/", "not a subdomain"),
        ("http://wine-diary-id.chorusconsulting.ai/", "not an https://<host>/ URL"),
    ] {
        let w = model("bad", issuer, Some("127.0.0.1:3011"));
        let e = identity_route(&w).unwrap_err();
        assert!(e.contains(want), "{issuer}: {e}");
        let _ = fs::remove_dir_all(&w);
    }
    let w = model("same", "https://wine-diary-id.chorusconsulting.ai/", Some("127.0.0.1:3510"));
    assert!(identity_route(&w).unwrap_err().contains("the API's own server.bind"));
    let _ = fs::remove_dir_all(&w);
    // a port another chorus product binds (principles-api's), the same check as the public route
    assert!(route_port_refused(&id(3393), &[3392, 3393]).unwrap().contains("another chorus product"));
    assert_eq!(route_port_refused(&id(3011), &[3392, 3393]), None);
}

#[test]
fn the_whole_host_rule_goes_before_the_catch_all_without_a_path_5079() {
    let out = with_ingress(CONFIG, &id(3011), "wine-diary").unwrap().expect("a change");
    let rule = out.find("- hostname: wine-diary-id.chorusconsulting.ai\n    service: http://127.0.0.1:3011").expect(&out);
    assert!(rule < out.find("- service: http_status:404").unwrap(), "{out}");
    assert!(out.contains("path: ^/wine-diary(/.*)?$\n    service: http://127.0.0.1:3510"), "the public route is untouched:\n{out}");
    assert!(out.contains("- hostname: chorusconsulting.ai\n    service: http://localhost:3520"), "the bare public host is untouched:\n{out}");
    assert_eq!(with_ingress(&out, &id(3011), "wine-diary").unwrap(), None, "equal -> nothing to change");
}

/// NEGATIVE PROOF: a stale whole-host rule on another port is replaced, never stacked.
#[test]
fn negative_proof_a_stale_sign_in_port_is_replaced_not_stacked_5079() {
    let stale = with_ingress(CONFIG, &id(3999), "wine-diary").unwrap().unwrap();
    let out = with_ingress(&stale, &id(3011), "wine-diary").unwrap().expect("a change");
    assert_eq!(out.matches("- hostname: wine-diary-id.chorusconsulting.ai").count(), 1, "{out}");
    assert_eq!(out.matches("# chorus #5079").count(), 1, "its comment is not stacked either:\n{out}");
    assert!(out.contains("127.0.0.1:3011") && !out.contains("127.0.0.1:3999"), "{out}");
}

/// NEGATIVE PROOF: equal -> no reload; a failed validate restores the old config and reloads back.
#[test]
fn negative_proof_apply_reloads_only_on_change_and_rolls_back_5079() {
    let d = std::env::temp_dir().join(format!("wd-5079-apply-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d); fs::create_dir_all(&d).unwrap();
    let p = d.join("config.yml");
    let reloads = Cell::new(0);
    let reload = || { reloads.set(reloads.get() + 1); true };
    let ok = |_: &str| true;
    let up = || None;
    fs::write(&p, CONFIG).unwrap();
    let ops = TunnelOps { validate: &ok, reload: &reload, answers: &up };
    apply_ingress(p.to_str().unwrap(), &id(3011), "wine-diary", &ops).unwrap();
    assert_eq!(reloads.get(), 1);
    assert!(apply_ingress(p.to_str().unwrap(), &id(3011), "wine-diary", &ops).unwrap().contains("unchanged"));
    assert_eq!(reloads.get(), 1, "equal -> no reload");
    fs::write(&p, CONFIG).unwrap();
    let bad = |_: &str| false;
    let e = apply_ingress(p.to_str().unwrap(), &id(3011), "wine-diary", &TunnelOps { validate: &bad, reload: &reload, answers: &up }).unwrap_err();
    assert!(e.contains("did not validate") && e.contains("restored"), "{e}");
    assert_eq!(fs::read_to_string(&p).unwrap(), CONFIG, "the old config is back");
    let _ = fs::remove_dir_all(&d);
}

/// NEGATIVE PROOF (Silas 07:42): the old sign-in host's hand rule to the same port
/// (wine-diary-id.lightlifeurbangardens.com -> :3011) is removed; a rule to another port and
/// #5078's path rule stay untouched.
#[test]
fn negative_proof_the_old_sign_in_host_goes_and_nothing_else_does_5079() {
    let with_old = CONFIG.replace("  - service: http_status:404\n",
        "  - hostname: wine-diary-id.lightlifeurbangardens.com\n    service: http://localhost:3011\n  - hostname: id.lightlifeurbangardens.com\n    service: http://localhost:3001\n  - service: http_status:404\n");
    let out = with_ingress(&with_old, &id(3011), "wine-diary").unwrap().expect("a change");
    assert!(!out.contains("wine-diary-id.lightlifeurbangardens.com"), "the old host's rule is gone:\n{out}");
    assert!(out.contains("- hostname: id.lightlifeurbangardens.com\n    service: http://localhost:3001"), "another port stays:\n{out}");
    assert!(out.contains("path: ^/wine-diary(/.*)?$\n    service: http://127.0.0.1:3510"), "#5078's path rule stays:\n{out}");
    assert_eq!(out.matches(":3011").count(), 1, "{out}");
}

/// The Chorus sign-in server's :3001 has no model row (shared-security's start.sh default), so
/// chorus_ports names it, and a product sign-in on :3001 is refused. NEGATIVE PROOF: the same
/// route on a free port passes, so the refusal is the port's.
#[test]
fn negative_proof_the_chorus_sign_in_port_is_taken_5079() {
    let chorus = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../..");
    let ports = chorus_ports(chorus.to_str().unwrap());
    assert!(ports.contains(&3001), "{ports:?}");
    assert!(route_port_refused(&id(3001), &ports).unwrap().contains("another chorus product"));
    assert_eq!(route_port_refused(&id(3011), &ports), None, "{ports:?}");
}

/// NEGATIVE PROOF (gate-code note, Silas 08:55): a removed rule's own keys (originRequest: and
/// its children) go with it; the next rule and its keys stay.
#[test]
fn negative_proof_a_removed_rule_takes_its_keys_5079() {
    let with_keys = CONFIG.replace("  - service: http_status:404\n",
        "  - hostname: wine-diary-id.lightlifeurbangardens.com\n    service: http://localhost:3011\n    originRequest:\n      httpHostHeader: old\n      access:\n        audTag:\n          - nested-aud-old\n        required: true\n  - hostname: id.lightlifeurbangardens.com\n    service: http://localhost:3001\n    originRequest:\n      noTLSVerify: true\n  - service: http_status:404\n");
    let out = with_ingress(&with_keys, &id(3011), "wine-diary").unwrap().expect("a change");
    assert!(!out.contains("httpHostHeader: old") && !out.contains("wine-diary-id.lightlifeurbangardens.com"), "the old rule and its keys are gone:\n{out}");
    // a list nested under its keys goes too: no orphaned line is left behind (Silas 08:57)
    assert!(!out.contains("nested-aud-old") && !out.contains("required: true") && !out.contains("audTag"), "nested keys are gone:\n{out}");
    assert!(out.contains("- hostname: id.lightlifeurbangardens.com\n    service: http://localhost:3001\n    originRequest:\n      noTLSVerify: true"), "the next rule keeps its keys:\n{out}");
    // a stale same-host rule with keys is replaced whole, never leaving its keys under the new rule
    let stale = with_ingress(CONFIG, &id(3999), "wine-diary").unwrap().unwrap()
        .replace("    service: http://127.0.0.1:3999\n", "    service: http://127.0.0.1:3999\n    originRequest:\n      connectTimeout: 5s\n");
    let out = with_ingress(&stale, &id(3011), "wine-diary").unwrap().expect("a change");
    assert!(!out.contains("connectTimeout") && out.matches("- hostname: wine-diary-id.chorusconsulting.ai").count() == 1, "{out}");
}

/// NEGATIVE PROOF (gate-quality note): an unread chorus model is empty, so every port is refused;
/// the sign-in port is never added on its own (else a failed scan would allow every other port).
#[test]
fn negative_proof_an_unread_chorus_model_stays_empty_5079() {
    let d = std::env::temp_dir().join(format!("wd-5079-nogit-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d); fs::create_dir_all(&d).unwrap();
    let ports = chorus_ports(d.to_str().unwrap());
    assert!(ports.is_empty(), "{ports:?}");
    assert!(route_port_refused(&id(3011), &ports).unwrap().contains("no chorus checkout"));
    let _ = fs::remove_dir_all(&d);
}
