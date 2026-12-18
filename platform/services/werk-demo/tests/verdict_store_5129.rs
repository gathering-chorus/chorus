// @test-type: unit — the review verdict of record is written into a store only its owner account can touch.
// @domain: security
// @card: #5129
// @owner: wren
//! #5129 S1 — werk-demo's review step writes each gate's verdict into chorus-go's store
//! (`verdicts/` under `$CHORUS_GO_DIR`). The dir must be 0700 and the file 0600, owned by the
//! account the pipeline runs as, so no role account can write a verdict (Silas 12-18: hole #2 is
//! closed by the OS, not by convention). Both modes are asserted, so a later chmod 0755 regression
//! goes red, not just a wrong owner.
include!("../../shared/verdict_store.rs");

use std::os::unix::fs::{MetadataExt, PermissionsExt};

fn tmp_store() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("werk-demo-verdicts-{}-{}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()))
}

#[test]
fn verdict_lands_in_a_0700_dir_as_a_0600_file_owned_by_the_writer() {
    let store = tmp_store();
    let path = write_verdict(&store, 5129, "code", "fail", "src:code-review x — y", "p1", "run1").unwrap();
    let dir = store.join("verdicts");
    assert_eq!(std::fs::metadata(&store).unwrap().permissions().mode() & 0o777, 0o700, "store dir");
    assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700, "verdicts dir");
    let m = std::fs::metadata(&path).unwrap();
    assert_eq!(m.permissions().mode() & 0o777, 0o600, "verdict file");
    // the owner is the account that wrote it (the pipeline's), compared to a file this process made
    let probe = store.join("owner-probe");
    std::fs::write(&probe, "").unwrap();
    assert_eq!(m.uid(), std::fs::metadata(&probe).unwrap().uid());
    assert_eq!(path.file_name().unwrap().to_str().unwrap(), "5129-p1-code.json");
}

#[test]
fn an_open_store_dir_is_closed_again_on_write() {
    // NEGATIVE PROOF: a store someone opened to 0755 is forced back to 0700 by the writer.
    let store = tmp_store();
    std::fs::create_dir_all(store.join("verdicts")).unwrap();
    std::fs::set_permissions(store.join("verdicts"), std::fs::Permissions::from_mode(0o755)).unwrap();
    write_verdict(&store, 5129, "arch", "pass", "", "p1", "run1").unwrap();
    assert_eq!(std::fs::metadata(store.join("verdicts")).unwrap().permissions().mode() & 0o777, 0o700);
}

#[test]
fn the_body_is_valid_json_even_for_hostile_findings() {
    let store = tmp_store();
    let hostile = "a \"quoted\" \\ back\nslash\ttab \u{1}";
    let p = write_verdict(&store, 5129, "quality", "fail", hostile, "p1", "run1").unwrap();
    let body = std::fs::read_to_string(p).unwrap();
    assert!(body.starts_with("{\"gate\":\"quality\",\"result\":\"fail\",\"findings\":\""));
    assert!(body.contains(r#"a \"quoted\" \\ back\nslash\ttab \u0001"#), "{body}");
    assert!(!body.contains('\n'), "one line, no raw newline");
}

#[test]
fn file_names_cannot_leave_the_verdicts_dir() {
    assert_eq!(verdict_store_name(5129, "../../x", "code"), "5129-______x-code.json");
}

#[test]
fn the_store_location_ignores_env_a_role_could_set() {
    // NEGATIVE PROOF (Silas 16:02): CHORUS_GO_DIR or HOME pointed at a dir the role wrote must not
    // move the store. The answer comes from the directory service for the effective account.
    let honest = fixed_go_store_dir().unwrap();
    let home = std::env::var_os("HOME");
    std::env::set_var("CHORUS_GO_DIR", "/tmp/forged-go");
    std::env::set_var("HOME", "/tmp/forged-home");
    let after = fixed_go_store_dir().unwrap();
    std::env::remove_var("CHORUS_GO_DIR");
    match home { Some(h) => std::env::set_var("HOME", h), None => std::env::remove_var("HOME") }
    assert_eq!(after, honest);
    assert!(!after.starts_with("/tmp/forged-go") && !after.starts_with("/tmp/forged-home"), "{after:?}");
    assert!(after.ends_with(".chorus/go") && after.is_absolute(), "{after:?}");
}
