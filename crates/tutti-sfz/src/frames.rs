//! [`Frames`]: what a bank keeps of a decoded file, all of it or the spans that stay in memory.

use alloc::vec;
use alloc::vec::Vec;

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
use core::ops::Range;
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
use tutti_buffers::SampleFormat;
use tutti_buffers::{ChannelCount, I24, Planes, PlanesBuf, Sample};
use tutti_dsp_sample::FrameAccess;
use tutti_units::Samples;

/// Frames of a file that follow one another, and where the first of them is.
#[derive(Debug, Clone)]
struct Span<S: Sample> {
    start: usize,
    planes: PlanesBuf<S>,
}

/// The frames of a file that are in memory, in the format the file has them in: a
/// [`FrameAccess`] that answers `None` for the rest.
#[derive(Debug, Clone)]
pub(crate) struct Stored<S: Sample> {
    /// The frames of the whole file.
    length: usize,
    channels: ChannelCount,
    /// In the order of their frames, no two of them touching.
    spans: Vec<Span<S>>,
}

impl<S: Sample> Stored<S> {
    /// All of a file.
    pub(crate) fn whole(planes: PlanesBuf<S>) -> Self {
        Self {
            length: planes.frames().get(),
            channels: planes.channels(),
            spans: vec![Span { start: 0, planes }],
        }
    }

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
    /// The spans of a file of `length` frames, each with where it starts, in order and apart.
    pub(crate) fn resident(
        length: usize,
        channels: ChannelCount,
        spans: impl IntoIterator<Item = (usize, PlanesBuf<S>)>,
    ) -> Self {
        Self {
            length,
            channels,
            spans: spans
                .into_iter()
                .map(|(start, planes)| Span { start, planes })
                .collect(),
        }
    }

    /// The planes of all the file, where all of it is here.
    #[inline]
    pub(crate) fn all(&self) -> Option<Planes<'_, S>> {
        match self.spans.as_slice() {
            [span] if span.planes.frames().get() == self.length => Some(span.planes.as_planes()),
            _ => None,
        }
    }

    /// The span that has `frame`, and where in it.
    #[inline]
    fn span(&self, frame: usize) -> Option<(&Span<S>, usize)> {
        let after = self.spans.partition_point(|span| span.start <= frame);
        let span = self.spans.get(after.checked_sub(1)?)?;
        let at = frame - span.start;
        (at < span.planes.frames().get()).then_some((span, at))
    }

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
    fn ranges(&self) -> impl Iterator<Item = Range<Samples>> {
        self.spans.iter().map(|span| {
            let end = span.start + span.planes.frames().get();
            Samples::new(span.start)..Samples::new(end)
        })
    }

    /// The first channel of the first span, as 32-bit float.
    fn first_channel(&self) -> Vec<f32> {
        self.spans.first().map_or_else(Vec::new, |span| {
            span.planes
                .as_planes()
                .plane(0)
                .iter()
                .map(|&s| s.convert_to())
                .collect()
        })
    }

    fn bytes(&self) -> usize {
        let frames: usize = self.spans.iter().map(|s| s.planes.frames().get()).sum();
        frames * self.channels.count() * size_of::<S>()
    }
}

impl<S: Sample> FrameAccess for Stored<S> {
    type Sample = S;

    #[inline]
    fn frames(&self) -> Samples {
        Samples::new(self.length)
    }

    #[inline]
    fn channels(&self) -> ChannelCount {
        self.channels
    }

    #[inline]
    fn get(&self, channel: usize, frame: usize) -> Option<S> {
        self.frames_from(channel, frame)?.first().copied()
    }

    #[inline]
    fn frames_from(&self, channel: usize, frame: usize) -> Option<&[S]> {
        let (span, at) = self.span(frame)?;
        if channel >= self.channels.count() {
            return None;
        }
        span.planes.as_planes().plane(channel).get(at..)
    }
}

/// The frames a bank keeps of a decoded file.
///
/// Unsigned 8-bit becomes 16-bit, exactly. A 64-bit float becomes 32-bit, rounded. Every other
/// format is kept.
#[derive(Debug, Clone)]
pub(crate) enum Frames {
    I16(Stored<i16>),
    I24(Stored<I24>),
    I32(Stored<i32>),
    F32(Stored<f32>),
}

/// The same thing done with the frames of whichever format.
macro_rules! each {
    ($frames:expr, $stored:ident => $with:expr) => {
        match $frames {
            Frames::I16($stored) => $with,
            Frames::I24($stored) => $with,
            Frames::I32($stored) => $with,
            Frames::F32($stored) => $with,
        }
    };
}

impl Frames {
    pub(crate) fn channels(&self) -> usize {
        self.channel_count().count()
    }

    pub(crate) fn channel_count(&self) -> ChannelCount {
        each!(self, s => s.channels)
    }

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
    pub(crate) fn format(&self) -> SampleFormat {
        match self {
            Self::I16(_) => SampleFormat::I16,
            Self::I24(_) => SampleFormat::I24,
            Self::I32(_) => SampleFormat::I32,
            Self::F32(_) => SampleFormat::F32,
        }
    }

    /// The frames of the whole file.
    pub(crate) fn len(&self) -> usize {
        each!(self, s => s.length)
    }

    /// The first channel of a whole file, as 32-bit float.
    pub(crate) fn first_channel(&self) -> Vec<f32> {
        each!(self, s => s.first_channel())
    }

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
    /// The frames in memory, in order.
    pub(crate) fn spans(&self) -> Vec<Range<Samples>> {
        each!(self, s => s.ranges().collect())
    }

    /// The memory the frames take.
    pub(crate) fn bytes(&self) -> usize {
        each!(self, s => s.bytes())
    }
}
