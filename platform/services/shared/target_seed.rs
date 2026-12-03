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

// #5058 AC3 — one build folder per account, outside every checkout: `$HOME/.chorus/cargo-target`
// (or CHORUS_CARGO_TARGET). A card's werk no longer keeps its own copy of the workspace's
// build output. Per account still (#4772: cargo cannot rewrite another account's files).

/// The account's shared CARGO_TARGET_DIR. `home` is the account's HOME; `named` is
/// CHORUS_CARGO_TARGET when set (blank counts as unset). Pure.
pub fn shared_target_dir(home: &str, named: Option<&str>) -> String {
    match named.map(str::trim).filter(|s| !s.is_empty()) {
        Some(n) => n.to_string(),
        None => format!("{home}/.chorus/cargo-target"),
    }
}

/// The shared folder for the account this process runs as.
pub fn current_shared_target() -> String {
    shared_target_dir(&std::env::var("HOME").unwrap_or_default(),
                      std::env::var("CHORUS_CARGO_TARGET").ok().as_deref())
}

/// #5058 — copy a binary this build made in the shared folder into the werk, where
/// built_binary() and the pipeline's PATH slot look for it. Whatever the werk held
/// before is removed first, so a build that made no such binary leaves none behind:
/// a werk never runs a binary another werk (or an earlier build) put there.
pub fn install_werk_bin(shared: &str, werk: &str, account: &str, bin: &str) -> Result<String, String> {
    let to = built_binary(werk, account, bin);
    let _ = std::fs::remove_file(&to);
    let from = format!("{shared}/release/{bin}");
    if !std::path::Path::new(&from).is_file() {
        return Err(format!("{bin}: this build made no {from}"));
    }
    if let Some(dir) = std::path::Path::new(&to).parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    // an APFS clone where it can (no new blocks), a plain copy otherwise
    let cloned = std::process::Command::new("cp").args(["-c", &from, &to]).status().map(|s| s.success()).unwrap_or(false);
    if !cloned {
        std::fs::copy(&from, &to).map_err(|e| format!("{bin}: copy to {to}: {e}"))?;
    }
    Ok(to)
}

/// #5058 AC4 — run one werk's build and the copy of its binaries under the account's
/// lock on the shared folder (`<shared>.lock`, beside it: the folder itself must not
/// exist before the seed, which runs inside the lock), so two werks building at once
/// both succeed, only one seeds, and neither copies the other's binary. Returns the
/// result and the seconds spent waiting. The lock is released when the job ends.
pub fn with_build_lock<T, F: FnOnce() -> Result<T, String>>(shared: &str, job: F) -> Result<(T, f64), String> {
    let shared = shared.trim_end_matches('/');
    if let Some(parent) = std::path::Path::new(shared).parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let path = format!("{shared}.lock");
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path)
        .map_err(|e| format!("{path}: {e}"))?;
    let started = std::time::Instant::now();
    f.lock().map_err(|e| format!("{path}: lock: {e}"))?;
    let waited = started.elapsed().as_secs_f64();
    let out = job();
    let _ = f.unlock();
    out.map(|v| (v, waited))
}

/// #5058 — the CARGO_TARGET_DIR for a build in `checkout`: canonical keeps its own
/// per-account folder (prod's builds, and the seed every werk starts from); every werk
/// builds into the account's shared folder. `canonical` is CHORUS_HOME. Pure.
pub fn build_target_for(checkout: &str, canonical: &str, account: &str, shared: &str) -> String {
    let same = std::path::Path::new(checkout.trim_end_matches('/')) == std::path::Path::new(canonical.trim_end_matches('/'));
    if same { account_target_dir(canonical.trim_end_matches('/'), account) } else { shared.to_string() }
}

/// `build_target_for` with this process's account, CHORUS_HOME and shared folder.
pub fn current_build_target(checkout: &str) -> String {
    let canonical = std::env::var("CHORUS_HOME")
        .unwrap_or_else(|_| format!("{}/CascadeProjects/chorus", std::env::var("HOME").unwrap_or_default()));
    build_target_for(checkout, &canonical, &current_account(), &current_shared_target())
}

/// #5058 — the binaries a crate builds: each `[[bin]] name`, else the package name when
/// the crate has a src/main.rs (`has_main`); a lib-only crate builds none. Pure.
pub fn crate_bin_names(cargo_toml: &str, has_main: bool) -> Vec<String> {
    let value = |l: &str| l.split_once('=').map(|(_, v)| v.trim().trim_matches('"').to_string());
    let (mut bins, mut package, mut section) = (Vec::new(), None, String::new());
    for l in cargo_toml.lines().map(str::trim) {
        if l.starts_with('[') { section = l.to_string(); continue; }
        if l.starts_with("name") && l[4..].trim_start().starts_with('=') {
            match section.as_str() {
                "[[bin]]" => bins.extend(value(l)),
                "[package]" => package = value(l),
                _ => {}
            }
        }
    }
    if bins.is_empty() && has_main { bins.extend(package); }
    bins
}
