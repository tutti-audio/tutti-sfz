//! What an SFZ instrument sounds: selection, with no graph.
//!
//! A [`Bank`] holds an instrument's regions. A [`Selector`] takes the note and controller
//! messages and says, through [`Orders`], which regions start, which are released and which are
//! turned off. The crate does no input or output, starts no thread, and is `no_std` with
//! `alloc`; a selection allocates nothing.
//!
//! # The specification
//!
//! sfzformat.com (the repository `sfz/sfz.github.io` at the revision the workspace pins), read as
//! one format. Where its text is silent, the behaviour of sfizz; where it is unclear, or sfizz
//! has none, one of the readings below or of the item concerned.
//!
//! # Readings: selection
//!
//! - A key struck again while down keeps its [`NoteRecord`]; a note-on at velocity 0 is a
//!   note-off.
//! - `lorand <= r < hirand` for one draw a message, so adjoining ranges never both sound.
//! - A region's sequence counts every message for its key, whatever its other conditions.
//! - `first` and `legato` count the other keys down on every channel; key switches are one state
//!   for the instrument, and `sw_down`/`sw_up` look at the keys down now.
//! - `lotimer`/`hitimer` count from the last start of a region of the same `group`, and hold
//!   before there is one.
//! - A pedal is each region's own: `trigger=release` waits for it, `release_key` does not.
//!   Sostenuto takes the keys down when its controller crosses the threshold upward.
//! - A release region asks its own conditions when the key comes up, its velocity range against
//!   the note-on's velocity. Unless `rt_dead=on` it sounds only while a voice of the note does.
//! - An `on_loccN` region ignores notes. It starts when a message changes the controller to a
//!   value in range, at velocity 127 and its `pitch_keycenter`.
//! - The turn-offs of a message (`off_by`) come before its starts, so a region is never turned
//!   off by the message that starts it.
//! - `polyphony_stealing` is not applied: the site gives its values no meaning.
//!
//! # What is not here
//!
//! Effects are declared by [`tutti_sfz_file`] and run by whoever builds the graph. Polyphony is decided by [`Bank::admit`], over the voices the caller has; the caller
//! holds the voices and turns them off.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod bank;
mod inputs;
mod polyphony;
mod random;
mod select;

pub use bank::{Bank, BankError, InitialController, Origin};
pub use inputs::{ChannelInputs, InstrumentState, Transport, World};
pub use polyphony::SoundingVoice;
pub use select::{Draws, Note, NoteRecord, Orders, Selector, Strike};
