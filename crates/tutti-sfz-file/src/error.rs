use core::fmt;

use crate::Text;

/// The number of one file of an instrument: the main text, or one that an `#include` named.
///
/// [`Sfz::file`](crate::Sfz::file) gives its path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(pub(crate) u32);

impl FileId {
    /// The text given to [`parse`](crate::parse).
    pub const MAIN: Self = Self(0);
}

/// A place in an instrument's text: a file and a line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Location {
    /// The file.
    pub file: FileId,
    /// The line, counting from 1.
    pub line: u32,
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {} of file {}", self.line, self.file.0)
    }
}

/// Why a text could not be read at all.
///
/// A single bad opcode does not cause one. It is listed in
/// [`Sfz::ignored`](crate::Sfz::ignored) and the rest of the instrument is read.
///
/// # Examples
///
/// ```
/// use tutti_sfz_file::{Limits, NoIncludes, ParseError};
///
/// let text = b"<region> sample=a.wav /* never closed";
/// let error = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default()).unwrap_err();
///
/// assert!(matches!(error, ParseError::UnterminatedComment { at } if at.line == 1));
/// ```
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ParseError<E: core::error::Error + 'static> {
    /// The [`Resolver`](crate::Resolver) could not supply an included file.
    #[error("the include at {at} could not be read")]
    Include {
        /// The `#include`.
        at: Location,
        /// The resolver's error.
        #[source]
        error: E,
    },
    /// A file includes itself, directly or through other files.
    #[error("the include at {at} includes a file that is being included")]
    IncludeCycle {
        /// The `#include`.
        at: Location,
    },
    /// Includes or definitions nest deeper than [`Limits::depth`](crate::Limits::depth).
    #[error("{at} nests too deeply")]
    TooDeep {
        /// Where the limit was passed.
        at: Location,
    },
    /// The text with its includes and definitions put in is longer than
    /// [`Limits::bytes`](crate::Limits::bytes).
    #[error("the expanded text passes its limit at {at}")]
    TooLarge {
        /// Where the limit was passed.
        at: Location,
    },
    /// The text has more regions than [`Limits::regions`](crate::Limits::regions).
    #[error("too many regions at {at}")]
    TooManyRegions {
        /// The region past the limit.
        at: Location,
    },
    /// The text defines more names than [`Limits::variables`](crate::Limits::variables).
    #[error("too many definitions at {at}")]
    TooManyVariables {
        /// The `#define` past the limit.
        at: Location,
    },
    /// A `/*` comment has no `*/`.
    #[error("the comment opened at {at} is not closed")]
    UnterminatedComment {
        /// The `/*`.
        at: Location,
    },
}

/// Something the text says that was not taken as written, with its place and name.
///
/// A real instrument file often has a few of these. Show them to the person who wrote it.
///
/// # Examples
///
/// A misspelt opcode is dropped, and a number out of range is moved to the nearest allowed one:
///
/// ```
/// use tutti_sfz_file::{Ignored, Limits, NoIncludes};
///
/// let text = b"<region> sample=a.wav volme=3
/// pan=400";
/// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
///
/// let [misspelt, clamped] = sfz.ignored() else { panic!() };
/// assert!(matches!(misspelt, Ignored::UnknownOpcode(..)));
/// assert_eq!(misspelt.name().as_bytes(), b"volme");
/// assert!(matches!(clamped, Ignored::OutOfRange(..)));
/// assert_eq!(clamped.location().line, 2);
/// assert_eq!(sfz.regions()[0].amplifier.pan.get(), 1.0);
/// # Ok::<(), tutti_sfz_file::ParseError<tutti_sfz_file::IncludeRefused>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Ignored {
    /// An opcode the specification does not have. It is dropped.
    UnknownOpcode(Location, Text),
    /// A header the specification does not have. Its opcodes are dropped.
    UnknownHeader(Location, Text),
    /// A value that cannot be read. The opcode is dropped.
    Malformed(Location, Text),
    /// A number outside its range. It is moved to the nearest end of the range.
    OutOfRange(Location, Text),
    /// A fraction where a whole number is read. It is rounded.
    Rounded(Location, Text),
    /// A `hint_` opcode, which the specification says other players ignore. It is dropped.
    ///
    /// `hint_ram_based` is the exception and is read.
    Hint(Location, Text),
    /// An opcode before the first header. It is dropped.
    OpcodeOutsideSection(Location, Text),
    /// An opcode under a header that does not take it. It is dropped.
    MisplacedOpcode(Location, Text),
    /// A `$name` with no `#define`. The text stays as written.
    UndefinedVariable(Location, Text),
    /// A `#` line that is not a well-formed `#define` or `#include`. The line is dropped.
    BadDirective(Location, Text),
    /// One opcode twice in one section. The later one is used.
    RepeatedOpcode(Location, Text),
    /// A range whose start is above its end, so that nothing is in it.
    EmptyRange(Location, Text),
    /// A region with no `sample`, which has nothing to play. It is dropped.
    RegionWithoutSample(Location, Text),
    /// A curve, smoothing or step for a modulation that no opcode gives a depth. Its depth is 0.
    DanglingModifier(Location, Text),
}

impl Ignored {
    /// Returns where it is.
    pub fn location(&self) -> Location {
        self.parts().0
    }

    /// Returns the opcode, header or line concerned.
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
