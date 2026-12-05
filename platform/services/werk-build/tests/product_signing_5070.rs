// @test-type: integration — invokes `sign_product_binary` on a compiled binary and verifies codesign metadata
// @domain: builds
// @card: #5070
//! #5070 AC3 — `werk-build` signs product binaries with a stable Chorus Local Signing identity
//! (`9086CB9855BC4642CA03D0B6415A50BD90B86AE3`) and identifier (`com.chorus.product.<bin>`),
//! matching `build-signed.sh`, never leaving an ad-hoc linker-signed binary.
//! NEGATIVE PROOF: a missing/unknown signing identity fails loud rather than falling back to ad-hoc.
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use werk_build::{
    product_signing_identifier, product_signing_identity, sign_product_binary, PRODUCT_SIGNING_IDENTITY,
};

fn tmp_dir(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let p = std::env::temp_dir().join(format!("werk-build-5070-{tag}-{}-{n}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    p
}

#[test]
fn product_signing_defaults_to_chorus_local_signing_and_stable_identifier_5070() {
    assert_eq!(PRODUCT_SIGNING_IDENTITY, "9086CB9855BC4642CA03D0B6415A50BD90B86AE3");
    assert_eq!(product_signing_identifier("wine-diary-api"), "com.chorus.product.wine-diary-api");
    std::env::remove_var("CHORUS_SIGNING_IDENTITY");
    assert_eq!(product_signing_identity(), PRODUCT_SIGNING_IDENTITY);
}

#[test]
fn sign_product_binary_applies_stable_identifier_and_refuses_unknown_identity_5070() {
    if !cfg!(target_os = "macos") {
        return;
    }
    let dir = tmp_dir("sign");
    let src = dir.join("tiny.rs");
    let bin = dir.join("wine-diary-api");
    fs::write(&src, "fn main() {}\n").unwrap();
    let status = Command::new("rustc").args([src.to_str().unwrap(), "-o", bin.to_str().unwrap()]).status().unwrap();
    assert!(status.success(), "rustc failed");

    // NEGATIVE PROOF: unknown signing identity must fail loud, never fall back to ad-hoc
    std::env::set_var("CHORUS_SIGNING_IDENTITY", "nonexistent-chorus-5070-identity");
    let err = sign_product_binary(bin.to_str().unwrap(), "wine-diary-api").unwrap_err();
    assert!(err.contains("codesign"), "{err}");

    // Use Chorus Local Signing when present in current keychain; otherwise ad-hoc still sets stable identifier
    let has_cert = Command::new("security")
        .args(["find-identity", "-v", "-p", "codesigning"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(PRODUCT_SIGNING_IDENTITY))
        .unwrap_or(false);
    if has_cert {
        std::env::remove_var("CHORUS_SIGNING_IDENTITY");
    } else {
        std::env::set_var("CHORUS_SIGNING_IDENTITY", "-");
    }
    sign_product_binary(bin.to_str().unwrap(), "wine-diary-api").unwrap();
    std::env::remove_var("CHORUS_SIGNING_IDENTITY");

    let info = Command::new("codesign").args(["-dvvv", bin.to_str().unwrap()]).output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&info.stdout), String::from_utf8_lossy(&info.stderr));
    assert!(text.contains("Identifier=com.chorus.product.wine-diary-api"), "{text}");
    if has_cert {
        assert!(!text.contains("Signature=adhoc"), "must not stay adhoc when Chorus Local Signing cert is present:\n{text}");
        assert!(text.contains("Authority=Chorus Local Signing"), "{text}");
    }
    let _ = fs::remove_dir_all(&dir);
}
