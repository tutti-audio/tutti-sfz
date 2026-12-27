//! The first pass: the text and its includes read once, in order, into headers and opcodes, with
//! comments dropped, definitions applied from their line on and `<sample>` data taken raw.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use crate::{FileId, Ignored, Limits, Location, ParseError, Resolver, Text};

pub(crate) enum Item {
    Header(Vec<u8>, Location),
    Opcode(Vec<u8>, Vec<u8>, Location),
    /// The decoded bytes of a `data=` under `<sample>`.
    Data(Vec<u8>, Location),
}

pub(crate) struct Scan {
    pub(crate) items: Vec<Item>,
    pub(crate) files: Vec<Text>,
    pub(crate) ignored: BTreeSet<Ignored>,
}

struct Frame {
    data: Vec<u8>,
    pos: usize,
    at: Location,
}

impl Frame {
    fn rest(&self) -> &[u8] {
        &self.data[self.pos..]
    }

    fn advance(&mut self, n: usize) {
        let end = (self.pos + n).min(self.data.len());
        self.at.line += self.data[self.pos..end]
            .iter()
            .filter(|&&b| b == b'\n')
            .count() as u32;
        self.pos = end;
    }
}

struct Scanner<'a> {
    limits: &'a Limits,
    stack: Vec<Frame>,
    defines: BTreeMap<Vec<u8>, Vec<u8>>,
    /// The length of the longest defined name.
    longest: usize,
    used: usize,
    in_sample: bool,
    out: Scan,
}

/// Why a scan stopped, before the resolver's error type is known.
enum Stop {
    TooDeep(Location),
    TooLarge(Location),
    TooManyVariables(Location),
    UnterminatedComment(Location),
}

impl<E: core::error::Error> From<Stop> for ParseError<E> {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::TooDeep(at) => Self::TooDeep { at },
            Stop::TooLarge(at) => Self::TooLarge { at },
            Stop::TooManyVariables(at) => Self::TooManyVariables { at },
            Stop::UnterminatedComment(at) => Self::UnterminatedComment { at },
        }
    }
}

fn is_blank(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n' | 0x0c)
}

fn is_name(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'#' | b'*')
}

/// The length of a `name=` at the start of `text`, or `None`.
fn opcode_start(text: &[u8]) -> Option<usize> {
    let n = text.iter().take_while(|&&b| is_name(b)).count();
    (n > 0 && text.get(n) == Some(&b'=')).then_some(n)
}

/// Whether `text` starts with `<name>`.
fn header_start(text: &[u8]) -> bool {
    let Some(rest) = text.strip_prefix(b"<") else {
        return false;
    };
    let n = rest.iter().take_while(|b| b.is_ascii_alphabetic()).count();
    n > 0 && rest.get(n) == Some(&b'>')
}

fn comment_start(text: &[u8]) -> bool {
    text.starts_with(b"//") || text.starts_with(b"/*")
}

