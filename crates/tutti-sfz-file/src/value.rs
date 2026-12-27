//! How one value is read. A value that does not parse drops its opcode; a number outside the
//! range `syntax.yml` gives is clamped to it. Both are listed.

use alloc::collections::BTreeSet;

use tutti_midi1::U7;
use tutti_units::{Bipolar, Normalized};

use crate::{Ignored, Location, Text, ranges};

pub(crate) struct Value<'a> {
    pub(crate) name: &'a [u8],
    pub(crate) text: &'a [u8],
    pub(crate) at: Location,
    /// The name with each number as `N`, which its range is filed under.
    pub(crate) skeleton: &'a str,
    pub(crate) ignored: &'a mut BTreeSet<Ignored>,
}

/// A note's number, from a number or a name: `c4` is 60 (`opcodes/key`).
fn note_name(text: &[u8]) -> Option<i64> {
    let (&letter, rest) = text.split_first()?;
    let step: i64 = match letter.to_ascii_lowercase() {
        b'c' => 0,
        b'd' => 2,
        b'e' => 4,
        b'f' => 5,
        b'g' => 7,
        b'a' => 9,
        b'b' => 11,
        _ => return None,
    };
    let (step, octave) = match rest.split_first() {
        Some((b'#', octave)) => (step + 1, octave),
        Some((b'b' | b'B', octave)) => (step - 1, octave),
        _ => (step, rest),
    };
    let octave: i64 = core::str::from_utf8(octave).ok()?.parse().ok()?;
    let note = step.checked_add(octave.checked_add(1)?.checked_mul(12)?)?;
    (0..=127).contains(&note).then_some(note)
}

fn round(x: f64) -> i64 {
    // `as` saturates, and `x` is finite.
    if x >= 0.0 {
        (x + 0.5) as i64
    } else {
        (x - 0.5) as i64
    }
}

impl Value<'_> {
    pub(crate) fn name(&self) -> Text {
        Text::from(self.name)
    }

    fn malformed<T>(&mut self) -> Option<T> {
        let name = self.name();
        self.ignored.insert(Ignored::Malformed(self.at, name));
        None
    }

    fn clamp(&mut self, x: f64) -> f64 {
        let Some((low, high)) = ranges::bounds(self.skeleton) else {
            return x;
        };
        if x >= low && x <= high {
            return x;
        }
        let name = self.name();
        self.ignored.insert(Ignored::OutOfRange(self.at, name));
        x.clamp(low, high)
    }

    fn finite(&self) -> Option<f64> {
        let text = core::str::from_utf8(self.text).ok()?;
        text.parse::<f64>().ok().filter(|x| x.is_finite())
    }

    /// A number, inside the name's range.
    pub(crate) fn number(&mut self) -> Option<f64> {
        match self.finite() {
            Some(x) => Some(self.clamp(x)),
            None => self.malformed(),
        }
    }

    fn whole(&mut self, x: f64) -> i64 {
        let n = round(x);
        if n as f64 != x {
            let name = self.name();
            self.ignored.insert(Ignored::Rounded(self.at, name));
        }
        n
    }

    /// An integer, inside the name's range.
    pub(crate) fn integer(&mut self) -> Option<i64> {
        let x = self.number()?;
        Some(self.whole(x))
    }

    /// A count: an integer of 0 or more.
    pub(crate) fn count(&mut self) -> Option<u32> {
        let n = self.integer()?;
        match u32::try_from(n) {
            Ok(n) => Some(n),
            Err(_) => self.malformed(),
        }
    }

    /// An integer between `low` and `high`, clamped to them.
    pub(crate) fn bounded(&mut self, low: i64, high: i64) -> Option<i64> {
        let n = self.integer()?;
        if n < low || n > high {
            let name = self.name();
            self.ignored.insert(Ignored::OutOfRange(self.at, name));
        }
        Some(n.clamp(low, high))
    }

    /// A key as a number or a name, before any offset: `None` for `-1`.
    pub(crate) fn key(&mut self) -> Option<Option<i64>> {
        if let Some(note) = note_name(self.text) {
            return Some(Some(note));
        }
        let n = match self.finite() {
            Some(x) => self.whole(x),
            None => return self.malformed(),
        };
        if n == -1 {
            return Some(None);
        }
        if !(0..=127).contains(&n) {
            let name = self.name();
            self.ignored.insert(Ignored::OutOfRange(self.at, name));
        }
        Some(Some(n.clamp(0, 127)))
    }

    pub(crate) fn u7(&mut self) -> Option<U7> {
        let n = self.bounded(0, 127)?;
        U7::new(n as u8)
    }

    /// A percentage of 0..100.
    pub(crate) fn percent(&mut self) -> Option<Normalized> {
        let x = self.number()?;
        Some(Normalized::clamped(x / 100.0))
    }

    /// A percentage of -100..100.
    pub(crate) fn signed_percent(&mut self) -> Option<Bipolar> {
        let x = self.number()?;
        Some(Bipolar::clamped(x / 100.0))
    }

    /// One of `options`.
    pub(crate) fn keyword<T: Copy>(&mut self, options: &[(&str, T)]) -> Option<T> {
        match options
            .iter()
            .find(|(word, _)| word.as_bytes() == self.text)
        {
            Some(&(_, value)) => Some(value),
            None => self.malformed(),
        }
    }

    pub(crate) fn switch(&mut self) -> Option<bool> {
        self.keyword(&[("on", true), ("off", false)])
    }

    pub(crate) fn flag(&mut self) -> Option<bool> {
        Some(self.bounded(0, 1)? != 0)
    }

    /// A value that names something: not empty.
    pub(crate) fn text(&mut self) -> Option<Text> {
        if self.text.is_empty() {
            return self.malformed();
        }
        Some(Text::from(self.text))
    }
}
