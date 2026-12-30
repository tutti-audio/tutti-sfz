//! An instrument's regions and its decoded samples.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::hash::{Hash, Hasher};
use core::ops::ControlFlow;
use core::sync::atomic::{AtomicUsize, Ordering};
use tutti_dsp_oscillator::OscillatorWave;
use tutti_dsp_synthesis::Wavetable;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_midi1::control_change::ControllerNumber;

use tutti_audio_file::io::{Read, Seek};
use tutti_audio_paging::SampleId;
use tutti_buffers::{AnyAudioBuf, PlanesBuf, Sample as _};
use tutti_sfz_file::{
    Control, CurveIndex, DepthSource, Generator, Modulation, PolyphonyLimit, Region, RegionIndex,
    SampleRef, Sfz, Source, SourceNumber, Text,
};
use tutti_units::{Normalized, SampleRate};

use crate::filter::MAX_BANDS;
use crate::frames::{Frames, Stored};
use crate::modulation;
use crate::voice;

#[cfg(feature = "std")]
mod streamed;

#[cfg(feature = "std")]
pub use streamed::{OpenSampleError, ReadSeek, Whole, WholeReason};

/// Where a bank gets its sound files. You implement it over an archive or memory, say. `SampleDir`
/// (with the `std` feature) is one over a directory on disk.
///
/// The crate opens nothing itself. See [`Bank`] for an example.
///
/// # Recordings of several parts
///
/// A file can have several parts: Ogg streams one after another (RFC 3533 §4, Vorbis I §A.1.1),
/// MP3 files joined end to end, or a FLAC stream whose format changes (RFC 9639, appendix C.8).
/// The specification does not say what `sample` then names. Here it is every part in order, so no
/// audio is lost. A later part at another sample rate or channel count skips the region
/// ([`SkipReason::PartFormat`]). FLAC parts of several bit depths are read at the widest.
pub trait SampleSource {
    /// An open sample file. Without the `std` feature of `tutti-audio-file` the one reader there
    /// is is [`SliceReader`](crate::SliceReader), of bytes in memory.
    type Reader<'a>: Read + Seek
    where
        Self: 'a;

    /// Why a file cannot be had.
    type Error: core::error::Error;

    /// Opens the file at `path`, as the instrument's text names it, at its first byte. Each call
    /// gives a reader with a position of its own.
    ///
    /// # Errors
    ///
    /// The file cannot be had.
    fn open(&self, path: &Text) -> Result<Self::Reader<'_>, Self::Error>;

    /// Returns a wave table to play in place of the file at `path`, read as one cycle of a wave.
    ///
    /// It is asked for a region with `oscillator=on`, and for one with `oscillator` unset whose
    /// file has a wavetable editor's mark. It is asked once for each file, or `<sample>`. `cycle`
    /// is all of the file's first channel, taken as one cycle (as in sfizz, also where the mark
    /// states a shorter one). A voice reads the table's first waveform.
    ///
    /// A table has a power of two samples, with the highest harmonics removed octave by octave so
    /// that they do not alias. Resample the cycle to such a length. Then build the table with
    /// `Wavetable::new` of `tutti-dsp-synthesis` (its `fft` feature, which needs `std`), or pass
    /// levels made ahead to `Wavetable::from_levels`.
    ///
    /// The default returns `None`, which leaves the region out ([`SkipReason::Wavetable`]).
    ///
    /// # Examples
    ///
    /// ```
    /// # #[cfg(feature = "decode-wav")]
    /// # mod example {
    /// use std::io::Cursor;
    /// use std::sync::Arc;
    /// use tutti_buffers::AudioBuf;
    /// use tutti_dsp_synthesis::{TableSize, Wavetable};
    /// use tutti_sfz::{Bank, SampleSource};
    /// use tutti_sfz_file::{Limits, NoIncludes, Text};
    /// use tutti_units::SampleRate;
    ///
    /// struct Files(Vec<u8>);
    ///
    /// fn wav(frames: usize) -> Vec<u8> {
    ///     let samples = vec![1000_i16; frames];
    ///     tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &samples)).unwrap()
    /// }
    ///
    /// impl SampleSource for Files {
    ///     type Reader<'a> = Cursor<Vec<u8>>;
    ///     type Error = std::fmt::Error;
    ///
    ///     fn open(&self, _: &Text) -> Result<Cursor<Vec<u8>>, Self::Error> {
    ///         Ok(Cursor::new(self.0.clone()))
    ///     }
    ///
    ///     fn wavetable(&mut self, _: &Text, cycle: &[f32]) -> Option<Arc<Wavetable<f32>>> {
    ///         let size = TableSize::new(cycle.len())?;
    ///         // A table has five levels, one for each octave. A real one removes from each
    ///         // level the harmonics that would alias there; this cycle has none.
    ///         Wavetable::from_levels(size, cycle.repeat(5)).ok().map(Arc::new)
    ///     }
    /// }
    /// # pub fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let text = b"<region> sample=C4.wav oscillator=on";
    /// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
    /// let mut source = Files(wav(64)); // one cycle of 64 samples
    /// let bank = Bank::new(&sfz, &mut source)?;
    /// assert!(bank.skipped().is_empty());
    /// # Ok(())
    /// # }
    /// # }
    /// # fn main() {
    /// #     #[cfg(feature = "decode-wav")]
    /// #     example::main().unwrap();
    /// # }
    /// ```
    fn wavetable(&mut self, path: &Text, cycle: &[f32]) -> Option<Arc<Wavetable<f32>>> {
        let _ = (path, cycle);
        None
    }
}

/// Why a region makes no sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SkipReason {
    /// The region names no file, or your [`SampleSource`] had none, or it could not be read.
    Missing,
    /// The file could not be decoded.
    Decode,
    /// The file's format has its `decode-*` feature off.
    CodecDisabled,
    /// The file is of no format this crate reads.
    UnknownFormat,
    /// The file has more than two channels, or none.
    Channels,
    /// The file has no frame, or more than a read position counts (2^32).
    Length,
    /// A later part of the file has another sample rate or channel count than the first, and a
    /// sample has one of each.
    PartFormat,
    /// A generator this crate does not make.
    Generator,
    /// The region reads its file as a wave, and [`SampleSource::wavetable`] gave no table.
    Wavetable,
}

/// A region that cannot sound. See [`Bank`] for an example.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Skipped {
    /// The region.
    pub region: RegionIndex,
    /// Why.
    pub reason: SkipReason,
}

/// Why a bank could not be made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BankError {
    /// The instrument has more regions than a bank numbers.
    #[error("an instrument of {0} regions is too large for a bank")]
    TooManyRegions(usize),
    /// Every number that tells one bank from another is taken.
    #[error("no more banks can be told apart")]
    TooManyBanks,
}

/// Which bank this is: a number no other bank of the program has. A clone has its original's,
/// being the same data, which nothing changes once it is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct BankId(usize);

impl BankId {
    /// The sample numbered `sample` of the bank, as a window and a planner of pages name it.
    pub(crate) fn sample(self, sample: usize) -> SampleId {
        SampleId {
            instrument: self.0 as u64,
            // A bank has no more samples than regions, far below 2^32.
            sample: u32::try_from(sample).unwrap_or(u32::MAX),
        }
    }

    /// The next number, `None` once each has been given. Only a load that finishes asks.
    fn next() -> Option<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .ok()
            .map(Self)
    }
}

/// Where a controller's starting position comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// `set_ccN`.
    SetCc,
    /// `set_hdccN`.
    SetHdcc,
    /// The text says nothing, so a default applies: volume 100, pan 64 and expression 127 of
    /// 127, as in sfizz.
    Default,
}

