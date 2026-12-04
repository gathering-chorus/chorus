// @domain: builds
//! #4522 AC13 — the product's installer: one-shot, run by launchd AS the product account
//! when its inbox/ changes (see werk_deploy::product_release for the handshake). Settings
//! come from its plist's environment:
//!   PRODUCT_ROOT                 the account's root (default $HOME)
//!   PRODUCT_RESTART              argv that restarts the API through launchd
//!   PRODUCT_HEALTH               argv that exits 0 when the API is healthy
//!   PRODUCT_HEALTH_TIMEOUT_SECS  how long health is retried (default 30)
use std::time::Duration;
use werk_deploy::product_release::{install_pending, Installer};

fn argv(key: &str) -> Result<Vec<String>, String> {
    let v: Vec<String> = std::env::var(key).unwrap_or_default().split_whitespace().map(str::to_string).collect();
    if v.is_empty() { Err(format!("{key} is not set")) } else { Ok(v) }
}

fn main() {
    let settings = (|| -> Result<Installer, String> {
        let root = std::env::var("PRODUCT_ROOT").ok().filter(|s| !s.is_empty())
            .or_else(|| std::env::var("HOME").ok()).ok_or("neither PRODUCT_ROOT nor HOME is set")?;
        let secs = std::env::var("PRODUCT_HEALTH_TIMEOUT_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(30);
        Ok(Installer { root, restart: argv("PRODUCT_RESTART")?, health: argv("PRODUCT_HEALTH")?, health_timeout: Duration::from_secs(secs) })
    })();
    match settings {
        Ok(inst) => {
            for line in install_pending(&inst) {
                println!("product-installer: {line}");
            }
        }
        Err(e) => {
            eprintln!("product-installer: {e}");
            std::process::exit(2);
        }
    }
}
