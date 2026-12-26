//! An instrument's regions and its decoded samples.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::ops::ControlFlow;
use core::sync::atomic::{AtomicUsize, Ordering};
use tutti_dsp_oscillator::OscillatorWave;
use tutti_dsp_synthesis::Wavetable;

use tutti_audio_file::io::{Read, Seek};
use tutti_buffers::{AnyAudioBuf, PlanesBuf, Sample as _};
use tutti_dsp_paging::SampleId;
use tutti_sfz_file::{
    Control, CurveIndex, DepthSource, Generator, Modulation, PolyphonyLimit, Region, RegionIndex,
    SampleRef, Sfz, Source, SourceNumber, Text,
};
use tutti_units::{Normalized, SampleRate};

use crate::filter::MAX_BANDS;
use crate::frames::{Frames, Stored};
use crate::modulation;
use crate::voice;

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
mod streamed;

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
pub use streamed::{OpenSampleError, ReadSeek, Whole, WholeReason};

/// Where a bank has its sample files from. The caller owns every file and search path.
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

    /// The table that a region plays in place of the file at `path`, or of the `<sample>` of
    /// that name, where it reads the file as a wave: with `oscillator=on`, or with `oscillator`
    /// unset where the file carries a wavetable editor's chunk. `cycle` is the whole of the
    /// file's first channel, one cycle of the wave (as sfizz, also where the chunk states a
    /// shorter cycle); a voice reads the table's first waveform. It is asked once for each file.
    ///
    /// A table takes a power of two samples, band-limited at each octave: the caller resamples
    /// the cycle to one and, with `std`, builds it with `Wavetable::new` of `tutti-dsp-synthesis`
    /// (its `fft` feature), or takes levels made ahead with `Wavetable::from_levels`.
    ///
    /// `None`, which is what it answers unless written, leaves the region out
    /// ([`SkipReason::Wavetable`]).
    fn wavetable(&mut self, path: &Text, cycle: &[f32]) -> Option<Arc<Wavetable<f32>>> {
        let _ = (path, cycle);
        None
    }
}

/// Why a region makes no sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SkipReason {
    /// The region names no sample, or the [`SampleSource`] had no file, or it could not be
    /// read.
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

/// A region that cannot sound.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Skipped {
    /// The region.
    pub region: RegionIndex,
    /// Why.
    pub reason: SkipReason,
}

/// Why a bank was refused.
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

/// Where a controller's value before any message comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// `set_ccN`.
    SetCc,
    /// `set_hdccN`.
    SetHdcc,
    /// Not stated: volume 100, pan 64, expression 127 (as sfizz).
    Default,
}

/// What a controller reads before any message.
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

/// An instrument ready to sound: its regions, curves and decoded samples.
///
/// A [`Selector`](crate::Selector) is made for one bank and a [`Voice`](crate::Voice) sounds one.
/// Given another, each refuses the call and counts it, so a caller that swaps banks keeps the old
/// one for its voices until they end, or lets them end at once. Each bank is told apart from
/// every other; a clone is the same bank.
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
    stream: Option<streamed::Stream>,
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
    whole: Vec<streamed::Whole>,
}

impl Bank {
    /// Loads the bank of `sfz`, with each sample file it names asked of `samples` once and
    /// decoded once.
    ///
    /// A region with no file that can be had and decoded is listed in
    /// [`skipped`](Self::skipped) and takes no part: no message starts it. The rest of the
    /// instrument loads.
    ///
    /// This does the whole load in one call. To show progress, or to give up midway, use a
    /// [`BankLoader`], which makes the same bank a file at a time.
    ///
    /// # Errors
    ///
    /// [`BankError::TooManyRegions`] past `u32::MAX` regions, and [`BankError::TooManyBanks`]
    /// once a program has made as many banks as a `usize` counts.
    pub fn new<S: SampleSource>(sfz: &Sfz, samples: &mut S) -> Result<Self, BankError> {
        let mut loading = Loading::default();
        while loading.step(sfz, samples)?.is_continue() {}
        loading.finish(sfz)
    }

    /// The number of regions.
    pub fn len(&self) -> usize {
        self.regions.len()
    }

