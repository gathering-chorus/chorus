// @test-type: unit — the pure bundle lookup; no files, no cargo
// @domain: builds
// @card: #5060 · owner: silas
//! #5060 AC2 — the test step uses the commit's bundled build for a target the bundle
//! holds, and only for that target. NEGATIVE PROOF: a target the bundle does not hold
//! (another binary, another crate, a TS unit asked for as rust) is not matched, so it
//! cannot be passed off as bundled.
use werk_test::{bundle_unit_for, package_name_at, BuildTarget, BundleEntry};

/// The real reader, on this repo's real package dirs.
fn real(p: &str) -> String {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("cargo test sets it");
    package_name_at(&std::path::Path::new(&manifest).join("../../..").join(p))
}

fn e(kind: &str, name: &str, rel: &str) -> BundleEntry {
    BundleEntry { kind: kind.into(), name: name.into(), hash: "H".into(), rel: rel.into() }
}

fn bundle() -> Vec<BundleEntry> {
    vec![e("rust", "werk-build", "rust/werk-build"), e("ts", "chorus-api", "ts/chorus-api/dist"),
         e("ts", "chorus-messaging", "ts/chorus-messaging/dist")]
}

#[test]
fn a_bundled_binary_crate_or_package_is_found() {
    let b = bundle();
    assert_eq!(bundle_unit_for(&BuildTarget::Bin("werk-build".into()), &b, &real).map(|x| &x.name[..]), Some("werk-build"));
    assert_eq!(bundle_unit_for(&BuildTarget::Crate("werk-build".into()), &b, &real).map(|x| &x.name[..]), Some("werk-build"));
    // the real dirs, whose basenames are not their package names (Borg Queen's catch)
    assert_eq!(bundle_unit_for(&BuildTarget::Package("platform/api".into()), &b, &real).map(|x| &x.name[..]), Some("chorus-api"));
    assert_eq!(bundle_unit_for(&BuildTarget::Package("platform/pulse".into()), &b, &real).map(|x| &x.name[..]), Some("chorus-messaging"));
}

#[test]
fn negative_a_target_the_bundle_does_not_hold_is_not_matched() {
    let b = bundle();
    assert!(bundle_unit_for(&BuildTarget::Bin("werk-test".into()), &b, &real).is_none(), "another binary");
    assert!(bundle_unit_for(&BuildTarget::Crate("werk-deploy".into()), &b, &real).is_none(), "another crate");
    assert!(bundle_unit_for(&BuildTarget::Bin("chorus-api".into()), &b, &real).is_none(), "a ts unit asked for as a binary");
    assert!(bundle_unit_for(&BuildTarget::Package("directing/clearing".into()), &b, &real).is_none(), "a package the bundle does not hold");
    // a dir named like a bundled unit, whose package.json names something else, is not it
    let renamed = |_: &str| "something-else".to_string();
    assert!(bundle_unit_for(&BuildTarget::Package("x/chorus-api".into()), &b, &renamed).is_none(), "matched by name, never by dir");
    assert!(bundle_unit_for(&BuildTarget::Bin("werk-build".into()), &[], &real).is_none(), "an empty bundle holds nothing");
}
