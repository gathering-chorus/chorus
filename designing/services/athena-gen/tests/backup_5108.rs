// @domain: domains
// @test-type: unit — the backup template itself, run on temp folders and fake dumps; no store, no services
//! #5108 — the nightly backup an embedded-store product's api runs (templates/backup.rs).
//! AC3: floors and keep, AC4: the restore drill gates what is kept, AC5: no backup.dir, no backup.
//! The real-engine half of the drill is in templates/embedded_tests.rs (it runs in every generated crate).
#[allow(dead_code)] // spawn is the generated api's; these tests drive run() directly
#[path = "../templates/backup.rs"]
mod backup;

use backup::{due, line, plan, prune, run, same_quads, stamp, Plan};
use std::path::{Path, PathBuf};

const NIGHT: u64 = 1_796_788_800; // 2026-12-09 04:00:00 UTC

fn temp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("athena-gen-backup-5108-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn plan_in(d: &Path, bytes: &str) -> Plan {
    Plan { product: "cellar".into(), dir: d.join("backups").to_string_lossy().into(), bytes_dir: bytes.into(),
           hour: 4, keep: 2, dump_floor: 10, bytes_floor: 10 }
}

fn files(dir: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

const DUMP: &[u8] = b"<urn:a> <urn:p> <urn:b> <urn:g> .\n";
const QUAD: &str = "<urn:a> <urn:p> <urn:b> <urn:g>";
fn dump_ok() -> Result<(Vec<u8>, Vec<String>), String> { Ok((DUMP.to_vec(), vec![QUAD.into()])) }
fn drill_ok(_: &[u8]) -> Result<Vec<String>, String> { Ok(vec![QUAD.into()]) }

#[test]
fn stamps_are_utc_and_sort_by_time() {
    assert_eq!(stamp(0), "1970-01-01_00-00-00");
    assert_eq!(stamp(NIGHT), "2026-12-09_04-00-00");
    assert_eq!(stamp(951_868_799), "2000-02-29_23-59-59", "a leap day");
}

// ── AC5: no backup.dir, no backup ──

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

// ── AC3: a night is kept over its floors, by name, keep N ──

#[test]
fn a_night_keeps_the_dump_and_the_bytes_archive_5108() {
    let d = temp("ok");
    let bytes = d.join("bytes");
    std::fs::create_dir_all(&bytes).unwrap();
    std::fs::write(bytes.join("photo"), vec![7u8; 4096]).unwrap();
    let p = plan_in(&d, &bytes.to_string_lossy());
    assert!(!due(&p, NIGHT - 3600), "not before its hour");
    assert!(due(&p, NIGHT), "04:00 UTC with nothing kept today is due");
    assert!(due(&p, NIGHT + 5 * 3600), "an api down through its hour catches up the same day");
    let m = run(&p, NIGHT, &dump_ok, &drill_ok).unwrap();
    assert_eq!(files(&p.dir), ["cellar-bytes_2026-12-09_04-00-00.tar.gz", "cellar_2026-12-09_04-00-00.trig"], "{m}");
    assert_eq!(std::fs::read(format!("{}/cellar_2026-12-09_04-00-00.trig", p.dir)).unwrap(), DUMP);
    assert!(!due(&p, NIGHT + 60), "a kept night is not run again");
    assert!(!due(&p, NIGHT + 5 * 3600), "nor later that day");
}

/// NEGATIVE PROOF (AC3): a dump under its floor keeps nothing, and the night stays due.
#[test]
fn negative_proof_a_dump_under_its_floor_is_not_kept_5108() {
    let d = temp("floor");
    let mut p = plan_in(&d, "");
    p.dump_floor = DUMP.len() as u64 + 1;
    let err = run(&p, NIGHT, &dump_ok, &drill_ok).unwrap_err();
    assert!(err.contains("under its floor") && err.contains("not kept"), "{err}");
    assert!(files(&p.dir).is_empty(), "{:?}", files(&p.dir));
    assert!(due(&p, NIGHT + 60), "a failed night is retried within its hour");
}

/// NEGATIVE PROOF (AC3): a bytes archive under its floor is not kept, and says so; the store's
/// dump, taken first, still is (a thin photo folder never costs the diary's night).
#[test]
fn negative_proof_a_bytes_archive_under_its_floor_is_not_kept_5108() {
    let d = temp("bfloor");
    let bytes = d.join("bytes");
    std::fs::create_dir_all(&bytes).unwrap();
    let mut p = plan_in(&d, &bytes.to_string_lossy());
    p.bytes_floor = 1_000_000;
    let err = run(&p, NIGHT, &dump_ok, &drill_ok).unwrap_err();
    assert!(err.contains("(kept)") && err.contains("bytes archive") && err.contains("under its floor"), "{err}");
    assert_eq!(files(&p.dir), ["cellar_2026-12-09_04-00-00.trig"]);
}

#[test]
fn keep_n_by_name_and_never_another_file_5108() {
    let d = temp("prune");
    let p = plan_in(&d, "");
    for night in 0..4 { run(&p, NIGHT + night * 86_400, &dump_ok, &drill_ok).unwrap(); }
    std::fs::write(format!("{}/notes.txt", p.dir), "keep me").unwrap();
    assert_eq!(files(&p.dir), ["cellar_2026-12-11_04-00-00.trig", "cellar_2026-12-12_04-00-00.trig", "notes.txt"]);
    assert_eq!(prune(&p.dir, "cellar_", ".trig", 1), 1);
    assert_eq!(files(&p.dir), ["cellar_2026-12-12_04-00-00.trig", "notes.txt"]);
}

// ── AC4: the restore drill gates what is kept ──

#[test]
fn the_drill_matches_a_whole_restore_even_with_new_blank_node_labels_5108() {
    let live = vec!["<urn:a> <urn:p> _:x1 <urn:g>".to_string(), "<urn:a> <urn:q> \"1\" <urn:g>".to_string()];
    let restored = vec!["<urn:a> <urn:q> \"1\" <urn:g>".to_string(), "<urn:a> <urn:p> _:c14n0 <urn:g>".to_string()];
    assert_eq!(same_quads(&live, &restored), Ok(2));
}

/// NEGATIVE PROOF (AC4): a restore with one quad removed fails the drill, by count.
#[test]
fn negative_proof_a_restore_missing_a_quad_fails_the_drill_5108() {
    let live = vec!["<urn:a> <urn:p> <urn:b> <urn:g>".to_string(), "<urn:a> <urn:p> <urn:c> <urn:g>".to_string()];
    let err = same_quads(&live, &live[..1]).unwrap_err();
    assert!(err.contains("live 2 quads, restored 1, 1 missing, 0 extra"), "{err}");
}

/// NEGATIVE PROOF (AC4): a night whose drill fails keeps nothing, not even the bytes archive.
#[test]
fn negative_proof_a_failed_drill_keeps_nothing_5108() {
    let d = temp("drill");
    let bytes = d.join("bytes");
    std::fs::create_dir_all(&bytes).unwrap();
    std::fs::write(bytes.join("photo"), vec![7u8; 4096]).unwrap();
    let p = plan_in(&d, &bytes.to_string_lossy());
    let lossy = |_: &[u8]| -> Result<Vec<String>, String> { Ok(Vec::new()) };
    let err = run(&p, NIGHT, &dump_ok, &lossy).unwrap_err();
    assert!(err.contains("1 missing"), "{err}");
    assert!(files(&p.dir).is_empty(), "{:?}", files(&p.dir));
}

#[test]
fn each_attempt_is_one_json_line_5108() {
    assert_eq!(line("backup.failed", "cellar", "a \"quoted\" \\ path\nnext"),
               r#"{"event":"backup.failed","product":"cellar","detail":"a \"quoted\" \\ path next"}"#);
}
