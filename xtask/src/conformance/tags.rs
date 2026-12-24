//! The `/// Spec:` tags of one source file.

use super::rows::is_id;

const TAG: &str = "/// Spec:";

/// One well-formed tag: its line and the ids it claims.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Tag {
    pub(super) line: usize,
    pub(super) ids: Vec<String>,
}

/// The tags of `text`, and what is wrong with them, each with its line.
pub(super) fn tags(text: &str) -> (Vec<Tag>, Vec<(usize, String)>) {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let (mut tags, mut problems) = (Vec::new(), Vec::new());
    let mut at = 0;
    while at < lines.len() {
        let line = at + 1;
        let Some(rest) = lines[at].strip_prefix(TAG) else {
            if lines[at].starts_with("// Spec:") || lines[at].starts_with("//! Spec:") {
                problems.push((line, "a Spec tag is a `///` line on a test".to_owned()));
            }
            at += 1;
            continue;
        };
        let mut list = rest.trim().to_owned();
        at += 1;
        while list.ends_with(',') {
            let Some(more) = lines.get(at).and_then(|next| next.strip_prefix("///")) else {
                break;
            };
            list.push_str(more);
            at += 1;
        }
        if lines.get(at).is_some_and(|next| next.starts_with("///")) {
            problems.push((line, "the Spec tag is not the last doc line".to_owned()));
        }
        if let Err(why) = documents_a_test(&lines[at..]) {
            problems.push((line, why.to_owned()));
            continue;
        }
        let ids: Vec<String> = list.split(',').map(|id| id.trim().to_owned()).collect();
        if let Some(bad) = ids.iter().find(|id| !is_id(id)) {
            let why = if bad.is_empty() {
                "the Spec tag has an empty id".to_owned()
            } else {
                format!("`{bad}` is not an id: a Spec tag is ids and commas only")
            };
            problems.push((line, why));
            continue;
        }
        tags.push(Tag { line, ids });
    }
    (tags, problems)
}

/// Whether the lines after a tag are the attributes and signature of a test that runs.
fn documents_a_test(lines: &[&str]) -> Result<(), &'static str> {
    let (mut test, mut open) = (false, 0_i32);
    for line in lines {
        if open > 0 || line.starts_with("#[") {
            if line.starts_with("#[ignore") {
                return Err("the tagged test is ignored, so it covers nothing");
            }
            test |= *line == "#[test]" || line.ends_with("::test]");
            open += line
                .chars()
                .map(|c| match c {
                    '[' => 1,
                    ']' => -1,
                    _ => 0,
                })
                .sum::<i32>();
        } else if !line.is_empty() && !line.starts_with("//") {
            let is_fn = line.starts_with("fn ") || line.contains(" fn ");
            return if test && is_fn {
                Ok(())
            } else {
                Err("the Spec tag does not document a `#[test]` fn")
            };
        }
    }
    Err("the Spec tag documents nothing")
}
