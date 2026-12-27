//! Plays SFZ sampled instruments: picks the recordings for each note and turns them into audio.
//!
//! An SFZ instrument is a text file beside a folder of recordings. These three lines are one, with
//! tones the crate makes itself in place of recordings:
//!
//! ```text
//! <group> ampeg_release=0.3
//! <region> sample=*sine lokey=0 hikey=59 volume=-6
//! <region> sample=*sine lokey=60 hikey=127
//! ```
//!
//! Each `<region>` says what plays (`sample`) and on which keys (`lokey` to `hikey`, where 60 is
//! middle C). Keys below middle C are 6 decibels quieter. The `<group>` line gives both a release
//! of 0.3 seconds: how long a note takes to die away after its key comes up. A `name=value` setting
//! is an *opcode*.
//!
//! You read the text with the `tutti-sfz-file` crate, and play it with this one. The crate opens no
//! device and starts no thread, so it fits in a plug-in, a game or an offline renderer.
//!
//! In a program built on the tutti audio graph, use the ready-made node of
//! [`tutti-nodes-sfz`](https://github.com/tutti-audio/tutti-nodes/tree/main/crates/tutti-nodes-sfz):
//! it keeps the channels and the voices for you.
//!
//! # Quick start
//!
//! Read the three lines, press a key and play one second of the note:
//!
//! ```
//! use tutti_sfz::tutti_midi1::control_change::ControllerNumber;
//! use tutti_sfz::tutti_midi1::{MidiChannel, U7};
//! use tutti_sfz::tutti_units::{Bipolar, Normalized, Seconds};
//! use tutti_sfz::{ChannelInputs, NoteRecord, Transport, World};
//!
//! // What the caller keeps for each MIDI channel. Here every channel is the same.
//! struct Channel {
//!     controllers: [Normalized; 128],
//! }
//!
//! impl ChannelInputs for Channel {
//!     fn controller(&self, number: ControllerNumber) -> Normalized {
//!         self.controllers[usize::from(number.get())]
//!     }
//!     fn pitch_wheel(&self) -> Bipolar {
//!         Bipolar::clamped(0.0)
//!     }
//!     fn channel_pressure(&self) -> U7 {
//!         U7::new(0).unwrap()
//!     }
//!     fn poly_pressure(&self, _: NoteNumber) -> U7 {
//!         U7::new(0).unwrap()
//!     }
//!     fn program(&self) -> U7 {
//!         U7::new(0).unwrap()
//!     }
//! }
//!
//! // What surrounds the instrument: the channels, the time and the song.
//! struct Host(Channel);
//!
//! impl World for Host {
//!     type Channel<'a> = &'a Channel;
//!     fn channel(&self, _: MidiChannel) -> &Channel {
//!         &self.0
//!     }
//!     fn now(&self) -> Seconds {
//!         Seconds::new(0.0)
//!     }
//!     fn transport(&self) -> Option<Transport> {
//!         None
//!     }
//!     fn is_sounding(&self, _: NoteRecord) -> bool {
//!         true
//!     }
//! }
//!
//! use tutti_sfz::tutti_sfz_file::Text;
//! use tutti_sfz::{SampleSource, SliceReader};
//!
//! // The instruments here play tones the crate makes, so there is no file to open.
//! struct NoFiles;
//!
//! impl SampleSource for NoFiles {
//!     type Reader<'a> = SliceReader<'a>;
//!     type Error = std::fmt::Error;
//!     fn open(&self, _: &Text) -> Result<SliceReader<'_>, Self::Error> {
//!         Err(std::fmt::Error)
//!     }
//! }
//!
//! use tutti_sfz::tutti_sfz_file::RegionIndex;
//! use tutti_sfz::{Orders, Strike};
//!
//! // What the selector asks for. This caller has one voice, so it keeps the last start.
//! #[derive(Default)]
//! struct Started(Option<Strike>);
//!
//! impl Orders for Started {
//!     fn start(&mut self, strike: Strike) {
//!         self.0 = Some(strike);
//!     }
//!     fn release(&mut self, _: NoteRecord, _: RegionIndex) {}
//!     fn stop(&mut self, _: RegionIndex) {}
//!     fn choke(&mut self, _: i32) {}
//! }
//!
//! use tutti_sfz::tutti_midi1::channel_voice::NoteNumber;
//! use tutti_sfz::tutti_sfz_file::{Limits, NoIncludes};
//! use tutti_sfz::tutti_units::SampleRate;
//! use tutti_sfz::{Bank, Inputs, Note, Selector, SincTables, Tuning, Voice, VoiceOutputs};
//! use tutti_sfz::{VoiceSettings, Window};
//!
//! fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     // Three lines of SFZ: a low and a high half of the keyboard, each a sine tone.
//!     let text = b"<group> ampeg_release=0.3
//! <region> sample=*sine lokey=0 hikey=59 volume=-6
//! <region> sample=*sine lokey=60 hikey=127";
//!     let sfz = tutti_sfz::tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
//!     // A bank holds the regions and their decoded recordings.
//!     let bank = Bank::new(&sfz, &mut NoFiles)?;
//!
//!     // The bank says where each controller starts, volume (CC 7) among them.
//!     let mut channel = Channel { controllers: [Normalized::MIN; 128] };
//!     for initial in bank.initial_controllers() {
//!         let number = usize::from(initial.number.get());
//!         if let Some(value) = channel.controllers.get_mut(number) {
//!             *value = initial.value;
//!         }
//!     }
//!     let host = Host(channel);
//!
//!     // Press A4, the key above middle C that sounds at 440 Hz.
//!     let mut selector = Selector::new(&bank, 1); // 1 seeds its random numbers
//!     let mut started = Started::default();
//!     let note = Note {
//!         channel: MidiChannel::new(0).unwrap(),
//!         key: NoteNumber::new(69).unwrap(),
//!         velocity: U7::new(127).unwrap(),
//!     };
//!     selector.note_on(&bank, note, &host, &mut started);
//!     let strike = started.0.ok_or("no region plays this key")?;
//!     assert_eq!(usize::from(strike.region), 1); // the high half
//!
//!     // Play the region that started.
//!     let sinc = SincTables::<f32>::new(&bank)?;
//!     let window = Window::new(); // for streamed samples; empty here
//!     let inputs = Inputs {
//!         instrument: selector.state(),
//!         world: &host,
//!         sinc: &sinc,
//!         window: &window,
//!     };
//!     let mut voice = Voice::<f32>::new(VoiceSettings {
//!         sample_rate: SampleRate::HZ_48000,
//!     });
//!     voice.start(&bank, strike, &inputs);
//!
//!     // One second of stereo. The voice adds to what is there.
//!     let mut left = vec![0.0; 48_000];
//!     let mut right = vec![0.0; 48_000];
//!     let out = VoiceOutputs {
//!         outputs: &mut [[&mut left, &mut right]],
//!         sends: [
//!             [&mut [], &mut []],
//!             [&mut [], &mut []],
//!             [&mut [], &mut []],
//!             [&mut [], &mut []],
//!         ],
//!     };
//!     voice.render(&bank, &inputs, Tuning::default(), out);
//!
//!     // A sine at 440 Hz goes upward through zero 440 times a second.
//!     let rises = left.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
//!     assert!((439..=440).contains(&rises));
//!     Ok(())
//! }
//! ```
//!
//! # What to use
//!
//! - To get an instrument ready, make a [`Bank`] from the parsed text. It decodes the recordings,
//!   which your [`SampleSource`] supplies.
//! - To open an instrument from its folder on disk, use a `Folder` (with the `std` feature), as
//!   under "Opening an instrument from a folder".
//! - To show progress while loading, use a [`BankLoader`].
//! - To decide what a key or controller starts, use a [`Selector`]. You tell it the state of your
//!   channels through [`World`], and it calls your [`Orders`].
//! - To turn what started into audio, use one [`Voice`] for each note sounding.
//! - To limit how many notes sound, call [`Bank::admit`]. You keep the voices and turn them off.
//! - To play instruments too large for memory, see
//!   [streaming](BankLoader#method.streamed) (with the `std` feature).
//! - To run the instrument's effects, read them from `tutti-sfz-file`. A voice writes its sends,
//!   and [`Bank::effect_value`] says where the controllers put each setting.
//!
//! # Opening an instrument from a folder
//!
//! With the `std` feature, a `Folder` gives the parser the text of each `#include` and the bank its
//! recordings. Turn on the `decode-*` feature of the recordings' format too.
//!
//! ```no_run
//! # #[cfg(feature = "std")]
//! # fn open() -> Result<(), Box<dyn std::error::Error>> {
//! use tutti_sfz::tutti_sfz_file::{self, Limits};
//! use tutti_sfz::{Bank, Folder};
//!
//! let mut folder = Folder::new("instruments/piano");
//! let text = std::fs::read(folder.path().join("piano.sfz"))?;
//! let sfz = tutti_sfz_file::parse(&text, &mut folder, &Limits::default())?;
//! let bank = Bank::new(&sfz, &mut folder)?;
//! # Ok(())
//! # }
//! ```
//!
//! # Sound files
//!
//! Each `decode-*` feature adds a file format. Without one, a region that names such a file is
//! skipped, and [`Bank::skipped`] says why.
//!
//! A [`SampleSource`] opens a file as a reader of [`io`]. With the `std` feature that is any
//! `Read + Seek` of `std::io`, a file among them. Without it, it is a [`SliceReader`] of bytes in
//! memory.
//!
//! # Real-time use
//!
//! [`Selector`] and [`Voice`] allocate only in their `new`, so both can run in an audio callback.
//! Loading a bank allocates, and belongs elsewhere.
//!
//! # Which SFZ
//!
//! SFZ version 1, version 2 and the ARIA player's additions are read as one format, as
//! [sfzformat.com](https://sfzformat.com) describes it (the repository `sfz/sfz.github.io`, at the
//! revision this repository names in `ci/sfz-revision`). Where that text is silent, the crate does
//! what the sfizz player does.
//!
//! Where it is unclear, or sfizz has no answer, the documentation of the item says which reading
//! was chosen:
//!
//! - [which regions a note starts](Selector#which-regions-a-note-starts), pedals, controllers and
//!   `off_by`,
//! - [playing the recording](Voice#playing-the-recording), envelopes, filters, LFOs and generated
//!   tones,
//! - [limits on voices](Bank#method.admit),
//! - [recordings of several parts](SampleSource#recordings-of-several-parts).
//!
//! The list of every opcode, one a line with whether it is played, is in
//! `conformance/tutti-sfz.txt` in the repository.
//!
//! Some things are not played: `waveguide`, `sample_dyn_paramN`, `<midi>`, `script`,
//! `polyphony_stealing`, `ringmod`, `drive`, `driveshape`, `noise_step` and `noise_tone`.
//!
//! # Crate features
//!
//! None is on by default.
//!
//! - `std`: sources may hand over any `std::io` reader, an instrument can be opened from a folder
//!   (`Folder`), sound files can be read a span at a time (`SampleFile`), and banks can be
//!   streamed.
//! - `serde`: `Serialize` and `Deserialize` for [`StreamSettings`] and [`Lead`].
//! - `decode-wav`: WAV, RF64 and BW64 files.
//! - `decode-aiff`: AIFF and AIFF-C files.
//! - `decode-flac`: FLAC files, native or in Ogg. One made from a WAV or AIFF file keeps its root
//!   key and loop.
//! - `decode-vorbis`: Ogg Vorbis files.
//! - `decode-mp3`: MP3 files.
//!
//! The other crates whose types appear here are re-exported, such as [`tutti_units`], so your
//! `Cargo.toml` does not have to list them.
//!
//! The crate is `no_std` (with `alloc`) and has no `unsafe` code.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod amplitude;
mod bank;
mod curve;
mod effect;
#[cfg(feature = "std")]
#[cfg_attr(
    not(any(
        feature = "decode-wav",
        feature = "decode-aiff",
        feature = "decode-flac",
        feature = "decode-vorbis",
        feature = "decode-mp3"
    )),
    path = "file_refused.rs"
)]
mod file;
#[cfg(feature = "std")]
mod file_error;
mod filter;
#[cfg(feature = "std")]
mod folder;
mod frames;
mod inputs;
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
mod received;
#[cfg(feature = "std")]
mod resident;
mod select;
mod sinc;
mod tone;
mod voice;

