//! A streamed load: the starts of the samples stay in memory, and the rest is read from the
//! sample source while the instrument plays.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use core::ops::Range;

use tutti_audio_file::io::{Read, Seek, SeekFrom};
use tutti_dsp_paging::{AnyPage, PagedSample, SampleId};
use tutti_sfz_file::{Region, SampleRef, Sfz, Text};
use tutti_units::{SampleRate, Samples};

use super::{Bank, BankLoader, Loading, Sample, SampleSource, SkipReason};
use crate::file::{SampleFile, SampleFileError};
use crate::resident;
use crate::stream::StreamSettings;

/// A reader of a sample file that any thread may have.
pub trait ReadSeek: Read + Seek + Send {}

impl<T: Read + Seek + Send + ?Sized> ReadSeek for T {}

/// Why a sample is in memory whole in a streamed bank.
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
}

/// A sample of a streamed bank that is in memory whole, and why.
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
    /// Makes this a streamed load: the start of each sample stays in memory, as much as a note
    /// can need in `settings.lead`, and the bank keeps the sample source to read the rest from
    /// while it plays ([`Bank::open_sample`]). A sample that cannot be paged, and one that paging
    /// would save nothing of, is loaded whole ([`Bank::whole`]).
    ///
    /// The bank has a clone of the source, which [`into_parts`](Self::into_parts) still hands
    /// back; wrap a costly one in an [`Arc`]. Call it before the first step: a file read before
    /// it stays whole.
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
        if let Some(Loading { streaming, .. }) = &mut self.loading {
            *streaming = Some(StreamLoad::new(&self.sfz, stream));
        }
        self
    }
}

impl Bank {
    /// Returns the number that tells this bank from every other, which its samples are named by
    /// in a [`SampleId`].
    #[must_use]
    pub fn instrument(&self) -> u64 {
        self.id.0 as u64
    }

    /// Returns how the bank is streamed, `None` for one that was loaded whole.
    #[must_use]
    pub fn stream_settings(&self) -> Option<StreamSettings> {
        self.stream.as_ref().map(|stream| stream.settings)
    }

    /// Returns the samples of a streamed bank that are in memory whole, and why. It is empty for a
    /// bank that was loaded whole, which pages nothing.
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

    /// Returns what a planner of pages needs of `sample`: the shape of its pages and the frames
    /// in memory. `None` for another bank's sample, and for one that is whole.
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

    /// Returns the path of the file of `sample`, `None` as
    /// [`paged_sample`](Self::paged_sample) does.
    #[must_use]
    pub fn sample_path(&self, sample: SampleId) -> Option<&Text> {
        self.paged(sample).map(|(_, paged)| &paged.path)
    }

    /// Opens the file of `sample` again, for reading its pages. It blocks on the sample source
    /// and takes no lock of the bank's, so threads can read at once.
    ///
    /// Another content of the same length, rate, channels, format and frames is not told from
    /// the file that was loaded.
    ///
    /// # Errors
    ///
    /// [`OpenSampleError`].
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