/// Where the value that starts `text` ends: at the line's end, at a comment, at a header, or at
/// the blanks before the next `name=`.
fn value_end(text: &[u8]) -> usize {
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        match rest[0] {
            b'\n' | b'\r' => break,
            b'/' if comment_start(rest) => break,
            b'<' if header_start(rest) => break,
            b' ' | b'\t' => {
                let blanks = rest
                    .iter()
                    .take_while(|&&b| b == b' ' || b == b'\t')
                    .count();
                let after = &rest[blanks..];
                if opcode_start(after).is_some() || after.starts_with(b"#include") {
                    break;
                }
                i += blanks;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    i
}

fn trim_end(mut text: &[u8]) -> &[u8] {
    while let [head @ .., last] = text {
        if !is_blank(*last) {
            break;
        }
        text = head;
    }
    text
}

impl Scanner<'_> {
    fn spend(&mut self, n: usize, at: Location) -> Result<(), Stop> {
        self.used = self.used.saturating_add(n);
        if self.used > self.limits.bytes {
            return Err(Stop::TooLarge(at));
        }
        Ok(())
    }

    /// `text` with each `$name` replaced by its definition: the shortest defined name after the
    /// `$` (`opcodes/define` does not say how a name is matched).
    fn expand(&mut self, text: &[u8], depth: u8, at: Location) -> Result<Vec<u8>, Stop> {
        let mut out = Vec::with_capacity(text.len());
        let mut i = 0;
        while i < text.len() {
            if text[i] != b'$' {
                out.push(text[i]);
                i += 1;
                continue;
            }
            let rest = &text[i + 1..];
            let found = (1..=rest.len().min(self.longest))
                .find_map(|n| self.defines.get(&rest[..n]).map(|value| (n, value.clone())));
            let Some((n, value)) = found else {
                let n = rest
                    .iter()
                    .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
                    .count();
                let name = Text::from(&text[i..=i + n]);
                self.out
                    .ignored
                    .insert(Ignored::UndefinedVariable(at, name));
                out.push(b'$');
                i += 1;
                continue;
            };
            if depth >= self.limits.depth {
                return Err(Stop::TooDeep(at));
            }
            self.spend(value.len(), at)?;
            let value = self.expand(&value, depth + 1, at)?;
            out.extend_from_slice(&value);
            i += 1 + n;
        }
        Ok(out)
    }

    /// `#define $name value`: the value is one word. A value that names itself takes the
    /// previous value.
    fn define(&mut self, line: &[u8], at: Location) -> Result<bool, Stop> {
        let mut words = line.split(|&b| is_blank(b)).filter(|w| !w.is_empty());
        let (Some(name), Some(value)) = (words.next(), words.next()) else {
            return Ok(false);
        };
        let Some(name) = name.strip_prefix(b"$").filter(|n| !n.is_empty()) else {
            return Ok(false);
        };
        let mut new = Vec::new();
        let mut i = 0;
        while i < value.len() {
            if value[i] == b'$' && value[i + 1..].starts_with(name) {
                match self.defines.get(name) {
                    Some(old) => new.extend_from_slice(old),
                    None => new.extend_from_slice(&value[i..i + 1 + name.len()]),
                }
                i += 1 + name.len();
            } else {
                new.push(value[i]);
                i += 1;
            }
            self.spend(1, at)?;
        }
        self.spend(new.len(), at)?;
        if !self.defines.contains_key(name) && self.defines.len() >= self.limits.variables {
            return Err(Stop::TooManyVariables(at));
        }
        self.longest = self.longest.max(name.len());
        self.defines.insert(name.to_vec(), new);
        Ok(true)
    }

    /// The data of a `<sample>`, decoded as `headers/sample` gives it.
    fn data(frame: &mut Frame) -> Vec<u8> {
        let mut out = Vec::new();
        let mut bytes = frame.rest().iter().copied();
        let mut taken = 0;
        while let Some(b) = bytes.next() {
            taken += 1;
            match b {
                b'$' => break,
                b'\r' | b'\n' => {}
                b'=' => {
                    if let Some(escaped) = bytes.next() {
                        taken += 1;
                        out.push(escaped.wrapping_add(0xC0));
                    }
                }
                _ => out.push(b.wrapping_add(0xD6)),
            }
        }
        frame.advance(taken);
        out
    }
}

pub(crate) fn scan<R: Resolver>(
    text: &[u8],
    resolver: &mut R,
    limits: &Limits,
) -> Result<Scan, ParseError<R::Error>> {
    let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(text);
    let mut s = Scanner {
        limits,
        stack: Vec::new(),
        defines: BTreeMap::new(),
        longest: 0,
        used: 0,
        in_sample: false,
        out: Scan {
            items: Vec::new(),
            files: Vec::from([Text::default()]),
            ignored: BTreeSet::new(),
        },
    };
    let start = Location {
        file: FileId::MAIN,
        line: 1,
    };
    s.spend(text.len(), start)?;
    s.stack.push(Frame {
        data: text.to_vec(),
        pos: 0,
        at: start,
    });
    while let Some(mut frame) = s.stack.pop() {
        let blanks = frame.rest().iter().take_while(|&&b| is_blank(b)).count();
        frame.advance(blanks);
        let at = frame.at;
        let rest = frame.rest();
        if rest.is_empty() {
            continue;
        }
        if rest.starts_with(b"//") {
            let n = rest.iter().take_while(|&&b| b != b'\n').count();
            frame.advance(n);
        } else if rest.starts_with(b"/*") {
            let Some(n) = rest[2..].windows(2).position(|w| w == b"*/") else {
                return Err(Stop::UnterminatedComment(at).into());
            };
            frame.advance(n + 4);
        } else if header_start(rest) {
            let n = rest.iter().take_while(|&&b| b != b'>').count();
            let name = rest[1..n].to_vec();
            frame.advance(n + 1);
            s.in_sample = name == b"sample";
            s.out.items.push(Item::Header(name, at));
        } else if rest.starts_with(b"#define") {
            let line_end = rest
                .iter()
                .take_while(|&&b| b != b'\n' && b != b'\r' && b != b'<')
                .count();
            let mut end = 7;
            while end < line_end && !comment_start(&rest[end..]) {
                end += 1;
            }
            let line = rest[7..end.max(7)].to_vec();
            let whole = Text::from(trim_end(&rest[..end]));
            // Only the name and the value belong to the directive.
            let mut used = 0;
            let mut words = 0;
            let mut in_word = false;
            for (i, &b) in line.iter().enumerate() {
                if !is_blank(b) {
                    in_word = true;
                    used = i + 1;
                } else if in_word {
                    in_word = false;
                    words += 1;
                    if words == 2 {
                        break;
                    }
                }
            }
            frame.advance(7 + used);
            if !s.define(&line[..used], at)? {
                s.out.ignored.insert(Ignored::BadDirective(at, whole));
                let n = frame.rest().iter().take_while(|&&b| b != b'\n').count();
                frame.advance(n);
            }
        } else if rest.starts_with(b"#include") {
            let line_end = rest.iter().take_while(|&&b| b != b'\n').count();
            let line = &rest[8..line_end];
            let quoted = line.iter().position(|&b| b == b'"').and_then(|open| {
                if !line[..open].iter().all(|&b| is_blank(b)) {
                    return None;
                }
                let close = line[open + 1..].iter().position(|&b| b == b'"')?;
                Some((open + 1, open + 1 + close))
            });
            let Some((open, close)) = quoted else {
                let whole = Text::from(trim_end(&rest[..line_end]));
                s.out.ignored.insert(Ignored::BadDirective(at, whole));
                frame.advance(line_end);
                s.stack.push(frame);
                continue;
            };
            let raw = line[open..close].to_vec();
            frame.advance(8 + close + 1);
            let mut path = s.expand(&raw, 0, at)?;
            for b in &mut path {
                if *b == b'\\' {
                    *b = b'/';
                }
            }
            let path = Text::from(path.as_slice());
            if s.stack
                .iter()
                .chain([&frame])
                .any(|f| s.out.files.get(f.at.file.0 as usize) == Some(&path))
            {
                return Err(ParseError::IncludeCycle { at });
            }
            if s.stack.len() >= usize::from(limits.depth) {
                return Err(Stop::TooDeep(at).into());
            }
            let limit = limits.bytes.saturating_sub(s.used);
            let data = resolver
                .include(path.as_bytes(), limit)
                .map_err(|error| ParseError::Include { at, error })?;
            s.spend(data.len().max(1), at)?;
            let file = FileId(s.out.files.len() as u32);
            s.out.files.push(path);
            let pos = if data.starts_with(b"\xef\xbb\xbf") {
                3
            } else {
                0
            };
            s.stack.push(frame);
            s.stack.push(Frame {
                data,
                pos,
                at: Location { file, line: 1 },
            });
            continue;
        } else if s.in_sample && rest.starts_with(b"data=") {
            frame.advance(5);
            let data = Scanner::data(&mut frame);
            s.out.items.push(Item::Data(data, at));
        } else if let Some(n) = opcode_start(rest) {
            let name = rest[..n].to_vec();
            frame.advance(n + 1);
            let end = value_end(frame.rest());
            let value = trim_end(&frame.rest()[..end]).to_vec();
            frame.advance(end);
            let name = s.expand(&name, 0, at)?;
            let value = s.expand(&value, 0, at)?;
            s.out.items.push(Item::Opcode(name, value, at));
        } else {
            // Words that are no header, directive or opcode.
            let mut n = 1;
            while n < rest.len()
                && !is_blank(rest[n])
                && !header_start(&rest[n..])
                && !comment_start(&rest[n..])
            {
                n += 1;
            }
            let word = Text::from(&rest[..n]);
            if rest[0] == b'#' {
                s.out.ignored.insert(Ignored::BadDirective(at, word));
            } else {
                s.out.ignored.insert(Ignored::UnknownOpcode(at, word));
            }
            frame.advance(n);
        }
        s.stack.push(frame);
    }
    Ok(s.out)
}
