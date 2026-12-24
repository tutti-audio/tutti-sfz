//! The repository's development commands: `cargo xtask <command>`.
//!
//! `check-conformance` is the spec gate (see [`conformance`]). It is std only.

mod conformance;
mod tree;

use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "cargo xtask <command>

  check-conformance   hold conformance/*.txt and the `/// Spec:` test tags to each other";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["check-conformance"] => {
            let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
            let report = conformance::check(&tree::Disk::new(root));
            for line in &report.summary {
                println!("{line}");
            }
            for finding in &report.findings {
                eprintln!("{finding}");
            }
            if report.findings.is_empty() {
                ExitCode::SUCCESS
            } else {
                eprintln!("check-conformance: {} finding(s)", report.findings.len());
                ExitCode::FAILURE
            }
        }
        ["help"] => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{HELP}");
            ExitCode::FAILURE
        }
    }
}
