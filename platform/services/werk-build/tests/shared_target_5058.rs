// @domain: builds
//! #5058 AC3 — werks share ONE build folder per account, outside every checkout, so a
//! card's werk no longer carries its own copy of the workspace's build output; the
//! binaries a card runs are copied into its own werk, so a werk never runs another
//! werk's binary (the PATH slot and built_binary() still name the werk).
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use werk_build::{built_binary, install_werk_bin, shared_target_dir};

fn tmp(tag: &str) -> PathBuf {
    let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("wb-5058-{}-{}", tag, n));
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn the_shared_folder_is_the_accounts_own_and_outside_every_werk() {
    assert_eq!(shared_target_dir("/Users/chorus-silas", None), "/Users/chorus-silas/.chorus/cargo-target");
    assert_eq!(shared_target_dir("/h", Some("/elsewhere")), "/elsewhere", "CHORUS_CARGO_TARGET names it");
    assert_eq!(shared_target_dir("/h", Some("  ")), "/h/.chorus/cargo-target", "blank is unset");
}

#[test]
fn a_built_binary_is_copied_into_the_werk_that_built_it() {
    let (shared, werk) = (tmp("shared"), tmp("werk"));
    fs::create_dir_all(shared.join("release")).unwrap();
    fs::write(shared.join("release/werk-test"), b"built-by-this-werk").unwrap();
    let to = install_werk_bin(shared.to_str().unwrap(), werk.to_str().unwrap(), "acct", "werk-test").unwrap();
    assert_eq!(to, built_binary(werk.to_str().unwrap(), "acct", "werk-test"));
    assert_eq!(fs::read(&to).unwrap(), b"built-by-this-werk");
}

#[test]
fn negative_proof_a_werk_never_keeps_another_werks_binary() {
    // werk B installed its werk-test earlier; werk A's build has none: A must not end up
    // with B's, and the copy must fail loudly rather than leave a stale file in place
    let (shared, werk) = (tmp("shared"), tmp("werk"));
    let stale = built_binary(werk.to_str().unwrap(), "acct", "werk-test");
    fs::create_dir_all(PathBuf::from(&stale).parent().unwrap()).unwrap();
    fs::write(&stale, b"stale-from-an-earlier-build").unwrap();
    let e = install_werk_bin(shared.to_str().unwrap(), werk.to_str().unwrap(), "acct", "werk-test").unwrap_err();
    assert!(e.contains("werk-test"), "{e}");
    assert!(!PathBuf::from(&stale).exists(), "the stale binary is removed, never run");
}

#[test]
fn canonical_keeps_its_own_folder_and_every_werk_uses_the_shared_one() {
    use werk_build::build_target_for;
    assert_eq!(build_target_for("/c", "/c/", "acct", "/s"), "/c/target/acct", "prod builds and the seed stay put");
    assert_eq!(build_target_for("/w/silas-1", "/c", "acct", "/s"), "/s");
}

#[test]
fn a_crates_binaries_come_from_its_manifest() {
    use werk_build::crate_bin_names;
    assert_eq!(crate_bin_names("[package]\nname = \"widget\"\n", true), vec!["widget"]);
    assert_eq!(crate_bin_names("[package]\nname=\"p\"\n[[bin]]\nname = \"a\"\npath=\"x\"\n[[bin]]\nname = \"b\"\n", false), vec!["a", "b"]);
    assert!(crate_bin_names("[workspace]\nmembers=[]\n", true).is_empty());
    // negative proof (navigator, 20:51): a lib-only crate (werk-teardown, chorus-oidc) builds no
    // binary, so none is copied and the build is not failed for a missing one
    assert!(crate_bin_names("[package]\nname = \"werk-teardown\"\n", false).is_empty());
}
