//! The part of TOML that `Cargo.lock` is written in: tables, arrays of tables, and keys whose
//! value is a string, a number or an array of strings.

/// A value, as far as a gate reads one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Value {
    /// A string, without its quotes.
    Text(String),
    /// A number or an array of strings, which no gate reads.
    Other,
}

/// One key of a lockfile with its whole path: the table it is in, then the key. The n-th
/// `[[name]]` table is `name`, then n counted from 0.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) path: Vec<String>,
    pub(crate) value: Value,
}

/// Every key of `text`, in order.
///
/// # Errors
///
/// The line at which `text` is not what a lockfile is written in.
pub(crate) fn parse(text: &str) -> Result<Vec<Entry>, String> {
    let mut entries = Vec::new();
    let mut table: Vec<String> = Vec::new();
    let mut arrays: Vec<&str> = Vec::new();
    let mut lines = text.lines().map(str::trim).enumerate();
    while let Some((at, line)) = lines.next() {
        let fault = |at: usize| format!("line {} is not a lockfile's", at + 1);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(header) = line.strip_prefix("[[") {
            let name = header.strip_suffix("]]").ok_or_else(|| fault(at))?;
            let index = arrays.iter().filter(|a| **a == name).count();
            arrays.push(name);
            table = name.split('.').map(str::to_owned).collect();
            table.push(index.to_string());
        } else if let Some(header) = line.strip_prefix('[') {
            let name = header.strip_suffix(']').ok_or_else(|| fault(at))?;
            table = name.split('.').map(str::to_owned).collect();
        } else {
            let (key, value) = line.split_once(" = ").ok_or_else(|| fault(at))?;
            let value = match value {
                "[" => {
                    loop {
                        let (at, item) = lines.next().ok_or_else(|| fault(at))?;
                        if item == "]" {
                            break;
                        }
                        item.strip_suffix(',')
                            .and_then(string)
                            .ok_or_else(|| fault(at))?;
                    }
                    Value::Other
                }
                _ if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) => Value::Other,
                _ => Value::Text(string(value).ok_or_else(|| fault(at))?.to_owned()),
            };
            let mut path = table.clone();
            path.push(key.to_owned());
            entries.push(Entry { path, value });
        }
    }
    Ok(entries)
}

/// The contents of `value`, a string with no quote and no escape in it.
fn string(value: &str) -> Option<&str> {
    let body = value.strip_prefix('"')?.strip_suffix('"')?;
    (!body.contains(['"', '\\'])).then_some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &[&str], value: Value) -> Entry {
        Entry {
            path: path.iter().map(|p| (*p).to_owned()).collect(),
            value,
        }
    }

    fn text(value: &str) -> Value {
        Value::Text(value.to_owned())
    }

    #[test]
    fn the_keys_of_a_lockfile_are_read_with_their_tables() {
        let read = parse(concat!(
            "# generated\n",
            "version = 4\n\n",
            "[[package]]\nname = \"a\"\ndependencies = [\n \"b\",\n]\n\n",
            "[[package]]\nname = \"b\"\n",
            "[[patch.unused]]\nname = \"c\"\n",
            "[metadata]\nkey = \"d\"\n",
        ))
        .unwrap();
        assert_eq!(
            read,
            [
                entry(&["version"], Value::Other),
                entry(&["package", "0", "name"], text("a")),
                entry(&["package", "0", "dependencies"], Value::Other),
                entry(&["package", "1", "name"], text("b")),
                entry(&["patch", "unused", "0", "name"], text("c")),
                entry(&["metadata", "key"], text("d")),
            ]
        );
    }

    #[test]
    fn what_it_cannot_read_is_a_fault_with_its_line() {
        for (bad, line) in [
            ("[[package]\n", 1),
            ("[package\n", 1),
            ("\nname \"a\"", 2),
            ("name = a", 1),
            ("name = \"a", 1),
            ("name = \"a\" # b", 1),
            ("name = \"a\" \"b\"", 1),
            ("name = ", 1),
            ("list = [\n \"b\",\n", 1),
            ("list = [\n b,\n]", 2),
        ] {
            assert_eq!(
                parse(bad),
                Err(format!("line {line} is not a lockfile's")),
                "{bad:?}"
            );
        }
    }
}
