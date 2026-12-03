// @test-type: unit — the pure bundle lookup; no files, no cargo
// @domain: builds
// @card: #5060 · owner: silas
//! #5060 AC2 — the test step uses the commit's bundled build for a target the bundle
//! holds, and only for that target. NEGATIVE PROOF: a target the bundle does not hold
//! (another binary, another crate, a TS unit asked for as rust) is not matched, so it
//! cannot be passed off as bundled.
use werk_test::{bundle_unit_for, BuildTarget, BundleEntry};

fn e(kind: &str, name: &str, rel: &str) -> BundleEntry {
    BundleEntry { kind: kind.into(), name: name.into(), hash: "H".into(), rel: rel.into() }
}

fn bundle() -> Vec<BundleEntry> {
    vec![e("rust", "werk-build", "rust/werk-build"), e("ts", "chorus-api", "ts/chorus-api/dist")]
}

#[test]
fn a_bundled_binary_crate_or_package_is_found() {
    let b = bundle();
    assert_eq!(bundle_unit_for(&BuildTarget::Bin("werk-build".into()), &b).map(|x| &x.name[..]), Some("werk-build"));
    assert_eq!(bundle_unit_for(&BuildTarget::Crate("werk-build".into()), &b).map(|x| &x.name[..]), Some("werk-build"));
    assert_eq!(bundle_unit_for(&BuildTarget::Package("platform/services/chorus-api".into()), &b).map(|x| &x.name[..]), Some("chorus-api"));
}

#[test]
fn negative_a_target_the_bundle_does_not_hold_is_not_matched() {
    let b = bundle();
    assert!(bundle_unit_for(&BuildTarget::Bin("werk-test".into()), &b).is_none(), "another binary");
    assert!(bundle_unit_for(&BuildTarget::Crate("werk-deploy".into()), &b).is_none(), "another crate");
    assert!(bundle_unit_for(&BuildTarget::Bin("chorus-api".into()), &b).is_none(), "a ts unit asked for as a binary");
    assert!(bundle_unit_for(&BuildTarget::Package("platform/services/chorus-api-x".into()), &b).is_none(), "a package whose name only starts the same");
    assert!(bundle_unit_for(&BuildTarget::Bin("werk-build".into()), &[]).is_none(), "an empty bundle holds nothing");
}
