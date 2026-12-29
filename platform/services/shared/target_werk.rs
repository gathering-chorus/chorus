// #4522 — which repo is this werk, and may a verb act on it? The ONE answer every verb
// asks, source-included (like target_repo.rs). #5098 AC2 (Wren 12-07 15:00): the marker is the
// card's `repo:<name>` label (#3842, the one werk-pull reads to make the werk), resolved through
// that repository's Repository row — no longer a werk-test.suites file in the repo. Three
// answers, never a bool (Kade 12-04 10:07): a werk that is neither plainly chorus nor plainly a
// target is Refused, so no verb reads "not a target" as "chorus" and goes green on the wrong
// repo. An unreadable card, an unreadable door, or a label with no Repository row refuses by
// name; none of them ever defaults to chorus. Bash callers ask the same function through
// `werk-test werk-kind <werk>`.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WerkKind {
    /// A worktree of the chorus repo, for a card with no repo label.
    Chorus,
    /// A worktree of the labelled repo, which has a Repository row: the repo's bare name.
    Target(String),
    /// Neither, or not knowable: said by name.
    Refused(String),
}

/// The git common dir of a tree, absolute and canonical. None when it is not a git tree.
pub fn git_common_dir(tree: &std::path::Path) -> Option<std::path::PathBuf> {
    let out = std::process::Command::new("git")
        .arg("-C").arg(tree)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output().ok()?;
    if !out.status.success() {
        return None;
    }
    std::path::PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()).canonicalize().ok()
}

/// #4522 (Kade 10:45) — the ONE generator a target repo's product is built and landed
/// with: `ATHENA_GEN` when set, else the installed binary `$CHORUS_BIN/athena-gen-bin`
/// (`~/.chorus/bin` without CHORUS_BIN). The `athena-gen` beside it is a wrapper that
/// routes to a role's slot, so its bytes say nothing about which generator ran: the real
/// binary is pinned and hashed. Returns (absolute path, sha256); Err when either is
/// unreadable — a build or land that cannot say what generated the binary is red.
pub fn pinned_generator() -> Result<(String, String), String> {
    // ATHENA_GEN is the tests' seam only: no pipeline env sets it (cicd.yaml and
    // cicd-land.yaml carry CHORUS_BIN, never it), so a build and its land read one pin.
    // Kade 10:26 — no fallback: an unset or relative CHORUS_BIN is red, never a guess.
    let path = match std::env::var("ATHENA_GEN").ok().filter(|s| !s.trim().is_empty()) {
        Some(p) => p,
        None => {
            let bin = std::env::var("CHORUS_BIN").ok().filter(|s| !s.trim().is_empty())
                .ok_or_else(|| "generator: CHORUS_BIN is not set, so no generator is pinned".to_string())?;
            format!("{}/athena-gen-bin", bin.trim_end_matches('/'))
        }
    };
    if !path.starts_with('/') {
        return Err(format!("generator: {path} is not an absolute path, so it is not a pin"));
    }
    let abs = std::fs::canonicalize(&path).map_err(|e| format!("generator {path}: {e}"))?;
    let abs = abs.to_string_lossy().into_owned();
    let out = std::process::Command::new("shasum").args(["-a", "256", &abs]).output()
        .map_err(|e| format!("cannot hash generator {abs}: {e}"))?;
    let sha = String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap_or("").to_string();
    if !out.status.success() || sha.len() != 64 {
        return Err(format!("cannot hash generator {abs}"));
    }
    Ok((abs, sha))
}

