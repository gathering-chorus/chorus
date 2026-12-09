// @domain: domains
// @test-type: unit — the backup template itself, run on temp folders and fake dumps; no store, no services
//! #5108 AC4 — the restore drill gates what is kept: a dump is kept only when its restore holds every live quad. The real-engine half is in templates/embedded_tests.rs (it runs in every generated crate).
mod backup_common;
use backup_common::*;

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
