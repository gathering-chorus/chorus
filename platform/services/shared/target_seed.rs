// #4494 — a new werk starts from prod's build cache, not from nothing. #4555: one
// workspace, so the cache is the checkout's <checkout>/target/<account>, cloned whole.
//
// Every card gets a fresh git worktree, so every crate it builds or tests began
// with an empty target/: a card that touched no Rust compiled rocksdb from scratch
// (#4465 run 2, 2026-10-11: build 16 min). Silas, 09:19: not one shared target/
// (parallel runs fight its lock) — clone canonical's target/ into the werk with
// `cp -c` (an APFS clone: the files share blocks until one is written). Measured
// 2026-10-11 10:05: athena-make 12,637 files in 2.8s, chorus-hooks 109,864 in 27s.
// Cargo still rebuilds whatever the card changed; what it keeps is everything
// else, the third-party crates first. Included by werk-build and werk-test. std only.

/// Should a crate's target/ be seeded? Only when the werk has none yet and
/// canonical has one. A werk's own target/ is never replaced: it holds this
/// card's builds.
pub fn should_seed_target(werk_target_exists: bool, canonical_target_exists: bool) -> bool {
    !werk_target_exists && canonical_target_exists
}

/// APFS-clone `src` to `dst` via a side name, then rename: a half-cloned
/// target/ never looks complete.
fn clone_target(src: &str, dst: &str, crate_rel: &str) -> String {
    let started = std::time::Instant::now();
    let tmp = format!("{}.seeding", dst);
    let ok = std::process::Command::new("cp")
        .args(["-c", "-R", src, &tmp])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if ok && std::fs::rename(&tmp, dst).is_ok() {
        format!("seeded {} in {:.1}s", crate_rel, started.elapsed().as_secs_f64())
    } else {
        let _ = std::fs::remove_dir_all(&tmp);
        format!("seed-failed {}: cp -c from {} did not complete", crate_rel, src)
    }
}

// #4772 — one build folder per account. A role's werk is written by the role
// (its own cargo) and by the pipeline's account (dagu runs every step as
// jeffbridwell). Cargo cannot rewrite a file another account owns: a build
// script's std::fs::copy ends in fchmod, which only the owner may call, so
// libsqlite3-sys build.rs:39 panicked "Operation not permitted" (#4805,
// 2026-10-31 05:30: bq's werk target/ held 1529 chorus-borg-queen files and
// 351 jeffbridwell ones). Each account builds in <crate>/target/<account>.

/// The account this process runs as: `id -un`, else $USER.
pub fn current_account() -> String {
    std::process::Command::new("id")
        .arg("-un")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("USER").ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "unknown".to_string())
}

/// `<dir>/target/<account>`: the CARGO_TARGET_DIR for `account`'s builds. #4555:
/// the repo root is one Cargo workspace, so `dir` is the checkout (werk or
/// canonical), not a crate: every member shares one build folder per account.
pub fn account_target_dir(dir: &str, account: &str) -> String {
    format!("{}/target/{}", dir, account)
}

/// #5091 AC1 — where a TEST SUITE's own cargo builds: a sibling of the account's
/// build folder (`<dir>/target/<account>-suite`), never `account_target_dir`, whose
/// `release/` holds werk-build's signed binaries. On 2026-12-06 a bats ran
/// `cargo test -p chorus-runner` with no CARGO_TARGET_DIR pin; cargo relinked
/// chorus-runner UNSIGNED into the one account target over werk-build's signed
/// binary, and #5081's land refused the unsigned copy at deploy-prod. A suite's
/// cargo lands here instead, so the signed binary is never touched.
/// #[allow(dead_code)] — target_seed.rs is include!'d into werk-build, werk-test and
/// werk-deploy; only werk-test's suite runner calls this, so the other two would warn.
#[allow(dead_code)]
pub fn suite_target_dir(dir: &str, account: &str) -> String {
    format!("{}/target/{}-suite", dir, account)
}

/// #5091 (Wren 12-12 21:01) — warm the suite target like the account dir (#4555 cp -c
/// clone), then drop its `release/`: a suite's `cargo test` (debug profile) reuses the
/// seeded dep cache instead of rebuilding every dep in a cold ephemeral werk (the 16-min
/// rocksdb, #4465), and no signed release binary is ever seeded into the suite-writable
/// area. Best-effort, same contract as seed_account_target; a failed seed just builds
/// cold. Returns seed_account_target's note.
#[allow(dead_code)]
pub fn seed_suite_target(werk: &str, canonical: &str, account: &str) -> String {
    let dst = suite_target_dir(werk, account);
    let note = seed_account_target(&dst, canonical, account, "suite");
    let _ = std::fs::remove_dir_all(format!("{}/release", dst));
    note
}

/// #4555 — where `account`'s release build of binary `bin` lands in `checkout`.
pub fn built_binary(checkout: &str, account: &str, bin: &str) -> String {
    format!("{}/release/{}", account_target_dir(checkout, account), bin)
}

/// Seed `dst` (an account's build folder in a werk) from the same account's folder
/// in canonical. #4555: only that folder — canonical's bare target/ holds every
/// account's folder, and cloning it would nest them all inside this one. Returns
/// `seeded <label> in 2.8s`, `kept <label>`, `cold <label>` or `seed-failed <label>: …`
/// (the build goes on cold; a failed seed never fails it).
pub fn seed_account_target(dst: &str, canonical: &str, account: &str, label: &str) -> String {
    let src = account_target_dir(canonical, account);
    let (have, can) = (std::path::Path::new(dst).exists(), std::path::Path::new(&src).is_dir());
    if !should_seed_target(have, can) {
        return format!("{} {}", if have { "kept" } else { "cold" }, label);
    }
    if let Some(parent) = std::path::Path::new(dst).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    clone_target(&src, dst, label)
}
