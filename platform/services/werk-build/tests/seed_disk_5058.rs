// @domain: builds
//! #5058 AC3 — a fresh werk's build folder costs almost no real disk. The seed is an APFS
//! clone of canonical's folder (`cp -c`, #4494): the files share blocks until cargo
//! rewrites one, so `du` counts the whole folder but the disk's free space hardly moves.
//! Measured by the volume's free space (df), not du. NEGATIVE PROOF: a plain copy of the
//! same folder takes its full size from the disk, and the same check fails it. (macOS `cp`
//! and `fs::copy` clone on APFS too, so the copy writes the bytes itself.)
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};
use werk_build::{account_target_dir, seed_account_target};

const MB: u64 = 1 << 20;
const BUILD: u64 = 256 * MB; // the stand-in for canonical's build output
const LIMIT: u64 = 64 * MB; // a clone must cost less than a quarter of it

/// Removes its folders when dropped, so a failed assert never leaves ~512 MB behind.
struct Cleanup(Vec<PathBuf>);
impl Drop for Cleanup {
    fn drop(&mut self) {
        for d in &self.0 { let _ = fs::remove_dir_all(d); }
    }
}

fn tmp(tag: &str) -> PathBuf {
    let n = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let d = std::env::temp_dir().join(format!("wb-5058-{}-{}-{}", tag, std::process::id(), n));
    fs::create_dir_all(&d).unwrap();
    d
}

/// Free bytes on the volume holding `p`, from `df -k`.
fn free_bytes(p: &Path) -> u64 {
    let out = Command::new("df").arg("-k").arg(p).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let row: Vec<&str> = text.lines().nth(1).unwrap().split_whitespace().collect();
    row[3].parse::<u64>().unwrap() * 1024
}

/// Canonical's folder for `acct`, holding BUILD bytes of real (non-zero, non-sparse) data.
fn canonical_with_build(root: &Path) -> PathBuf {
    let deps = PathBuf::from(account_target_dir(root.to_str().unwrap(), "acct")).join("release/deps");
    fs::create_dir_all(&deps).unwrap();
    let chunk: Vec<u8> = (0..MB).map(|i| (i * 31 % 251) as u8 + 1).collect();
    for f in 0..(BUILD / (16 * MB)) {
        let mut data = Vec::with_capacity((16 * MB) as usize);
        for _ in 0..16 { data.extend_from_slice(&chunk); }
        fs::write(deps.join(format!("lib{}.rlib", f)), data).unwrap();
    }
    let _ = Command::new("sync").status();
    root.to_path_buf()
}

fn cost<F: FnOnce()>(at: &Path, act: F) -> u64 {
    let before = free_bytes(at);
    act();
    let _ = Command::new("sync").status();
    before.saturating_sub(free_bytes(at))
}

// One test, two steps in turn: the free-space reads are of the whole volume, so a byte copy
// running beside the seed would be counted against it (Borg Queen, 06:35).
#[test]
fn a_seeded_build_folder_costs_under_the_limit_and_a_byte_copy_does_not() {
    let (c, w, w2) = (tmp("canon"), tmp("werk"), tmp("werk2"));
    let _cleanup = Cleanup(vec![c.clone(), w.clone(), w2.clone()]);
    let canon = canonical_with_build(&c);
    let src = account_target_dir(canon.to_str().unwrap(), "acct");

    // the seed: an APFS clone of canonical's folder (#4494)
    let werk = w;
    let dst = account_target_dir(werk.to_str().unwrap(), "acct");
    let mut line = String::new();
    let used = cost(&werk, || line = seed_account_target(&dst, canon.to_str().unwrap(), "acct", "workspace"));
    eprintln!("seed: {line}; real disk used {} MB of a {} MB build", used / MB, BUILD / MB);
    assert!(line.starts_with("seeded"), "{line}");
    assert!(Path::new(&dst).join("release/deps/lib0.rlib").exists());
    assert!(used < LIMIT, "seed used {} MB, limit {} MB", used / MB, LIMIT / MB);

    // NEGATIVE PROOF: a byte copy of the same folder fails the same check
    let werk2 = w2;
    let (from, to) = (Path::new(&src).join("release/deps"),
        Path::new(&account_target_dir(werk2.to_str().unwrap(), "acct")).join("release/deps"));
    fs::create_dir_all(&to).unwrap();
    let copied = cost(&werk2, || {
        for e in fs::read_dir(&from).unwrap() {
            let e = e.unwrap();
            fs::write(to.join(e.file_name()), fs::read(e.path()).unwrap()).unwrap();
        }
    });
    eprintln!("plain copy: real disk used {} MB of a {} MB build", copied / MB, BUILD / MB);
    assert!(copied >= LIMIT, "a byte copy used only {} MB: the check cannot tell a copy from a clone", copied / MB);
}
