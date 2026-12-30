//! [`SampleFile`] with no `decode-*` feature on: every file is refused, as a whole load refuses
//! it.

use alloc::vec::Vec;
use core::convert::Infallible;
use core::fmt;
use core::marker::PhantomData;
use core::ops::Range;

use tutti_audio_file::io::{Read, Seek};
use tutti_audio_paging::WindowFilling;
use tutti_buffers::{ChannelCount, SampleFormat};
use tutti_units::{SampleRate, Samples};

use crate::bank::Stated;
use crate::file_error::{SampleFileError, failed};
use crate::frames::Frames;

/// A sample file open for reading spans of its frames. With no `decode-*` feature none opens.
pub struct SampleFile<R: Read + Seek> {
    never: Infallible,
    reader: PhantomData<R>,
}

impl<R: Read + Seek> fmt::Debug for SampleFile<R> {
    fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.never {}
    }
}

impl<R: Read + Seek> SampleFile<R> {
    /// Refuses the file in `reader`, of which the start is read to know its format.
    ///
    /// This build has no `decode-*` feature, so it plays no file. See the
    /// [crate page](crate#sound-files) for the features, and [`Bank`](crate::Bank) for an example
    /// of a load, which skips such files.
    ///
    /// # Errors
    ///
    /// [`SampleFileError::Refused`] with the reason a whole load of the file gives, and
    /// [`SampleFileError::Read`] where it cannot be read.
    pub fn open(reader: R) -> Result<Self, SampleFileError> {
        // Enough for the first packet of an Ogg stream (RFC 3533 §6).
        let mut start = Vec::new();
        Read::take(reader, 27 + 255 + 8)
            .read_to_end(&mut start)
            .map_err(failed)?;
        Err(SampleFileError::Refused(crate::bank::refusal(&start)))
    }

    /// The format a bank keeps the file's frames in.
    #[must_use]
    pub fn format(&self) -> SampleFormat {
        match self.never {}
    }

    /// The channels, one or two.
    #[must_use]
    pub const fn channels(&self) -> ChannelCount {
        match self.never {}
    }

    /// The sample rate.
    #[must_use]
    pub const fn sample_rate(&self) -> SampleRate {
        match self.never {}
    }

    /// The frames the file states, at least one.
    #[must_use]
    pub const fn frames(&self) -> Samples {
        match self.never {}
    }

    /// Writes the frames from `from` into the planes of `page`.
    ///
    /// # Errors
    ///
    /// None: no file is open.
    pub fn fill(
        &mut self,
        _: Samples,
        _: &mut WindowFilling<'_>,
    ) -> Result<Samples, SampleFileError> {
        match self.never {}
    }

    pub(crate) const fn stated(&self) -> Stated {
        match self.never {}
    }

    pub(crate) fn resident(&mut self, _: &[Range<usize>]) -> Result<Frames, SampleFileError> {
        match self.never {}
    }
}
