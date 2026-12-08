// @domain: domains
// @test-type: unit — the generated crate's source, as athena-gen writes it for a fixture with a redeem op
// @card: #5101
//! #5101 (Wren 20:08) — the allow-set exemption reaches the redeem route only. In the generated
//! crate, `verify_unlisted` is called once, inside `Auth::stranger`, and `stranger(` is called
//! only from redeem.rs; and the request log line takes no body, so a code in a redeem body
//! never reaches a log.
//! NEGATIVE PROOF: the same check on a copy with a planted `stranger(` call in rules.rs (a
//! second route skipping the allow-set) is refused, naming the file.
mod redeem_common;
use std::collections::BTreeMap;
use std::process::Command;

fn generated() -> BTreeMap<String, String> {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let base = std::env::temp_dir().join(format!("athena-gen-5101-reach-{}-{n}", std::process::id()));
    std::fs::create_dir_all(base.join("designing/ontology")).unwrap();
    std::fs::write(base.join("designing/ontology/m.ttl"), redeem_common::MODEL).unwrap();
    let out = base.join("api");
    let g = Command::new(env!("CARGO_BIN_EXE_athena-gen")).args(["generate", "--root"]).arg(&base)
        .args(["--product", "wine", "--out"]).arg(&out).arg("--verifier")
        .arg(redeem_common::repo().join("platform/services/chorus-oidc")).output().unwrap();
    assert!(g.status.success(), "{}", String::from_utf8_lossy(&g.stderr));
    let mut files = BTreeMap::new();
    for e in std::fs::read_dir(out.join("src")).unwrap() {
        let p = e.unwrap().path();
        files.insert(p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read_to_string(&p).unwrap());
    }
    let _ = std::fs::remove_dir_all(&base);
    files
}

/// Where the exemption may appear: `verify_unlisted` only in auth.rs, `.stranger(` only in redeem.rs.
fn exemption_reach(files: &BTreeMap<String, String>) -> Result<(), String> {
    for (f, text) in files {
        if f.ends_with("_tests.rs") {
            continue;
        }
        if text.contains("verify_unlisted") && f != "auth.rs" {
            return Err(format!("{f} calls verify_unlisted"));
        }
        if text.contains(".stranger(") && f != "redeem.rs" {
            return Err(format!("{f} calls Auth::stranger: a second route skipping the allow-set"));
        }
    }
    let auth = &files["auth.rs"];
    if auth.matches("verify_unlisted").count() != 1 || !auth.contains("pub fn stranger") {
        return Err("auth.rs must call verify_unlisted exactly once, inside stranger".into());
    }
    if !files["redeem.rs"].contains("who.stranger(") {
        return Err("redeem.rs no longer verifies its caller".into());
    }
    Ok(())
}

#[test]
fn the_allow_set_exemption_reaches_the_redeem_route_only_5101() {
    let files = generated();
    assert_eq!(exemption_reach(&files), Ok(()));
    // the request log line has no body parameter: a code in a body cannot reach it
    let reqlog = &files["reqlog.rs"];
    let sig = reqlog.lines().find(|l| l.contains("pub fn request(")).expect("reqlog::request");
    assert!(!sig.contains("body"), "{sig}");
}

#[test]
fn negative_proof_a_second_route_calling_stranger_is_refused_5101() {
    let mut files = generated();
    let rules = files.get_mut("rules.rs").unwrap();
    rules.push_str("\nfn leak(who: &crate::auth::Auth) { let _ = who.stranger(None); }\n");
    let e = exemption_reach(&files).unwrap_err();
    assert!(e.contains("rules.rs"), "{e}");
}
