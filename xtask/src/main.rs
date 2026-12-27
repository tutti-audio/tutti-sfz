//! The repository's development commands: `cargo xtask <command>`.
//!
//! `check-conformance` is the spec gate (see [`conformance`]); `check-revisions` reads
//! `Cargo.lock` (see [`revisions`]). It is std only.

mod conformance;
#[cfg(test)]
mod readme;
mod revisions;
mod toml;
mod tree;

use std::path::PathBuf;
use std::process::ExitCode;

use conformance::Report;

const HELP: &str = "cargo xtask <command>

  check-conformance   hold conformance/*.txt and the `/// Spec:` test tags to each other
  check-revisions     Cargo.lock takes one revision of each tutti-audio repository,
                    and every rev in a tracked *.md file is that revision";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.iter().map(String::as_str).collect::<Vec<_>>();
    let gate: fn(&dyn tree::Tree) -> Report = match command[..] {
        ["check-conformance"] => conformance::check,
        ["check-revisions"] => revisions::check,
        ["help"] => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("{HELP}");
            return ExitCode::FAILURE;
        }
    };
    let report = gate(&tree::Disk::new(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".."),
    ));
    for line in &report.summary {
        println!("{line}");
    }
    for finding in &report.findings {
        eprintln!("{finding}");
    }
    if report.findings.is_empty() {
        ExitCode::SUCCESS
    } else {
        eprintln!("{}: {} finding(s)", command[0], report.findings.len());
        ExitCode::FAILURE
    }
}
