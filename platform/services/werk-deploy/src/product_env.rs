// @domain: builds
//! #4522 AC12 — the demo of a target repo's product. A card whose werk is another repo
//! (#3842 `repo:<name>`, WerkKind::Target) has none of chorus's services: its demo is the
//! product's own API, the binary werk-build bundled (kind `product`), started on a demo
//! port with a fresh embedded store under the werk's ignored target/. Nothing here starts
//! a chorus service, and nothing reaches the live product or chorus's stores: the
//! product's events go nowhere and its store is a scratch folder (#3615 membrane).

use std::fs;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

pub type R<T> = Result<T, String>;

/// #4522 — the first role's product demo port; each role's is this plus its slot.
/// 3511-3515: clear of every chorus demo service's ports (test below).
pub const PRODUCT_BASE_PORT: u16 = 3511;

/// The role's product demo port.
pub fn product_port(role: &str) -> R<u16> {
    let slot = crate::demo_env::known_roles().iter().position(|r| *r == role)
        .ok_or_else(|| format!("product demo: unknown role '{role}'"))?;
    Ok(PRODUCT_BASE_PORT + slot as u16)
}

/// #5065 AC5 — the first role's product page port (the product's own web server, when the
/// repo has one); each role's is this plus its slot. Clear of every demo port (test below).
pub const PRODUCT_WEB_BASE_PORT: u16 = 3521;

/// The role's product page port.
pub fn product_web_port(role: &str) -> R<u16> {
    Ok(PRODUCT_WEB_BASE_PORT + (product_port(role)? - PRODUCT_BASE_PORT))
}

/// #5065 AC5 (Jeff 16:03) — the seed a product's demo starts from: `designing/data/demo-seed.trig`
/// in the product repo (its people, so the invited sign in and no one else). None when the repo
/// has none: the demo then starts empty, and every sign-in is refused.
pub fn demo_seed(werk_root: &str) -> Option<String> {
    let p = Path::new(werk_root).join("designing/data/demo-seed.trig");
    p.is_file().then(|| p.to_string_lossy().into_owned())
}

/// #5065 AC5 — the product's own page server, when the repo has one (`web/serve.py`).
pub fn product_web(werk_root: &str) -> Option<String> {
    let p = Path::new(werk_root).join("web/serve.py");
    p.is_file().then(|| p.to_string_lossy().into_owned())
}

