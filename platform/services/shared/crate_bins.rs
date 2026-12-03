// #3317 / #5060 — the binaries a crate emits, discovered from its Cargo.toml and src/bin.
// One implementation, included by werk-deploy (which installs them) and werk-build (which
// writes every one of them into the commit's bundle). Moved here from werk-deploy by #5060.
// std only; callers have `std::fs` and `std::path::Path` in scope.

/// #3317 — STRUCTURAL binary discovery (port of bash chorus-deploy's crate_binaries; the
/// #3179/#3250 union rule). Every binary a crate emits = the UNION of cargo's two default
/// rules: explicit `[[bin]] name = ...` entries ∪ `src/bin/*.rs` autobins, with the package
/// name as the single-binary fallback (when no [[bin]], or when src/main.rs exists alongside
/// autobins). NO hardcoded list — a crate that gains a binary is discovered structurally,
/// closing the allowlist class (#3132/#3313). Dedup, first-seen order; no Cargo.toml → the
/// dir basename. Supersedes the hardcoded crate_binaries(&str) once callers pass the dir.
pub fn crate_binaries_in(crate_dir: &Path) -> Vec<String> {
    let toml = match fs::read_to_string(crate_dir.join("Cargo.toml")) {
        Ok(c) => c,
        Err(_) => {
            return crate_dir
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| vec![s.to_string()])
                .unwrap_or_default();
        }
    };
    let explicit = bin_names_in_toml(&toml);
    let pkg = package_name_in_toml(&toml);
    // #3902 — a src/bin/*.rs whose PATH is claimed by an explicit [[bin]] is not
    // an autobin: cargo builds it under the [[bin]]'s NAME only. Discovering it
    // by file stem invented a phantom binary (chorus_model_retired) that no
    // build produces — and the #3896 sibling deploy then refused, correctly, on
    // an artifact that cannot exist. Exclude explicitly-pathed files.
    let claimed_paths: std::collections::HashSet<String> = bin_paths_in_toml(&toml).into_iter().collect();
    let mut autobins: Vec<String> = Vec::new();
    if let Ok(rd) = fs::read_dir(crate_dir.join("src").join("bin")) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("rs") {
                let rel = p.strip_prefix(crate_dir).ok()
                    .and_then(|r| r.to_str())
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                if claimed_paths.contains(&rel) {
                    continue;
                }
                if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                    autobins.push(stem.to_string());
                }
            }
        }
        autobins.sort(); // read_dir is unordered — make discovery deterministic
    }
    let mut out: Vec<String> = Vec::new();
    if !explicit.is_empty() {
        out.extend(explicit);
    } else if autobins.is_empty() {
        // Single-binary fallback needs an actual binary root. A LIB-ONLY crate
        // (src/lib.rs, no main.rs, no [[bin]], no src/bin — e.g. werk-teardown,
        // #3431) emits no binaries; returning the package name here would send
        // deploy hunting for a target/release binary that cannot exist.
        if crate_dir.join("src").join("main.rs").is_file() {
            out.extend(pkg.clone());
        }
    } else if crate_dir.join("src").join("main.rs").is_file() {
        out.extend(pkg.clone());
    }
    out.extend(autobins);
    let mut seen = std::collections::HashSet::new();
    out.into_iter().filter(|b| !b.is_empty() && seen.insert(b.clone())).collect()
}

/// `[[bin]] path = "..."` entries — the source files explicit bins claim.
/// Companion to bin_names_in_toml; used to keep autobin discovery from
/// re-inventing an explicitly-pathed file under its stem name (#3902).
fn bin_paths_in_toml(toml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_bin = false;
    for line in toml.lines() {
        let t = line.trim_start();
        if t.starts_with("[[bin]]") {
            in_bin = true;
            continue;
        }
        if t.starts_with('[') {
            in_bin = false;
            continue;
        }
        if in_bin && t.starts_with("path") {
            if let Some(v) = t.split('"').nth(1) {
                out.push(v.to_string());
            }
        }
    }
    out
}

/// `[[bin]] name = "..."` entries from a Cargo.toml (mirrors chorus-deploy's awk: inside a
/// [[bin]] table until the next [ header, capture name = "...").
fn bin_names_in_toml(toml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_bin = false;
    for line in toml.lines() {
        let t = line.trim_start();
        if t.starts_with("[[bin]]") {
            in_bin = true;
            continue;
        }
        if t.starts_with('[') {
            in_bin = false;
        }
        if in_bin {
            if let Some(name) = toml_name_value(t) {
                out.push(name);
            }
        }
    }
    out
}

/// `[package] name = "..."` from a Cargo.toml.
fn package_name_in_toml(toml: &str) -> Option<String> {
    let mut in_pkg = false;
    for line in toml.lines() {
        let t = line.trim_start();
        if t.starts_with("[package]") {
            in_pkg = true;
            continue;
        }
        if t.starts_with('[') {
            in_pkg = false;
        }
        if in_pkg {
            if let Some(name) = toml_name_value(t) {
                return Some(name);
            }
        }
    }
    None
}

/// Parse a `name = "value"` line → the value between the first pair of quotes.
fn toml_name_value(line: &str) -> Option<String> {
    let t = line.trim_start();
    if t.split('=').next()?.trim() != "name" {
        return None;
    }
    let after = t.split_once('=')?.1;
    let start = after.find('"')? + 1;
    let rest = &after[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

/// #4494 — the repo paths a crate's binary is built from: its own directory,
/// the shared include files, and every `path = "…"` dependency in its
/// Cargo.toml (resolved against the crate). Pure: the manifest text comes in.
pub fn build_inputs(crate_rel: &str, cargo_toml: &str) -> Vec<String> {
    let mut out = vec![crate_rel.to_string(), "platform/services/shared".to_string()];
    for line in cargo_toml.lines() {
        let Some(i) = line.find("path") else { continue };
        let rest = line[i + 4..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else { continue };
        let Some(q) = rest.trim_start().strip_prefix('"') else { continue };
        let Some(end) = q.find('"') else { continue };
        let mut parts: Vec<&str> = crate_rel.split('/').collect();
        for seg in q[..end].split('/') {
            match seg {
                "" | "." => {}
                ".." => { parts.pop(); }
                s => parts.push(s),
            }
        }
        let p = parts.join("/");
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}
