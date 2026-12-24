use core::fmt;

use crate::Text;

/// A file of the instrument: the main text, or one an `#include` named.
/// [`Sfz::file`](crate::Sfz::file) gives its path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(pub(crate) u32);

impl FileId {
    /// The text given to [`parse`](crate::parse).
    pub const MAIN: Self = Self(0);
}

/// Where in the instrument's files something stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Location {
    /// The file.
    pub file: FileId,
    /// Its line, from 1.
    pub line: u32,
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {} of file {}", self.line, self.file.0)
    }
}

/// Why a text was refused. A faulty opcode never refuses a file: it is listed
/// ([`Sfz::ignored`](crate::Sfz::ignored)).
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ParseError<E: core::error::Error + 'static> {
    /// The resolver could not supply an included text.
    #[error("the include at {at} could not be read")]
    Include {
        /// The `#include`.
        at: Location,
        /// The resolver's error.
        #[source]
        error: E,
    },
    /// A file includes itself, directly or through others.
    #[error("the include at {at} includes a file that is being included")]
    IncludeCycle {
        /// The `#include`.
        at: Location,
    },
    /// Includes nest deeper than [`Limits::depth`](crate::Limits::depth), or a definition
    /// expands through more names than that.
    #[error("{at} nests too deeply")]
    TooDeep {
        /// Where the limit was passed.
        at: Location,
    },
    /// The expanded text is longer than [`Limits::bytes`](crate::Limits::bytes).
    #[error("the expanded text passes its limit at {at}")]
    TooLarge {
        /// Where the limit was passed.
        at: Location,
    },
    /// More regions than [`Limits::regions`](crate::Limits::regions).
    #[error("too many regions at {at}")]
    TooManyRegions {
        /// The region past the limit.
        at: Location,
    },
    /// More defined names than [`Limits::variables`](crate::Limits::variables).
    #[error("too many definitions at {at}")]
    TooManyVariables {
        /// The `#define` past the limit.
        at: Location,
    },
    /// A `/*` comment with no `*/`.
    #[error("the comment opened at {at} is not closed")]
    UnterminatedComment {
        /// The `/*`.
        at: Location,
    },
}

/// Something the text states that the model does not hold as written. Each carries where it
/// stands and the name concerned.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Ignored {
    /// A name the specification does not have. Dropped.
    UnknownOpcode(Location, Text),
    /// A header the specification does not have. Its opcodes are dropped.
    UnknownHeader(Location, Text),
    /// A value that does not parse. The opcode is dropped.
    Malformed(Location, Text),
    /// A number outside the range. It is clamped to the range.
    OutOfRange(Location, Text),
    /// A fraction where an integer is read. It is rounded.
    Rounded(Location, Text),
    /// A `hint_` opcode, which the specification says other parsers ignore. Dropped.
    Hint(Location, Text),
    /// An opcode before the first header. Dropped.
    OpcodeOutsideSection(Location, Text),
    /// An opcode under a header that does not take it. Dropped.
    MisplacedOpcode(Location, Text),
    /// A `$` with no definition. The text stays as written.
    UndefinedVariable(Location, Text),
    /// A `#` line that is not a `#define` or an `#include` in their form. The line is dropped.
    BadDirective(Location, Text),
    /// One name twice in one section. The later one is used.
    RepeatedOpcode(Location, Text),
    /// A range whose start is above its end: it holds nothing.
    EmptyRange(Location, Text),
    /// A region with no `sample`, which has nothing to play. Dropped.
    RegionWithoutSample(Location, Text),
    /// A curve, smoothing or step for a modulation no opcode gives a depth. Its depth is 0.
    DanglingModifier(Location, Text),
}

impl Ignored {
    /// Where it stands.
    pub fn location(&self) -> Location {
        self.parts().0
    }

    /// The opcode, header or line concerned.
    pub fn name(&self) -> &Text {
        self.parts().1
    }

    fn parts(&self) -> (Location, &Text, &'static str) {
        match self {
            Self::UnknownOpcode(at, name) => (*at, name, "unknown opcode"),
            Self::UnknownHeader(at, name) => (*at, name, "unknown header"),
            Self::Malformed(at, name) => (*at, name, "malformed value"),
            Self::OutOfRange(at, name) => (*at, name, "value out of range, clamped"),
            Self::Rounded(at, name) => (*at, name, "fraction rounded"),
            Self::Hint(at, name) => (*at, name, "hint"),
            Self::OpcodeOutsideSection(at, name) => (*at, name, "opcode outside a section"),
            Self::MisplacedOpcode(at, name) => (*at, name, "opcode under the wrong header"),
            Self::UndefinedVariable(at, name) => (*at, name, "undefined variable"),
            Self::BadDirective(at, name) => (*at, name, "unreadable directive"),
            Self::RepeatedOpcode(at, name) => (*at, name, "repeated opcode"),
            Self::EmptyRange(at, name) => (*at, name, "empty range"),
            Self::RegionWithoutSample(at, name) => (*at, name, "region without a sample"),
            Self::DanglingModifier(at, name) => (*at, name, "modifier without a depth"),
        }
    }
}

impl fmt::Display for Ignored {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (at, name, what) = self.parts();
        write!(f, "{what} `{name}` at {at}")
    }
}
