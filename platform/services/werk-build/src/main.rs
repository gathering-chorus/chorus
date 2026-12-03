//! werk-build binary — thin shell over the testable core (ADR-032 §1).
use werk_build::{run_build, verify_bundle};

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    // #5060 — `werk-build bundle-verify <dir> <commit>`: check a bundle, print its units.
    if argv.first().map(String::as_str) == Some("bundle-verify") {
        let (Some(dir), Some(commit)) = (argv.get(1), argv.get(2)) else {
            eprintln!("usage: werk-build bundle-verify <dir> <commit>");
            std::process::exit(2);
        };
        match verify_bundle(dir, commit) {
            Ok(entries) => {
                for e in entries {
                    println!("{}\t{}\t{}", e.kind, e.name, e.hash);
                }
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("werk-build: REFUSED — {}", e);
                std::process::exit(1);
            }
        }
    }
    match run_build() {
        Ok(summary) => {
            println!("{}", summary);
            std::process::exit(0);
        }
        Err(e) => {
            eprintln!("werk-build: {}", e);
            std::process::exit(1);
        }
    }
}
