// @test-type: integration — a fixture product repo and a stand-in product binary that records
// how it was called; no launchd unit is started and nothing live is touched
// @domain: builds
// @card: #5065
//! #5065 AC5 (Jeff 16:03, found on #5064) — a product's demo loads the seed file from the
//! product repo (designing/data/demo-seed.trig) into its scratch store before the API starts,
//! and serves the product's page beside it, so Jeff signs in on the demo as an invited person.
//! NEGATIVE PROOF: with the seed file removed nothing is loaded, the demo store holds no one,
//! and the sign-in is refused; a seed that fails to load stops the demo.
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use werk_deploy::product_env::{demo_seed, product_env, product_env_leak, product_port, product_web, product_web_env,
    product_web_plist, product_web_port, seed_demo};

fn tmp(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let p = std::env::temp_dir().join(format!("wd-5065-ac5-{tag}-{}-{n}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    p
}

/// A product repo with (or without) its seed and page, and a binary that records its call.
fn world(tag: &str, seed: bool, exit: u8) -> (PathBuf, String, PathBuf) {
    let t = tmp(tag);
    let werk = t.join("wine-diary");
    fs::create_dir_all(werk.join("designing/data")).unwrap();
    fs::create_dir_all(werk.join("web")).unwrap();
    fs::write(werk.join("web/serve.py"), "# the page\n").unwrap();
    if seed {
        fs::write(werk.join("designing/data/demo-seed.trig"), "<urn:wine-diary:domains:security> { }\n").unwrap();
    }
    let calls = t.join("calls");
    let bin = t.join("wine-diary-api");
    fs::write(&bin, format!("#!/bin/sh\necho \"$@ store=$WINE_DIARY_STORE_PATH home=$HOME\" >> '{}'\nexit {exit}\n", calls.display())).unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    (werk, bin.to_string_lossy().into_owned(), calls)
}

#[test]
fn the_demo_loads_the_product_repo_s_seed_into_its_scratch_store_5065() {
    let (werk, bin, calls) = world("seed", true, 0);
    let w = werk.to_str().unwrap();
    let demo = format!("{w}/target/demo");
    let env = product_env("wine-diary", 3511, &demo, None);
    let seeded = seed_demo(&bin, w, &env).unwrap().expect("the seed was loaded");
    assert!(seeded.ends_with("designing/data/demo-seed.trig"), "{seeded}");
    let call = fs::read_to_string(&calls).unwrap();
    assert_eq!(call.trim(), format!("load {seeded} store={demo}/store home={demo}"), "loaded into the demo store, HOME the demo dir");
}

/// NEGATIVE PROOF: no seed file → nothing is loaded (the binary never runs), so the demo starts
/// empty and every sign-in, Jeff's included, is refused.
#[test]
fn negative_proof_without_the_seed_nothing_is_loaded_5065() {
    let (werk, bin, calls) = world("noseed", false, 0);
    let w = werk.to_str().unwrap();
    assert_eq!(demo_seed(w), None);
    assert_eq!(seed_demo(&bin, w, &product_env("wine-diary", 3511, "/x/target/demo", None)).unwrap(), None);
    assert!(!calls.exists(), "the binary ran with no seed to load");
}

/// NEGATIVE PROOF: a seed that does not load stops the demo; it never starts half-seeded.
#[test]
fn negative_proof_a_seed_that_fails_to_load_stops_the_demo_5065() {
    let (werk, bin, _) = world("bad", true, 1);
    let e = seed_demo(&bin, werk.to_str().unwrap(), &product_env("wine-diary", 3511, "/x/target/demo", None)).unwrap_err();
    assert!(e.contains("loading") && e.contains("failed"), "{e}");
}

/// The page: the repo's own server, beside the demo API, on its own port, inside the membrane.
#[test]
fn the_demo_serves_the_product_s_page_beside_its_api_5065() {
    let (werk, _, _) = world("page", true, 0);
    let w = werk.to_str().unwrap();
    let serve = product_web(w).expect("the repo's page server");
    let (api, web) = (product_port("silas").unwrap(), product_web_port("silas").unwrap());
    assert_ne!(api, web);
    let env = product_web_env("wine-diary", web, api, "/w/target/demo");
    let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap();
    assert_eq!(get("WINE_DIARY_API"), format!("http://127.0.0.1:{api}"), "the page talks to the demo API");
    assert_eq!(get("WINE_DIARY_WEB_BIND"), format!("0.0.0.0:{web}"));
    assert_eq!(get("WINE_DIARY_PHOTOS"), "/w/target/demo/photos", "photos in the demo dir, never ~/.wine-diary");
    assert_eq!(get("WINE_DIARY_WEB_BASE"), "", "the page at the root of its demo port");
    assert_eq!(product_web_env_leak(&env), None);
    let plist = product_web_plist("com.chorus.product-wine-diary-web.werk.silas", &serve, "/w/target/demo", &env);
    assert!(plist.contains(&format!("<string>/usr/bin/python3</string>\n    <string>{serve}</string>\n  </array>")), "{plist}");
    // NEGATIVE PROOF: a repo with no page server serves no page
    fs::remove_file(werk.join("web/serve.py")).unwrap();
    assert_eq!(product_web(w), None);
}

fn product_web_env_leak(env: &[(String, String)]) -> Option<String> {
    product_env_leak(env, "wine-diary")
}

/// Every role's page port is clear of every role's API port.
#[test]
fn page_ports_never_collide_with_api_ports_5065() {
    for r in ["silas", "kade", "wren"] {
        let web = product_web_port(r).unwrap();
        for o in ["silas", "kade", "wren"] {
            assert_ne!(web, product_port(o).unwrap(), "{r} page vs {o} api");
        }
    }
}
