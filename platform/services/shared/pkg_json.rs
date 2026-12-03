// #3126 / #5060 — package.json, read std-only (ADR-032 §1: no serde). One reader,
// include!d by werk-build, werk-deploy, werk-test and werk-merge (each used to keep its
// own copy; #5060 found the copies drifting from what the bundle names a TS unit by).

/// #3126 — pure: extract `(dep_name, file_target)` for every `"x": "file:<path>"`
/// dependency in a package.json. This is the primitive of graph-driven consumer
/// discovery: a consumer of a shared lib declares it as a `file:` dep, so scanning
/// every package.json for file-deps whose target resolves to the lib yields the
/// bundler set WITHOUT a hardcoded list that rots. JSON-shape tolerant (no serde:
/// std-only per ADR-032 §1) — keys on the literal `"file:` value prefix.
pub fn extract_file_deps(pkg_json: &str) -> Vec<(String, String)> {
    // Tokenize into ordered double-quoted strings — robust against nesting/newlines
    // (the comma/colon-split approach broke on the `dependencies: { ... }` object).
    // A file dep is the token PAIR ["<name>", "file:<target>"]: in JSON the value
    // string immediately follows its key string, so tokens[i-1] is the dep name.
    let tokens = quoted_tokens(pkg_json);
    let mut out = Vec::new();
    for i in 0..tokens.len() {
        if let Some(target) = tokens[i].strip_prefix("file:") {
            if i > 0 && !tokens[i - 1].is_empty() && !target.is_empty() {
                out.push((tokens[i - 1].clone(), target.to_string()));
            }
        }
    }
    out
}

/// Collect every double-quoted string token, in order. std-only JSON-lite scan.
pub fn quoted_tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_str = false;
    let mut cur = String::new();
    let mut prev = '\0';
    for ch in s.chars() {
        if ch == '"' && prev != '\\' {
            if in_str {
                out.push(std::mem::take(&mut cur));
                in_str = false;
            } else {
                in_str = true;
            }
        } else if in_str {
            cur.push(ch);
        }
        prev = ch;
    }
    out
}

/// #3126 — pure: read the `"name"` field of a package.json (the consumer's deploy
/// identity in the build summary). std-only, shape-tolerant.
pub fn pkg_name(pkg_json: &str) -> Option<String> {
    let tokens = quoted_tokens(pkg_json);
    // the top-level "name" key's value is the token immediately after the first
    // "name" token. (Sufficient: package.json's top-level name precedes any nested
    // "name" in deps, which are version-range values not bare "name" keys.)
    for i in 0..tokens.len() {
        if tokens[i] == "name" {
            if let Some(v) = tokens.get(i + 1) {
                if !v.is_empty() {
                    return Some(v.clone());
                }
            }
        }
    }
    None
}

/// #5060 — the `"name"` in the package.json of `dir` ("" when unreadable): how the
/// bundle names a TS unit (platform/api is chorus-api, platform/pulse chorus-messaging).
pub fn package_name_at(dir: &std::path::Path) -> String {
    std::fs::read_to_string(dir.join("package.json")).ok().and_then(|t| pkg_name(&t)).unwrap_or_default()
}

/// #5060 AC3 — the repo paths a TS package's dist is built from: its own dir and every
/// `file:` dependency (a shared TS lib such as chorus-sdk), resolved against the dir.
/// The TS twin of `build_inputs` for a crate's `path =` deps. Pure: the text comes in.
pub fn ts_build_inputs(dir_rel: &str, pkg_json: &str) -> Vec<String> {
    let dir_rel = dir_rel.trim_end_matches('/');
    let mut out = vec![dir_rel.to_string()];
    for (_, target) in extract_file_deps(pkg_json) {
        let mut parts: Vec<&str> = dir_rel.split('/').filter(|p| !p.is_empty()).collect();
        for seg in target.split('/') {
            match seg {
                "" | "." => {}
                ".." => { parts.pop(); }
                s => parts.push(s),
            }
        }
        let p = parts.join("/");
        if !p.is_empty() && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}
