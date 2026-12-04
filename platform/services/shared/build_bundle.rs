// #5060 — build once, promote. werk-build's one build of a commit is written as a
// bundle keyed by that commit: every shipped Rust binary with its cdhash, every TS
// dist with its sha256. The steps after it (test, deploy-demo, env-up, deploy-prod)
// read the bundle and compile nothing, so the tested, demoed and landed units are
// the same files. Included by werk-build, werk-test and werk-deploy. std only.
//
// Layout: <checkout>/target/bundles/<commit>/
//   manifest.tsv   one line per unit: kind \t name \t hash \t path-in-bundle
//   rust/<binary>  an APFS clone of the signed release binary
//   ts/<name>/dist an APFS clone of the package's dist tree
// The folder is not per account: the land runs as Jeff's account and reads the
// bundle a role's account wrote.

/// One unit in a bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleEntry {
    /// "rust", "ts", or (#4522) "product" (a target repo's generated binary) and
    /// "generator" (the generator that built it: path and sha256, hashed as a tree)
    pub kind: String,
    /// crate or package name
    pub name: String,
    /// cdhash (rust) or dist sha256 (ts)
    pub hash: String,
    /// path inside the bundle folder
    pub rel: String,
}

pub const BUNDLE_MANIFEST: &str = "manifest.tsv";

/// The bundle folder for `commit` in `checkout`.
pub fn bundle_dir(checkout: &str, commit: &str) -> String {
    format!("{}/target/bundles/{}", checkout.trim_end_matches('/'), commit)
}

pub fn manifest_text(commit: &str, entries: &[BundleEntry]) -> String {
    let mut s = format!("# commit\t{}\n", commit);
    for e in entries {
        s.push_str(&format!("{}\t{}\t{}\t{}\n", e.kind, e.name, e.hash, e.rel));
    }
    s
}

/// (commit, entries) from a manifest. A malformed line is an error, never skipped:
/// a unit the reader drops would be a unit some step then rebuilds.
pub fn parse_manifest(text: &str) -> Result<(String, Vec<BundleEntry>), String> {
    let mut commit = None;
    let mut entries = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(c) = line.strip_prefix("# commit\t") {
            commit = Some(c.trim().to_string());
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() != 4 || !matches!(f[0], "rust" | "ts" | "product" | "generator") || f.iter().any(|x| x.trim().is_empty()) {
            return Err(format!("manifest line {} is not kind\\tname\\thash\\tpath: {:?}", n + 1, line));
        }
        if f[3].starts_with('/') || f[3].split('/').any(|p| p == "..") {
            return Err(format!("manifest line {} names a path outside the bundle: {}", n + 1, f[3]));
        }
        entries.push(BundleEntry { kind: f[0].into(), name: f[1].into(), hash: f[2].into(), rel: f[3].into() });
    }
    let commit = commit.ok_or_else(|| "manifest has no '# commit' line".to_string())?;
    Ok((commit, entries))
}

fn bundle_sh(cmd: &str, args: &[&str]) -> Result<std::process::Output, String> {
    std::process::Command::new(cmd).args(args).output().map_err(|e| format!("{}: {}", cmd, e))
}

/// The cdhash a signed binary carries, after codesign has checked the file still
/// matches its signature. A changed byte fails the check; a different binary has a
/// different cdhash. Either way the hash this returns is not the manifest's.
pub fn signed_cdhash(path: &str) -> Result<String, String> {
    let v = bundle_sh("codesign", &["--verify", "--strict", path])?;
    if !v.status.success() {
        return Err(format!("{} fails its signature: {}", path, String::from_utf8_lossy(&v.stderr).trim()));
    }
    let d = bundle_sh("codesign", &["-d", "--verbose=4", path])?;
    let text = format!("{}{}", String::from_utf8_lossy(&d.stdout), String::from_utf8_lossy(&d.stderr));
    text.lines()
        .find_map(|l| l.trim().strip_prefix("CDHash=").map(|h| h.trim().to_string()))
        .filter(|h| !h.is_empty())
        .ok_or_else(|| format!("{} has no cdhash", path))
}

