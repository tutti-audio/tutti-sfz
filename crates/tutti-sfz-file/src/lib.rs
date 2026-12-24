//! Reads SFZ instrument text into a typed, fully inherited model.
//!
//! [`parse`] takes the bytes of the main file and a [`Resolver`] for its includes, and answers an
//! [`Sfz`] or a [`ParseError`]. The crate does no input or output and no synthesis. It is
//! `no_std` with `alloc`.
//!
//! # The specification
//!
//! sfzformat.com (the repository `sfz/sfz.github.io` at the revision the workspace pins), read as
//! one format. Where its text is silent, the behaviour of sfizz; where it is unclear, a reading
//! the item's documentation states.
//!
//! # The order of work
//!
//! The text is read once, in order, with each `#include` in place (`opcodes/include`). At each
//! point stands one of: the raw data of a `<sample>` (`headers/sample`); a comment, `//` to the
//! end of its line or `/* */`; a `#define` or `#include`; a header or an opcode, with each
//! defined `$name` put in as it is read. A definition applies from its line on. Then headers
//! group the opcodes, each region inherits `<global>`, `<master>`, `<group>` and its own as one
//! list in that order, and each opcode of that list is typed.
//!
//! An opcode's value runs to the end of its line, or to the blanks before the next `name=`, or to
//! a comment or a header, so a sample's name may hold blanks.
//!
//! # Refused, or read with each fault listed
//!
//! A text is refused only where it cannot be read as a whole: an include that fails or forms a
//! cycle, an unclosed comment, or a [`Limits`] bound. Every other fault is listed by
//! [`Sfz::ignored`] with its file and line. A value that does not parse drops its opcode; a
//! number outside its range is clamped to it.
//!
//! # Ranges and offsets
//!
//! Each number's range is that of the specification's machine-readable list. `note_offset` and
//! `octave_offset` move every key value the text states, key switches included, and
//! `sw_note_offset` and `sw_octave_offset` move the switches further.

#![cfg_attr(doctest, doc = include_str!("../README.md"))]
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod apply;
mod build;
mod effect;
mod effects;
mod error;
mod modulation;
mod name;
#[cfg(test)]
mod names;
#[rustfmt::skip]
mod ranges;
mod region;
mod scan;
mod sfz;
mod source;
mod target;
mod text;
mod value;

pub use effect::*;
pub use error::{FileId, Ignored, Location, ParseError};
pub use modulation::*;
pub use region::*;
pub use sfz::{
    Control, Curve, LegatoPriority, Metadata, MidiProcessor, PolyphonyLimit, PolyphonyScope,
    SetController, Sfz,
};
pub use source::{IncludeRefused, Limits, NoIncludes, Resolver};
pub use text::Text;

/// Reads the instrument whose main file is `text`, with its includes from `resolver`.
///
/// # Errors
///
/// The text or one it includes cannot be read as a whole: see [`ParseError`].
pub fn parse<R: Resolver>(
    text: &[u8],
    resolver: &mut R,
    limits: &Limits,
) -> Result<Sfz, ParseError<R::Error>> {
    let scan = scan::scan(text, resolver, limits)?;
    build::build(scan, limits)
}
