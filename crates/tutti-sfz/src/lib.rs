//! What an SFZ instrument sounds: selection and a voice, with no graph.
//!
//! A [`Bank`] holds an instrument's regions and its decoded samples; a [`BankLoader`] makes one a
//! file at a time, for a host that shows progress or gives up midway. A [`Selector`] takes the
//! note and controller messages and says, through [`Orders`], which regions start, which are
//! released and which are turned off. A [`Voice`] renders one region that was started. The crate
//! reads the files its [`SampleSource`] opens and does no other input or output, starts no
//! thread, and is `no_std` with `alloc`; a selection and a render allocate nothing.
//!
//! # Sample files
//!
//! Each `decode-*` feature adds a format. A [`SampleSource`] opens a file as a reader of
//! [`io`]: with the `std` feature any `Read + Seek` of `std::io`, a file among them, and without
//! it a [`SliceReader`] of bytes in memory. With `std` a sample file can also be read a span at a
//! time, as `SampleFile`, in the format a bank keeps it in.
//!
//! # Streaming
//!
//! A load made `streamed` (`BankLoader::streamed`, with `std` and a `decode-*` feature) keeps of
//! each sample the frames a note can need within [`StreamSettings::lead`] of its start, over
//! every region that plays it: from every frame it can start at, at the highest pitch the text
//! can raise it to, up to two octaves; a loop no longer than a page; and after the end of a loop
//! that a release leaves. `Bank::whole` says which samples are in memory whole, and why. A
//! pitch past what the text states, a device's tuning or a wider bend range set by MIDI, gets
//! through the head sooner.
//!
//! A voice reads the frames in memory and those in its [`Window`], a fixed set of page slots of its
//! own. Whoever loads pages asks, after each block, where the voice is (`Voice::playhead`), what
//! it reads next (`SincTables::upcoming`) and which pages those are (a `WindowPlanner` of
//! `tutti-dsp-paging`, over `Bank::paged_sample` and `Bank::open_sample`), and hands the pages
//! over between blocks. A frame that is not there in time is late: the voice slides to silence,
//! keeps its time, fades back in, and counts it (`Voice::missing`).
//!
//! # Saving settings
//!
//! The `serde` feature, off by default, gives `Serialize` and `Deserialize` to
//! [`StreamSettings`] and [`Lead`].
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
//! - A controller above 137 that the instrument names (`set_cc300` with `label_cc300`, a knob of
//!   its own) is carried by no MIDI message. It is one value for the whole instrument, set by
//!   [`Selector::set_instrument_controller`], and does there what a controller does (as sfizz's
//!   `sfizz_automate_hdcc`). A region it starts plays on the lowest channel the region admits.
//!   A value the caller had set already goes back into a reset selector, or one made for a new
//!   instrument, by [`Selector::restore_instrument_controller`], which is no message.
//! - Of the numbers above 127 (`extensions/midi_ccs`), 128 to 137 follow the channel and the
//!   notes and are computed. 138 and 139 the page gives no source, so they are the instrument's
//!   own. 140 to 155 are ARIA's sources, whose values are the engine's: none is computed yet,
//!   each reads what `set_ccN` sets, and the caller cannot set one, so that each has one owner
//!   when it is computed.
//! - The turn-offs of a message (`off_by`) come before its starts, so a region is never turned
//!   off by the message that starts it: the layers of one note-on, or the release regions of all
//!   the notes one pedal or one All Notes Off ([`Selector::all_notes_off`]) ends. Release
//!   regions of notes that come up one message after another turn each other off, as their
//!   `off_by` says (`opcodes/off_by`).
//!
//! # Where sfizz differs
//!
//! - A new region turns off a release region's voice by its `off_by`, as any other
//!   (`opcodes/off_by` names no exception). `sfizz` turns off only voices a note-on or a
//!   controller started.
//! - A release region that waited for a pedal turns off by `off_by` when it starts, which the
//!   page asks; `sfizz` turns off nothing there.
//! - A voice cut by `off_by` starts no release region, which plays on a note-off and a cut is
//!   none. `sfizz` starts the note's.
//! - `polyphony_stealing` is not applied: the site gives its values no meaning.
//!
//! # Readings: playback
//!
//! - The site says nothing of an `output` past those the player has. As sfizz, the numbers
//!   wrap round: with two outputs, `output=2` is the first.
//! - Offsets, `end` and loop points count along the sample as it is played, so with
//!   `direction=reverse` from the last frame of the file. `end` and `loop_end` are the last
//!   frame played; `loop_end_offset` moves the end a file states, not one the text states.
//! - A file's loop plays unless `loop_mode` says otherwise; a loop mode with no point anywhere
//!   loops the whole region. `offset_mode` is about `offset` and its controllers, and
//!   `offset_random` stays in frames.
//! - Cents add: keytracking, `transpose`, the four tunes, `pitch_veltrack` over velocity/127,
//!   the random draw, controllers, the wheel and the device's tuning ([`Tuning`], whose key
//!   part goes through `pitch_keytrack`).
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
//! - Under `ampeg_decay_zero` or `ampeg_release_zero` a fall of a shape goes by the part of the
//!   whole fall that lies between its two levels.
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
//!   that can sound reads that controller, in a `varNN` too, and each with a smoothing of 10: sfizz's number, in the site's unit.
//! - `smoothccN` is in milliseconds (`modulations/smoothccN`), read as the time constant of a
//!   one-pole, for gain, place and the filters; `stepccN` cuts a contribution toward zero to whole steps.
//! - `pan_law` is `mma` where unstated: `cos` and `sin`, 3 dB down at the center. A stereo
//!   sample is panned, widened and then placed by `position`, and one of the two 3 dB is made
//!   up. A mono sample has no width or position.
//! - A crossfade is nothing at or below the low end of a fade in and whole at or above its high
//!   end; `power` is the square root of the way.
//!
//! # Readings: filters and the equalizer
//!
//! - The order is the source, filter 1, filter 2, the bands, then the gains (as sfizz). A region
//!   with no `cutoff` has no filter.
//! - `resonance` is how far the response stands over the passband at the cutoff, `Q =
//!   10^(resonance/20)`, and under 0 dB is 0 dB (as sfizz). The first-order types have none.
//! - The steeper types are two or three equal sections; `_2p_sv` is the same state-variable
//!   filter as `_2p`; `pkf_2p` is `peq` (as sfizz).
//! - `bpf_1p` is the low-pass then the high-pass. `brf_1p` is the input plus itself through the
//!   all-pass twice, so it passes at 6 dB over the input (as sfizz).
//! - `pink` falls 3 dB an octave from 20 Hz whatever its cutoff (sfizz's takes no cutoff either).
//! - `comb` passes unfiltered: nothing defines its response. René Ceballos, who wrote SFZ 2,
//!   said of its opcodes that there was no official documentation "as the spec isn't totally
//!   finished" (Cakewalk forum, 2005-11-24); his test suite (`sfz/tests`, "08 - filters",
//!   tests 60 and 98) uses `comb` and defines no response for it; and sfizz has none.
//! - The cutoff moves in cents by the key, the velocity, the draws, controllers, pressures and
//!   `fileg`; a depth in hertz (`fil_mode=hz`) is added after. It is kept within 1 Hz and just
//!   under half the sample rate.
//! - `eqN_bw` gives `Q = 1 / (2 sinh(ln 2 / 2 bw w / sin w))`, `w` the centre in radians a
//!   frame, for the shelves too; a depth of `eqN_freq` is in hertz unless `eqN_mode=cents` (as
//!   sfizz).
//! - `eqN_dynamic` is read as the other `_dynamic` opcodes are: the envelopes' pages say that
//!   at 1 they are "recalculated when a MIDI CC message modulating those envelopes is received"
//!   and at 0 "calculated only at the start". At 0, the default, a band's controllers are read
//!   at the note-on and kept; its envelopes and LFOs move it either way.
//! - A voice runs [`MAX_BANDS`] bands, the lowest numbers first
//!   ([`Bank::bands_left_out`]).
//! - `fileg` is read at each period's first frame, and the coefficients move to the new design in
//!   a line across the period. Its stages follow `ampeg`'s, with its own defaults.
//! - A voice ends with its source or its envelope, and a filter's ring past that is cut.
//!
//! # Readings: modulation
//!
//! - Envelopes, LFOs and variables are read every 64 frames, at the first of them.
//! - `pitcheg` and `fileg` have `ampeg`'s stages, with their own defaults. Without `_dynamic`
//!   their times and levels are read at the note-on, and the release's when the key comes up.
//! - A flex envelope starts at point 0, at once at no level where the text sets none
//!   (`opcodes/egN_points`). `egN_points` is read and every point set is used, as ARIA does.
//!   `egN_sustain` is point 0 where unset (as sfizz). Once every point has run its level is 0.
//! - `egN_loop` names the point the loop goes back to: from the sustain point the level moves
//!   to that point's in that point's time and on to the sustain point, `egN_loop_count` times
//!   or while the key is down.
//! - `egN_shapeX` bends the segment that ends at point X as `ampeg`'s `_shape`s do. Where it
//!   is not stated, the segment moves along the curve of `egN_curveX`, its value at a progress
//!   the fraction of the way; where neither is, along curve 0, a straight line. A stated shape takes the place of the curve (as sfizz; the
//!   site does not say).
//! - `egN_ampeg` takes the place of `ampeg`, moving a frame at a time; a level under 0 is
//!   silent. The voice ends when it has run.
//! - An LFO with no wave is the sine. The waves are those of `opcodes/lfoN_wave`, -1 random and
//!   12 random twice a cycle; the other numbers are the sine. The pulses run from 0 to 1 (as
//!   sfizz, which says ARIA does). `lfoN_steps` takes the place of the waves. A wave's jumps
//!   are smoothed over a frame, as the oscillator it is built on does.
//! - `_delay` starts the cycle late and gives nothing before it, `_fade` is a line from nothing,
//!   `lfoN_count` cycles after which the LFO is at 0; these and `_phase` are read at the
//!   note-on. A frequency is kept within 0 and 100 Hz (as sfizz). `lfoN_smooth` is a one-pole
//!   of that many milliseconds, moved once a period. The site and sfizz are both silent on its
//!   unit (sfizz does not read it): the reading follows the site's `smoothccN`, which is in
//!   milliseconds. No LFO runs on between notes.
//! - `lfoN_freq_lfoX` from a lower numbered LFO moves a higher one in the same period, from a
//!   higher one a lower one in the next.
//! - `_depth_lfoX` scales LFO X's effect, 100 leaving it as it is, several multiplying;
//!   `_depthadd_lfoX` adds its percent to that scale.
//! - `egN_bitred`, `lfoN_bitred`, `_decim` and `_rectify` are per voice, the first two before
//!   the filters and `rectify` after the bands, by the laws of sfizz's `lofi` and `rectify`
//!   effects: `(101 - bitred) 3/4` steps a unit, at least 1 bit, cut to -1 to 1, and a hold of
//!   `c (a^(b decim) - 1)` seconds in whole frames.
//! - `ringmod`, `drive`, `driveshape`, `noise_step` and `noise_tone` do nothing, nor do their
//!   targets: the site gives them names and no behaviour, and sfizz has none.
//! - A `varNN` adds, or under `varNN_mod=mult` multiplies, each `varNN_onccX` times its
//!   controller through `varNN_curveccX`. A `*_mod=mult` modulation multiplies what the target
//!   and the added modulations come to.
//! - `smoothccN` is a one-pole of that many milliseconds moved once a period, `stepccN` cuts
//!   toward zero.
//! - A voice runs [`MAX_FLEX_ENVELOPES`] flex envelopes of [`MAX_FLEX_POINTS`] points and
//!   [`MAX_LFOS`] LFOs ([`Bank::generators_left_out`]).
//!
//! # Readings: generators and noise
//!
//! - `*sine`, `*saw`, `*square` and `*triangle` sound at the key's pitch, over -1 to 1.
//!   `oscillator_phase` is in degrees, and a negative one is drawn for each voice.
//! - `oscillator_multi` 3 to 9 is the site's unison. A controller's detune is added to
//!   `oscillator_detune` before each oscillator takes its part of it, as the site has the
//!   spread (sfizz moves every oscillator by the controller's cents alike).
//! - With `oscillator_multi=2` and mode 0 the second oscillator, detuned, times
//!   `oscillator_mod_depth` rings the first. Under `oscillator_mode=1` it moves the first's
//!   phase by `depth m` cycles. The site names the mode phase modulation and gives no unit, so
//!   the depth is read in cycles, 100 % a whole one at the second's full scale; sfizz makes
//!   mode 1 frequency modulation instead. Under mode 2 it moves
//!   the first's frequency, `f (1 + depth m)`, backwards below 0 Hz. The depth's controllers
//!   multiply it (as sfizz), so a depth left at 0 is 0.
//! - A file with `oscillator=on` is one cycle of a wave, played at the key's pitch from the
//!   table that [`SampleSource::wavetable`] gives for its first channel, as sfizz reads it;
//!   the loop and offset opcodes of a sample do not move it. The phase, multi, ring and
//!   modulation readings here hold for it.
//! - The site states no default for `oscillator`, and unset follows the file (as sfizz): a WAV,
//!   AIFF or AIFF-C file, or a FLAC file made from a WAV file, with a wavetable editor's `clm `,
//!   `srge`, `srgo` or `uhWT` chunk is `on`, and any other file `off`, a FLAC file made from an
//!   AIFF file among them (as sfizz). RF64 and BW64 files are read for these chunks too, which
//!   sfizz does not. An incomplete chunk marks nothing, and a chunk after it is not found.
//! - `oscillator_quality` says how a table is read (as sfizz): 0 the sample nearest, 1 a line,
//!   2 a cubic, each in one mip level, and 3 the cubic in a blend of two levels. The site states
//!   no default, and unset is 1 (sfizz's). It does not move `*sine` and its kin, which are
//!   computed.
//! - `*noise` is white, uniform over -1 to 1, each side its own (as sfizz).
//! - `noise_level` adds white noise at that level to whatever the region reads, before the
//!   lofi stages and the filters; `noise_stereo` gives each side its own. Only a region that
//!   states `noise_level` has the noise that controllers, envelopes and LFOs move.
//!   `noise_filter=pink` makes it pink; the other filters have no cutoff to take, and leave it
//!   white.
//! - `stop_beats` counts from the note-on, as `delay_beats` does, at the tempo of the note-on,
//!   and turns the voice off by its `off_mode`.
//! - Not made: `waveguide` and `sample_dyn_paramN`.
//!
//! # Readings: sample files of several parts
//!
//! - The site does not say what `sample` names in a file of several parts: chained Ogg streams
//!   (RFC 3533 §4, Vorbis I §A.1.1), MP3 files appended to each other, or a FLAC stream whose
//!   format changes (RFC 9639, appendix C.8). The sample is every part in its order, so none
//!   of the audio is dropped. A later part at another sample rate or with another channel
//!   count skips the region, as [`SkipReason::PartFormat`]. FLAC parts of several bit depths
//!   are read at the widest.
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
//! its sends, and [`Bank::effect_value`] gives what the controllers make of an effect's
//! parameter. Polyphony is decided by [`Bank::admit`], over the voices the caller has; the caller
//! holds the voices and turns them off.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod amplitude;
mod bank;
mod curve;
mod effect;
#[cfg(all(
    feature = "std",
    any(
        feature = "decode-wav",
        feature = "decode-aiff",
        feature = "decode-flac",
        feature = "decode-vorbis",
        feature = "decode-mp3"
    )
))]
mod file;
mod filter;
mod frames;
mod inputs;
mod late;
mod modulation;
mod moves;
#[cfg(any(
    feature = "decode-flac",
    feature = "decode-vorbis",
    feature = "decode-mp3"
))]
mod parts;
mod polyphony;
mod random;
#[cfg(all(
    feature = "std",
    any(
        feature = "decode-wav",
        feature = "decode-aiff",
        feature = "decode-flac",
        feature = "decode-vorbis",
        feature = "decode-mp3"
    )
))]
mod resident;
mod select;
mod sinc;
mod stream;
mod tone;
mod voice;

