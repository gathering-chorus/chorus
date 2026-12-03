// @test-type: unit — real files in a temp folder; no npm, no launchd
// @domain: builds
// @card: #5060 · owner: silas
// #5060 AC4 — a TS dist is placed by sha256. NEGATIVE PROOF: a copy whose sha is not the
// bundle's is refused and removed, so nothing unverified is left where the daemon reads.
use werk_deploy::{promote_dist, tree_sha};

fn src(tag: &str) -> (std::path::PathBuf, String) {
    let d = std::env::temp_dir().join(format!("dist-5060-{}-{}", tag, std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("src/sub")).unwrap();
    std::fs::write(d.join("src/index.js"), "a\n").unwrap();
    std::fs::write(d.join("src/sub/b.js"), "b\n").unwrap();
    let sha = tree_sha(d.join("src").to_str().unwrap()).unwrap();
    (d, sha)
}

#[test]
fn a_dist_with_the_bundles_sha_is_placed() {
    let (d, sha) = src("ok");
    let dst = d.join("dist");
    promote_dist(d.join("src").to_str().unwrap(), dst.to_str().unwrap(), &sha).expect("placed");
    assert_eq!(tree_sha(dst.to_str().unwrap()).unwrap(), sha);
}

#[test]
fn negative_a_dist_whose_sha_differs_is_refused_and_removed() {
    let (d, _) = src("bad");
    let dst = d.join("dist");
    let e = promote_dist(d.join("src").to_str().unwrap(), dst.to_str().unwrap(), "0000").expect_err("refused");
    assert!(e.contains("refused"), "{e}");
    assert!(!dst.exists(), "the unverified copy is not left in place");
}

#[test]
fn negative_an_unreadable_file_fails_the_hash_instead_of_hashing_a_partial_list() {
    let (d, _) = src("unreadable");
    let f = d.join("src/sub/b.js");
    std::fs::set_permissions(&f, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
    let r = tree_sha(d.join("src").to_str().unwrap());
    std::fs::set_permissions(&f, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
    assert!(r.is_err(), "an unreadable dist file must fail the hash, got {:?}", r);
}

#[test]
fn a_name_with_a_space_is_hashed_not_split() {
    let (d, sha) = src("space");
    std::fs::write(d.join("src/a b.js"), "c\n").unwrap();
    let with = tree_sha(d.join("src").to_str().unwrap()).expect("hashes");
    assert_ne!(with, sha, "the spaced file counts");
}
