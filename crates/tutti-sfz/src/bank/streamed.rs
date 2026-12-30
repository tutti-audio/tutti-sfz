//! A streamed load: the starts of the samples stay in memory, and the rest is read from the
//! sample source while the instrument plays.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use core::ops::Range;

use tutti_audio_file::io::{Read, Seek, SeekFrom};
use tutti_audio_paging::{AnyPage, PagedSample, SampleId, StreamSettings};
use tutti_sfz_file::{Region, SampleRef, Sfz, Text};
use tutti_units::{SampleRate, Samples};

use super::{Bank, BankLoader, Sample, SampleSource, SkipReason};
use crate::file::SampleFile;
use crate::file_error::SampleFileError;
use crate::resident;

/// A reader of a sound file that any thread may own.
pub trait ReadSeek: Read + Seek + Send {}

impl<T: Read + Seek + Send + ?Sized> ReadSeek for T {}

/// Why a recording of a streamed bank is kept whole in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WholeReason {
    /// A region reads it as a wave.
    Wavetable,
    /// It is a `<sample>` of the instrument's own text.
    Embedded,
    /// A region says `hint_ram_based=1`.
    RamHint,
    /// What paging would leave out of it is no longer than one page.
    Short,
    /// The file is not read a span at a time: it has several parts, or its bytes do not bear out
    /// the length it states.
    NotPaged,
    /// It was read before [`streamed`](crate::BankLoader::streamed) was called.
    ReadFirst,
}

/// A recording of a streamed bank that is whole in memory, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Whole {
    /// The file, or the name of the `<sample>`.
    pub path: Text,
    /// Why.
    pub reason: WholeReason,
}

/// Why [`Bank::open_sample`] gives no file.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OpenSampleError {
    /// The bank has no paged sample of that number: it is another bank's, or the sample is whole.
    #[error("the bank pages no such sample")]
    NotPaged,
    /// The sample source did not open the file.
    #[error("the sample source did not open the file")]
    Source(#[source] Box<dyn core::error::Error + Send + Sync>),
    /// The file is not the one that was loaded: its length in bytes, rate, channels, format or
    /// frames differ.
    #[error("the file is not the one that was loaded")]
    Changed,
    /// The file could not be read as a sample file.
    #[error(transparent)]
    File(#[from] SampleFileError),
}

/// The sample source of a streamed bank, whatever its type.
trait Reopen: Send + Sync {
    fn reopen(
        &self,
        path: &Text,
    ) -> Result<Box<dyn ReadSeek>, Box<dyn core::error::Error + Send + Sync>>;
}

struct Source<S>(S);

impl<S, R> Reopen for Source<S>
where
    S: for<'a> SampleSource<Reader<'a> = R> + Send + Sync + 'static,
    S::Error: Send + Sync + 'static,
    R: Read + Seek + Send + 'static,
{
    fn reopen(
        &self,
        path: &Text,
    ) -> Result<Box<dyn ReadSeek>, Box<dyn core::error::Error + Send + Sync>> {
        match self.0.open(path) {
            Ok(reader) => Ok(Box::new(reader)),
            Err(error) => Err(Box::new(error)),
        }
    }
}

/// How a bank is streamed.
#[derive(Clone)]
pub(super) struct Stream {
    settings: StreamSettings,
    source: Arc<dyn Reopen>,
}

impl fmt::Debug for Stream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Stream")
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

/// What a sample that is paged keeps for its feeder.
#[derive(Debug, Clone)]
pub(super) struct Paged {
    path: Text,
    /// The bytes of the file.
    file_len: u64,
    /// The frames in memory.
    resident: Vec<Range<Samples>>,
}

/// A streamed load under way.
pub(super) struct StreamLoad {
    pub(super) stream: Stream,
    /// The regions that play each file, by number.
    users: BTreeMap<Text, Vec<usize>>,
}

/// The bytes of the file in `reader`, which is left at its start.
fn length(reader: &mut (impl Read + Seek)) -> Option<u64> {
    let len = reader.seek(SeekFrom::End(0)).ok()?;
    reader.seek(SeekFrom::Start(0)).ok()?;
    Some(len)
}

/// The frames of a page of `file`.
fn page_frames<R: Read + Seek>(file: &SampleFile<R>) -> Option<usize> {
    AnyPage::shape(file.format(), file.frames(), file.channels())
        .ok()
        .map(|shape| shape.page_frames().get())
}

/// The resident part of the file in `reader`, which `regions` play; or why all of it is to be in
/// memory.
fn resident_part<'a, R: Read + Seek>(
    mut reader: R,
    path: &Text,
    regions: impl Iterator<Item = &'a Region> + Clone,
    settings: StreamSettings,
) -> Result<Sample, WholeReason> {
    let file_len = length(&mut reader).ok_or(WholeReason::NotPaged)?;
    let mut file = SampleFile::open(reader).map_err(|_| WholeReason::NotPaged)?;
    let stated = file.stated();
    if regions
        .clone()
        .any(|r| r.oscillator.enabled.unwrap_or(stated.wavetable))
    {
        return Err(WholeReason::Wavetable);
    }
    if regions.clone().any(|r| r.playback.ram_based) {
        return Err(WholeReason::RamHint);
    }
    let shape = resident::Shape {
        length: file.frames().get(),
        rate: file.sample_rate(),
        root: stated.root,
        looped: stated.looped,
        page: page_frames(&file).ok_or(WholeReason::NotPaged)?,
    };
    let spans = resident::spans(shape, regions, settings.lead);
    let kept: usize = spans.iter().map(Range::len).sum();
    if shape.length - kept <= shape.page {
        return Err(WholeReason::Short);
    }
    let frames = file.resident(&spans).map_err(|_| WholeReason::NotPaged)?;
    let resident = frames.spans();
    Ok(Sample {
        frames,
        sample_rate: shape.rate,
        stated,
        paged: Some(Paged {
            path: path.clone(),
            file_len,
            resident,
        }),
    })
}

