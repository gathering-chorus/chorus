// @domain: domains
//! #5108 — what the three backup test files share: the backup template itself (templates/backup.rs,
//! std only) and its fixtures: a temp folder, a plan in it, a one-quad dump and its restore.
#![allow(dead_code)]
#[path = "../../templates/backup.rs"]
pub mod backup;

pub use backup::*;
use std::path::{Path, PathBuf};

pub const NIGHT: u64 = 1_796_788_800; // 2026-12-09 04:00:00 UTC

pub fn temp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("athena-gen-backup-5108-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub fn plan_in(d: &Path, bytes: &str) -> Plan {
    Plan { product: "cellar".into(), dir: d.join("backups").to_string_lossy().into(), bytes_dir: bytes.into(),
           hour: 4, keep: 2, dump_floor: 10, bytes_floor: 10 }
}

pub fn files(dir: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).map(|r| r.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    v.sort();
    v
}

pub const DUMP: &[u8] = b"<urn:a> <urn:p> <urn:b> <urn:g> .\n";
pub const QUAD: &str = "<urn:a> <urn:p> <urn:b> <urn:g>";
pub fn dump_ok() -> Result<(Vec<u8>, Vec<String>), String> { Ok((DUMP.to_vec(), vec![QUAD.into()])) }
pub fn drill_ok(_: &[u8]) -> Result<Vec<String>, String> { Ok(vec![QUAD.into()]) }
