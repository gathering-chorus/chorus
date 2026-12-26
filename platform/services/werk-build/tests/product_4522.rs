// @test-type: integration — real git and cargo on temp repos, a stand-in athena-gen; no live service
// @domain: builds
//! #4522 AC12 — a target repo card's build. Its werk (#3842 repo:<name>, told by the card's
//! label resolved through its Repository row, #5098 AC2) holds a model, not crates: werk-build generates the
//! product's API from it with athena-gen, builds it with cargo, and bundles the binary.
//! NEGATIVE PROOFS: a target repo whose card has no repo label is refused (never built as chorus),
//! a model that does not generate is red, and an API folder the repo does not ignore
//! is refused before anything is written into the werk.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use werk_build::build;

/// ATHENA_GEN is process env, read by build(): the tests that set it take this lock so a
/// parallel run never builds one test's werk with another's generator (Kade 10:11).
static ENV: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn tmp(tag: &str) -> PathBuf {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let p = std::env::temp_dir().join(format!("wb-4522-{tag}-{}-{n}", std::process::id()));
    fs::create_dir_all(&p).unwrap();
    p
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git").arg("-C").arg(dir)
        .args(["-c", "user.email=t@t", "-c", "user.name=t", "-c", "commit.gpgsign=false"])
        .args(args).status().unwrap().success();
    assert!(ok, "git {args:?} in {}", dir.display());
}

fn write(p: &Path, body: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, body).unwrap();
}

/// A stand-in athena-gen: `generate --root R --product P --out O --verifier V` writes a
/// one-file crate named `<P>-api` to O, or fails when the product is `broken`.
/// #5098 AC2 — point target_werk at this world's board and door stand-ins (call under ENV).
fn seams(t: &Path) {
    std::env::set_var("CHORUS_CARDS_BIN", t.join("cards"));
    std::env::set_var("CHORUS_REPOSITORIES_URL", format!("file://{}", t.join("repositories.json").display()));
}