/// #5098 AC2 — the pure decision. `same_as_home`: is the werk a worktree of chorus (None: git
/// cannot read it). `label`: the card's repo label (Ok(None): no label; Err: the card cannot be
/// read). `repositories`: the Repository rows' bare names, asked only when a label needs them.
pub fn classify_werk(
    same_as_home: Option<bool>,
    label: Result<Option<String>, String>,
    repositories: impl FnOnce() -> Result<Vec<String>, String>,
) -> WerkKind {
    let Some(same) = same_as_home else {
        return WerkKind::Refused("werk-unreadable: git cannot read the werk or the chorus repo as a repo".into());
    };
    let label = match label {
        Ok(l) => l,
        Err(e) => return WerkKind::Refused(format!("card-unreadable: {e}; the repo label decides the werk, so nothing is assumed")),
    };
    match (label, same) {
        (None, true) => WerkKind::Chorus,
        (None, false) => WerkKind::Refused("target-repo-no-label: the werk is not the chorus repo and its card has no repo:<name> label".into()),
        (Some(n), true) => WerkKind::Refused(format!("label-on-chorus: the card says repo:{n} but its werk is the chorus repo")),
        (Some(n), false) => match repositories() {
            Err(e) => WerkKind::Refused(format!("door-unreadable: cannot read the Repository rows ({e}); repo:{n} is not assumed")),
            Ok(rows) if rows.iter().any(|r| r == &n) => WerkKind::Target(n),
            Ok(_) => WerkKind::Refused(format!("repo-label-no-row: the card says repo:{n} and no Repository row is named {n}")),
        },
    }
}

/// The card a werk belongs to: `<role>-<card>` (the werk-pull layout), digits only.
pub fn card_of_werk(werk: &std::path::Path) -> Option<String> {
    let name = werk.file_name()?.to_string_lossy().into_owned();
    let card = name.rsplit('-').next()?;
    (!card.is_empty() && card.chars().all(|c| c.is_ascii_digit()) && name.contains('-')).then(|| card.to_string())
}

/// The bare `repo:<name>` label in a card's `cards view --json` body, if any.
pub fn repo_label(card_json: &str) -> Result<Option<String>, String> {
    let Some(i) = card_json.find("\"repo:") else { return Ok(None) };
    let after = &card_json[i + 6..];
    let end = after.find('"').ok_or("unterminated repo label")?;
    let name = &after[..end];
    if name.is_empty() || name.contains('/') || name.contains("..") {
        return Err(format!("label repo:{name} is not a bare repository name"));
    }
    Ok(Some(name.to_string()))
}

/// The bare names of the Repository rows in a door `/code/repositories` list body.
pub fn repository_names(body: &str) -> Vec<String> {
    body.split("\"name\"").skip(1).filter_map(|t| {
        let t = t.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
        let n = &t[..t.find('"')?];
        Some(n.strip_prefix("repository-").unwrap_or(n).to_string())
    }).collect()
}

/// #5189 — a git remote as one comparable string: no scheme, no `user@`, the ssh `host:owner/repo`
/// form as `host/owner/repo`, no trailing `/` or `.git`, lower case.
pub fn normalize_remote(remote: &str) -> String {
    let mut s = remote.trim().to_lowercase();
    for scheme in ["https://", "http://", "ssh://", "git://"] {
        if let Some(rest) = s.strip_prefix(scheme) {
            s = rest.to_string();
        }
    }
    if let Some(at) = s.find('@') {
        if s[..at].find('/').is_none() {
            s = s[at + 1..].to_string();
        }
    }
    // ssh form: the first ':' before any '/' separates the host from the path
    if let Some(colon) = s.find(':') {
        if s[..colon].find('/').is_none() {
            s.replace_range(colon..=colon, "/");
        }
    }
    let s = s.trim_end_matches('/');
    s.strip_suffix(".git").unwrap_or(s).to_string()
}

