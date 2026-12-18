// #5129 S3 — the ONE patch-id rule, shared by werk-demo (which stamps every review verdict with it)
// and werk-merge (which passes it to `chorus-go check`, so every verdict must be at the patch being
// merged — Silas 16:03). Moved unchanged from werk-demo's #3459 git_patch_id.
//
// `git patch-id --stable` of `merge-base(origin/main,HEAD)..HEAD`. The `diff | patch-id` pipe is
// wired natively through std Stdio — no `bash -c` (ADR-032 §1). Empty on any failure: an empty
// patch matches nothing on either side.
pub fn git_patch_id(werk: &str) -> String {
    if !std::path::Path::new(werk).is_dir() { return String::new(); }
    let base = std::process::Command::new("git")
        .args(["-C", werk, "merge-base", "origin/main", "HEAD"])
        .output().ok().filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    if base.is_empty() { return String::new(); }
    let mut diff = match std::process::Command::new("git")
        .args(["-C", werk, "diff", &format!("{}..HEAD", base)])
        .stdout(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return String::new(),
    };
    let diff_stdout = match diff.stdout.take() {
        Some(s) => s,
        None => return String::new(),
    };
    let pid = std::process::Command::new("git")
        .args(["patch-id", "--stable"])
        .stdin(diff_stdout)
        .output().ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.split_whitespace().next().map(|t| t.to_string()))
        .unwrap_or_default();
    let _ = diff.wait();
    pid
}
