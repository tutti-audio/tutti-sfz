//! The check: the lists and the tags, checked against each other.

use super::DIR;
use super::rows::{self, Row, Status};
use super::tags::tags;
use crate::tree::Tree;
use std::collections::{BTreeMap, BTreeSet};

/// The directories whose sources hold tests.
const SOURCES: [&str; 2] = ["crates", "testing"];

/// What the gate says: the counts, and what fails it.
#[derive(Debug, Default)]
pub(crate) struct Report {
    pub(crate) summary: Vec<String>,
    pub(crate) findings: Vec<String>,
}

/// The counts of one list, or of all.
#[derive(Debug, Default, Clone, Copy)]
struct Counts {
    covered: usize,
    unverified: usize,
    missing: usize,
    informative: usize,
    instrument: usize,
    not_applicable: usize,
}

impl Counts {
    fn add(&mut self, status: Status) {
        *match status {
            Status::Covered => &mut self.covered,
            Status::Unverified => &mut self.unverified,
            Status::Missing => &mut self.missing,
            Status::Informative => &mut self.informative,
            Status::Instrument => &mut self.instrument,
            Status::NotApplicable => &mut self.not_applicable,
        } += 1;
    }

    fn line(self, name: &str) -> String {
        format!(
            "{name}: {} covered, {} unverified, {} missing, {} informative, {} instrument, \
             {} not applicable",
            self.covered,
            self.unverified,
            self.missing,
            self.informative,
            self.instrument,
            self.not_applicable
        )
    }
}

/// Every list's rows by id, each with the `file:line` that declares it.
fn load(tree: &dyn Tree, report: &mut Report) -> BTreeMap<String, (String, Row)> {
    let mut clauses = BTreeMap::<String, (String, Row)>::new();
    let mut total = Counts::default();
    let mut lists = 0;
    for path in tree.files(DIR) {
        let Some(name) = path
            .strip_prefix("conformance/")
            .and_then(|file| file.strip_suffix(".txt"))
        else {
            report
                .findings
                .push(format!("{path}: not a `{DIR}/<crate>.txt` list"));
            continue;
        };
        if tree.read(&format!("crates/{name}/Cargo.toml")).is_none() {
            report
                .findings
                .push(format!("{path}: no crate `crates/{name}` has this list"));
        }
        let Some(text) = tree.read(&path) else {
            report.findings.push(format!("{path}: cannot be read"));
            continue;
        };
        lists += 1;
        let mut counts = Counts::default();
        for (number, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let at = format!("{path}:{}", number + 1);
            match rows::parse(line) {
                Err(why) => report.findings.push(format!("{at}: {why}")),
                Ok(row) => {
                    if let Some((first, _)) = clauses.get(&row.id) {
                        report
                            .findings
                            .push(format!("{at}: `{}` is already a row at {first}", row.id));
                    } else {
                        counts.add(row.status);
                        total.add(row.status);
                        clauses.insert(row.id.clone(), (at, row));
                    }
                }
            }
        }
        report.summary.push(counts.line(name));
    }
    if lists == 0 {
        report.findings.push(format!("{DIR}: no list at all"));
    }
    report.summary.push(total.line("check-conformance"));
    clauses
}

/// Checks the lists under `conformance/` and the tags under `crates/` and `testing/` against each
/// other.
pub(crate) fn check(tree: &dyn Tree) -> Report {
    let mut report = Report::default();
    let clauses = load(tree, &mut report);
    let mut tagged = BTreeSet::new();
    for path in SOURCES.iter().flat_map(|dir| tree.files(dir)) {
        if !path.ends_with(".rs") {
            continue;
        }
        let Some(text) = tree.read(&path) else {
            continue;
        };
        let (found, problems) = tags(&text);
        for (line, why) in problems {
            report.findings.push(format!("{path}:{line}: {why}"));
        }
        for tag in found {
            for id in tag.ids {
                match clauses.get(&id) {
                    None => report.findings.push(format!(
                        "{path}:{}: the Spec tag names no listed clause `{id}`",
                        tag.line
                    )),
                    Some((at, row)) if !row.status.is_tested() => {
                        report.findings.push(format!(
                            "{path}:{}: the Spec tag names `{id}`, which {at} lists as {}",
                            tag.line,
                            row.status.name()
                        ));
                    }
                    Some(_) => {
                        tagged.insert(id);
                    }
                }
            }
        }
    }
    for (id, (at, row)) in &clauses {
        if row.status.is_tested() && !tagged.contains(id) {
            report.findings.push(format!(
                "{at}: `{id}` is listed as {} and no test is tagged with it",
                row.status.name()
            ));
        }
    }
    report
}