/// Where a controller stands before you touch it.
///
/// See [`Bank::initial_controllers`] for an example.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct InitialController {
    /// The controller.
    pub number: SourceNumber,
    /// The value.
    pub value: Normalized,
    /// Where it comes from.
    pub origin: Origin,
}

/// A loop a sample file states: its frames, the end excluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileLoop {
    pub(crate) start: u64,
    pub(crate) end: u64,
}

/// What a file states of itself besides its frames.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Stated {
    /// The root key.
    pub(crate) root: Option<u8>,
    /// The loop.
    pub(crate) looped: Option<FileLoop>,
    /// Whether a wavetable editor marked the file.
    pub(crate) wavetable: bool,
}

/// A decoded file.
#[derive(Debug, Clone)]
pub(crate) struct Sample {
    pub(crate) frames: Frames,
    pub(crate) sample_rate: SampleRate,
    pub(crate) stated: Stated,
    #[cfg(feature = "std")]
    paged: Option<streamed::Paged>,
}

/// What a region reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sound {
    /// A decoded file, by number.
    Sample(usize),
    /// `*silence`.
    Silence,
    /// `*sine`, `*saw`, `*square` or `*triangle`.
    Wave(OscillatorWave),
    /// `*noise`.
    Noise,
    /// A table in place of a file read as a wave: the file, by number, and its table.
    Table { sample: usize, table: usize },
    /// Nothing: it is in [`Bank::skipped`].
    Nothing,
}

/// An instrument ready to play: its regions, curves and decoded recordings.
///
/// Make one from a parsed instrument, then give it to a [`Selector`](crate::Selector), which
/// decides what each key plays, and to each [`Voice`](crate::Voice), which plays it. Both are made
/// for one bank and refuse another, counting the call. So if you swap banks, keep the old one until
/// its voices end.
///
/// Each bank is told apart from every other. A clone is the same bank.
///
/// # Examples
///
/// Two recordings, one of them missing:
///
/// ```
/// # #[cfg(feature = "decode-wav")]
/// # mod example {
/// use std::io::Cursor;
/// use tutti_buffers::AudioBuf;
/// use tutti_sfz::{Bank, SampleSource, SkipReason};
/// use tutti_sfz_file::{Limits, NoIncludes, Text};
/// use tutti_units::SampleRate;
///
/// // A source with one recording, `C4.wav`, made in memory. Yours opens a file.
/// #[derive(Clone)]
/// struct Files(Vec<u8>);
///
/// impl SampleSource for Files {
///     type Reader<'a> = Cursor<Vec<u8>>;
///     type Error = std::fmt::Error;
///
///     fn open(&self, path: &Text) -> Result<Cursor<Vec<u8>>, Self::Error> {
///         if path.as_bytes() == b"C4.wav" {
///             Ok(Cursor::new(self.0.clone()))
///         } else {
///             Err(std::fmt::Error)
///         }
///     }
/// }
///
/// // A mono 16-bit WAV file of `frames` frames at 48 kHz.
/// fn wav(frames: usize) -> Vec<u8> {
///     let samples = vec![1000_i16; frames];
///     tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &samples)).unwrap()
/// }
/// # pub fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let text = b"<group> ampeg_release=0.3
/// <region> sample=C4.wav key=c4
/// <region> sample=D4.wav key=d4";
/// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
/// let bank = Bank::new(&sfz, &mut Files(wav(480)))?;
///
/// assert_eq!(bank.len(), 2);
/// // 480 frames of 2 bytes are in memory.
/// assert_eq!(bank.resident_bytes(), 960);
/// // There is no `D4.wav`, so the second region will not sound.
/// let [skipped] = bank.skipped() else { panic!("one region") };
/// assert_eq!(usize::from(skipped.region), 1);
/// assert_eq!(skipped.reason, SkipReason::Missing);
/// # Ok(())
/// # }
/// # }
/// # fn main() {
/// #     #[cfg(feature = "decode-wav")]
/// #     example::main().unwrap();
/// # }
/// ```
///
/// Two banks are equal, and hash the same, by identity: a bank equals itself and its clones, not
/// another bank loaded from the same instrument and files.
#[derive(Debug, Clone)]
pub struct Bank {
    id: BankId,
    regions: Vec<(RegionIndex, Region)>,
    control: Control,
    curves: BTreeMap<u8, tutti_sfz_file::Curve>,
    polyphony: Vec<PolyphonyLimit>,
    sounds: Vec<Sound>,
    samples: Vec<Sample>,
    tables: Vec<Arc<Wavetable<f32>>>,
    skipped: Vec<Skipped>,
    initial: Vec<InitialController>,
    /// The instrument's own controllers, by number.
    own: Vec<SourceNumber>,
    /// Whether the instrument names CC 7 and CC 10, which then have no default mapping.
    names_volume: bool,
    names_pan: bool,
    /// The regions a note of each key may start or release, by number.
    pub(crate) by_key: Vec<Vec<u32>>,
    /// The regions a controller message may start (`on_loccN`) or stop (`stop_loccN`).
    pub(crate) by_controller: Vec<u32>,
    /// The keys that are key switches.
    pub(crate) switch_keys: [bool; 128],
    #[cfg(feature = "std")]
    stream: Option<streamed::Stream>,
    #[cfg(feature = "std")]
    whole: Vec<streamed::Whole>,
}

impl PartialEq for Bank {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for Bank {}

impl Hash for Bank {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

impl Bank {
    /// Loads the bank of `sfz`, reading and decoding each sound file once.
    ///
    /// A region whose file cannot be read or decoded is listed in [`skipped`](Self::skipped), and
    /// no note starts it. The rest of the instrument loads.
    ///
    /// This is the whole load in one call. To show progress or to give up midway, use a
    /// [`BankLoader`], which makes the same bank one file at a time. See [`Bank`] for an example.
    ///
    /// # Errors
    ///
    /// - Returns [`BankError::TooManyRegions`] past `u32::MAX` regions.
    /// - Returns [`BankError::TooManyBanks`] once the program has made as many banks as a `usize`
    ///   counts.
    pub fn new<S: SampleSource>(sfz: &Sfz, samples: &mut S) -> Result<Self, BankError> {
        let mut loading = Loading::default();
        while loading.step(sfz, samples)?.is_continue() {}
        loading.finish(sfz)
    }

    /// Returns the number of regions.
    pub fn len(&self) -> usize {
        self.regions.len()
    }

    /// Returns `true` if there is no region.
    pub fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }

    /// Returns the region numbered `index`.
    ///
    /// Returns `None` for an index past the last, which comes from another instrument.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_sfz::{SampleSource, SliceReader};
    /// # use tutti_sfz_file::Text;
    /// #
    /// # // The instruments here play tones the crate makes, so there is no file to open.
    /// # struct NoFiles;
    /// #
    /// # impl SampleSource for NoFiles {
    /// #     type Reader<'a> = SliceReader<'a>;
    /// #     type Error = std::fmt::Error;
    /// #     fn open(&self, _: &Text) -> Result<SliceReader<'_>, Self::Error> {
    /// #         Err(std::fmt::Error)
    /// #     }
    /// # }
    /// #
    /// # use tutti_sfz::Bank;
    /// # use tutti_sfz_file::{Limits, NoIncludes};
    /// let text = b"<region> sample=*sine volume=-6";
    /// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
    /// let bank = Bank::new(&sfz, &mut NoFiles)?;
    /// let (first, _) = sfz.indexed_regions().next().ok_or("one region")?;
    ///
    /// assert_eq!(bank.region(first).map(|r| r.amplifier.volume.get()), Some(-6.0));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn region(&self, index: RegionIndex) -> Option<&Region> {
        self.regions
            .get(usize::from(index))
            .map(|(_, region)| region)
    }