impl StreamLoad {
    pub(super) fn new(sfz: &Sfz, stream: Stream) -> Self {
        let mut users: BTreeMap<Text, Vec<usize>> = BTreeMap::new();
        for (i, region) in sfz.regions().iter().enumerate() {
            if let SampleRef::File(path) = &region.source {
                users.entry(path.clone()).or_default().push(i);
            }
        }
        Self { stream, users }
    }

    /// The sample of the file at `path`, and why it is whole where it is.
    pub(super) fn sample<S: SampleSource>(
        &self,
        sfz: &Sfz,
        samples: &S,
        path: &Text,
    ) -> Result<(Sample, Option<WholeReason>), SkipReason> {
        let reader = samples.open(path).map_err(|_| SkipReason::Missing)?;
        let users = self.users.get(path).map_or(&[][..], Vec::as_slice);
        let regions = users.iter().filter_map(|&i| sfz.regions().get(i));
        match resident_part(reader, path, regions, self.stream.settings) {
            Ok(sample) => Ok((sample, None)),
            // The whole load says why a file cannot be played at all.
            Err(reason) => {
                let bytes = super::whole(samples, path)?;
                Ok((super::decode(&bytes)?, Some(reason)))
            }
        }
    }
}

impl<S: SampleSource> BankLoader<S> {
    /// Makes this a streamed load: only the start of each recording is kept in memory.
    ///
    /// *Streaming* reads the rest from your source while the note plays, so large instruments need
    /// little memory. As much of each start is kept as a note can need within `settings.lead`. The
    /// bank keeps a clone of your source, and [`into_parts`](Self::into_parts) still gives yours
    /// back. Wrap a costly one in an [`Arc`].
    ///
    /// Call it before the first [`step`](Self::step): a file read earlier stays whole, and
    /// [`Bank::whole`] lists it. A recording
    /// that cannot be read in pieces, or that would save nothing, is also kept whole
    /// ([`Bank::whole`]).
    ///
    /// # Which frames stay in memory
    ///
    /// Each recording keeps what a note can need within [`StreamSettings::lead`] of its start, over
    /// every region that plays it:
    ///
    /// - from every frame a note can start at, at the highest pitch the text can raise it to, up to
    ///   two octaves,
    /// - a loop no longer than one page (the block of frames loaded at a time),
    /// - and what follows the end of a loop that a release leaves.
    ///
    /// A pitch beyond what the text states, from your tuning or a wider bend range set by MIDI,
    /// gets through that start sooner.
    ///
    /// # Feeding the voices
    ///
    /// A voice reads the frames in memory and those in its [`Window`](crate::Window), a fixed set
    /// of page slots of its own. After each block, ask where the voice is
    /// ([`Voice::playhead`](crate::Voice::playhead)) and what it reads next
    /// ([`SincTables::upcoming`](crate::SincTables::upcoming)). A `WindowPlanner` of
    /// `tutti-audio-paging` says which pages those are. Load them off the audio thread and hand them
    /// over between blocks.
    ///
    /// A frame that is not there in time is *late*. The voice slides to silence, keeps its time,
    /// fades back in, and counts it ([`Voice::missing`](crate::Voice::missing)).
    ///
    /// # Examples
    ///
    /// Loading one page by hand:
    ///
    /// ```
    /// # #[cfg(feature = "decode-wav")]
    /// # mod example {
    /// # use std::io::Cursor;
    /// # use tutti_buffers::AudioBuf;
    /// # use tutti_sfz::{Bank, SampleSource};
    /// # use tutti_sfz_file::{Limits, NoIncludes, Text};
    /// # use tutti_units::SampleRate;
    /// #
    /// # // A source with one recording, `C4.wav`, made in memory. Yours opens a file.
    /// # #[derive(Clone)]
    /// # struct Files(Vec<u8>);
    /// #
    /// # impl SampleSource for Files {
    /// #     type Reader<'a> = Cursor<Vec<u8>>;
    /// #     type Error = std::fmt::Error;
    /// #
    /// #     fn open(&self, path: &Text) -> Result<Cursor<Vec<u8>>, Self::Error> {
    /// #         if path.as_bytes() == b"C4.wav" {
    /// #             Ok(Cursor::new(self.0.clone()))
    /// #         } else {
    /// #             Err(std::fmt::Error)
    /// #         }
    /// #     }
    /// # }
    /// #
    /// # // A mono 16-bit WAV file of `frames` frames at 48 kHz.
    /// # fn wav(frames: usize) -> Vec<u8> {
    /// #     let samples = vec![1000_i16; frames];
    /// #     tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &samples)).unwrap()
    /// # }
    /// #
    /// # use tutti_audio_paging::{AnyPage, WindowPlanner, WindowStep};
    /// # use tutti_sfz::{BankLoader, SampleId, StreamSettings, Window};
    /// # use tutti_units::Samples;
    /// # pub fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let text = b"<region> sample=C4.wav";
    /// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
    /// // Over four seconds of sound: 200,000 frames, or 400,000 bytes.
    /// let bank = BankLoader::new(sfz, Files(wav(200_000)))
    ///     .streamed(StreamSettings::default())
    ///     .run()?;
    /// assert!(bank.whole().is_empty()); // it is paged
    /// assert!(bank.resident_bytes() < 100_000);
    ///
    /// // The recordings are numbered from 0.
    /// let sample = SampleId { instrument: bank.instrument(), sample: 0 };
    /// assert_eq!(bank.sample_path(sample).map(Text::as_bytes), Some(&b"C4.wav"[..]));
    ///
    /// // On a thread that may block: ask for the page that holds frame 100,000.
    /// let paged = bank.paged_sample(sample).ok_or("not paged")?;
    /// let mut file = bank.open_sample(sample)?;
    /// let mut window = Window::new(); // one for each voice
    /// let mut planner = WindowPlanner::new();
    /// let mut plan = planner.plan();
    /// plan.want(&paged, &[Samples::new(100_000)..Samples::new(100_001)])?;
    /// let WindowStep::Load(loading) = plan.step() else { panic!("a page to load") };
    ///
    /// // Read it from the file and hand it to the voice's window.
    /// let start = loading.frames().start;
    /// let page = AnyPage::new(file.format()).ok_or("no page of this format")?;
    /// let mut filling = loading.fill(page).map_err(|_| "a page of another shape")?;
    /// let frames = file.fill(start, &mut filling)?;
    /// assert!(frames.get() > 0);
    /// let answer = window.install(filling.send());
    /// planner.answered(answer).map_err(|_| "not this planner's")?;
    /// # Ok(())
    /// # }
    /// # }
    /// # fn main() {
    /// #     #[cfg(feature = "decode-wav")]
    /// #     example::main().unwrap();
    /// # }
    /// ```
    #[must_use]
    pub fn streamed<R>(mut self, settings: StreamSettings) -> Self
    where
        S: Clone + Send + Sync + 'static,
        S: for<'a> SampleSource<Reader<'a> = R>,
        S::Error: Send + Sync + 'static,
        R: Read + Seek + Send + 'static,
    {
        let stream = Stream {
            settings,
            source: Arc::new(Source(self.samples.clone())),
        };
        if let Some(loading) = &mut self.loading {
            if loading.streaming.is_none() {
                loading.list_read_whole();
            }
            loading.streaming = Some(StreamLoad::new(&self.sfz, stream));
        }
        self
    }
}