/// #5065 AC5 — load the seed into the demo's scratch store with the product binary's own
/// `load` (the same env the demo runs with, so it lands in the demo store and nowhere else).
/// Ok(None) when the repo has no seed; Err when the load fails (the demo is not started).
pub fn seed_demo(binary: &str, werk_root: &str, env: &[(String, String)]) -> R<Option<String>> {
    let Some(seed) = demo_seed(werk_root) else { return Ok(None) };
    let o = std::process::Command::new(binary).args(["load", &seed]).env_clear()
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str()))).output()
        .map_err(|e| format!("product demo: seed load could not run {binary}: {e}"))?;
    if !o.status.success() {
        return Err(format!("product demo: loading {seed} failed: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(Some(seed))
}

/// #5065 AC5 — the page server's environment: its port, the demo API, photos in the demo dir,
/// the page at the root (no /<product> prefix on a demo port), HOME the demo dir. Pure.
pub fn product_web_env(product: &str, web_port: u16, api_port: u16, demo_dir: &str) -> Vec<(String, String)> {
    let p = settings_prefix(product);
    vec![
        (format!("{p}WEB_BIND"), format!("0.0.0.0:{web_port}")),
        (format!("{p}API"), format!("http://127.0.0.1:{api_port}")),
        (format!("{p}PHOTOS"), format!("{demo_dir}/photos")),
        (format!("{p}WEB_BASE"), String::new()),
        ("HOME".into(), demo_dir.into()),
        ("PATH".into(), "/usr/bin:/bin".into()),
    ]
}

/// The launchd label of a role's product demo. `product-` keeps it apart from every
/// chorus service label, so env_down can find it by its prefix.
pub fn product_label(product: &str, role: &str) -> String {
    format!("com.chorus.product-{product}.werk.{role}")
}

/// Where the demo keeps its store and spine: under the werk's ignored target/, so the
/// demo never dirties the werk (werk-accept refuses a dirty one).
pub fn product_demo_dir(werk_root: &str) -> String {
    format!("{}/target/demo", werk_root.trim_end_matches('/'))
}

/// The settings env prefix the generated API reads (athena-gen settings.rs):
/// `wine-diary` → `WINE_DIARY_`.
pub fn settings_prefix(product: &str) -> String {
    format!("{}_", product.to_uppercase().replace('-', "_"))
}

/// #5078 AC1 — the product's built page, when the repo has one (`web/package.json`: werk-build
/// builds it into `web/dist`): the folder the demo API serves at /<product>/. None: no page.
pub fn product_page(werk_root: &str) -> Option<String> {
    let w = Path::new(werk_root).join("web");
    w.join("package.json").is_file().then(|| w.join("dist").to_string_lossy().into_owned())
}

/// The demo's environment: its port, an embedded store, spine and photo bytes inside the demo
/// dir, the werk's built page when it has one (#5078), events that go nowhere, and HOME = the
/// demo dir (Kade 10:35: an API default that reads `$HOME/...` must land in the scratch dir,
/// never the real home beside the live diary). Pure.
pub fn product_env(product: &str, port: u16, demo_dir: &str, page: Option<&str>) -> Vec<(String, String)> {
    let p = settings_prefix(product);
    let mut env = vec![
        (format!("{p}SERVER_BIND"), format!("0.0.0.0:{port}")),
        (format!("{p}STORE_KIND"), "embedded".into()),
        (format!("{p}STORE_PATH"), format!("{demo_dir}/store")),
        (format!("{p}SPINE_PATH"), format!("{demo_dir}/spine.log")),
        (format!("{p}SERVER_BYTES_DIR"), format!("{demo_dir}/bytes")),
        (format!("{p}EVENTS_COMMAND"), "/usr/bin/true".into()),
        ("HOME".into(), demo_dir.into()),
        ("PATH".into(), "/usr/bin:/bin".into()),
    ];
    if let Some(dir) = page {
        env.push((format!("{p}SERVER_STATIC_DIR"), dir.into()));
    }
    env
}

/// #5078 AC1 (Kade 16:42) — the path settings the product's model declares (store.path,
/// server.bytes_dir, server.static_dir). Each one the demo env does not override falls back to
/// the model's value: a prod folder. Read from what the generator already wrote, the committed
/// api/src/model.rs `SETTINGS` (one `("key", "default")` line each; Kade 16:43: no second TTL
/// parser to drift). No generated model.rs: every path setting is required (fail closed).
pub const PATH_SETTINGS: [&str; 3] = ["store.path", "server.bytes_dir", "server.static_dir"];
pub fn model_path_settings(werk_root: &str) -> Result<Vec<String>, String> {
    Ok(match generated_settings(werk_root)? {
        None => PATH_SETTINGS.iter().map(|s| s.to_string()).collect(),
        Some(set) => PATH_SETTINGS.iter().filter(|k| set.iter().any(|(n, _)| n == *k)).map(|s| s.to_string()).collect(),
    })
}

/// The one reader of the generated api/src/model.rs `SETTINGS` block: its `("key", "value")`
/// lines. Ok(None): no generated model. Err: a model.rs whose SETTINGS block is not found
/// (a format change fails closed, never reads as "nothing declared").
pub fn generated_settings(werk_root: &str) -> Result<Option<Vec<(String, String)>>, String> {
    let Ok(model) = fs::read_to_string(Path::new(werk_root).join("api/src/model.rs")) else { return Ok(None) };
    let block = model.split("pub const SETTINGS").nth(1).and_then(|s| s.split("];").next())
        .ok_or("api/src/model.rs has no `pub const SETTINGS` block to read the model's settings from")?;
    Ok(Some(block.lines().filter_map(|l| {
        let r = l.trim().strip_prefix("(\"")?;
        let (k, r) = r.split_once("\", \"")?;
        Some((k.to_string(), r.split('"').next()?.to_string()))
    }).collect()))
}

/// #5078 AC1 — what an API demo env must carry: every path setting the model declares
/// (`declared`, from model_path_settings), since an absent one falls back to the model's prod
/// folder. With a page, its built folder must exist too (the API refuses to start without it).
/// Some(reason) refuses, naming the key.
pub fn demo_env_missing(env: &[(String, String)], product: &str, page: Option<&str>, declared: &[String]) -> Option<String> {
    let p = settings_prefix(product);
    for k in declared {
        let var = format!("{p}{}", k.to_uppercase().replace('.', "_"));
        if !env.iter().any(|(n, v)| *n == var && !v.is_empty()) {
            let hint = if k == "server.static_dir" && page.is_none() { " (the model declares a page, but the werk has no web/package.json)" } else { "" };
            return Some(format!("{var} is not set, so the API would fall back to the model's {k}, a prod folder{hint}"));
        }
    }
    match page {
        Some(dir) if !Path::new(dir).is_dir() => Some(format!("the page {dir} is absent: werk-build builds web/dist before the demo")),
        _ => None,
    }
}

/// The live surfaces a product demo must never be handed: the live product's own data
/// (`~/.<product>`, its account's home), chorus's spine and stores. Some(reason) refuses.
pub fn product_env_leak(env: &[(String, String)], product: &str) -> Option<String> {
    let live = [format!("/.{product}"), format!("/Users/{product}/"), "/.chorus/chorus.log".to_string(),
                ":3030".to_string(), ":3340".to_string(), ":3360".to_string(), ":3475".to_string()];
    for (k, v) in env {
        if let Some(hit) = live.iter().find(|s| v.contains(s.as_str())) {
            return Some(format!("{k}={v} reaches a live surface ({hit})"));
        }
    }
    None
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The demo's launch file. No KeepAlive: a demo tied to a card must not resurrect after
/// its teardown. Pure.
pub fn product_plist(label: &str, binary: &str, workdir: &str, env: &[(String, String)], log: &str) -> String {
    let env_xml: String = env.iter()
        .map(|(k, v)| format!("    <key>{}</key><string>{}</string>", xml_escape(k), xml_escape(v)))
        .collect::<Vec<_>>().join("\n");
    format!(r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{label}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{bin}</string>
  </array>
  <key>WorkingDirectory</key><string>{wd}</string>
  <key>EnvironmentVariables</key>
  <dict>
{env_xml}
  </dict>
  <key>LimitLoadToSessionType</key>
  <array>
    <string>Aqua</string>
    <string>Background</string>
    <string>StandardIO</string>
    <string>LoginWindow</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>StandardOutPath</key><string>{log}</string>
  <key>StandardErrorPath</key><string>{log}</string>
</dict>
</plist>
"#, label = xml_escape(label), bin = xml_escape(binary), wd = xml_escape(workdir), log = xml_escape(log))
}

/// The product binary in the commit's bundle. Err when the bundle is missing, fails its
/// check, or holds no product unit: the demo never builds and never runs anything else.
pub fn bundled_product(werk_root: &str) -> R<(String, String)> {
    let (dir, entries) = crate::head_bundle(werk_root).map_err(|e| format!("product demo: {e}"))?;
    let e = entries.iter().find(|e| e.kind == "product")
        .ok_or_else(|| format!("product demo: the bundle at {dir} holds no product unit (werk-build builds it for a target repo)"))?;
    Ok((format!("{}/{}", dir, e.rel), e.hash.clone()))
}

fn launchctl(args: &[&str]) -> bool {
    launchctl_out(args).is_ok()
}

fn launchctl_out(args: &[&str]) -> R<String> {
    let o = std::process::Command::new("launchctl").args(args).output().map_err(|e| format!("launchctl: {e}"))?;
    if o.status.success() { Ok(String::from_utf8_lossy(&o.stdout).into_owned()) }
    else { Err(format!("launchctl {}: {}", args.join(" "), String::from_utf8_lossy(&o.stderr).trim())) }
}

/// #4522 (Kade 10:35) — is anything already listening on `port` on 127.0.0.1? The smoke
/// answers 200 from whatever holds the port, so a port someone else holds is refused first.
pub fn port_in_use(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_millis(300)).is_ok()
}

/// #4522 (Kade 10:35) — the files a running process has open (lsof -Fn), and the first one
/// that is a live surface. The env check reads what we pass; this reads what it opened.
pub fn opened_live_path(open_files: &str, product: &str) -> Option<String> {
    let live = [format!("/.{product}/"), format!("/Users/{product}/"), "/.chorus/chorus.log".to_string(), "/.chorus/index.db".to_string()];
    open_files.lines().filter_map(|l| l.strip_prefix('n')).find(|f| live.iter().any(|s| f.contains(s.as_str()))).map(String::from)
}

fn pid_of(unit: &str) -> Option<u32> {
    launchctl_out(&["print", unit]).ok()?.lines().map(str::trim).find_map(|l| l.strip_prefix("pid = ").and_then(|p| p.trim().parse().ok()))
}

fn domain() -> String {
    let uid = std::process::Command::new("id").arg("-u").output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    if launchctl(&["print", &format!("gui/{uid}")]) { format!("gui/{uid}") } else { format!("user/{uid}") }
}

/// Stand up the product demo: the bundled binary, a fresh store, the role's port; wait
/// for /health. Returns `env_up role=<r> <product>=:<port>`.
pub fn product_env_up(role: &str, werk_root: &str, canonical_root: &str, product: &str, card: u64, trace: &str) -> R<String> {
    let home_p = Path::new(canonical_root);
    let (binary, _hash) = bundled_product(werk_root)?;
    let port = product_port(role)?;
    let demo_dir = product_demo_dir(werk_root);
    let _ = fs::remove_dir_all(format!("{demo_dir}/store")); // a demo starts from an empty store
    fs::create_dir_all(&demo_dir).map_err(|e| format!("product demo: mkdir {demo_dir}: {e}"))?;
    let home = std::env::var("HOME").unwrap_or_default();
    let page = product_page(werk_root);
    let env = product_env(product, port, &demo_dir, page.as_deref());
    let declared = model_path_settings(werk_root).map_err(|e| format!("product demo: refusing to start {product} — {e}"))?;
    if let Some(why) = demo_env_missing(&env, product, page.as_deref(), &declared).or_else(|| product_env_leak(&env, product)) {
        return Err(format!("product demo: refusing to start {product} — {why}"));
    }
    // #5065 AC5 — the demo's people come from the product repo's seed, before the API starts
    let seeded = seed_demo(&binary, werk_root, &env)?;
    let label = product_label(product, role);
    let plist_path = format!("{home}/Library/LaunchAgents/{label}.plist");
    let log = format!("{demo_dir}/daemon.log");
    fs::write(&plist_path, product_plist(&label, &binary, &demo_dir, &env, &log))
        .map_err(|e| format!("product demo: write {plist_path}: {e}"))?;
    let dom = domain();
    let unit = format!("{dom}/{label}");
    let _ = launchctl(&["bootout", &unit]);
    let t = Instant::now();
    while launchctl(&["print", &unit]) && t.elapsed() < Duration::from_secs(5) {
        sleep(Duration::from_millis(200));
    }
    if port_in_use(port) {
        return Err(format!("product demo: port {port} is already in use, so a smoke there proves nothing; free it first"));
    }
    launchctl_out(&["bootstrap", &dom, &plist_path]).map_err(|e| format!("product demo: {e} (plist {plist_path})"))?;
    let url = format!("http://127.0.0.1:{port}/health");
    let t = Instant::now();
    let timeout = crate::demo_env::smoke_timeout();
    let port_s = port.to_string();
    loop {
        let ok = std::process::Command::new("/usr/bin/curl").args(["-s", "-f", "-o", "/dev/null", "--max-time", "5", &url])
            .status().map(|s| s.success()).unwrap_or(false);
        if ok {
            break;
        }
        if t.elapsed() >= timeout {
            crate::emit_spine(home_p, "env.up.smoked", role, card, trace, &[("svc", product), ("port", &port_s), ("result", "fail")]);
            return Err(format!("product demo: {product} did not answer {url} within {:?} (log {log})", timeout));
        }
        sleep(Duration::from_millis(500));
    }
    let pid = pid_of(&unit).ok_or_else(|| format!("product demo: {unit} answered but launchd names no pid for it"))?;
    let open = std::process::Command::new("/usr/sbin/lsof").args(["-p", &pid.to_string(), "-Fn"]).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).map_err(|e| format!("product demo: lsof: {e}"))?;
    if let Some(f) = opened_live_path(&open, product) {
        let _ = launchctl(&["bootout", &unit]);
        crate::emit_spine(home_p, "env.up.smoked", role, card, trace, &[("svc", product), ("port", &port_s), ("result", "fail")]);
        return Err(format!("product demo: {product} (pid {pid}) opened a live surface {f}; booted out"));
    }
    crate::emit_spine(home_p, "env.up.smoked", role, card, trace, &[("svc", product), ("port", &port_s), ("result", "ok")]);
    let page = match product_web(werk_root) {
        Some(serve) => format!(" page=:{}", start_product_web(role, product, &serve, port, &demo_dir, &dom)?),
        None => String::new(),
    };
    let seed = seeded.map(|s| format!(" seed={s}")).unwrap_or_else(|| " seed=none".into());
    Ok(format!("env_up role={role} {product}=:{port}{page}{seed}"))
}

/// #5065 AC5 — the page server's launch file: python3 running the repo's serve.py. Pure.
pub fn product_web_plist(label: &str, serve: &str, demo_dir: &str, env: &[(String, String)]) -> String {
    product_plist(label, "/usr/bin/python3", demo_dir, env, &format!("{demo_dir}/web.log"))
        .replacen("<string>/usr/bin/python3</string>\n", &format!("<string>/usr/bin/python3</string>\n    <string>{}</string>\n", xml_escape(serve)), 1)
}

/// #5065 AC5 — start the product's page server beside the demo API, under the same membrane
/// (no live surface in its env, its port free first), and wait for its page. Returns its port.
fn start_product_web(role: &str, product: &str, serve: &str, api_port: u16, demo_dir: &str, dom: &str) -> R<u16> {
    let web_port = product_web_port(role)?;
    let env = product_web_env(product, web_port, api_port, demo_dir);
    if let Some(leak) = product_env_leak(&env, product) {
        return Err(format!("product demo: refusing to start {product}'s page — {leak}"));
    }
    let _ = fs::create_dir_all(format!("{demo_dir}/photos"));
    let label = product_label(&format!("{product}-web"), role);
    let home = std::env::var("HOME").unwrap_or_default();
    let plist_path = format!("{home}/Library/LaunchAgents/{label}.plist");
    let unit = format!("{dom}/{label}");
    let _ = launchctl(&["bootout", &unit]);
    if port_in_use(web_port) {
        return Err(format!("product demo: page port {web_port} is already in use; free it first"));
    }
    fs::write(&plist_path, product_web_plist(&label, serve, demo_dir, &env)).map_err(|e| format!("product demo: write {plist_path}: {e}"))?;
    launchctl_out(&["bootstrap", dom, &plist_path]).map_err(|e| format!("product demo: {e} (plist {plist_path})"))?;
    let url = format!("http://127.0.0.1:{web_port}/");
    let t = Instant::now();
    while !std::process::Command::new("/usr/bin/curl").args(["-s", "-f", "-o", "/dev/null", "--max-time", "5", &url])
        .status().map(|s| s.success()).unwrap_or(false) {
        if t.elapsed() >= crate::demo_env::smoke_timeout() {
            return Err(format!("product demo: {product}'s page did not answer {url} (log {demo_dir}/web.log)"));
        }
        sleep(Duration::from_millis(500));
    }
    // Borg Queen 18:22 — what the page server opened is read too, as the API's is
    let pid = pid_of(&unit).ok_or_else(|| format!("product demo: {unit} answered but launchd names no pid for it"))?;
    let open = std::process::Command::new("/usr/sbin/lsof").args(["-p", &pid.to_string(), "-Fn"]).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).map_err(|e| format!("product demo: lsof: {e}"))?;
    if let Some(f) = opened_live_path(&open, product) {
        let _ = launchctl(&["bootout", &unit]);
        return Err(format!("product demo: {product}'s page (pid {pid}) opened a live surface {f}; booted out"));
    }
    Ok(web_port)
}

/// Tear down every product demo of the role (any product): bootout and remove its plist.
pub fn product_env_down(role: &str) -> Vec<String> {
    let home = std::env::var("HOME").unwrap_or_default();
    let dir = format!("{home}/Library/LaunchAgents");
    let suffix = format!(".werk.{role}.plist");
    let dom = domain();
    let mut stopped = Vec::new();
    for e in fs::read_dir(&dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with("com.chorus.product-") && name.ends_with(&suffix) {
            let label = name.trim_end_matches(".plist").to_string();
            let _ = launchctl(&["bootout", &format!("{dom}/{label}")]);
            let _ = fs::remove_file(e.path());
            stopped.push(label);
        }
    }
    stopped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_product_demo_reads_only_its_own_scratch_store_and_port() {
        let env = product_env("wine-diary", 3511, "/w/silas-4522/target/demo", None);
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("WINE_DIARY_SERVER_BIND"), "0.0.0.0:3511");
        assert_eq!(get("WINE_DIARY_STORE_KIND"), "embedded");
        assert_eq!(get("WINE_DIARY_STORE_PATH"), "/w/silas-4522/target/demo/store");
        assert_eq!(get("WINE_DIARY_EVENTS_COMMAND"), "/usr/bin/true");
        assert_eq!(get("HOME"), "/w/silas-4522/target/demo", "HOME is the scratch dir, never the real home");
        assert_eq!(product_env_leak(&env, "wine-diary"), None);
    }

    fn all() -> Vec<String> { PATH_SETTINGS.iter().map(|s| s.to_string()).collect() }

    /// #5078 AC1 — the path settings are read from the generated model.rs SETTINGS; with no
    /// generated model, all are required (fail closed)
    #[test]
    fn the_model_s_declared_path_settings_are_read_from_the_generated_settings_5078() {
        let w = werk("model", false, false);
        assert_eq!(model_path_settings(w.to_str().unwrap()).unwrap(), all(), "no model.rs: every path setting is required");
        fs::create_dir_all(w.join("api/src")).unwrap();
        fs::write(w.join("api/src/model.rs"), "pub const SETTINGS: &[(&str, &str)] = &[\n    (\"server.bind\", \"127.0.0.1:3510\"),\n    (\"server.static_dir\", \"/Users/x/web\"),\n    (\"store.path\", \"/Users/x/store\"),\n];\npub const OTHER: &str = \"(\\\"server.bytes_dir\\\",\";\n").unwrap();
        assert_eq!(model_path_settings(w.to_str().unwrap()).unwrap(), vec!["store.path".to_string(), "server.static_dir".to_string()],
            "only SETTINGS lines count, not a key mentioned elsewhere");
        // NEGATIVE PROOF (gate-code 17:1x): a model.rs with no SETTINGS block refuses, never "nothing declared"
        fs::write(w.join("api/src/model.rs"), "pub const SETTING: &[(&str, &str)] = &[];\n").unwrap();
        assert!(model_path_settings(w.to_str().unwrap()).unwrap_err().contains("no `pub const SETTINGS`"));
        let _ = fs::remove_dir_all(&w);
    }

    fn werk(tag: &str, page: bool, built: bool) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("wd-5078-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        if page { fs::create_dir_all(d.join("web")).unwrap(); fs::write(d.join("web/package.json"), "{}").unwrap(); }
        if built { fs::create_dir_all(d.join("web/dist")).unwrap(); }
        d
    }

    /// #5078 AC1 — a web product's demo serves the werk's built page and keeps photo bytes in
    /// the demo dir; a page-less product gets no page and is not refused for lacking one.
    #[test]
    fn the_demo_serves_the_werk_page_and_keeps_bytes_in_the_demo_dir_5078() {
        let w = werk("page", true, true);
        let (root, demo) = (w.to_str().unwrap(), format!("{}/target/demo", w.display()));
        let page = product_page(root);
        assert_eq!(page.as_deref(), Some(format!("{root}/web/dist").as_str()));
        let env = product_env("wine-diary", 3511, &demo, page.as_deref());
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("WINE_DIARY_SERVER_STATIC_DIR"), Some(format!("{root}/web/dist")));
        assert_eq!(get("WINE_DIARY_SERVER_BYTES_DIR"), Some(format!("{demo}/bytes")));
        assert_eq!(demo_env_missing(&env, "wine-diary", page.as_deref(), &all()), None);
        assert_eq!(product_env_leak(&env, "wine-diary"), None);

        let bare = werk("bare", false, false);
        let page = product_page(bare.to_str().unwrap());
        assert_eq!(page, None, "no web/ -> no page");
        let env = product_env("pulse", 3511, "/w/target/demo", None);
        assert!(!env.iter().any(|(k, _)| k == "PULSE_SERVER_STATIC_DIR"), "a page-less product gets no static_dir");
        let no_page = vec!["store.path".to_string(), "server.bytes_dir".to_string()];
        assert_eq!(demo_env_missing(&env, "pulse", None, &no_page), None, "a page-less model's demo is not refused for lacking a page");
        let _ = (fs::remove_dir_all(&w), fs::remove_dir_all(&bare));
    }

    /// NEGATIVE PROOF (#5078 AC1): an absent key is refused by name (the API would fall back to
    /// the model's prod folder), a prod bytes path is refused as a live surface, and a page
    /// whose web/dist was never built is refused before the API would exit 2.
    #[test]
    fn negative_proof_missing_prod_or_unbuilt_demo_dirs_are_refused_5078() {
        let w = werk("np", true, true);
        let page = product_page(w.to_str().unwrap());
        let env = product_env("wine-diary", 3511, "/w/target/demo", page.as_deref());
        for key in ["WINE_DIARY_SERVER_BYTES_DIR", "WINE_DIARY_SERVER_STATIC_DIR", "WINE_DIARY_STORE_PATH"] {
            let without: Vec<_> = env.iter().filter(|(k, _)| k != key).cloned().collect();
            let why = demo_env_missing(&without, "wine-diary", page.as_deref(), &all()).unwrap_or_default();
            assert!(why.contains(key), "{key} left out must be refused by name: {why:?}");
            // gate-quality 17:1x — set but empty is the same fall-back to prod, refused too
            let empty: Vec<_> = env.iter().map(|(k, v)| if k == key { (k.clone(), String::new()) } else { (k.clone(), v.clone()) }).collect();
            assert!(demo_env_missing(&empty, "wine-diary", page.as_deref(), &all()).unwrap_or_default().contains(key), "{key} empty must be refused");
        }
        // Kade 16:42 — the model declares a page but the werk has none: no STATIC_DIR is set, refused
        let env_np = product_env("wine-diary", 3511, "/w/target/demo", None);
        let why = demo_env_missing(&env_np, "wine-diary", None, &all()).unwrap_or_default();
        assert!(why.contains("WINE_DIARY_SERVER_STATIC_DIR") && why.contains("no web/package.json"), "{why}");
        let prod: Vec<_> = env.iter().map(|(k, v)| if k == "WINE_DIARY_SERVER_BYTES_DIR" { (k.clone(), "/Users/wine-diary/data/bytes".into()) } else { (k.clone(), v.clone()) }).collect();
        assert!(product_env_leak(&prod, "wine-diary").unwrap_or_default().contains("/Users/wine-diary/"), "a prod bytes path is a live surface");
        let unbuilt = werk("unbuilt", true, false);
        let page = product_page(unbuilt.to_str().unwrap());
        let env = product_env("wine-diary", 3511, "/w/target/demo", page.as_deref());
        assert!(demo_env_missing(&env, "wine-diary", page.as_deref(), &all()).unwrap_or_default().contains("web/dist"), "an unbuilt page is refused by name");
        let _ = (fs::remove_dir_all(&w), fs::remove_dir_all(&unbuilt));
    }

    #[test]
    fn product_ports_collide_with_no_chorus_demo_service() {
        let mut seen = std::collections::HashSet::new();
        for svc in crate::demo_env::env_services() {
            for role in crate::demo_env::known_roles() {
                let p = svc.port_for(role).unwrap();
                if p == 0 { continue; }
                seen.insert(p);
                if svc.name == "clearing" { seen.insert(crate::demo_env::clearing_https_port(p)); }
            }
        }
        for role in crate::demo_env::known_roles() {
            let p = product_port(role).unwrap();
            assert!(!seen.contains(&p), "product port {p} for {role} is a chorus demo port");
            // #5065 AC5 — the page port too
            let w = product_web_port(role).unwrap();
            assert!(!seen.contains(&w), "product page port {w} for {role} is a chorus demo port");
        }
        assert!(product_port("ghost").is_err());
    }

    #[test]
    fn the_label_is_apart_from_every_chorus_label() {
        assert_eq!(product_label("wine-diary", "silas"), "com.chorus.product-wine-diary.werk.silas");
        for svc in crate::demo_env::env_services() {
            assert!(!svc.label("silas").starts_with("com.chorus.product-"), "{}", svc.label("silas"));
        }
    }

    #[test]
    fn the_plist_runs_the_bundled_binary_with_its_env_and_no_keepalive() {
        let env = product_env("wine-diary", 3511, "/w/target/demo", None);
        let p = product_plist("com.chorus.product-wine-diary.werk.silas", "/w/target/bundles/c/product/wine-diary-api", "/w/target/demo", &env, "/w/target/demo/daemon.log");
        assert!(p.contains("<string>/w/target/bundles/c/product/wine-diary-api</string>\n  </array>"), "{p}");
        assert!(p.contains("<key>WINE_DIARY_STORE_PATH</key><string>/w/target/demo/store</string>"), "{p}");
        assert!(!p.contains("KeepAlive"), "{p}");
    }

    /// NEGATIVE PROOF: a bundle with no product unit is refused, never run as a demo.
    #[test]
    fn a_werk_with_no_bundle_or_no_product_unit_is_refused() {
        let d = std::env::temp_dir().join(format!("wd-4522-noprod-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        std::process::Command::new("git").args(["init", "-q"]).current_dir(&d).status().unwrap();
        std::process::Command::new("git").args(["-c", "user.email=t@t", "-c", "user.name=t", "commit", "-q", "--allow-empty", "-m", "x"]).current_dir(&d).status().unwrap();
        let e = bundled_product(d.to_str().unwrap()).unwrap_err();
        assert!(e.contains("no bundle"), "{e}");
        let head = String::from_utf8(std::process::Command::new("git").args(["rev-parse", "HEAD"]).current_dir(&d).output().unwrap().stdout).unwrap();
        let bdir = d.join(format!("target/bundles/{}", head.trim()));
        fs::create_dir_all(&bdir).unwrap();
        fs::write(bdir.join("manifest.tsv"), format!("# commit\t{}\n", head.trim())).unwrap();
        let e = bundled_product(d.to_str().unwrap()).unwrap_err();
        assert!(e.contains("holds no product unit"), "{e}");
        let _ = fs::remove_dir_all(&d);
    }

    /// NEGATIVE PROOF (Kade 10:35): what the process opened is read, and a live file is caught.
    #[test]
    fn an_opened_live_file_is_caught_and_scratch_files_are_not() {
        let scratch = "p123\nn/w/target/demo/store/LOCK\nn/w/target/demo/spine.log\n";
        assert_eq!(opened_live_path(scratch, "wine-diary"), None);
        let live = "p123\nn/w/target/demo/spine.log\nn/Users/x/.wine-diary/data/store/LOCK\n";
        assert_eq!(opened_live_path(live, "wine-diary").as_deref(), Some("/Users/x/.wine-diary/data/store/LOCK"));
    }

    /// NEGATIVE PROOF (Kade 10:35): a port someone else holds reads as in use.
    #[test]
    fn a_held_port_reads_in_use_and_a_free_one_does_not() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let p = l.local_addr().unwrap().port();
        assert!(port_in_use(p));
        // a released ephemeral port can be re-taken by a parallel test, so the free side
        // asks port 9 (discard), which nothing on this box listens on
        drop(l);
        assert!(!port_in_use(9));
    }
}
