//! Reads SFZ instrument files: which recording each key plays, and how.
//!
//! An SFZ instrument is a text file beside a folder of recordings. These three lines are one:
//!
//! ```text
//! <group> ampeg_release=0.3
//! <region> sample=C4.wav key=c4
//! <region> sample=D4.wav key=d4
//! ```
//!
//! Each `<region>` names a recording (`sample`) and the key that plays it. A setting written
//! `name=value` is an *opcode*. The `<group>` line gives both regions a release of 0.3 seconds:
//! how long a note takes to die away after its key comes up.
//!
//! This crate turns such text into Rust values. It opens no file and makes no sound. To play an
//! instrument, give the result to the `tutti-sfz` crate.
//!
//! # Quick start
//!
//! [`parse`] takes the bytes of the text:
//!
//! ```
//! use tutti_sfz_file::{Limits, NoIncludes, SampleRef};
//!
//! let text = b"<group> ampeg_release=0.3
//! <region> sample=C4.wav key=c4
//! <region> sample=D4.wav key=d4";
//! let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
//!
//! let [c, d] = sfz.regions() else { panic!("two regions") };
//! assert_eq!(c.source, SampleRef::File("C4.wav".into()));
//! // `c4` is middle C, MIDI note 60, and `d4` is two semitones above it.
//! assert_eq!(c.keys.as_ref().map(|keys| keys.start().get()), Some(60));
//! assert_eq!(d.keys.as_ref().map(|keys| keys.start().get()), Some(62));
//! // The group's release reached both.
//! assert_eq!(d.envelopes.amplitude.release.get(), 0.3);
//! // Nothing in the text was passed over.
//! assert!(sfz.ignored().is_empty());
//! # Ok::<(), tutti_sfz_file::ParseError<tutti_sfz_file::IncludeRefused>>(())
//! ```
//!
//! # What to use
//!
//! - To read a text, call [`parse`]. It gives an [`Sfz`], whose [`Region`]s are the heart of it.
//! - To supply `#include`d files, implement [`Resolver`], or pass [`NoIncludes`].
//! - To protect yourself from a hostile file, set [`Limits`].
//! - To tell the author of an instrument what was passed over, show [`Sfz::ignored`].
//!
//! # Where an opcode ends up
//!
//! | Opcodes | Where to look |
//! |---|---|
//! | `sample` | [`Region::source`] |
//! | `key`, `lokey`, `hikey`, `lovel`, `hivel` | [`Region::keys`], [`Region::velocities`] |
//! | `lorand`, `seq_*`, `sw_*`, `locc*`, `lobpm` and other conditions | [`Conditions`] |
//! | `trigger`, `on_locc*`, `stop_locc*` | [`Trigger`] |
//! | `group`, `off_by`, `off_mode`, `output` | [`Lifecycle`] |
//! | `offset`, `end`, `loop_*`, `delay*`, `direction` | [`Playback`] |
//! | `pitch_*`, `tune`, `transpose`, `bend_*` | [`Pitch`] |
//! | `volume`, `amplitude`, `pan`, `width`, `amp_*`, `xf*` | [`Amplifier`] |
//! | `cutoff`, `resonance`, `fil_*` | [`FilterSettings`] |
//! | `eq*`, `noise_*` | [`EqualizerBand`], [`Noise`] |
//! | `ampeg_*`, `pitcheg_*`, `fileg_*`, `eg*` | [`Envelopes`] |
//! | `*lfo_*`, `lfo*` | [`Lfos`] |
//! | `*_oncc*`, `*_cc*`, `*_curvecc*`, `var*` | [`Modulation`], [`Variable`] |
//! | `sustain_*`, `sostenuto_*` | [`Pedals`] |
//! | `polyphony*`, `note_polyphony`, `note_selfmask` | [`PolyphonyLimit`] |
//! | `set_cc*`, `*_offset` under `<control>` | [`Control`] |
//! | `label_*`, `*_label`, `image`, `md5` | [`Metadata`] |
//! | `<effect>`, `<curve>`, `<midi>` | [`Effect`], [`Curve`], [`MidiProcessor`] |
//!
//! The list of every opcode, one a line, is in `conformance/tutti-sfz-file.txt` in the
//! repository.
//!
//! # Which SFZ
//!
//! SFZ has several dialects: version 1, version 2, and the additions of the ARIA player. The
//! crate reads them all as one format, as [sfzformat.com](https://sfzformat.com) describes it
//! (the repository `sfz/sfz.github.io`, at the revision this repository names in
//! `ci/sfz-revision`). A version tag there only says where a name came from.
//!
//! Where that text is silent, the crate does what the sfizz player does. Where it is unclear,
//! the documentation of the item concerned says which reading was chosen.
//!
//! # How a text is read
//!
//! The text is read once, from the top, with each `#include` put in where it stands. Comments
//! run from `//` to the end of a line, or from `/*` to `*/`. A `#define $name value` applies from
//! its line on. The data written under `<sample>` is taken as it is, unread.
//!
//! A region takes the opcodes of its `<global>`, `<master>`, `<group>` and `<region>` headers, in
//! that order. So a setting nearer the region replaces one further out.
//!
//! An opcode's value runs to the end of its line, or to the next `name=`, comment or header.
//! That is why a file name may hold spaces.
//!
//! # What stops a read, and what does not
//!
//! [`parse`] fails only where the text cannot be read as a whole. That is an include that fails
//! or goes in a circle, an unclosed comment, or a passed [`Limits`] bound. See [`ParseError`].
//!
//! Every other fault is listed by [`Sfz::ignored`] with its file and line. A value that cannot be
//! read drops its opcode. A number outside its range is moved to the nearest end of it.
//!
//! # Ranges and offsets
//!
//! Each number's range is the one in the specification's machine-readable list. The
//! `note_offset` and `octave_offset` opcodes move every key the text states, key switches
//! included. `sw_note_offset` and `sw_octave_offset` move the key switches further.
//!
//! The other crates whose types appear here are re-exported, such as [`tutti_units`], so your
//! `Cargo.toml` does not have to list them.
//!
//! The crate is `no_std` (with `alloc`) and has no `unsafe` code.
//!
//! # Crate features
//!
//! - `serde` (off by default): `Serialize` and `Deserialize` for [`SourceNumber`].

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

