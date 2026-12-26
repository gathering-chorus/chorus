// @test-type: integration — real npm on a fixture web/ with no dependencies, in a temp dir
// @domain: builds
// @card: #5078
//! #5078 AC3 (Jeff 17:54) — werk-build builds a target repo's page: with web/package.json,
//! `npm ci` + `npm run build` run in web/ and web/dist/index.html must exist after. A product
//! with no web/package.json has no page and builds as before.
use std::fs;
use std::path::PathBuf;
use werk_build::{build_product_data, build_product_page};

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

// #5169 — the data step (parallel to the page): a target repo with designing/tools/build-release-data.sh
// has werk-build run it, and on exit 0 with the file written, target/release-data/data.trig is the
// release's data drop (product_data_drop reads it on deploy). No script → no drop. A stale drop never survives.
fn werk_data(tag: &str, script: &str) -> PathBuf {
    let w = std::env::temp_dir().join(format!("wb-5169-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&w);
    fs::create_dir_all(w.join("designing/tools")).unwrap();
    let s = w.join("designing/tools/build-release-data.sh");
    fs::write(&s, format!("#!/bin/sh\n{script}\n")).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&s, fs::Permissions::from_mode(0o755)).unwrap();
    w
}

#[test]
fn the_data_step_writes_the_release_drop_5169() {
    // the script writes the drop at $2 → Ok(Some) and target/release-data/data.trig present
    let w = werk_data("ok", "mkdir -p \"$(dirname \"$2\")\"; echo 'drop' > \"$2\"");
    let out = build_product_data(w.to_str().unwrap()).unwrap().expect("a data drop");
    assert!(out.ends_with("target/release-data/data.trig"), "{out}");
    assert!(w.join("target/release-data/data.trig").is_file(), "the drop file exists");
    // NEGATIVE PROOF: a script that exits 0 but writes no file fails the build. The assertion matches
    // a phrase of the MESSAGE ("produced no usable drop"), NOT the temp path — the old
    // contains("no") was hollow because the temp dir name itself contains "no".
    let w2 = werk_data("silent", "true");
    let e = build_product_data(w2.to_str().unwrap()).unwrap_err();
    assert!(e.contains("build-release-data.sh") && e.contains("produced no usable drop"), "{e}");
    // NEGATIVE PROOF: a zero-byte drop (exit 0, empty file) is not a drop and fails the build
    let w2b = werk_data("blank", "mkdir -p \"$(dirname \"$2\")\"; : > \"$2\"");
    let e = build_product_data(w2b.to_str().unwrap()).unwrap_err();
    assert!(e.contains("produced no usable drop"), "{e}");
    // NEGATIVE PROOF: a removal error other than NotFound is fatal, never swallowed — make
    // target/release-data a FILE so remove_dir_all fails with NotADirectory (not NotFound)
    let w6 = werk_data("badclear", "true");
    fs::create_dir_all(w6.join("target")).unwrap();
    fs::write(w6.join("target/release-data"), "not a dir").unwrap();
    let e = build_product_data(w6.to_str().unwrap()).unwrap_err();
    assert!(e.contains("cannot clear a stale"), "{e}");
    // NEGATIVE PROOF: a script that exits non-zero fails the build — and it writes a file FIRST, so
    // only the exit-status check (not the no-file check) can catch it, keeping that guard honest
    let w3 = werk_data("fails", "mkdir -p \"$(dirname \"$2\")\"; echo x > \"$2\"; exit 3");
    let e = build_product_data(w3.to_str().unwrap()).unwrap_err();
    assert!(e.contains("build-release-data.sh"), "{e}");
    let _ = (fs::remove_dir_all(&w), fs::remove_dir_all(&w2), fs::remove_dir_all(&w2b), fs::remove_dir_all(&w6), fs::remove_dir_all(&w3));
}

#[test]
fn no_script_builds_no_drop_and_a_stale_drop_is_removed_5169() {
    let w = std::env::temp_dir().join(format!("wb-5169-noscript-{}", std::process::id()));
    let _ = fs::remove_dir_all(&w);
    fs::create_dir_all(&w).unwrap();
    // a stale drop left by an earlier build, with no script present now
    fs::create_dir_all(w.join("target/release-data")).unwrap();
    fs::write(w.join("target/release-data/data.trig"), "stale").unwrap();
    assert_eq!(build_product_data(w.to_str().unwrap()).unwrap(), None, "no script: no drop");
    // NEGATIVE PROOF: the stale drop is removed before the (absent) step, so nothing stale ships
    assert!(!w.join("target/release-data/data.trig").exists(), "the stale drop is gone");
    let _ = fs::remove_dir_all(&w);
}