impl Bank {
    /// Returns how the bank is streamed, or `None` for one loaded whole.
    #[must_use]
    pub fn stream_settings(&self) -> Option<StreamSettings> {
        self.stream.as_ref().map(|stream| stream.settings)
    }

    /// Returns the recordings of a streamed bank that are whole in memory, and why.
    ///
    /// It is empty for a bank loaded whole, which pages nothing.
    #[must_use]
    pub fn whole(&self) -> &[Whole] {
        &self.whole
    }

    fn paged(&self, sample: SampleId) -> Option<(&Sample, &Paged)> {
        if sample.instrument != self.instrument() {
            return None;
        }
        let kept = self.samples.get(sample.sample as usize)?;
        Some((kept, kept.paged.as_ref()?))
    }

    /// Returns what a planner needs to know of `sample`: the shape of its pages and what is in
    /// memory.
    ///
    /// Returns `None` for another bank's sample and for one kept whole. See
    /// [`BankLoader::streamed`](BankLoader#method.streamed) for an example.
    #[must_use]
    pub fn paged_sample(&self, sample: SampleId) -> Option<PagedSample<'_>> {
        let (kept, paged) = self.paged(sample)?;
        let shape = AnyPage::shape(
            kept.frames.format(),
            Samples::new(kept.frames.len()),
            kept.frames.channel_count(),
        )
        .ok()?;
        Some(PagedSample {
            sample,
            shape,
            resident: &paged.resident,
        })
    }

    /// Returns the path of the file of `sample`.
    ///
    /// Returns `None` where [`paged_sample`](Self::paged_sample) does. See
    /// [`BankLoader::streamed`](BankLoader#method.streamed) for an example.
    #[must_use]
    pub fn sample_path(&self, sample: SampleId) -> Option<&Text> {
        self.paged(sample).map(|(_, paged)| &paged.path)
    }

    /// Opens the file of `sample` again, to read its pages.
    ///
    /// It blocks on your source and takes no lock of the bank's, so several threads can read at
    /// once. See [`BankLoader::streamed`](BankLoader#method.streamed) for an example.
    ///
    /// The file is compared with the one loaded by its length, rate, channels, format and frame
    /// count. Other content that matches in all of these is not noticed.
    ///
    /// # Errors
    ///
    /// Returns [`OpenSampleError`] if there is no such paged sample, the file cannot be opened or
    /// read, or it is not the one loaded.
    pub fn open_sample(
        &self,
        sample: SampleId,
    ) -> Result<SampleFile<Box<dyn ReadSeek>>, OpenSampleError> {
        let (Some((kept, paged)), Some(stream)) = (self.paged(sample), &self.stream) else {
            return Err(OpenSampleError::NotPaged);
        };
        let mut reader = stream
            .source
            .reopen(&paged.path)
            .map_err(OpenSampleError::Source)?;
        let file_len = length(&mut reader).ok_or(OpenSampleError::Changed)?;
        if file_len != paged.file_len {
            return Err(OpenSampleError::Changed);
        }
        let file = SampleFile::open(reader)?;
        let same: (SampleRate, usize, usize, _) = (
            file.sample_rate(),
            file.channels().count(),
            file.frames().get(),
            file.format(),
        );
        let loaded = (
            kept.sample_rate,
            kept.frames.channels(),
            kept.frames.len(),
            kept.frames.format(),
        );
        if same != loaded {
            return Err(OpenSampleError::Changed);
        }
        Ok(file)
    }
}
