// @test-type: unit — open_logs against fixture account folders; no real account is touched
// @domain: builds
// @card: #5090
//! #5090 AC3 — the product-installer opens the account's logs to Chorus's log shipper:
//! logs/ 0750 and each plain file in it 0640, so promtail (in the folder's group) can read
//! the API's log. NEGATIVE PROOFS: a missing logs/ is said, never silently fine; a link in
//! logs/ is not followed; and a folder left closed (0700) is what the check catches.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use werk_deploy::product_release::{open_logs, LOGS};

fn account(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("wd-5090-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn mode(p: &std::path::Path) -> u32 {
    fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777
}

fn readable_by_group(d: &std::path::Path) -> bool {
    mode(d) & 0o050 == 0o050 && mode(&d.join("api.log")) & 0o040 == 0o040
}

#[test]
fn a_closed_log_folder_and_its_log_are_opened_to_the_group() {
    let a = account("open");
    let logs = a.join(LOGS);
    fs::create_dir_all(&logs).unwrap();
    fs::write(logs.join("api.log"), "{\"event\":\"api.started\"}\n").unwrap();
    fs::set_permissions(&logs, fs::Permissions::from_mode(0o700)).unwrap();
    fs::set_permissions(logs.join("api.log"), fs::Permissions::from_mode(0o600)).unwrap();
    // NEGATIVE PROOF: the check sees the closed state launchd leaves behind
    assert!(!readable_by_group(&logs), "a 0700 folder must read as closed, or the check proves nothing");
    let said = open_logs(a.to_str().unwrap());
    assert!(said.is_empty(), "{said:?}");
    assert_eq!(mode(&logs), 0o750);
    assert_eq!(mode(&logs.join("api.log")), 0o640);
    assert!(readable_by_group(&logs));
    let _ = fs::remove_dir_all(&a);
}

#[test]
fn a_missing_log_folder_is_said() {
    let a = account("missing");
    let said = open_logs(a.to_str().unwrap());
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("cannot be shipped"), "{said:?}");
    let _ = fs::remove_dir_all(&a);
}

#[test]
fn a_link_in_the_log_folder_is_not_followed() {
    let a = account("link");
    let logs = a.join(LOGS);
    fs::create_dir_all(&logs).unwrap();
    let outside = a.join("secret");
    fs::write(&outside, "x").unwrap();
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o600)).unwrap();
    std::os::unix::fs::symlink(&outside, logs.join("api.log")).unwrap();
    let said = open_logs(a.to_str().unwrap());
    assert!(said.is_empty(), "{said:?}");
    assert_eq!(mode(&outside), 0o600, "a link's target must stay closed");
    let _ = fs::remove_dir_all(&a);
}