pub use bank::{
    Bank, BankError, BankLoader, InitialController, Origin, SampleSource, SkipReason, Skipped,
};
#[cfg(feature = "std")]
pub use bank::{OpenSampleError, ReadSeek, Whole, WholeReason};
#[cfg(feature = "std")]
pub use file::SampleFile;
#[cfg(feature = "std")]
pub use file_error::SampleFileError;
pub use filter::MAX_BANDS;
#[cfg(feature = "std")]
pub use folder::{Folder, FolderError};
pub use inputs::{ChannelInputs, InstrumentState, Transport, World};
pub use modulation::{MAX_FLEX_ENVELOPES, MAX_FLEX_POINTS, MAX_LFOS};
pub use polyphony::SoundingVoice;
pub use received::{ReceivedChannel, normalized_from_control_value};
pub use select::{ControllerError, Draws, Note, NoteRecord, Orders, Selector, Strike};
pub use sinc::SincTables;
pub use tutti_audio_file::{SliceReader, io};
pub use tutti_dsp_paging::{Lead, LeadError, PagedSample, SampleId, StreamSettings, Window};
pub use tutti_dsp_sample::{BandLimitError, ReadRate, ReaderState, TouchedSpans};
pub use voice::{Inputs, Playhead, Tuning, Voice, VoiceOutputs, VoiceSettings};

/// The reading and seeking traits, [`io`], that a sample source implements,
/// re-exported.
pub use tutti_audio_file;

/// The channel counts, sample formats and float types this crate takes and returns, re-exported.
pub use tutti_buffers;

/// The pages and windows that playing from disk uses, re-exported.
pub use tutti_dsp_paging;

/// The read positions and playback rates of a voice, re-exported.
pub use tutti_dsp_sample;

/// The wavetables of a bank's generated tones, re-exported.
pub use tutti_dsp_synthesis;

/// The crate whose `Receiver` a [`ReceivedChannel`] reads, re-exported.
pub use tutti_midi_receiver;

/// The MIDI channels, key numbers and controller numbers this crate takes, re-exported.
pub use tutti_midi1;

/// The crate that reads an SFZ text into the instrument a [`Bank`] is made from, re-exported.
pub use tutti_sfz_file;

/// The units this crate's settings and methods take and return, re-exported.
pub use tutti_units;

// The README's examples are compiled as tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
