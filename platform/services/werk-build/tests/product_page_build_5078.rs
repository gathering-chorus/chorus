// @test-type: integration — real npm on a fixture web/ with no dependencies, in a temp dir
// @domain: builds
// @card: #5078
//! #5078 AC3 (Jeff 17:54) — werk-build builds a target repo's page: with web/package.json,
//! `npm ci` + `npm run build` run in web/ and web/dist/index.html must exist after. A product
//! with no web/package.json has no page and builds as before.
use std::fs;
use std::path::PathBuf;
use werk_build::build_product_page;

fn werk(tag: &str, build: &str) -> PathBuf {
    let w = std::env::temp_dir().join(format!("wb-5078-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&w);
    fs::create_dir_all(w.join("web")).unwrap();
    fs::write(w.join("web/package.json"), format!(
        "{{\"name\":\"page\",\"version\":\"1.0.0\",\"private\":true,\"scripts\":{{\"build\":\"{build}\"}}}}\n")).unwrap();
    fs::write(w.join("web/package-lock.json"),
        "{\"name\":\"page\",\"version\":\"1.0.0\",\"lockfileVersion\":3,\"requires\":true,\"packages\":{\"\":{\"name\":\"page\",\"version\":\"1.0.0\"}}}\n").unwrap();
    w
}

#[test]
fn a_product_with_a_page_builds_web_dist_5078() {
    let w = werk("ok", "mkdir -p dist && echo '<h1>page</h1>' > dist/index.html");
    // a stale dist from an earlier build is cleared first
    fs::create_dir_all(w.join("web/dist")).unwrap();
    fs::write(w.join("web/dist/stale.html"), "old").unwrap();
    let dist = build_product_page(w.to_str().unwrap()).unwrap().expect("a page");
    assert!(dist.ends_with("web/dist"), "{dist}");
    assert_eq!(fs::read_to_string(w.join("web/dist/index.html")).unwrap().trim(), "<h1>page</h1>");
    assert!(!w.join("web/dist/stale.html").exists(), "the stale page is gone");
    let none = std::env::temp_dir().join(format!("wb-5078-none-{}", std::process::id()));
    fs::create_dir_all(&none).unwrap();
    assert_eq!(build_product_page(none.to_str().unwrap()).unwrap(), None, "no web/package.json: no page");
    let _ = (fs::remove_dir_all(&w), fs::remove_dir_all(&none));
}

/// NEGATIVE PROOF: a web build that leaves no web/dist fails by name; a failing build too.
#[test]
fn negative_proof_a_build_with_no_dist_fails_by_name_5078() {
    let w = werk("nodist", "true");
    let e = build_product_page(w.to_str().unwrap()).unwrap_err();
    assert!(e.contains("left no") && e.contains("index.html"), "{e}");
    let w2 = werk("fails", "exit 3");
    let e = build_product_page(w2.to_str().unwrap()).unwrap_err();
    assert!(e.contains("npm run build"), "{e}");
    let _ = (fs::remove_dir_all(&w), fs::remove_dir_all(&w2));
}