pub use bank::{
    Bank, BankError, BankLoader, InitialController, Origin, SampleSource, SkipReason, Skipped,
};
#[cfg(all(
    feature = "std",
    any(
        feature = "decode-wav",
        feature = "decode-aiff",
        feature = "decode-flac",
        feature = "decode-vorbis",
        feature = "decode-mp3"
    )
))]
pub use bank::{OpenSampleError, ReadSeek, Whole, WholeReason};
#[cfg(all(
    feature = "std",
    any(
        feature = "decode-wav",
        feature = "decode-aiff",
        feature = "decode-flac",
        feature = "decode-vorbis",
        feature = "decode-mp3"
    )
))]
pub use file::{SampleFile, SampleFileError};
pub use filter::MAX_BANDS;
pub use inputs::{ChannelInputs, InstrumentState, Transport, World};
pub use modulation::{MAX_FLEX_ENVELOPES, MAX_FLEX_POINTS, MAX_LFOS};
pub use polyphony::SoundingVoice;
pub use select::{ControllerError, Draws, Note, NoteRecord, Orders, Selector, Strike};
pub use sinc::SincTables;
pub use stream::{Lead, LeadError, StreamSettings};
pub use tutti_audio_file::{SliceReader, io};
pub use tutti_dsp_paging::{PagedSample, SampleId, Window};
pub use tutti_dsp_sample::{BandLimitError, ReadRate, ReaderState, TouchedSpans};
pub use voice::{Inputs, Playhead, Tuning, Voice, VoiceOutputs, VoiceSettings};