    /// Returns the number that tells this bank from every other.
    ///
    /// A [`SampleId`] carries it. See [`BankLoader::streamed`](crate::BankLoader#method.streamed)
    /// for an example.
    #[must_use]
    pub fn instrument(&self) -> u64 {
        self.id.0 as u64
    }

    pub(crate) fn id(&self) -> BankId {
        self.id
    }

    pub(crate) fn at(&self, i: u32) -> Option<(RegionIndex, &Region)> {
        self.regions
            .get(i as usize)
            .map(|(index, region)| (*index, region))
    }

    /// Every region with its number.
    pub(crate) fn numbered(&self) -> impl Iterator<Item = (RegionIndex, &Region)> {
        self.regions.iter().map(|(index, region)| (*index, region))
    }

    /// Returns the memory the decoded recordings take, in bytes.
    ///
    /// For a streamed bank it is the part that stays in memory.
    #[must_use]
    pub fn resident_bytes(&self) -> usize {
        self.samples.iter().map(|s| s.frames.bytes()).sum()
    }

    /// Returns the regions that cannot sound. See [`Bank`] for an example.
    pub fn skipped(&self) -> &[Skipped] {
        &self.skipped
    }

    /// Returns the regions with more equalizer bands than a voice runs.
    ///
    /// Their first [`MAX_BANDS`] sound and the rest do not.
    pub fn bands_left_out(&self) -> impl Iterator<Item = RegionIndex> + '_ {
        self.numbered()
            .filter(|(_, region)| region.equalizer.len() > MAX_BANDS)
            .map(|(index, _)| index)
    }

    /// Returns the regions with more envelopes or LFOs than a voice runs.
    ///
    /// Free envelopes past [`MAX_FLEX_ENVELOPES`](crate::MAX_FLEX_ENVELOPES), points past
    /// [`MAX_FLEX_POINTS`](crate::MAX_FLEX_POINTS) and LFOs past [`MAX_LFOS`](crate::MAX_LFOS) are
    /// left out.
    pub fn generators_left_out(&self) -> impl Iterator<Item = RegionIndex> + '_ {
        self.numbered()
            .filter(|(_, region)| modulation::left_out(region))
            .map(|(index, _)| index)
    }

    /// Returns how many stereo outputs the instrument uses.
    ///
    /// It is one more than the highest `output` of a region that can sound, and 1 where none states
    /// one. A voice given fewer wraps round them ([`VoiceOutputs`](crate::VoiceOutputs)).
    pub fn outputs(&self) -> usize {
        self.numbered()
            .filter(|&(index, _)| self.sound(index) != Sound::Nothing)
            .map(|(_, region)| usize::from(region.lifecycle.output) + 1)
            .max()
            .unwrap_or(1)
    }

    /// Returns the limits on voices. [`admit`](Self::admit) applies them.
    pub fn polyphony_limits(&self) -> &[PolyphonyLimit] {
        &self.polyphony
    }

    /// Returns what the `<control>` header sets.
    pub fn control(&self) -> &Control {
        &self.control
    }

    /// Returns the numbers of the knobs that are the instrument's own.
    ///
    /// They are the controllers above 137 that the text names (`set_ccN`, `label_ccN` or anything
    /// that reads one) and that ARIA does not define (140 to 155, `extensions/midi_ccs`). No MIDI
    /// message carries one. A [`Selector`](crate::Selector) keeps their values, and
    /// [`set_instrument_controller`](crate::Selector::set_instrument_controller) moves them.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_midi1::control_change::ControllerNumber;
    /// # use tutti_midi1::{MidiChannel, U7};
    /// # use tutti_sfz::{ChannelInputs, NoteRecord, Transport, World};
    /// # use tutti_units::{Bipolar, Normalized, Seconds};
    /// #
    /// # // What the caller keeps for each MIDI channel. Here every channel is the same.
    /// # struct Channel {
    /// #     controllers: [Normalized; 128],
    /// # }
    /// #
    /// # impl ChannelInputs for Channel {
    /// #     fn controller(&self, number: ControllerNumber) -> Normalized {
    /// #         self.controllers[usize::from(number.get())]
    /// #     }
    /// #     fn pitch_wheel(&self) -> Bipolar {
    /// #         Bipolar::clamped(0.0)
    /// #     }
    /// #     fn channel_pressure(&self) -> U7 {
    /// #         U7::new(0).unwrap()
    /// #     }
    /// #     fn poly_pressure(&self, _: tutti_midi1::channel_voice::NoteNumber) -> U7 {
    /// #         U7::new(0).unwrap()
    /// #     }
    /// #     fn program(&self) -> U7 {
    /// #         U7::new(0).unwrap()
    /// #     }
    /// # }
    /// #
    /// # // What surrounds the instrument: the channels, the time and the song.
    /// # struct Host(Channel);
    /// #
    /// # impl World for Host {
    /// #     type Channel<'a> = &'a Channel;
    /// #     fn channel(&self, _: MidiChannel) -> &Channel {
    /// #         &self.0
    /// #     }
    /// #     fn now(&self) -> Seconds {
    /// #         Seconds::new(0.0)
    /// #     }
    /// #     fn transport(&self) -> Option<Transport> {
    /// #         None
    /// #     }
    /// #     fn is_sounding(&self, _: NoteRecord) -> bool {
    /// #         true
    /// #     }
    /// # }
    /// #
    /// # use tutti_sfz::{SampleSource, SliceReader};
    /// # use tutti_sfz_file::Text;
    /// #
    /// # // The instruments here play tones the crate makes, so there is no file to open.
    /// # struct NoFiles;
    /// #
    /// # impl SampleSource for NoFiles {
    /// #     type Reader<'a> = SliceReader<'a>;
    /// #     type Error = std::fmt::Error;
    /// #     fn open(&self, _: &Text) -> Result<SliceReader<'_>, Self::Error> {
    /// #         Err(std::fmt::Error)
    /// #     }
    /// # }
    /// #
    /// # use tutti_sfz::{Orders, Strike};
    /// # use tutti_sfz_file::RegionIndex;
    /// #
    /// # // What the selector asks for. This caller has one voice, so it keeps the last start.
    /// # #[derive(Default)]
    /// # struct Started(Option<Strike>);
    /// #
    /// # impl Orders for Started {
    /// #     fn start(&mut self, strike: Strike) {
    /// #         self.0 = Some(strike);
    /// #     }
    /// #     fn release(&mut self, _: NoteRecord, _: RegionIndex) {}
    /// #     fn stop(&mut self, _: RegionIndex) {}
    /// #     fn choke(&mut self, _: i32) {}
    /// # }
    /// #
    /// # use tutti_sfz::{Bank, ControllerError, Selector};
    /// # use tutti_sfz_file::{Limits, NoIncludes, SourceNumber};
    /// // Controller 300 is a knob of the instrument's own. Turning it past halfway plays a tone.
    /// let text = b"<region> sample=*sine on_locc300=64 on_hicc300=127";
    /// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
    /// let bank = Bank::new(&sfz, &mut NoFiles)?;
    /// assert_eq!(bank.instrument_controllers(), [SourceNumber::new(300)]);
    ///
    /// # let host = Host(Channel { controllers: [Normalized::MIN; 128] });
    /// let mut selector = Selector::new(&bank, 1);
    /// let mut started = Started::default();
    /// let knob = SourceNumber::new(300);
    /// selector.set_instrument_controller(&bank, knob, Normalized::MAX, &host, &mut started)?;
    /// assert!(started.0.is_some());
    ///
    /// // Putting a value back plays nothing.
    /// started.0 = None;
    /// selector.reset();
    /// selector.restore_instrument_controller(&bank, knob, Normalized::MAX)?;
    /// assert!(started.0.is_none());
    ///
    /// // The mod wheel, controller 1, is no knob of the instrument's own.
    /// let refused = selector.restore_instrument_controller(&bank, SourceNumber::new(1), Normalized::MAX);
    /// assert_eq!(refused, Err(ControllerError::Unknown(SourceNumber::new(1))));
    /// # let _ = host.0.controllers;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn instrument_controllers(&self) -> &[SourceNumber] {
        &self.own
    }

    /// Returns where each controller stands before you touch it.
    ///
    /// There is one entry for every `set_ccN` and `set_hdccN`, and for volume (controller 7), pan
    /// (10) and expression (11) where the text sets none. Write those of 0 to 127 into your
    /// channels, or an instrument may be silent. A [`Selector`](crate::Selector) takes the rest
    /// itself.
    ///
    /// A controller's value is its 7-bit value over 127, as `set_ccN` gives it and a received one
    /// reads. Volume starts at 100 and expression at 127 so. Pan starts at 0.5, the middle of its
    /// law, which is no 7-bit value: a received 64 reads 64/127, just right of it.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_sfz::{SampleSource, SliceReader};
    /// # use tutti_sfz_file::Text;
    /// #
    /// # // The instruments here play tones the crate makes, so there is no file to open.
    /// # struct NoFiles;
    /// #
    /// # impl SampleSource for NoFiles {
    /// #     type Reader<'a> = SliceReader<'a>;
    /// #     type Error = std::fmt::Error;
    /// #     fn open(&self, _: &Text) -> Result<SliceReader<'_>, Self::Error> {
    /// #         Err(std::fmt::Error)
    /// #     }
    /// # }
    /// #
    /// # use tutti_sfz::{Bank, Origin};
    /// # use tutti_sfz_file::{Limits, NoIncludes};
    /// let text = b"<control> set_cc1=127 <region> sample=*sine";
    /// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
    /// let bank = Bank::new(&sfz, &mut NoFiles)?;
    ///
    /// let initial: Vec<(u16, Origin)> = bank
    ///     .initial_controllers()
    ///     .iter()
    ///     .map(|c| (c.number.get(), c.origin))
    ///     .collect();
    /// // The text sets controller 1. Volume, pan and expression have defaults.
    /// assert_eq!(
    ///     initial,
    ///     [(1, Origin::SetCc), (7, Origin::Default), (10, Origin::Default), (11, Origin::Default)],
    /// );
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn initial_controllers(&self) -> &[InitialController] {
        &self.initial
    }

    pub(crate) fn names_volume(&self) -> bool {
        self.names_volume
    }

    pub(crate) fn names_pan(&self) -> bool {
        self.names_pan
    }

    pub(crate) fn initial(&self, number: SourceNumber) -> Option<f64> {
        let at = self
            .initial
            .binary_search_by_key(&number, |c| c.number)
            .ok()?;
        Some(self.initial[at].value.get())
    }

    pub(crate) fn curve(&self, index: u8, x: f64) -> f64 {
        crate::curve::value(index, self.curves.get(&index), x)
    }

    /// What the region reads; nothing where there is no such region.
    pub(crate) fn sound(&self, index: RegionIndex) -> Sound {
        self.sounds
            .get(usize::from(index))
            .copied()
            .unwrap_or(Sound::Nothing)
    }

    pub(crate) fn table(&self, number: usize) -> Option<&Wavetable<f32>> {
        self.tables.get(number).map(|table| &**table)
    }

    pub(crate) fn sample(&self, number: usize) -> Option<&Sample> {
        self.samples.get(number)
    }

    /// The root key of a region ([`voice::keycenter`]).
    pub(crate) fn keycenter(&self, index: RegionIndex) -> NoteNumber {
        let root = match self.sound(index) {
            Sound::Sample(n) | Sound::Table { sample: n, .. } => {
                self.sample(n).and_then(|s| s.stated.root)
            }
            _ => None,
        };
        let key = self
            .region(index)
            .map_or(0, |region| voice::keycenter(region, root));
        NoteNumber::new(key).unwrap_or(NoteNumber::MIN)
    }

    /// Whether the region plays to its end whatever the key does ([`voice::one_shot`]).
    pub(crate) fn is_one_shot(&self, index: RegionIndex) -> bool {
        self.region(index).is_some_and(voice::one_shot)
    }
}