fn fake_athena_gen(dir: &Path) -> PathBuf {
    let p = dir.join("athena-gen");
    fs::write(&p, r#"#!/bin/sh
while [ $# -gt 0 ]; do case "$1" in --product) prod="$2"; shift ;; --out) out="$2"; shift ;; esac; shift; done
[ "$prod" = broken ] && { echo "product 'broken' has no domains in the model" >&2; exit 1; }
mkdir -p "$out/src"
printf '[package]\nname = "%s-api"\nversion = "0.1.0"\nedition = "2021"\n[workspace]\n' "$prod" > "$out/Cargo.toml"
echo 'fn main() { println!("ok"); }' > "$out/src/main.rs"
"#).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    p
}

/// home: a chorus-like repo; the werk: a worktree of a separate repo named `repo`,
/// on branch silas/<card>, its card with or without the repo:<repo> label (#5098: the board
/// and the door are stand-ins in the temp dir, set by `seams` under the ENV lock), and a
/// .gitignore of target/.
fn world(tag: &str, repo: &str, card: u64, manifest: bool, ignore_target: bool) -> (PathBuf, PathBuf, PathBuf) {
    let t = tmp(tag);
    let home = t.join("chorus");
    fs::create_dir_all(&home).unwrap();
    git(&home, &["init", "-q", "-b", "main"]);
    git(&home, &["commit", "-q", "--allow-empty", "-m", "base"]);
    let src = t.join(repo);
    fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "-q", "-b", "main"]);
    write(&src.join("designing/ontology/tastings.ttl"), "# model\n");
    let label = if manifest { format!(", \"repo:{repo}\"") } else { String::new() };
    write(&t.join("cards"), &format!("#!/bin/sh\necho '{{\"domains\": [\"domain:chorus\"{label}]}}'\n"));
    write(&t.join("repositories.json"), &format!("{{\"data\": [{{\"name\": \"chorus\"}}, {{\"name\": \"{repo}\"}}]}}"));
    if manifest {
        write(&src.join("designing/tests/test-shapes.sh"), "#!/bin/sh\nexit 0\n");
    }
    if ignore_target {
        write(&src.join(".gitignore"), "target/\n");
    }
    git(&src, &["add", "-A"]);
    git(&src, &["commit", "-q", "-m", "base"]);
    git(&src, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let base = t.join("werks");
    fs::create_dir_all(&base).unwrap();
    git(&src, &["worktree", "add", "-q", "-b", &format!("silas/{card}"), base.join(format!("silas-{card}")).to_str().unwrap()]);
    (home, base, t)
}

#[test]
fn a_target_repo_werk_builds_its_generated_api_and_bundles_it_4522() {
    let (home, base, t) = world("ok", "wine-diary", 94522, true, true);
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    seams(&t);
    std::env::set_var("ATHENA_GEN", fake_athena_gen(&t));
    let out = build(94522, "silas", &home, &base, "werk", &[]).expect("the product builds");
    assert!(out.starts_with("wine-diary-api="), "summary names the generated binary: {out}");
    // the bundle holds it as a product (never a chorus rust verb), under its cdhash
    let werk = base.join("silas-94522");
    let head = String::from_utf8(Command::new("git").arg("-C").arg(&werk).args(["rev-parse", "HEAD"]).output().unwrap().stdout).unwrap();
    let manifest = fs::read_to_string(werk.join(format!("target/bundles/{}/manifest.tsv", head.trim()))).expect("the commit's bundle");
    let hash = out.split_once('=').unwrap().1;
    assert!(manifest.lines().any(|l| l == format!("product\twine-diary-api\t{hash}\tproduct/wine-diary-api")), "{manifest}");
    assert!(!manifest.lines().any(|l| l.starts_with("rust\t")), "no chorus rust unit: {manifest}");
    // the generator that built it is a hashed entry of the bundle (Kade 10:14)
    let gen_rec = werk.join(format!("target/bundles/{}/generator/athena-gen/generator.tsv", head.trim()));
    let rec = fs::read_to_string(&gen_rec).expect("the generator record");
    let gen = fs::canonicalize(t.join("athena-gen")).unwrap();
    assert!(rec.starts_with(&format!("{}\t", gen.display())) && rec.trim().len() > 64, "{rec}");
    assert!(manifest.lines().any(|l| l.starts_with("generator\tathena-gen\t")), "{manifest}");
    // NEGATIVE PROOF: an edited generator record fails the bundle check
    fs::write(&gen_rec, "/somewhere/else\t0000\n").unwrap();
    let rebuilt = build(94522, "silas", &home, &base, "werk", &[]).unwrap_err();
    assert!(rebuilt.contains("does not match the manifest"), "{rebuilt}");
    // nothing the build wrote shows as a change in the werk
    let st = Command::new("git").arg("-C").arg(&werk).args(["status", "--porcelain"]).output().unwrap();
    assert!(String::from_utf8_lossy(&st.stdout).trim().is_empty(), "the werk is dirty: {}", String::from_utf8_lossy(&st.stdout));
    let _ = fs::remove_dir_all(&t);
}

#[test]
fn negative_proof_a_target_repo_without_its_label_is_refused_never_built_as_chorus_4522() {
    let (home, base, t) = world("nomanifest", "wine-diary", 94523, false, true);
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    seams(&t);
    std::env::set_var("ATHENA_GEN", fake_athena_gen(&t));
    let e = build(94523, "silas", &home, &base, "werk", &[]).unwrap_err();
    assert!(e.contains("target-repo-no-label"), "{e}");
    let _ = fs::remove_dir_all(&t);
}

#[test]
fn negative_proof_a_model_that_does_not_generate_is_red_4522() {
    let (home, base, t) = world("broken", "broken", 94524, true, true);
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    seams(&t);
    std::env::set_var("ATHENA_GEN", fake_athena_gen(&t));
    let e = build(94524, "silas", &home, &base, "werk", &[]).unwrap_err();
    assert!(e.contains("could not generate") && e.contains("no domains"), "{e}");
    let _ = fs::remove_dir_all(&t);
}

#[test]
fn negative_proof_an_api_folder_the_repo_does_not_ignore_is_refused_4522() {
    let (home, base, t) = world("noignore", "wine-diary", 94525, true, false);
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    seams(&t);
    std::env::set_var("ATHENA_GEN", fake_athena_gen(&t));
    let e = build(94525, "silas", &home, &base, "werk", &[]).unwrap_err();
    assert!(e.contains("not ignored"), "{e}");
    assert!(!base.join("silas-94525/target/api").exists(), "nothing was generated into the werk");
    let _ = fs::remove_dir_all(&t);
}

#[test]
fn negative_proof_a_generator_that_cannot_be_found_is_red_never_unrecorded_4522() {
    let (home, base, t) = world("nogen", "wine-diary", 94526, true, true);
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    seams(&t);
    std::env::set_var("ATHENA_GEN", t.join("no-such-athena-gen"));
    let e = build(94526, "silas", &home, &base, "werk", &[]).unwrap_err();
    assert!(e.contains("no-such-athena-gen"), "{e}");
    assert!(!base.join("silas-94526/target/api").exists(), "nothing generated without a known generator");
    let _ = fs::remove_dir_all(&t);
}

/// #5169 — the WIRING proof: a target repo with a data step (designing/tools/build-release-data.sh)
/// has its release drop written by a REAL build(), not by a direct call. build_product_data's own
/// unit suite (product_page_build_5078.rs) calls the function directly, so it cannot prove the call
/// site (build_product_data's call inside build_product) — deleting that call would leave those
/// units green. This drives the whole
/// build_product path and asserts target/release-data/data.trig is present after it, so removing the
/// call turns THIS red. The drop sits under the ignored target/, so the werk stays clean.
#[test]
fn a_target_repo_with_a_data_step_ships_its_release_drop_after_a_full_build_5169() {
    let (home, base, t) = world("data", "wine-diary", 95169, true, true);
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    seams(&t);
    std::env::set_var("ATHENA_GEN", fake_athena_gen(&t));
    // the product's data step, committed into the werk so a real build finds it on disk
    let werk = base.join("silas-95169");
    let script = werk.join("designing/tools/build-release-data.sh");
    write(&script, "#!/bin/sh\nmkdir -p \"$(dirname \"$2\")\"\nprintf 'drop\\n' > \"$2\"\n");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    git(&werk, &["add", "-A"]);
    git(&werk, &["commit", "-q", "-m", "data step"]);
    let out = build(95169, "silas", &home, &base, "werk", &[]).expect("the product builds");
    assert!(out.starts_with("wine-diary-api="), "{out}");
    // WIRING: a real build ran the data step and wrote the drop (build_product_data's call in build_product)
    assert!(werk.join("target/release-data/data.trig").is_file(),
        "a real build must run the product's data step and write target/release-data/data.trig");
    // the drop is under the ignored target/, so the werk stays clean
    let st = Command::new("git").arg("-C").arg(&werk).args(["status", "--porcelain"]).output().unwrap();
    assert!(String::from_utf8_lossy(&st.stdout).trim().is_empty(), "the werk is dirty: {}", String::from_utf8_lossy(&st.stdout));
    let _ = fs::remove_dir_all(&t);
}
