// @test-type: unit — pure ingress edits and a fixture config file; the real tunnel is never touched
// @domain: builds
// @card: #5078
//! #5078 AC2 — the public route comes from the model (public.host, public.path, server.bind's
//! port) and is written into the tunnel's ingress before the bare host's rule: absent -> added,
//! a different port -> replaced, equal -> no write and no reload. A failed validate or a page
//! that stops answering restores the old config and reloads once more. A port another chorus
//! product binds, or a missing chorus checkout, is refused.
use std::cell::Cell;
use std::fs;
use werk_deploy::product_release::{apply_ingress, chorus_ports, model_route, route_port_refused, with_ingress, PublicRoute, TunnelOps};

const CONFIG: &str = "tunnel: x\ningress:\n  - hostname: lightlifeurbangardens.com\n    path: ^/go(/.*)?$\n    service: http://127.0.0.1:3490\n  # #4296 — the consulting page\n  - hostname: chorusconsulting.ai\n    service: http://localhost:3520\n  - service: http_status:404\n";

fn route(port: u16) -> PublicRoute { PublicRoute { host: "chorusconsulting.ai".into(), path: "/wine-diary".into(), port } }
fn tmp(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("wd-5078-ing-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d); fs::create_dir_all(&d).unwrap(); d
}

#[test]
fn the_route_rule_goes_before_the_bare_host_and_its_comment_5078() {
    let out = with_ingress(CONFIG, &route(3510), "wine-diary").unwrap().expect("a change");
    let rule = out.find("path: ^/wine-diary(/.*)?$").unwrap();
    assert!(rule < out.find("# #4296").unwrap(), "before the bare host's comment block:\n{out}");
    assert!(out.contains("    service: http://127.0.0.1:3510"), "{out}");
    assert!(out.find("path: ^/go").unwrap() < rule, "other rules keep their place");
    assert_eq!(with_ingress(&out, &route(3510), "wine-diary").unwrap(), None, "equal -> nothing to change");
}

/// NEGATIVE PROOF (Kade 16:54): a stale row on another port is replaced, never stacked.
#[test]
fn negative_proof_a_stale_port_is_replaced_not_stacked_5078() {
    let stale = with_ingress(CONFIG, &route(8768), "wine-diary").unwrap().unwrap();
    let out = with_ingress(&stale, &route(3510), "wine-diary").unwrap().expect("a change");
    assert_eq!(out.matches("path: ^/wine-diary(/.*)?$").count(), 1, "{out}");
    assert_eq!(out.matches("# chorus #5078").count(), 1, "its comment is not stacked either:\n{out}");
    assert!(out.contains("127.0.0.1:3510") && !out.contains("127.0.0.1:8768"), "{out}");
}

/// NEGATIVE PROOF (Kade 16:54): equal -> no reload; a failed validate or a page that stops
/// answering restores the old config and reloads once more (kickstarts counted).
#[test]
fn negative_proof_apply_reloads_only_on_change_and_rolls_back_on_failure_5078() {
    let d = tmp("apply");
    let p = d.join("config.yml");
    let reloads = Cell::new(0);
    let reload = || { reloads.set(reloads.get() + 1); true };
    let ok = |_: &str| true;
    let up = || None;
    fs::write(&p, CONFIG).unwrap();
    let ops = TunnelOps { validate: &ok, reload: &reload, answers: &up };
    apply_ingress(p.to_str().unwrap(), &route(3510), "wine-diary", &ops).unwrap();
    assert_eq!(reloads.get(), 1, "a change reloads once");
    assert!(fs::read_to_string(d.join("config.yml.prev")).unwrap() == CONFIG, "the old config is kept");
    assert!(apply_ingress(p.to_str().unwrap(), &route(3510), "wine-diary", &ops).unwrap().contains("unchanged"));
    assert_eq!(reloads.get(), 1, "equal -> no reload");

    fs::write(&p, CONFIG).unwrap();
    let bad = |_: &str| false;
    let e = apply_ingress(p.to_str().unwrap(), &route(3510), "wine-diary", &TunnelOps { validate: &bad, reload: &reload, answers: &up }).unwrap_err();
    assert!(e.contains("did not validate") && e.contains("restored"), "{e}");
    assert_eq!(fs::read_to_string(&p).unwrap(), CONFIG, "the old config is back");

    let down = || Some("https://lightlifeurbangardens.com/go/approvals (502)".to_string());
    let before = reloads.get();
    let e = apply_ingress(p.to_str().unwrap(), &route(3510), "wine-diary", &TunnelOps { validate: &ok, reload: &reload, answers: &down }).unwrap_err();
    assert!(e.contains("/go/approvals") && e.contains("restored"), "{e}");
    assert_eq!(reloads.get(), before + 2, "reload, then reload back once");
    assert_eq!(fs::read_to_string(&p).unwrap(), CONFIG);
    let _ = fs::remove_dir_all(&d);
}

/// The route is read from the generated SETTINGS; a taken port or no chorus model refuses.
#[test]
fn the_route_comes_from_the_model_and_a_taken_port_is_refused_5078() {
    let d = tmp("model");
    fs::create_dir_all(d.join("api/src")).unwrap();
    fs::write(d.join("api/src/model.rs"), "pub const SETTINGS: &[(&str, &str)] = &[\n    (\"public.host\", \"chorusconsulting.ai\"),\n    (\"public.path\", \"/wine-diary\"),\n    (\"server.bind\", \"127.0.0.1:3510\"),\n];\n").unwrap();
    assert_eq!(model_route(d.to_str().unwrap()).unwrap(), Some(route(3510)));
    // NEGATIVE PROOF (gate-quality 17:1x): a path carrying regex characters never reaches the ingress rule
    for bad in ["/wine.*", "/a(b)", "/x$", "wine-diary", "/"] {
        fs::write(d.join("api/src/model.rs"), format!("pub const SETTINGS: &[(&str, &str)] = &[\n    (\"public.host\", \"chorusconsulting.ai\"),\n    (\"public.path\", \"{bad}\"),\n    (\"server.bind\", \"127.0.0.1:3510\"),\n];\n")).unwrap();
        assert!(model_route(d.to_str().unwrap()).unwrap_err().contains("not a plain /<prefix>"), "{bad} must be refused");
    }
    assert_eq!(route_port_refused(&route(3510), &[3392, 3393]), None);
    // NEGATIVE PROOF: principles-api's port, and an unread chorus model
    assert!(route_port_refused(&route(3393), &[3392, 3393]).unwrap().contains("another chorus product"));
    assert!(route_port_refused(&route(3510), &[]).unwrap().contains("no chorus checkout"));
    // the real chorus model names at least pulse's and principles' ports
    let chorus = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("../../..");
    let ports = chorus_ports(chorus.to_str().unwrap());
    assert!(ports.contains(&3392) && ports.contains(&3393), "{ports:?}");
    let _ = fs::remove_dir_all(&d);
}