/// A load under way, over an instrument and a sample source that its owner passes to each step:
/// what [`Bank::new`] and [`BankLoader`] both run.
#[derive(Default)]
struct Loading {
    decoded: Vec<Sample>,
    /// What came of each file asked for, and of each `<sample>`, by name.
    files: BTreeMap<Text, Result<usize, SkipReason>>,
    embedded: BTreeMap<Text, Result<usize, SkipReason>>,
    /// The table of each file read as one, by the file's number.
    tables: Vec<Arc<Wavetable<f32>>>,
    table_of: BTreeMap<usize, Option<usize>>,
    /// The number of every region, had once: a step goes on at a region without walking to it.
    indices: Vec<RegionIndex>,
    /// What each region reads, for the regions done so far.
    sounds: Vec<Sound>,
    skipped: Vec<Skipped>,
    #[cfg(feature = "std")]
    streaming: Option<streamed::StreamLoad>,
    #[cfg(feature = "std")]
    whole: Vec<streamed::Whole>,
}

impl Loading {
    fn files_read(&self) -> usize {
        self.files.len() + self.embedded.len()
    }

    /// Whether [`region`](Self::region) would read a file or ask for a table for `region`.
    fn asks(&self, region: &Region) -> bool {
        let had = match &region.source {
            SampleRef::File(path) => self.files.get(path),
            SampleRef::Embedded(name) => self.embedded.get(name),
            _ => return false,
        };
        match had {
            None => true,
            Some(Err(_)) => false,
            Some(&Ok(sample)) => {
                self.is_wave(region, sample) && !self.table_of.contains_key(&sample)
            }
        }
    }

    /// Whether `region` plays the decoded `sample` as one cycle of a wave.
    fn is_wave(&self, region: &Region, sample: usize) -> bool {
        region
            .oscillator
            .enabled
            .unwrap_or(self.decoded[sample].stated.wavetable)
    }

    /// Takes the regions in order, up to the second one that asks the sample source for something.
    /// [`ControlFlow::Break`] says every region is done.
    fn step<S: SampleSource>(
        &mut self,
        sfz: &Sfz,
        samples: &mut S,
    ) -> Result<ControlFlow<()>, BankError> {
        let count = sfz.regions().len();
        if u32::try_from(count).is_err() {
            return Err(BankError::TooManyRegions(count));
        }
        if self.indices.is_empty() {
            self.indices = sfz.indexed_regions().map(|(index, _)| index).collect();
        }
        let mut asked = false;
        while let Some(region) = sfz.regions().get(self.sounds.len()) {
            if self.asks(region) {
                if asked {
                    return Ok(ControlFlow::Continue(()));
                }
                asked = true;
            }
            self.region(sfz, samples, self.indices[self.sounds.len()], region);
        }
        Ok(ControlFlow::Break(()))
    }

    /// Lists every recording read so far as whole, for a load made a streamed one after it.
    #[cfg(feature = "std")]
    fn list_read_whole(&mut self) {
        let files = self.files.iter().filter(|(_, had)| had.is_ok());
        let embedded = self.embedded.iter().filter(|(_, had)| had.is_ok());
        let listed = files
            .map(|(path, _)| (path, streamed::WholeReason::ReadFirst))
            .chain(embedded.map(|(name, _)| (name, streamed::WholeReason::Embedded)));
        self.whole
            .extend(listed.map(|(path, reason)| streamed::Whole {
                path: path.clone(),
                reason,
            }));
    }