    /// Whether there is no region.
    pub fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }

    /// The region numbered `index`, `None` where there is none: the index is of another
    /// instrument with more regions.
    pub fn region(&self, index: RegionIndex) -> Option<&Region> {
        self.regions
            .get(usize::from(index))
            .map(|(_, region)| region)
    }

    /// Returns the number that tells this bank from every other, which its samples are named by
    /// in a [`SampleId`].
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

    /// Returns the memory the decoded samples take, in bytes: all of each, or of a streamed bank
    /// the part that stays.
    #[must_use]
    pub fn resident_bytes(&self) -> usize {
        self.samples.iter().map(|s| s.frames.bytes()).sum()
    }

    /// The regions that cannot sound.
    pub fn skipped(&self) -> &[Skipped] {
        &self.skipped
    }

    /// The regions with more equalizer bands than a voice runs: their first [`MAX_BANDS`] sound
    /// and the rest are left out.
    pub fn bands_left_out(&self) -> impl Iterator<Item = RegionIndex> + '_ {
        self.numbered()
            .filter(|(_, region)| region.equalizer.len() > MAX_BANDS)
            .map(|(index, _)| index)
    }

    /// The regions with more generators than a voice runs: flex envelopes past the first
    /// [`MAX_FLEX_ENVELOPES`](crate::MAX_FLEX_ENVELOPES), points past [`MAX_FLEX_POINTS`](crate::MAX_FLEX_POINTS) and LFOs
    /// past [`MAX_LFOS`](crate::MAX_LFOS) are left out.
    pub fn generators_left_out(&self) -> impl Iterator<Item = RegionIndex> + '_ {
        self.numbered()
            .filter(|(_, region)| modulation::left_out(region))
            .map(|(index, _)| index)
    }

    /// How many stereo outputs the instrument uses: one past the highest `output` of a region
    /// that can sound, and 1 where no region states one. A voice given fewer wraps round them
    /// ([`VoiceOutputs`](crate::VoiceOutputs)).
    pub fn outputs(&self) -> usize {
        self.numbered()
            .filter(|&(index, _)| self.sound(index) != Sound::Nothing)
            .map(|(_, region)| usize::from(region.lifecycle.output) + 1)
            .max()
            .unwrap_or(1)
    }

    /// The polyphony limits.
    pub fn polyphony_limits(&self) -> &[PolyphonyLimit] {
        &self.polyphony
    }

    /// What `<control>` sets.
    pub fn control(&self) -> &Control {
        &self.control
    }

    /// The controllers that are the instrument's own, by number: those above 137 that the text
    /// names (`set_ccN`, `label_ccN`, or anything that reads one) and that ARIA does not define
    /// (140 to 155, `extensions/midi_ccs`). No MIDI message carries one; a
    /// [`Selector`](crate::Selector) keeps their values and
    /// [`set_instrument_controller`](crate::Selector::set_instrument_controller) moves them.
    pub fn instrument_controllers(&self) -> &[SourceNumber] {
        &self.own
    }

    /// What a controller reads before any message, one for each controller: every `set_ccN` and
    /// `set_hdccN`, and volume (CC 7), pan (CC 10) and expression (CC 11) where the text sets
    /// none. The caller writes those of 0 to 127 to its channels' state; a
    /// [`Selector`](crate::Selector) takes the rest from here itself.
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
    pub(crate) fn keycenter(&self, index: RegionIndex) -> u8 {
        let root = match self.sound(index) {
            Sound::Sample(n) | Sound::Table { sample: n, .. } => {
                self.sample(n).and_then(|s| s.stated.root)
            }
            _ => None,
        };
        self.region(index)
            .map_or(0, |region| voice::keycenter(region, root))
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
    streaming: Option<streamed::StreamLoad>,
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

    /// Keeps the sample of the file at `path`, and returns its number.
    fn file<S: SampleSource>(
        &mut self,
        sfz: &Sfz,
        samples: &S,
        path: &Text,
    ) -> Result<usize, SkipReason> {
        // Only a streamed load reads the regions of the file here.
        let _ = sfz;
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
            names_volume: names(sfz, &sounds, 7),
            names_pan: names(sfz, &sounds, 10),
            control: sfz.control().clone(),
            polyphony: sfz.polyphony_limits().to_vec(),
            regions,
            curves,
            sounds,
            samples: self.decoded,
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
            stream: self.streaming.map(|streaming| streaming.stream),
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
            whole: self.whole,
            tables: self.tables,
            skipped: self.skipped,
            by_key,
            by_controller,
            switch_keys,
        })
    }
}

/// A [`Bank`] being loaded a sample file at a time: a value that does nothing until the app runs
/// it. It makes the bank [`Bank::new`] makes, asking the [`SampleSource`] the same things in the
/// same order.
///
/// [`run`](Self::run) does all of it. To show progress, or to give up, call
/// [`step`](Self::step) instead, read [`files_read`](Self::files_read) against
/// [`files`](Self::files), and drop the loader to stop. Once a step has answered
/// [`ControlFlow::Break`], `run` gives the bank at once, and
/// [`into_parts`](Self::into_parts) gives it with the instrument and the sample source. Lend the
/// source (a type of yours that borrows it) to keep it through a drop.
///
/// It starts no thread and blocks only in the sample source. It allocates, so it does not belong
/// on the audio thread.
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
    /// Creates a loader of the bank of `sfz`, its sample files had from `samples`. Nothing is
    /// read yet.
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

    /// Returns the number of sample files the instrument names, each `<sample>` it plays among
    /// them: a file that several regions name counts once.
    #[must_use]
    pub const fn files(&self) -> usize {
        self.files
    }

    /// Returns how many of the [`files`](Self::files) have been read. A file that could not be
    /// had or decoded counts too.
    #[must_use]
    pub const fn files_read(&self) -> usize {
        self.files_read
    }

    /// Does one bounded part of the load: reads and decodes at most one sample file or
    /// `<sample>`, and asks for at most one [wavetable](SampleSource::wavetable).
    /// [`ControlFlow::Break`] says the bank is loaded, and every later call says the same. The step
    /// that asks for the last file or table also finishes the bank, so a table can be left to make
    /// when every file is read.
    ///
    /// # Errors
    ///
    /// [`BankError`], as [`Bank::new`] gives it; every later call gives the same error. A file
    /// that cannot be had or decoded is no error: its regions are [skipped](Bank::skipped).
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
    /// # Errors
    ///
    /// [`BankError`], as [`step`](Self::step) gives it.
    pub fn run(mut self) -> Result<Bank, BankError> {
        loop {
            if self.step()?.is_break()
                && let Some(bank) = self.bank.take()
            {
                return Ok(bank);
            }
        }
    }

    /// Returns the bank, `None` unless a step has answered [`ControlFlow::Break`], with the
    /// instrument and the sample source.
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
fn names(sfz: &Sfz, sounds: &[Sound], number: u16) -> bool {
    let number = SourceNumber::new(number);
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
    // CC 10 = 64 is the center, which 64 of 127 scales to by the min-center-max rule of MIDI 2.0.
    for (number, value) in [(7, 100.0 / 127.0), (10, 0.5), (11, 1.0)] {
        let number = SourceNumber::new(number);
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
