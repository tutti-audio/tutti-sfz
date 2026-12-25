//! `check-conformance`: the spec is the oracle, and every clause of it says where it stands.
//!
//! A list is `conformance/<crate>.txt`, the clauses of the specifications that crate under
//! `crates/` implements, one a line, seven columns separated by `|`:
//!
//! ```text
//! id | side | kind | section | status | paraphrase | note
//! ```
//!
//! Blank lines and lines starting with `#` are skipped. `id` is made of `a-z A-Z 0-9 . _ / # -`
//! and is unique across every list. `side` is a lowercase token (`sender`, `receiver`, ..).
//! `kind` is `required`, `recommended`, `permitted` or empty. `section` cites where the
//! specification says it, and `paraphrase` is the clause in our own words: nothing of a
//! specification is quoted here. `status` is one of:
//!
//! - `covered`: a test tagged with the id covers it.
//! - `unverified`: a test is tagged with the id, and nobody has checked the citation against the
//!   specification; `note` says why. It is not counted as covered.
//! - `missing`: work to do. No test names it.
//! - `informative`: the clause states no requirement: it explains, gives an example, or
//!   recommends with no testable effect. `note` cites the line that shows it. No test names it.
//! - `instrument`: the requirement is only on what the sound does or on the product, so nothing
//!   a receiver or sender of messages computes, keeps or reports can meet it. `note` cites the
//!   line. No test names it.
//! - `na-deprecated`, `na-forbidden-for-side`, `na-other-side`: the specification rules it
//!   out; `note` is the citation. No test names it.
//!
//! A test claims clauses with a last rustdoc line `/// Spec: id, id` on its `#[test]` fn. A
//! line that ends with a comma goes on in the next one. A tag that names no clause, is empty,
//! is not the last doc line, or does not document a test that runs is a finding, as is a
//! `covered` or `unverified` clause no tag names and a `missing`, `informative`, `instrument`
//! or `na-` clause one does.

mod check;
mod rows;
mod tags;
#[cfg(test)]
mod tests;

pub(crate) use check::{Report, check};

/// Where the lists are.
const DIR: &str = "conformance";