    /// Keeps the sample of the file at `path`, and returns its number.
    fn file<S: SampleSource>(
        &mut self,
        sfz: &Sfz,
        samples: &S,
        path: &Text,
    ) -> Result<usize, SkipReason> {
        // Only a streamed load reads the regions of the file here.
        let _ = sfz;
        #[cfg(feature = "std")]
        if let Some(streaming) = &self.streaming {
            let (sample, reason) = streaming.sample(sfz, samples, path)?;
            self.decoded.push(sample);
            if let Some(reason) = reason {
                let path = path.clone();
                self.whole.push(streamed::Whole { path, reason });
            }
            return Ok(self.decoded.len() - 1);
        }
        whole(samples, path).and_then(|bytes| keep(&mut self.decoded, &bytes))
    }

    /// Finds what the region numbered `index` reads, reading its file if none has.
    fn region<S: SampleSource>(
        &mut self,
        sfz: &Sfz,
        samples: &mut S,
        index: RegionIndex,
        region: &Region,
    ) {
        let found = match &region.source {
            SampleRef::File(path) => Some(match self.files.get(path) {
                Some(&had) => had,
                None => {
                    let had = self.file(sfz, samples, path);
                    self.files.insert(path.clone(), had);
                    had
                }
            }),
            SampleRef::Embedded(name) => Some(match self.embedded.get(name) {
                Some(&had) => had,
                None => {
                    let had = sfz
                        .embedded(name.as_bytes())
                        .ok_or(SkipReason::Missing)
                        .and_then(|bytes| keep(&mut self.decoded, bytes));
                    #[cfg(feature = "std")]
                    if had.is_ok() && self.streaming.is_some() {
                        self.whole.push(streamed::Whole {
                            path: name.clone(),
                            reason: streamed::WholeReason::Embedded,
                        });
                    }
                    self.embedded.insert(name.clone(), had);
                    had
                }
            }),
            SampleRef::Generator(_) => None,
            SampleRef::None => Some(Err(SkipReason::Missing)),
            _ => Some(Err(SkipReason::Generator)),
        };
        let sound = match found {
            None => match region.source {
                SampleRef::Generator(Generator::Sine) => Sound::Wave(OscillatorWave::Sine),
                SampleRef::Generator(Generator::Saw) => Sound::Wave(OscillatorWave::Saw),
                SampleRef::Generator(Generator::Square) => Sound::Wave(OscillatorWave::Square),
                SampleRef::Generator(Generator::Triangle) => Sound::Wave(OscillatorWave::Triangle),
                SampleRef::Generator(Generator::Noise) => Sound::Noise,
                _ => Sound::Silence,
            },
            Some(Ok(sample)) if self.is_wave(region, sample) => {
                let table = *self.table_of.entry(sample).or_insert_with(|| {
                    let (SampleRef::File(path) | SampleRef::Embedded(path)) = &region.source else {
                        return None;
                    };
                    let cycle = self.decoded[sample].frames.first_channel();
                    samples.wavetable(path, &cycle).map(|table| {
                        self.tables.push(table);
                        self.tables.len() - 1
                    })
                });
                match table {
                    Some(table) => Sound::Table { sample, table },
                    None => {
                        self.skipped.push(Skipped {
                            region: index,
                            reason: SkipReason::Wavetable,
                        });
                        Sound::Nothing
                    }
                }
            }
            Some(Ok(sample)) => Sound::Sample(sample),
            Some(Err(reason)) => {
                self.skipped.push(Skipped {
                    region: index,
                    reason,
                });
                Sound::Nothing
            }
        };
        self.sounds.push(sound);
    }

    /// The bank of the regions done, which are all of them once a step has answered
    /// [`ControlFlow::Break`].
    fn finish(self, sfz: &Sfz) -> Result<Bank, BankError> {
        let sounds = self.sounds;
        let regions: Vec<(RegionIndex, Region)> = sfz
            .indexed_regions()
            .map(|(index, region)| (index, region.clone()))
            .collect();
        let mut curves = BTreeMap::new();
        for n in 0..=254 {
            if let Some(curve) = CurveIndex::new(n).and_then(|i| sfz.curve(i)) {
                curves.insert(n, curve.clone());
            }
        }

        let mut by_key: Vec<Vec<u32>> = (0..128).map(|_| Vec::new()).collect();
        let mut by_controller = Vec::new();
        let mut switch_keys = [false; 128];
        for (i, (_, region)) in regions.iter().enumerate() {
            // A region that cannot sound takes no part (as sfizz, which drops it).
            if sounds[i] == Sound::Nothing {
                continue;
            }
            let i = i as u32;
            if !region.trigger.on.is_empty() || !region.trigger.stop.is_empty() {
                by_controller.push(i);
            }
            // `on_loccN` takes the place of the note trigger (`opcodes/on_loccN`).
            if region.trigger.on.is_empty()
                && let Some(keys) = &region.keys
            {
                for k in keys.start().get()..=keys.end().get() {
                    by_key[usize::from(k)].push(i);
                }
            }
            let switches = &region.conditions.switches;
            if let (Some(low), Some(high)) = (switches.low, switches.high) {
                for k in low.get()..=high.get() {
                    switch_keys[usize::from(k)] = true;
                }
            }
            if let Some(last) = &switches.last {
                for k in last.start().get()..=last.end().get() {
                    switch_keys[usize::from(k)] = true;
                }
            }
        }

        Ok(Bank {
            id: BankId::next().ok_or(BankError::TooManyBanks)?,
            initial: initial_controllers(sfz.control()),
            own: instrument_controllers(sfz),
            names_volume: names(sfz, &sounds, ControllerNumber::CHANNEL_VOLUME),
            names_pan: names(sfz, &sounds, ControllerNumber::PAN),
            control: sfz.control().clone(),
            polyphony: sfz.polyphony_limits().to_vec(),
            regions,
            curves,
            sounds,
            samples: self.decoded,
            #[cfg(feature = "std")]
            stream: self.streaming.map(|streaming| streaming.stream),
            #[cfg(feature = "std")]
            whole: self.whole,
            tables: self.tables,
            skipped: self.skipped,
            by_key,
            by_controller,
            switch_keys,
        })
    }
}

/// Loads a [`Bank`] one sound file at a time, to show progress or to give up midway.
///
/// It makes the same bank as [`Bank::new`] and asks your [`SampleSource`] the same things in the
/// same order. It does nothing until you call it. [`run`](Self::run) does the whole load.
///
/// To show progress, call [`step`](Self::step) instead and compare [`files_read`](Self::files_read)
/// with [`files`](Self::files). To give up, drop the loader. Once a step has returned
/// [`ControlFlow::Break`], `run` gives the bank at once. [`into_parts`](Self::into_parts) gives it
/// with the instrument and your source. To keep the source through a drop, lend it: pass a type of
/// yours that borrows it.
///
/// It starts no thread, and blocks only where your source does. It allocates, so it does not belong
/// on the audio thread.
///
/// # Examples
///
/// A source with no files, so both regions are skipped:
///
/// ```
/// use tutti_sfz::{BankLoader, SampleSource, SliceReader};
/// use tutti_sfz_file::{Limits, NoIncludes, Text};
///
/// /// A source with no file: each region that names one is skipped.
/// struct Empty;
///
/// impl SampleSource for Empty {
///     type Reader<'a> = SliceReader<'a>;
///     type Error = std::fmt::Error;
///
///     fn open(&self, _: &Text) -> Result<SliceReader<'_>, Self::Error> {
///         Err(std::fmt::Error)
///     }
/// }
///
/// let text = b"<region> sample=low.wav <region> sample=high.wav";
/// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
/// let mut loader = BankLoader::new(sfz, Empty);
/// assert_eq!(loader.files(), 2);
/// while loader.step()?.is_continue() {
///     println!("{} of {}", loader.files_read(), loader.files());
/// }
/// let bank = loader.run()?;
/// assert_eq!(bank.skipped().len(), 2);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct BankLoader<S: SampleSource> {
    sfz: Sfz,
    samples: S,
    /// `None` once the load has finished or failed.
    loading: Option<Loading>,
    bank: Option<Bank>,
    failed: Option<BankError>,
    files: usize,
    files_read: usize,
}

