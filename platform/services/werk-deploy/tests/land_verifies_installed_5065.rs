// @test-type: integration — real signed files in a fixture bundle and a fixture bin dir, read
// with codesign the way the land reads them; nothing in ~/.chorus/bin is touched
// @domain: builds
// @card: #5065
//! #5065 AC1 — a land checks every binary it installed against the commit's bundle before
//! it says done. #5060 and #4522 landed with chorus-make and chorus-crawl stale in
//! ~/.chorus/bin, and the Deployment row stamped the stale cdhash (Borg Queen 16:58).
//! NEGATIVE PROOF: a stale binary planted after the install turns the land red.

use std::fs;
use std::path::{Path, PathBuf};
use werk_deploy::installed_gate::{expected_from_bundle, installed_verdict};
use werk_deploy::{deployment_name_names_unit, resolve_binary_target_path, signed_cdhash};

fn tmp(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let p = std::env::temp_dir().join(format!("land-5065-{tag}-{}-{n}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    p
}

fn cdhash(f: &str) -> Option<String> { signed_cdhash(f).ok() }

/// a bundle holding two binaries (a verb and its sibling, like chorus-make's), and the
/// bin dir the land installed them into: `<bin>-bin` behind a wrapper, as canonical does
struct World { t: PathBuf, bundle: PathBuf, bin: PathBuf, bins: Vec<String> }

fn world(tag: &str) -> World {
    let t = tmp(tag);
    let (bundle, bin) = (t.join("bundle/rust"), t.join("bin"));
    fs::create_dir_all(&bundle).unwrap();
    fs::create_dir_all(&bin).unwrap();
    let bins = vec!["tool-make".to_string(), "tool-crawl".to_string()];
    for b in &bins {
        fs::copy("/usr/bin/true", bundle.join(b)).unwrap();
        fs::copy("/usr/bin/true", bin.join(format!("{b}-bin"))).unwrap();
        fs::write(bin.join(b), "#!/bin/sh\n").unwrap();
    }
    World { t, bundle, bin, bins }
}

fn verdict(w: &World) -> Result<usize, String> {
    let bundle_file = |b: &str| Some(w.bundle.join(b)).filter(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned());
    let expected = expected_from_bundle(&w.bins, &bundle_file, &cdhash)?;
    let installed = |b: &str| cdhash(&resolve_binary_target_path(&w.bin.join(b).to_string_lossy()));
    installed_verdict(&expected, &installed)
}

#[test]
fn every_installed_binary_matching_the_bundle_lets_the_land_say_done_5065() {
    let w = world("ok");
    assert_eq!(verdict(&w), Ok(2));
    let _ = fs::remove_dir_all(&w.t);
}

/// NEGATIVE PROOF: a stale binary planted after the install (the sibling, as chorus-crawl
/// was) turns the land red, naming the binary and both cdhashes.
#[test]
fn negative_proof_a_stale_binary_planted_after_the_install_turns_the_land_red_5065() {
    let w = world("stale");
    fs::copy("/usr/bin/false", w.bin.join("tool-crawl-bin")).unwrap();
    let e = verdict(&w).unwrap_err();
    assert!(e.contains("tool-crawl: installed cdhash"), "{e}");
    assert!(!e.contains("tool-make:"), "the matching binary is not named: {e}");
    let _ = fs::remove_dir_all(&w.t);
}

/// NEGATIVE PROOFS: a binary that is gone, a bundle that lacks one, and a land that names
/// nothing to check are each red, never a vacuous pass.
#[test]
fn negative_proof_missing_installs_missing_bundle_entries_and_empty_lists_are_red_5065() {
    let w = world("missing");
    fs::remove_file(w.bin.join("tool-make-bin")).unwrap();
    fs::remove_file(w.bin.join("tool-make")).unwrap();
    assert!(verdict(&w).unwrap_err().contains("tool-make: no installed binary"));
    fs::remove_file(w.bundle.join("tool-crawl")).unwrap();
    assert!(verdict(&w).unwrap_err().contains("tool-crawl is not in this commit's bundle"));
    assert!(installed_verdict(&[], &|_: &str| Some("x".into())).unwrap_err().contains("nothing verified"));
    let _ = fs::remove_dir_all(&w.t);
}

/// Borg Queen guard B — a row name is read whole for a hyphenated unit; the old split read
/// `wine-diary-api` as `api`. NEGATIVE PROOF: a shorter or longer unit, or a name without
/// a numeric card and epoch, never matches.
#[test]
fn a_deployment_name_names_its_whole_hyphenated_unit_5065() {
    assert!(deployment_name_names_unit("dep-5064-wine-diary-api-1796420430", "wine-diary-api"));
    assert!(deployment_name_names_unit("dep-4773-werk-deploy-1731170000", "werk-deploy"));
    assert!(!deployment_name_names_unit("dep-5064-wine-diary-api-1796420430", "api"));
    assert!(!deployment_name_names_unit("dep-4773-werk-deploy-1731170000", "werk"));
    assert!(!deployment_name_names_unit("dep-prior-testbin", "testbin"));
    assert!(!deployment_name_names_unit("dep-5064-wine-diary-api-x", "wine-diary-api"));
    let _ = Path::new("/");
}
