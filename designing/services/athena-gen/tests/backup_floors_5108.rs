// @domain: domains
// @test-type: unit — the backup template itself, run on temp folders and fake dumps; no store, no services
//! #5108 AC3 — the nightly backup keeps a dump and a bytes archive only over their floors, by name, keep N (templates/backup.rs).
mod backup_common;
use backup_common::*;

#[test]
fn stamps_are_utc_and_sort_by_time() {
    assert_eq!(stamp(0), "1970-01-01_00-00-00");
    assert_eq!(stamp(NIGHT), "2026-12-09_04-00-00");
    assert_eq!(stamp(951_868_799), "2000-02-29_23-59-59", "a leap day");
}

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

#[test]
fn each_attempt_is_one_json_line_5108() {
    // #5113 AC2 — with its level
    assert_eq!(line("error", "backup.failed", "cellar", "a \"quoted\" \\ path\nnext"),
               r#"{"level":"error","event":"backup.failed","product":"cellar","detail":"a \"quoted\" \\ path next"}"#);
}
