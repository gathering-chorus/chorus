// #5129 S1 — write one review gate's verdict of record into chorus-go's store (`<fixed home>/.chorus/go`,
// see fixed_go_store_dir) under `verdicts/<card>-<patch_id>-<gate>.json`. The dir is forced to 0700
// and the file to 0600: only the account the pipeline runs as (dagu, as jeffbridwell; measured
// 12-18) can write it, and no role account (chorus-*) can. chorus-go reads verdicts from here only;
// werk-demo.jsonl stays a log (Silas 12-18, ruling 1). The file name rule matches chorus-go's
// `verdict_file_name` (only [A-Za-z0-9_] kept, anything else becomes `_`).
/// #5129 S3 (Silas 16:02) — the store's ONE location, from the account's FIXED home in the
/// directory service: the effective user (`/usr/bin/id -un`) and its NFSHomeDirectory
/// (`/usr/bin/dscl`). Never $HOME and never $CHORUS_GO_DIR: an env a role sets cannot point the
/// writer or the land at a dir the role wrote. Absolute binaries, so PATH cannot swap them.
pub fn fixed_go_store_dir() -> Result<std::path::PathBuf, String> {
    let out = |bin: &str, args: &[&str]| -> Result<String, String> {
        let o = std::process::Command::new(bin).args(args).env_clear().output().map_err(|e| format!("{bin}: {e}"))?;
        if !o.status.success() { return Err(format!("{bin} {}: exit {:?}", args.join(" "), o.status.code())); }
        Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let user = out("/usr/bin/id", &["-un"])?;
    if user.is_empty() || !user.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.') {
        return Err(format!("no usable account name: '{user}'"));
    }
    let rec = out("/usr/bin/dscl", &[".", "-read", &format!("/Users/{user}"), "NFSHomeDirectory"])?;
    let home = rec.strip_prefix("NFSHomeDirectory:").map(str::trim).filter(|h| h.starts_with('/'))
        .ok_or_else(|| format!("no home for {user} in the directory service: '{rec}'"))?;
    Ok(std::path::Path::new(home).join(".chorus/go"))
}

pub fn verdict_store_name(card: u64, patch_id: &str, gate: &str) -> String {
    let safe = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect::<String>();
    format!("{card}-{}-{}.json", safe(patch_id), safe(gate))
}

pub fn write_verdict(store: &std::path::Path, card: u64, gate: &str, result: &str, findings: &str,
                     patch_id: &str, run_id: &str) -> Result<std::path::PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;
    let dir = store.join("verdicts");
    for d in [store.to_path_buf(), dir.clone()] {
        std::fs::create_dir_all(&d).map_err(|e| format!("mkdir {}: {e}", d.display()))?;
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o700)).map_err(|e| format!("chmod {}: {e}", d.display()))?;
    }
    // werk-demo is zero-dependency, so the JSON is built by hand with a full string escaper.
    let esc = |s: &str| {
        let mut o = String::with_capacity(s.len() + 2);
        for c in s.chars() {
            match c {
                '"' => o.push_str("\\\""),
                '\\' => o.push_str("\\\\"),
                '\n' => o.push_str("\\n"),
                '\r' => o.push_str("\\r"),
                '\t' => o.push_str("\\t"),
                c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
                c => o.push(c),
            }
        }
        o
    };
    let body = format!("{{\"gate\":\"{}\",\"result\":\"{}\",\"findings\":\"{}\",\"patch_id\":\"{}\",\"run_id\":\"{}\"}}",
                       esc(gate), esc(result), esc(findings), esc(patch_id), esc(run_id));
    let path = dir.join(verdict_store_name(card, patch_id, gate));
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, body).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("rename {}: {e}", path.display()))?;
    Ok(path)
}
