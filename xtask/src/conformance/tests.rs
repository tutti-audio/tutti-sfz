use super::check;
use super::check::Report;
use crate::tree::Memory;

const SOURCE: &str = "crates/a/src/lib.rs";
const LIST: &str = "conformance/a.txt";

/// A tree with one crate, one list and one source file.
fn check_lists(list: &str, source: &str) -> Report {
    check(&Memory(
        [("crates/a/Cargo.toml", ""), (LIST, list), (SOURCE, source)]
            .map(|(path, text)| (path.to_owned(), text.to_owned()))
            .into(),
    ))
}

fn row(id: &str, status: &str, note: &str) -> String {
    format!("{id} | receiver | required | M9 §1 | {status} | a clause | {note}\n")
}

fn test(tag: &str) -> String {
    format!("/// Spec: {tag}\n#[test]\nfn t() {{}}\n")
}

/// The report has exactly one finding, and it says `part`.
#[track_caller]
fn one_finding(report: &Report, part: &str) {
    assert!(
        report.findings.len() == 1 && report.findings[0].contains(part),
        "want one finding with `{part}`, got {:#?}",
        report.findings
    );
}

#[test]
fn every_status_in_its_place_passes_and_is_counted() {
    let list = [
        "# a comment\n\n".to_owned(),
        row("m9/1#1", "covered", ""),
        row("m9/1#2", "missing", ""),
        row("m9/1#3", "na-other-side", "M9 §1: about the sender"),
        row("m9/1#4", "unverified", "text not on disk"),
        row("m9/1#5", "informative", "M9 §1: an example"),
        row("m9/1#6", "instrument", "M9 §1: about the sound"),
    ]
    .concat();
    let report = check_lists(&list, &test("m9/1#1, m9/1#4"));
    assert_eq!(report.findings, Vec::<String>::new());
    assert_eq!(
        report.summary,
        [
            "a: 1 covered, 1 unverified, 1 missing, 1 informative, 1 instrument, 1 not applicable",
            "check-conformance: 1 covered, 1 unverified, 1 missing, 1 informative, 1 instrument, \
             1 not applicable",
        ]
    );
}

#[test]
fn a_tag_naming_no_clause_fails() {
    let report = check_lists(&row("m9/1#1", "covered", ""), &test("m9/1#1, m9/2#1"));
    one_finding(&report, "names no listed clause `m9/2#1`");
}

#[test]
fn a_tested_status_with_no_test_fails() {
    for status in ["covered", "unverified"] {
        let report = check_lists(&row("m9/1#1", status, "why"), "fn t() {}\n");
        one_finding(&report, "no test is tagged with it");
    }
}

#[test]
fn a_test_of_an_untested_status_fails() {
    for status in ["missing", "informative", "instrument", "na-deprecated"] {
        let report = check_lists(&row("m9/1#1", status, "M9 §1"), &test("m9/1#1"));
        one_finding(&report, "lists as");
    }
}

#[test]
fn not_applicable_and_unverified_need_a_note() {
    let report = check_lists(&row("m9/1#1", "na-forbidden-for-side", ""), "");
    one_finding(&report, "no citation");
    let report = check_lists(&row("m9/1#1", "unverified", ""), "");
    one_finding(&report, "no reason");
}

#[test]
fn informative_and_instrument_need_a_note() {
    for status in ["informative", "instrument"] {
        let report = check_lists(&row("m9/1#1", status, ""), "");
        one_finding(&report, &format!("{status} with no citation"));
    }
}

#[test]
fn a_malformed_row_names_its_line() {
    for (bad, part) in [
        (
            "m9/1#1 | receiver | required | M9 | missing | a clause\n",
            "7 columns",
        ),
        (
            "m9 1 | receiver |  | M9 | missing | a clause |\n",
            "character outside",
        ),
        (
            "m9/1 | Receiver |  | M9 | missing | a clause |\n",
            "lowercase token",
        ),
        (
            "m9/1 | receiver | must | M9 | missing | a clause |\n",
            "kind `must`",
        ),
        (
            "m9/1 | receiver |  |  | missing | a clause |\n",
            "cites nothing",
        ),
        (
            "m9/1 | receiver |  | M9 | missing |  |\n",
            "paraphrase is empty",
        ),
        (
            "m9/1 | receiver |  | M9 | done | a clause |\n",
            "status `done`",
        ),
    ] {
        let report = check_lists(&format!("# head\n{bad}"), "");
        one_finding(&report, part);
        assert!(report.findings[0].starts_with("conformance/a.txt:2: "));
    }
}

#[test]
fn an_id_is_a_row_once() {
    let list = row("m9/1#1", "missing", "").repeat(2);
    one_finding(
        &check_lists(&list, ""),
        "already a row at conformance/a.txt:1",
    );
}

#[test]
fn a_list_belongs_to_a_crate_and_there_is_one() {
    let tree = |path: &str| {
        check(&Memory(
            [(path.to_owned(), row("m9/1#1", "missing", ""))].into(),
        ))
    };
    one_finding(&tree("conformance/b.txt"), "no crate `crates/b`");
    let report = tree("elsewhere/b.txt");
    one_finding(&report, "no list at all");
}

#[test]
fn a_tag_goes_on_over_lines_that_end_with_a_comma() {
    let list = [row("m9/1#1", "covered", ""), row("m9/1#2", "covered", "")].concat();
    let report = check_lists(&list, &test("m9/1#1,\n    /// m9/1#2"));
    assert_eq!(report.findings, Vec::<String>::new());
}

#[test]
fn a_tag_is_ids_only_and_the_last_doc_line() {
    let list = row("m9/1#1", "covered", "");
    let good = test("m9/1#1");
    for (tag, part) in [
        (test("m9/1#1 (the text)"), "ids and commas only"),
        (test("m9/1#1,"), "empty id"),
        (test("m9/1#1\n/// more"), "not the last doc line"),
    ] {
        let report = check_lists(&list, &format!("{good}{tag}"));
        one_finding(&report, part);
    }
    one_finding(
        &check_lists(&list, &format!("{good}// Spec: m9/1#1\n")),
        "a `///` line",
    );
}

#[test]
fn a_tag_documents_a_test_that_runs() {
    let list = row("m9/1#1", "covered", "");
    let good = test("m9/1#1");
    for (item, part) in [
        ("fn t() {}", "`#[test]` fn"),
        ("#[test]\nconst N: u8 = 0;", "`#[test]` fn"),
        ("#[test]\n#[ignore = \"slow\"]\nfn t() {}", "is ignored"),
        ("", "documents nothing"),
    ] {
        let report = check_lists(&list, &format!("{good}/// Spec: m9/1#1\n{item}\n"));
        one_finding(&report, part);
    }
    let attributes = "#[cfg_attr(\n    miri,\n    ignore\n)]\n#[test]\nfn t() {}";
    let report = check_lists(&list, &format!("/// Spec: m9/1#1\n{attributes}\n"));
    assert_eq!(report.findings, Vec::<String>::new());
}
