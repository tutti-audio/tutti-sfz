//! What an SFZ instrument sounds: selection and a voice, with no graph.
//!
//! A [`Bank`] holds an instrument's regions and its decoded samples. A [`Selector`] takes the
//! note and controller messages and says, through [`Orders`], which regions start, which are
//! released and which are turned off. A [`Voice`] renders one region that was started. The crate
//! does no input or output, starts no thread, and is `no_std` with `alloc`; a selection and a
//! render allocate nothing.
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
//! # Readings: playback
//!
//! - Offsets, `end` and loop points count along the sample as it is played, so with
//!   `direction=reverse` from the last frame of the file. `end` and `loop_end` are the last
//!   frame played; `loop_end_offset` moves the end a file states, not one the text states.
//! - A file's loop plays unless `loop_mode` says otherwise; a loop mode with no point anywhere
//!   loops the whole region. `offset_mode` is about `offset` and its controllers, and
//!   `offset_random` stays in frames.
//! - Cents add: keytracking, `transpose`, the four tunes, `pitch_veltrack` over velocity/127,
//!   the random draw, controllers, the wheel and the device's tuning.
//! - `sample_quality=1` is linear, 2 and the default cubic Hermite, 3 to 10 windowed sincs of
//!   growing width ([`SincTables`]).
//! - A loop crossfade is a raised cosine of equal gain, `(1 - cos(pi x)) / 2` coming in,
//!   shorter than the loop and its lead-in.
//! - Delays of every kind add; beats are at the tempo of the note-on.
//! - Controls are read every 64 frames of a voice's own time, and the gains move in a line
//!   across the next 64.
//!
//! # Readings: the amplitude envelope
//!
//! - The default shape of the decay and the release, -10.3616, is a straight line in decibels
//!   that falls 90 dB. Any other `_shape` `k` goes by `expm1(k x) / expm1(k)`, `k` kept within
//!   -64..=64; 0 is a line. `ampeg_delay` is silence.
//! - Under `ampeg_decay_zero` or `ampeg_release_zero` a fall of a shape that does not end at
//!   silence runs its whole shape over the shorter time.
//! - Without `ampeg_dynamic` the settings are those of the note-on, the release time that of
//!   the note-off (as last read).
//! - A voice whose envelope decayed to a sustain of 0 ends, unless `ampeg_dynamic` can raise it.
//!
//! # Readings: gain and place
//!
//! - Decibels add (`volume` of every header, its modulations, `amp_keytrack`, `rt_decay`);
//!   percentages multiply.
//! - `amp_veltrack` `t` of a velocity curve `c` is `1 - t (1 - c)`, and `|t| (1 - c)` below 0.
//! - CC 7 multiplies the gain by its square and CC 10 pans over -1 to 1, each unless a region
//!   reads that controller, and each with a smoothing of 10: sfizz's number, in the site's unit.
//! - `smoothccN` is in milliseconds (`modulations/smoothccN`), read as the time constant of a
//!   one-pole, for gain and place; `stepccN` cuts a contribution toward zero to whole steps.
//! - `pan_law` is `mma` where unstated: `cos` and `sin`, 3 dB down at the center. A stereo
//!   sample is panned, widened and then placed by `position`, and one of the two 3 dB is made
//!   up. A mono sample has no width or position.
//! - A crossfade is nothing at or below the low end of a fade in and whole at or above its high
//!   end; `power` is the square root of the way.
//!
//! # Readings: turning off
//!
//! - `off_mode=fast` is `time` at its defaults, 6 ms. The fade holds the envelope where it was.
//! - `off_curve` 0 is `1 - x^off_shape`, 1 is that of `off_shape^x`, -2 holds the level and then
//!   cuts, and 2, which the site says no player has, is read as 10, the default.
//!
//! # What is not here
//!
//! Effects are declared by [`tutti_sfz_file`] and run by whoever builds the graph: a voice writes
//! its sends. Polyphony is decided by [`Bank::admit`], over the voices the caller has; the caller
//! holds the voices and turns them off.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod amplitude;
mod bank;
mod curve;
mod inputs;
mod polyphony;
mod random;
mod select;
mod sinc;
mod voice;

pub use bank::{Bank, BankError, InitialController, Origin, SampleSource, SkipReason, Skipped};
pub use inputs::{ChannelInputs, InstrumentState, Transport, World};
pub use polyphony::SoundingVoice;
pub use select::{Draws, Note, NoteRecord, Orders, Selector, Strike};
pub use sinc::SincTables;
pub use tutti_dsp_sample::BandLimitError;
pub use voice::{Inputs, Voice, VoiceOutputs, VoiceSettings};