/// The MIDI key numbers and seven-bit values this crate's instruments are written in, re-exported.
pub use tutti_midi1;

/// The units of an instrument's settings, re-exported.
pub use tutti_units;

/// Reads the instrument whose main file is `text`.
///
/// `resolver` supplies the text of each `#include`, and `limits` bounds what reading may use.
/// What could not be taken as written is listed in [`Sfz::ignored`], not reported as an error.
///
/// # Errors
///
/// Returns a [`ParseError`] if the text or one it includes cannot be read as a whole.
///
/// # Examples
///
/// Text with no includes, and one that asks for a file it may not have:
///
/// ```
/// use tutti_sfz_file::{Limits, NoIncludes, ParseError, parse};
///
/// let sfz = parse(b"<region> sample=*sine", &mut NoIncludes, &Limits::default())?;
/// assert_eq!(sfz.regions().len(), 1);
///
/// let refused = parse(b"#include \"more.sfz\"", &mut NoIncludes, &Limits::default());
/// assert!(matches!(refused, Err(ParseError::Include { .. })));
/// # Ok::<(), ParseError<tutti_sfz_file::IncludeRefused>>(())
/// ```
pub fn parse<R: Resolver>(
    text: &[u8],
    resolver: &mut R,
    limits: &Limits,
) -> Result<Sfz, ParseError<R::Error>> {
    let scan = scan::scan(text, resolver, limits)?;
    build::build(scan, limits)
}

// The README's examples are compiled as tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