/// #5189 — the Repository row whose repoRemote is `remote`, from a door `/code/repositories` list
/// body; None when no row holds it (an empty remote matches nothing).
pub fn repo_by_remote(remote: &str, body: &str) -> Option<String> {
    let want = normalize_remote(remote);
    if want.is_empty() {
        return None;
    }
    let field = |obj: &str, key: &str| -> Option<String> {
        let i = obj.find(&format!("\"{key}\""))?;
        let t = obj[i + key.len() + 2..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
        Some(t[..t.find('"')?].to_string())
    };
    body.split('{').skip(1).find_map(|obj| {
        let name = field(obj, "name")?;
        let r = field(obj, "repoRemote")?;
        (!r.is_empty() && normalize_remote(&r) == want)
            .then(|| name.strip_prefix("repository-").unwrap_or(&name).to_string())
    })
}

/// The door's `/code/repositories` list body (CHORUS_REPOSITORIES_URL: the tests' seam, a file://).
fn repositories_body() -> Result<String, String> {
    let url = std::env::var("CHORUS_REPOSITORIES_URL").ok().filter(|u| !u.is_empty())
        .unwrap_or_else(|| "http://localhost:3360/code/repositories?limit=1000".into());
    let o = std::process::Command::new("curl").args(["-sf", "--max-time", "10", &url])
        .output().map_err(|e| e.to_string())?;
    if !o.status.success() {
        return Err(format!("curl exit {:?}", o.status.code()));
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// #5189 AC2 (Jeff 12-29: Wine Diary has its own nightly, never inside Chorus's) — a tree werk-test
/// was pointed at (WERK_TEST_TREE: a product's own nightly, on the product's own checkout) is no
/// card's werk. Chorus's checkout is Chorus; any other tree is the repository whose repoRemote its
/// git remote carries, or refused by name. Only the cicd-test run a WERK param starts sets
/// WERK_TEST_TREE, and only for that exact tree, so the verbs that write (build, demo, deploy) never
/// act on a checkout this way.
fn tree_kind_by_remote(tree: &std::path::Path, same_as_home: Option<bool>) -> WerkKind {
    match same_as_home {
        None => return WerkKind::Refused("werk-unreadable: git cannot read the tree or the chorus repo as a repo".into()),
        Some(true) => return WerkKind::Chorus,
        Some(false) => {}
    }
    let remote = std::process::Command::new("git").arg("-C").arg(tree).args(["remote", "get-url", "origin"]).output()
        .ok().filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    if remote.is_empty() {
        return WerkKind::Refused(format!("tree-no-remote: {} has no origin remote, so no repository is assumed", tree.display()));
    }
    // said as normalized (no user@ part), so a remote carrying a credential is never echoed
    let shown = normalize_remote(&remote);
    match repositories_body() {
        Err(e) => WerkKind::Refused(format!("door-unreadable: cannot read the Repository rows ({e}); {shown} is not assumed")),
        Ok(body) => match repo_by_remote(&remote, &body) {
            Some(name) => WerkKind::Target(name),
            None => WerkKind::Refused(format!("tree-remote-no-row: no Repository row has the remote {shown}")),
        },
    }
}

/// Which werk this is, against the chorus repo at `home`: its card's label, read with the board
/// CLI, and the Repository rows, read from the door (localhost:3360).
pub fn werk_kind(werk: &std::path::Path, home: &std::path::Path) -> WerkKind {
    let same = match (git_common_dir(werk), git_common_dir(home)) {
        (Some(w), Some(h)) => Some(w == h),
        _ => None,
    };
    // #5189 — the tree werk-test was pointed at is told by its remote, not by a card
    if std::env::var("WERK_TEST_TREE").ok().filter(|t| !t.is_empty()).is_some_and(|t| std::path::Path::new(&t) == werk) {
        return tree_kind_by_remote(werk, same);
    }
    // a worktree of chorus is chorus (werk-pull makes a labelled card's werk in its own repo), so
    // the board is asked only about a werk that is not chorus's
    let label = match card_of_werk(werk) {
        _ if same != Some(false) => Ok(None),
        None => Err(format!("{} is not a <role>-<card> werk", werk.display())),
        Some(card) => {
            // CHORUS_CARDS_BIN: the tests' seam for the board (a script printing the card's JSON)
            let cards = std::env::var("CHORUS_CARDS_BIN").ok().filter(|c| !c.is_empty())
                .map(std::path::PathBuf::from).unwrap_or_else(|| home.join("platform/scripts/cards"));
            match std::process::Command::new("bash").arg(&cards).args(["view", &card, "--json"]).output() {
                Ok(o) if o.status.success() => repo_label(&String::from_utf8_lossy(&o.stdout)),
                Ok(o) => Err(format!("cards view {card}: exit {:?}", o.status.code())),
                Err(e) => Err(format!("cards view {card}: {e}")),
            }
        }
    };
    classify_werk(same, label, || repositories_body().map(|b| repository_names(&b)))
}