impl<S: SampleSource> BankLoader<S> {
    /// Creates a loader of the bank of `sfz`, with its files from `samples`.
    ///
    /// Nothing is read yet. See [`BankLoader`] for an example.
    #[must_use]
    pub fn new(sfz: Sfz, samples: S) -> Self {
        let mut files = BTreeSet::new();
        let mut embedded = BTreeSet::new();
        for region in sfz.regions() {
            match &region.source {
                SampleRef::File(path) => {
                    files.insert(path);
                }
                SampleRef::Embedded(name) => {
                    embedded.insert(name);
                }
                _ => {}
            }
        }
        let files = files.len() + embedded.len();
        Self {
            sfz,
            samples,
            loading: Some(Loading::default()),
            bank: None,
            failed: None,
            files,
            files_read: 0,
        }
    }

    /// Returns the number of sound files the instrument names, each `<sample>` it plays included.
    ///
    /// A file that several regions name counts once. See [`BankLoader`] for an example.
    #[must_use]
    pub const fn files(&self) -> usize {
        self.files
    }

    /// Returns how many of the [`files`](Self::files) have been read.
    ///
    /// A file that could not be read or decoded counts too. See [`BankLoader`] for an example.
    #[must_use]
    pub const fn files_read(&self) -> usize {
        self.files_read
    }

    /// Returns how much of the load is done, from 0 to 1, for a progress bar.
    ///
    /// Each of the [`files`](Self::files) counts the same, since a source does not say how long
    /// one is before it is read, and finishing the bank counts as one more. It never goes back,
    /// not even at an error, and is 1 once the bank is loaded.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_sfz::{SampleSource, SliceReader};
    /// # use tutti_sfz_file::{Limits, NoIncludes, Text};
    /// # struct Empty;
    /// # impl SampleSource for Empty {
    /// #     type Reader<'a> = SliceReader<'a>;
    /// #     type Error = std::fmt::Error;
    /// #     fn open(&self, _: &Text) -> Result<SliceReader<'_>, Self::Error> {
    /// #         Err(std::fmt::Error)
    /// #     }
    /// # }
    /// use tutti_sfz::BankLoader;
    ///
    /// let text = b"<region> sample=low.wav <region> sample=high.wav";
    /// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
    /// let mut loader = BankLoader::new(sfz, Empty);
    /// assert_eq!(loader.progress(), 0.0);
    /// while loader.step()?.is_continue() {}
    /// assert_eq!(loader.progress(), 1.0);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn progress(&self) -> f32 {
        if self.bank.is_some() {
            1.0
        } else {
            (self.files_read as f64 / (self.files + 1) as f64) as f32
        }
    }

    /// Does the next part of the load.
    ///
    /// One step reads and decodes at most one file or `<sample>`, and asks for at most one
    /// [wavetable](SampleSource::wavetable). The step that handles the last one also finishes the
    /// bank.
    ///
    /// Returns [`ControlFlow::Break`] once the bank is loaded, and so does every later call. See
    /// [`BankLoader`] for an example.
    ///
    /// # Errors
    ///
    /// Returns a [`BankError`] as [`Bank::new`] does, and every later call returns it again. A file
    /// that cannot be read or decoded is no error: its regions are [skipped](Bank::skipped).
    pub fn step(&mut self) -> Result<ControlFlow<()>, BankError> {
        if let Some(error) = &self.failed {
            return Err(error.clone());
        }
        let Some(loading) = &mut self.loading else {
            return Ok(ControlFlow::Break(()));
        };
        let step = loading.step(&self.sfz, &mut self.samples);
        self.files_read = loading.files_read();
        let done = match step {
            Ok(ControlFlow::Continue(())) => return Ok(ControlFlow::Continue(())),
            Ok(ControlFlow::Break(())) => core::mem::take(loading).finish(&self.sfz),
            Err(error) => Err(error),
        };
        self.loading = None;
        match done {
            Ok(bank) => {
                self.bank = Some(bank);
                Ok(ControlFlow::Break(()))
            }
            Err(error) => {
                self.failed = Some(error.clone());
                Err(error)
            }
        }
    }

    /// Loads all that is left and returns the bank.
    ///
    /// See [`BankLoader`] for an example.
    ///
    /// # Errors
    ///
    /// Returns a [`BankError`] as [`step`](Self::step) does.
    pub fn run(mut self) -> Result<Bank, BankError> {
        loop {
            if self.step()?.is_break()
                && let Some(bank) = self.bank.take()
            {
                return Ok(bank);
            }
        }
    }

    /// Returns the bank, the instrument and the sample source.
    ///
    /// The bank is `None` unless a step has returned [`ControlFlow::Break`]. See [`BankLoader`] for
    /// an example of the loader.
    #[must_use]
    pub fn into_parts(self) -> (Option<Bank>, Sfz, S) {
        (self.bank, self.sfz, self.samples)
    }
}

impl<S: SampleSource> core::fmt::Debug for BankLoader<S> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("BankLoader")
            .field("files", &self.files)
            .field("files_read", &self.files_read)
            .field("loaded", &self.bank.is_some())
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}

/// Hands `read` each controller `region` reads: of a modulation or its depth, a `varNN`, a
/// condition, a crossfade, a trigger or a reversal. A pedal's controller is not among them (as
/// sfizz's used controllers, which keep the pedals' apart).
fn controllers_read(region: &Region, mut read: impl FnMut(SourceNumber)) {
    modulated(&region.modulations, &mut read);
    let conditions = [
        &region.conditions.controllers,
        &region.trigger.on,
        &region.trigger.stop,
        &region.playback.reverse_when,
    ];
    for range in conditions.into_iter().flatten() {
        read(range.number);
    }
    for source in region.variables.iter().flat_map(|v| &v.sources) {
        read(source.number);
    }
    for fade in &region.amplifier.crossfades.controllers {
        read(fade.number);
    }
}

/// Hands `read` each controller of `routes`, their sources and what moves their depths.
fn modulated(routes: &[Modulation], read: &mut impl FnMut(SourceNumber)) {
    for route in routes {
        if let Source::Controller(n) = route.source {
            read(n);
        }
        for by in &route.depth {
            if let DepthSource::Controller(n) = by.source {
                read(n);
            }
        }
    }
}

/// Whether a region of `sfz` that can sound reads controller `number`, which then has no default
/// mapping (as sfizz, which drops the regions with no sample before it looks).
fn names(sfz: &Sfz, sounds: &[Sound], controller: ControllerNumber) -> bool {
    let number = SourceNumber::from(controller);
    let mut named = false;
    for (region, &sound) in sfz.regions().iter().zip(sounds) {
        if sound != Sound::Nothing {
            controllers_read(region, |n| named |= n == number);
        }
    }
    named
}

/// Whether no MIDI message, note or engine gives controller `number` its value: above 137 and
/// not one of ARIA's (`extensions/midi_ccs`).
fn is_instruments_own(number: SourceNumber) -> bool {
    !matches!(number.get(), 0..=137 | 140..=155)
}

