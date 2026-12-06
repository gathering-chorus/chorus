// @test-type: integration — signs a freshly compiled binary with werk-build's product signer and reads codesign back
// @domain: builds
// @card: #5078
//! #5078 AC4 (Jeff 19:51) — werk-build signs product binaries ad hoc with the stable identifier
//! com.chorus.product.<bin>: the signature macOS accepted for com.wine-diary.api. With the
//! Chorus Local Signing certificate, launchd refused the binary at launch (OS_REASON_CODESIGNING,
//! #5068 land 19:00), so a certificate-signed product binary is refused by the build, by name.
use std::fs;
use std::process::Command;
use werk_build::{product_signature_refused, sign_product_binary};

fn codesign_dv(bin: &str) -> String {
    let o = Command::new("codesign").args(["-dvv", bin]).output().unwrap();
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

#[test]
fn a_product_binary_is_signed_ad_hoc_with_its_stable_identifier_5078() {
    if !cfg!(target_os = "macos") { return; }
    let dir = std::env::temp_dir().join(format!("wb-5078-adhoc-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let (src, bin) = (dir.join("tiny.rs"), dir.join("wine-diary-api"));
    fs::write(&src, "fn main() {}\n").unwrap();
    assert!(Command::new("rustc").args([src.to_str().unwrap(), "-o", bin.to_str().unwrap()]).status().unwrap().success());
    // a stray identity in the environment changes nothing: product binaries are never cert-signed
    std::env::set_var("CHORUS_SIGNING_IDENTITY", "9086CB9855BC4642CA03D0B6415A50BD90B86AE3");
    sign_product_binary(bin.to_str().unwrap(), "wine-diary-api").unwrap();
    std::env::remove_var("CHORUS_SIGNING_IDENTITY");
    let info = codesign_dv(bin.to_str().unwrap());
    assert!(info.contains("Signature=adhoc"), "{info}");
    assert!(info.contains("Identifier=com.chorus.product.wine-diary-api"), "{info}");
    assert!(!info.contains("Authority="), "{info}");
    assert_eq!(product_signature_refused(&info, "wine-diary-api"), None);
    let _ = fs::remove_dir_all(&dir);
}

/// Kade 19:54 — a bundle kept for the commit with a wrongly signed product is set aside, so the
/// rebuild's ad hoc binary is kept; a rightly signed one stays. NEGATIVE PROOF: the wrong one
/// (a bare linker-signed binary) is the one moved.
#[test]
fn negative_proof_a_kept_bundle_with_a_wrong_signature_is_set_aside_5078() {
    if !cfg!(target_os = "macos") { return; }
    let w = std::env::temp_dir().join(format!("wb-5078-aside-{}", std::process::id()));
    let _ = fs::remove_dir_all(&w);
    let (src, bin) = (w.join("tiny.rs"), w.join("target/bundles/c0ffee/product/wine-diary-api"));
    fs::create_dir_all(bin.parent().unwrap()).unwrap();
    fs::write(&src, "fn main() {}\n").unwrap();
    assert!(Command::new("rustc").args([src.to_str().unwrap(), "-o", bin.to_str().unwrap()]).status().unwrap().success());
    let ws = w.to_str().unwrap();
    let note = werk_build::set_aside_refused_bundle(ws, "c0ffee", "wine-diary-api").unwrap().expect("set aside");
    assert!(note.contains("refused") && !w.join("target/bundles/c0ffee").exists(), "{note}");
    // a rightly signed kept bundle stays
    fs::create_dir_all(bin.parent().unwrap()).unwrap();
    assert!(Command::new("rustc").args([src.to_str().unwrap(), "-o", bin.to_str().unwrap()]).status().unwrap().success());
    sign_product_binary(bin.to_str().unwrap(), "wine-diary-api").unwrap();
    assert_eq!(werk_build::set_aside_refused_bundle(ws, "c0ffee", "wine-diary-api").unwrap(), None);
    assert!(bin.is_file());
    let _ = fs::remove_dir_all(&w);
}

/// NEGATIVE PROOF: a certificate-signed product binary (the #5068 19:00 shape), and one with no
/// stable identifier, are refused by name.
#[test]
fn negative_proof_a_cert_signed_product_binary_is_refused_5078() {
    let cert = "Executable=/x/wine-diary-api\nIdentifier=com.chorus.product.wine-diary-api\nFormat=Mach-O thin (arm64)\nCodeDirectory v=20400 size=35098 flags=0x0(none) hashes=1091+2 location=embedded\nSignature size=1819\nAuthority=Chorus Local Signing\nTeamIdentifier=not set\n";
    let why = product_signature_refused(cert, "wine-diary-api").expect("refused");
    assert!(why.contains("certificate") && why.contains("Chorus Local Signing"), "{why}");
    let linker = "Executable=/x/wine-diary-api\nIdentifier=wine-diary-api-55554944a1b2\nCodeDirectory v=20400 size=1 flags=0x20002(adhoc,linker-signed)\nSignature=adhoc\n";
    assert!(product_signature_refused(linker, "wine-diary-api").expect("refused").contains("com.chorus.product.wine-diary-api"));
}