/// sha256 of a dist tree by relative paths: one `./path` shasum line per file, sorted,
/// hashed again. The one implementation (#5060 folded werk-build's two and werk-deploy's
/// two into this), so a bundle's dist hash is the one the build and the land compute.
/// Every stage of the pipe must succeed (pipefail): an unreadable file used to fail
/// `shasum` while the outer hash still printed a digest of the partial list. Paths go
/// NUL-separated, so a name with a space is hashed, not split.
pub fn tree_sha(dir: &str) -> Result<String, String> {
    if !std::path::Path::new(dir).is_dir() {
        return Err(format!("dist not found at {}", dir));
    }
    let q = dir.replace('\'', "'\\''");
    let cmd = format!(
        "set -o pipefail; cd '{}' && find . -type f -print0 | LC_ALL=C sort -z | xargs -0 shasum -a 256 | shasum -a 256 | cut -d' ' -f1",
        q
    );
    let o = bundle_sh("/bin/bash", &["-c", &cmd])?;
    let sha = String::from_utf8_lossy(&o.stdout).trim().to_string();
    if !o.status.success() || sha.len() != 64 {
        return Err(format!("dist hash failed for {}: {}", dir, String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(sha)
}

/// The hash of one unit's file(s) as they sit in the bundle now.
pub fn entry_hash(dir: &str, e: &BundleEntry) -> Result<String, String> {
    let p = format!("{}/{}", dir, e.rel);
    match e.kind.as_str() {
        // #4522 — a target repo's product binary is signed like a chorus one, but is its
        // own kind: no chorus step reads it as a chorus verb to install or restart
        "rust" | "product" => signed_cdhash(&p),
        _ => tree_sha(&p),
    }
}

/// #5060 — the commit a bundle is keyed by: the werk's HEAD, with "-dirty" when the
/// tree has uncommitted changes, so a bundle of uncommitted code is never found by a
/// step looking for a commit.
pub fn bundle_commit(checkout: &str) -> Result<String, String> {
    let git = |args: &[&str]| -> Result<String, String> {
        let o = std::process::Command::new("git").arg("-C").arg(checkout).args(args).output()
            .map_err(|e| format!("git: {}", e))?;
        if !o.status.success() {
            return Err(format!("git {} in {}: {}", args.join(" "), checkout, String::from_utf8_lossy(&o.stderr).trim()));
        }
        Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let head = git(&["rev-parse", "HEAD"])?;
    let dirty = git(&["status", "--porcelain", "--untracked-files=no"])?;
    Ok(if dirty.is_empty() { head } else { format!("{}-dirty", head) })
}

/// The bundle for the checkout's current commit, checked. The one read every step
/// after the build makes: no bundle, or a bundle that fails its check, is an error,
/// never a reason to build.
pub fn head_bundle(checkout: &str) -> Result<(String, Vec<BundleEntry>), String> {
    let commit = bundle_commit(checkout)?;
    let dir = bundle_dir(checkout, &commit);
    let entries = verify_bundle(&dir, &commit)?;
    Ok((dir, entries))
}

/// Read and check the bundle for `commit`: the folder exists, its manifest names
/// this commit, and every unit's file still has the manifest's hash. Any miss is
/// an error naming the unit. The caller must fail on it, never build instead.
pub fn verify_bundle(dir: &str, commit: &str) -> Result<Vec<BundleEntry>, String> {
    let text = std::fs::read_to_string(format!("{}/{}", dir, BUNDLE_MANIFEST))
        .map_err(|_| format!("no bundle for commit {} (no {} in {})", commit, BUNDLE_MANIFEST, dir))?;
    let (c, entries) = parse_manifest(&text)?;
    if c != commit {
        return Err(format!("bundle at {} is for commit {}, not {}", dir, c, commit));
    }
    for e in &entries {
        let now = entry_hash(dir, e).map_err(|err| format!("bundle {} unit {}: {}", commit, e.name, err))?;
        if now != e.hash {
            return Err(format!(
                "bundle {} unit {}: hash {} does not match the manifest's {}",
                commit, e.name, now, e.hash
            ));
        }
    }
    Ok(entries)
}

/// APFS-clone `src` (file or tree) to `dst`.
fn bundle_clone(src: &str, dst: &str) -> Result<(), String> {
    if let Some(parent) = std::path::Path::new(dst).parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {}", parent.display(), e))?;
    }
    let o = bundle_sh("cp", &["-c", "-R", src, dst])?;
    if !o.status.success() {
        return Err(format!("clone {} -> {}: {}", src, dst, String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(())
}

/// A unit the build produced: where its output is and the hash the build reported.
#[derive(Debug, Clone)]
pub struct BuiltUnit {
    pub kind: String,
    pub name: String,
    pub hash: String,
    /// the release binary (rust) or the dist folder (ts)
    pub src: String,
    /// file name in the bundle: the binary's name (rust), the package name (ts)
    pub file: String,
}

/// Write the bundle for `commit`: clone each unit in, hash the clone, and refuse
/// if it differs from what the build reported. Written beside the final folder and
/// renamed into place, so a reader sees a whole bundle or none. A bundle already
/// there for this commit is checked and kept: one commit, one bundle.
pub fn write_bundle(checkout: &str, commit: &str, units: &[BuiltUnit]) -> Result<String, String> {
    let dir = bundle_dir(checkout, commit);
    if std::path::Path::new(&dir).join(BUNDLE_MANIFEST).is_file() {
        verify_bundle(&dir, commit)?;
        return Ok(dir);
    }
    let tmp = format!("{}.writing-{}", dir, std::process::id());
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("mkdir {}: {}", tmp, e))?;
    let mut entries = Vec::new();
    let res = (|| {
        for u in units {
            let rel = match u.kind.as_str() {
                "rust" => format!("rust/{}", u.file),
                "ts" => format!("ts/{}/dist", u.file),
                "product" => format!("product/{}", u.file),
                // #4522 — which generator built a product (a folder holding generator.tsv:
                // path and sha256), hashed like a dist so an edit fails the bundle check
                "generator" => format!("generator/{}", u.file),
                k => return Err(format!("unit {} has unknown kind {}", u.name, k)),
            };
            bundle_clone(&u.src, &format!("{}/{}", tmp, rel))?;
            let e = BundleEntry { kind: u.kind.clone(), name: u.name.clone(), hash: u.hash.clone(), rel };
            let now = entry_hash(&tmp, &e)?;
            if now != u.hash {
                return Err(format!("unit {}: the bundled copy hashes {}, the build reported {}", u.name, now, u.hash));
            }
            entries.push(e);
        }
        std::fs::write(format!("{}/{}", tmp, BUNDLE_MANIFEST), manifest_text(commit, &entries))
            .map_err(|e| format!("write manifest: {}", e))
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, &dir) {
        let _ = std::fs::remove_dir_all(&tmp);
        // another build of the same commit placed it first: keep that one if it checks
        if std::path::Path::new(&dir).join(BUNDLE_MANIFEST).is_file() {
            verify_bundle(&dir, commit)?;
            return Ok(dir);
        }
        return Err(format!("place bundle {}: {}", dir, e));
    }
    Ok(dir)
}

/// #5060 AC3 — the files main changed under a unit's build inputs since the werk forked.
/// `main_changed` is `git diff --name-only <fork>..origin/main`; `inputs` are repo paths
/// (a file or a folder). Any hit means the bundle is not a build of what main now holds
/// for that unit, so the land must not ship it. Pure.
pub fn moved_under(main_changed: &[String], inputs: &[String]) -> Vec<String> {
    main_changed.iter()
        .filter(|f| inputs.iter().any(|i| {
            let i = i.trim_end_matches('/');
            f.as_str() == i || f.starts_with(&format!("{}/", i))
        }))
        .cloned()
        .collect()
}