/// The instrument's own controllers that `sfz` names, by number.
fn instrument_controllers(sfz: &Sfz) -> Vec<SourceNumber> {
    let mut numbers: Vec<SourceNumber> =
        sfz.control().controllers.iter().map(|c| c.number).collect();
    numbers.extend(
        sfz.metadata()
            .controllers
            .keys()
            .filter_map(|&n| u16::try_from(n).ok())
            .map(SourceNumber::new),
    );
    for effect in sfz.effects() {
        modulated(&effect.modulations, &mut |n| numbers.push(n));
    }
    for region in sfz.regions() {
        controllers_read(region, |n| numbers.push(n));
    }
    numbers.retain(|&n| is_instruments_own(n));
    numbers.sort_unstable();
    numbers.dedup();
    numbers
}

fn initial_controllers(control: &Control) -> Vec<InitialController> {
    let mut out: Vec<InitialController> = control
        .controllers
        .iter()
        .map(|c| InitialController {
            number: c.number,
            value: c.value,
            origin: if c.high_resolution {
                Origin::SetHdcc
            } else {
                Origin::SetCc
            },
        })
        .collect();
    // A controller is its 7-bit value over 127, as `set_ccN` and a received value are, which
    // gives volume and expression theirs. Pan's is no 7-bit value: it is the middle of its
    // law, so an instrument told nothing is centred, and a received 64 is 64/127.
    let defaults = [
        (ControllerNumber::CHANNEL_VOLUME, 100.0 / 127.0),
        (ControllerNumber::PAN, 0.5),
        (ControllerNumber::EXPRESSION, 1.0),
    ];
    for (controller, value) in defaults {
        let number = SourceNumber::from(controller);
        if !out.iter().any(|c| c.number == number) {
            out.push(InitialController {
                number,
                value: Normalized::clamped(value),
                origin: Origin::Default,
            });
        }
    }
    out.sort_by_key(|c| c.number);
    out
}

/// Keeps the sample that `bytes` decodes to, and returns its number.
fn keep(decoded: &mut Vec<Sample>, bytes: &[u8]) -> Result<usize, SkipReason> {
    decode(bytes).map(|sample| {
        decoded.push(sample);
        decoded.len() - 1
    })
}

/// The bytes of the whole file at `path`.
fn whole<S: SampleSource>(samples: &S, path: &Text) -> Result<Vec<u8>, SkipReason> {
    let mut reader = samples.open(path).map_err(|_| SkipReason::Missing)?;
    let mut bytes = Vec::new();
    Read::take(&mut reader, u64::MAX)
        .read_to_end(&mut bytes)
        .map_err(|_| SkipReason::Missing)?;
    Ok(bytes)
}

/// A file's format, by its first bytes.
///
/// A file can have several parts: Ogg streams one after another (RFC 3533 §4, Vorbis I
/// §A.1.1), MP3 files appended to each other, and a FLAC stream whose frames change their
/// format (RFC 9639, appendix C.8). The sample is all of them in their order, where each has
/// the sample rate and channel count of the first; otherwise it is [`SkipReason::PartFormat`].
/// Neither sfz nor any of these states what a sample of such a file is.
fn decode(file: &[u8]) -> Result<Sample, SkipReason> {
    let sample = match file {
        [b'R', b'I', b'F', b'F', ..]
        | [b'R', b'F', b'6', b'4', ..]
        | [b'B', b'W', b'6', b'4', ..] => decode_wav(file),
        [b'F', b'O', b'R', b'M', ..] => decode_aiff(file),
        [b'f', b'L', b'a', b'C', ..] => decode_flac(file),
        [b'O', b'g', b'g', b'S', ..] => decode_ogg(file),
        [b'I', b'D', b'3', ..] | [0xFF, 0xE0..=0xFF, ..] => decode_mp3(file),
        _ => Err(SkipReason::UnknownFormat),
    }?;
    if !(1..=2).contains(&sample.frames.channels()) {
        return Err(SkipReason::Channels);
    }
    if sample.frames.len() == 0 || u32::try_from(sample.frames.len()).is_err() {
        return Err(SkipReason::Length);
    }
    Ok(sample)
}

/// An Ogg file, by the codec the first packet of its first page names (RFC 3533 §6): the FLAC
/// mapping (RFC 9639 §10.1) or a Vorbis identification header (Vorbis I §4.2.1).
fn decode_ogg(file: &[u8]) -> Result<Sample, SkipReason> {
    // A page header is 27 bytes, the last of them the length of the table that follows it.
    let packet = file
        .get(26)
        .and_then(|&segments| file.get(27 + usize::from(segments)..))
        .unwrap_or_default();
    if packet.starts_with(b"\x7FFLAC") {
        decode_flac(file)
    } else if packet.starts_with(b"\x01vorbis") {
        decode_vorbis(file)
    } else {
        Err(SkipReason::UnknownFormat)
    }
}

/// Why a whole load refuses a file that starts with `start`, with no `decode-*` feature on.
#[cfg(all(
    feature = "std",
    not(any(
        feature = "decode-wav",
        feature = "decode-aiff",
        feature = "decode-flac",
        feature = "decode-vorbis",
        feature = "decode-mp3"
    ))
))]
pub(crate) fn refusal(start: &[u8]) -> SkipReason {
    decode(start).err().unwrap_or(SkipReason::CodecDisabled)
}

/// A decoded file with no root key or loop of its own.
fn plain(audio: AnyAudioBuf) -> Result<Sample, SkipReason> {
    let (frames, rate) = match audio {
        // A FLAC file of 4 to 8 bits (RFC 9639 §9.1.4) or an AIFF file of up to 8.
        AnyAudioBuf::I8(a) => (
            Frames::I16(Stored::whole(
                PlanesBuf::from_planes(a.as_planes()).map(|s| s.convert_to()),
            )),
            a.spec().sample_rate,
        ),
        AnyAudioBuf::U8(a) => (
            Frames::I16(Stored::whole(
                PlanesBuf::from_planes(a.as_planes()).map(|s| s.convert_to()),
            )),
            a.spec().sample_rate,
        ),
        AnyAudioBuf::I16(a) => (
            Frames::I16(Stored::whole(PlanesBuf::from_planes(a.as_planes()))),
            a.spec().sample_rate,
        ),
        AnyAudioBuf::I24(a) => (
            Frames::I24(Stored::whole(PlanesBuf::from_planes(a.as_planes()))),
            a.spec().sample_rate,
        ),
        AnyAudioBuf::I32(a) => (
            Frames::I32(Stored::whole(PlanesBuf::from_planes(a.as_planes()))),
            a.spec().sample_rate,
        ),
        AnyAudioBuf::F32(a) => (
            Frames::F32(Stored::whole(PlanesBuf::from_planes(a.as_planes()))),
            a.spec().sample_rate,
        ),
        AnyAudioBuf::F64(a) => (
            Frames::F32(Stored::whole(
                PlanesBuf::from_planes(a.as_planes()).map(|s| s.convert_to()),
            )),
            a.spec().sample_rate,
        ),
        _ => return Err(SkipReason::Decode),
    };
    Ok(Sample {
        frames,
        sample_rate: rate,
        stated: Stated::default(),
        #[cfg(feature = "std")]
        paged: None,
    })
}

/// Whether `chunks`, a file's in its order, have one by which a wavetable editor marks its
/// files, with as much of it as sfizz asks for (`extractClmWavetable`, `extractSurgeWavetable`
/// and `extractUheWavetable` in its `FileMetadata.cpp`): `clm ` of 16 bytes whose bytes 3 to 6
/// are the cycle length in decimal, `srge` or else `srgo` of 8, or `uhWT` of 12. The first
/// chunk of an identifier counts. sfizz asks the same of a WAV and of an AIFF file: the byte
/// order of the container is that of the chunks' sizes, and the editor's own numbers are
/// little-endian in both, none of which decides the mark.
#[cfg(any(
    feature = "decode-wav",
    feature = "decode-aiff",
    feature = "decode-flac"
))]
fn has_wavetable_mark(chunks: &[([u8; 4], &[u8])]) -> bool {
    let first = |id: &[u8; 4]| chunks.iter().find(|c| c.0 == *id).map(|c| c.1);
    let clm = first(b"clm ")
        .and_then(|c| c.first_chunk::<16>())
        .and_then(|c| core::str::from_utf8(&c[3..7]).ok())
        .is_some_and(|length| length.trim_ascii().parse::<u32>().is_ok());
    let surge = first(b"srge")
        .or_else(|| first(b"srgo"))
        .is_some_and(|c| c.len() >= 8);
    let uhe = first(b"uhWT").is_some_and(|c| c.len() >= 12);
    clm || surge || uhe
}

