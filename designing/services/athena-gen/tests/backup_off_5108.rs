// @domain: domains
// @test-type: unit — the backup template itself, run on temp folders and fake dumps; no store, no services
//! #5108 AC5 — a product without backup.dir runs no backup; with it set, the api plans and spawns one, and a wrong value refuses the start.
mod backup_common;
use backup_common::*;

#[test]
fn no_backup_dir_is_no_backup_5108() {
    assert_eq!(plan("cellar", "", "", "4", "7", "1000", "1000").unwrap(), None);
}

/// NEGATIVE PROOF (AC5): the same settings with backup.dir set do plan a backup, so the check
/// can tell the two apart; and a wrong value refuses the start rather than skipping nights.
#[test]
fn negative_proof_a_backup_dir_plans_a_backup_5108() {
    let p = plan("cellar", "/var/cellar/backups", "/var/cellar/bytes", "4", "7", "15000", "18000000").unwrap().unwrap();
    assert_eq!((p.hour, p.keep, p.dump_floor, p.bytes_floor), (4, 7, 15_000, 18_000_000));
    assert!(plan("cellar", "backups", "", "4", "7", "1", "1").unwrap_err().contains("absolute"));
    assert!(plan("cellar", "/b", "", "24", "7", "1", "1").unwrap_err().contains("0-23"));
    assert!(plan("cellar", "/b", "", "4", "0", "1", "1").unwrap_err().contains("at least 1"));
    assert!(plan("cellar", "/b", "", "4", "7", "lots", "1").unwrap_err().contains("whole number"));
    assert!(plan("cellar", "/var/cellar/bytes/backups", "/var/cellar/bytes", "4", "7", "1", "1").unwrap_err().contains("inside server.bytes_dir"));
}

/// main.rs code lines (comments dropped) declare the module, plan from the settings and spawn.
fn starts_backup(main: &str) -> bool {
    let code: Vec<&str> = main.lines().map(str::trim_start).filter(|l| !l.starts_with("//")).collect();
    let has = |s: &str| code.iter().any(|l| l.contains(s));
    has("mod backup;") && has("backup::plan(PRODUCT, &s.backup_dir") && has("backup::spawn(p,")
}

#[test]
fn the_generated_api_starts_the_backup_from_its_settings_5108() {
    let main = include_str!("../templates/main.rs");
    assert!(starts_backup(main), "main.rs never starts the backup");
    // NEGATIVE PROOF: the same main with the spawn commented out is caught
    assert!(!starts_backup(&main.replace("backup::spawn(p,", "// backup::spawn(p,")), "a commented-out spawn passed");
    let settings = include_str!("../templates/settings.rs");
    assert!(settings.contains(r#"backup_dir: optional("backup.dir", &file, "")"#), "backup.dir must default to empty (no backup)");
}