/// Whether a WAV file is marked as a wavetable ([`has_wavetable_mark`]), a chunk past the size
/// the header states counting too; an incomplete chunk ends the search.
#[cfg(any(feature = "decode-wav", feature = "decode-flac"))]
fn is_wav_wavetable(file: &[u8]) -> bool {
    let Ok(chunks) = tutti_wav::chunks(file) else {
        return false;
    };
    let chunks: Vec<_> = chunks
        .map_while(Result::ok)
        .map(|c| (c.id, c.contents))
        .collect();
    has_wavetable_mark(&chunks)
}

/// Whether an AIFF or AIFF-C file is marked as a wavetable, its chunks read as
/// [`is_wav_wavetable`] reads a WAV file's.
#[cfg(feature = "decode-aiff")]
pub(crate) fn is_aiff_wavetable(file: &[u8]) -> bool {
    let Ok(chunks) = tutti_aiff::chunks(file) else {
        return false;
    };
    let chunks: Vec<_> = chunks
        .map_while(Result::ok)
        .map(|c| (c.id, c.contents))
        .collect();
    has_wavetable_mark(&chunks)
}

/// What a WAV file states besides its samples: the root key and the first loop of its `smpl`
/// chunk, and whether it is a wavetable.
#[cfg(any(feature = "decode-wav", feature = "decode-flac"))]
pub(crate) fn wav_instrument(stated: &mut Stated, file: &[u8]) {
    stated.wavetable = is_wav_wavetable(file);
    // A faulty `smpl` chunk leaves the samples good.
    if let Ok(Some(instrument)) = tutti_wav::Instrument::parse(file) {
        stated.root = instrument.base_note;
        stated.looped = instrument.loops.first().map(|l| FileLoop {
            start: l.frames.start.get(),
            end: l.frames.end.get(),
        });
    }
}

/// The root key and the sustain loop of an AIFF file, where its `INST` chunk states them.
#[cfg(any(feature = "decode-aiff", feature = "decode-flac"))]
pub(crate) fn aiff_instrument(stated: &mut Stated, file: &[u8]) {
    if let Ok(Some(instrument)) = tutti_aiff::Instrument::parse(file) {
        stated.root = instrument.base_note;
        stated.looped = instrument.sustain_loop.map(|l| FileLoop {
            start: l.frames.start.get(),
            end: l.frames.end.get(),
        });
    }
}

#[cfg(feature = "decode-wav")]
fn decode_wav(file: &[u8]) -> Result<Sample, SkipReason> {
    let mut sample = plain(tutti_wav::decode(file).map_err(|_| SkipReason::Decode)?)?;
    wav_instrument(&mut sample.stated, file);
    Ok(sample)
}

#[cfg(feature = "decode-aiff")]
fn decode_aiff(file: &[u8]) -> Result<Sample, SkipReason> {
    let mut sample = plain(tutti_aiff::decode(file).map_err(|_| SkipReason::Decode)?)?;
    aiff_instrument(&mut sample.stated, file);
    sample.stated.wavetable = is_aiff_wavetable(file);
    Ok(sample)
}

#[cfg(feature = "decode-flac")]
fn decode_flac(file: &[u8]) -> Result<Sample, SkipReason> {
    let mut sample = plain(crate::parts::flac(file)?)?;
    let blocks = tutti_flac::Decoder::new(tutti_flac::SliceReader::new(file))
        .and_then(|mut decoder| decoder.application_blocks());
    flac_instrument(&mut sample.stated, blocks);
    Ok(sample)
}

/// The root key and the loop of the file that the FLAC file with `blocks` was made from.
#[cfg(feature = "decode-flac")]
pub(crate) fn flac_instrument(
    stated: &mut Stated,
    blocks: Result<Vec<tutti_flac::ApplicationBlock>, tutti_flac::DecodeError>,
) {
    // A faulty metadata block leaves the samples good.
    let blocks = blocks.unwrap_or_default();
    if let Some(wav) = foreign_file(&blocks, *b"riff", b"data", u32::to_le_bytes) {
        wav_instrument(stated, &wav);
    } else if let Some(aiff) = foreign_file(&blocks, *b"aiff", b"SSND", u32::to_be_bytes) {
        aiff_instrument(stated, &aiff);
    }
}

/// The file a FLAC file was made from, without its samples: what `flac --keep-foreign-metadata`
/// keeps in APPLICATION blocks (RFC 9639 §8.4) of one `id`, the first block holding the start of
/// the file and each other block a chunk. The size in bytes 4..8 is made that of what is left.
/// `None` where no block has the `id`: the file states no root key and no loop.
#[cfg(feature = "decode-flac")]
fn foreign_file(
    blocks: &[tutti_flac::ApplicationBlock],
    id: [u8; 4],
    samples: &[u8],
    size: fn(u32) -> [u8; 4],
) -> Option<Vec<u8>> {
    let file: Vec<u8> = blocks
        .iter()
        .filter(|block| block.id == id && !block.data.starts_with(samples))
        .flat_map(|block| block.data.iter().copied())
        .collect();
    let mut file = Some(file).filter(|file| !file.is_empty())?;
    // An RF64 file states its size elsewhere.
    if file.starts_with(b"RIFF") || file.starts_with(b"FORM") {
        let len = u32::try_from(file.len().checked_sub(8)?).ok()?;
        file.get_mut(4..8)?.copy_from_slice(&size(len));
    }
    Some(file)
}

#[cfg(feature = "decode-vorbis")]
fn decode_vorbis(file: &[u8]) -> Result<Sample, SkipReason> {
    plain(crate::parts::vorbis(file)?)
}

#[cfg(feature = "decode-mp3")]
fn decode_mp3(file: &[u8]) -> Result<Sample, SkipReason> {
    plain(crate::parts::mp3(file)?)
}

#[cfg(not(feature = "decode-wav"))]
fn decode_wav(_: &[u8]) -> Result<Sample, SkipReason> {
    disabled().and_then(plain)
}

#[cfg(not(feature = "decode-aiff"))]
fn decode_aiff(_: &[u8]) -> Result<Sample, SkipReason> {
    disabled().and_then(plain)
}

#[cfg(not(feature = "decode-flac"))]
fn decode_flac(_: &[u8]) -> Result<Sample, SkipReason> {
    disabled().and_then(plain)
}

#[cfg(not(feature = "decode-vorbis"))]
fn decode_vorbis(_: &[u8]) -> Result<Sample, SkipReason> {
    disabled().and_then(plain)
}

#[cfg(not(feature = "decode-mp3"))]
fn decode_mp3(_: &[u8]) -> Result<Sample, SkipReason> {
    disabled().and_then(plain)
}

/// What a format with its feature off decodes to.
#[cfg(not(all(
    feature = "decode-wav",
    feature = "decode-aiff",
    feature = "decode-flac",
    feature = "decode-vorbis",
    feature = "decode-mp3"
)))]
fn disabled() -> Result<AnyAudioBuf, SkipReason> {
    Err(SkipReason::CodecDisabled)
}
