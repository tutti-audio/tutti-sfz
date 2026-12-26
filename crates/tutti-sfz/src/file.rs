//! [`SampleFile`]: a sample file read a span at a time.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;
use core::ops::Range;

use tutti_audio_file::io::{Read, Seek, SeekFrom};
use tutti_buffers::{ChannelCount, I24, Sample as _, SampleFormat, SignalSpec};
use tutti_dsp_paging::{PageSample, WindowFilling};
use tutti_units::{Frame, SampleRate, Samples};

use crate::SkipReason;

/// The frames to decode at a time.
const BLOCK: usize = 4096;

/// Why a [`SampleFile`] could not be opened or read.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SampleFileError {
    /// The file is one no bank plays.
    #[error("the file cannot be played: {0:?}")]
    Refused(SkipReason),
    /// The file is read whole or not at all: it has several parts, or states no length that its
    /// bytes bear out.
    #[error("the file cannot be read a span at a time")]
    Whole,
    /// The file ends before the last frame it states.
    #[error("the file ends before its last frame")]
    Ended,
    /// Reading or decoding the file failed.
    #[error("reading or decoding the file failed")]
    Read(#[source] Box<dyn core::error::Error + Send + Sync>),
}

fn failed(error: impl core::error::Error + Send + Sync + 'static) -> SampleFileError {
    SampleFileError::Read(Box::new(error))
}

/// The decoder of a file.
enum Codec<R: Read + Seek> {
    #[cfg(feature = "decode-wav")]
    Wav(Box<tutti_wav::Reader<R>>),
    #[cfg(feature = "decode-aiff")]
    Aiff(Box<tutti_aiff::Reader<R>>),
    #[cfg(feature = "decode-flac")]
    Flac(Box<tutti_flac::Decoder<R>>),
    #[cfg(feature = "decode-vorbis")]
    Vorbis(Box<tutti_vorbis::Decoder<R>>),
    #[cfg(feature = "decode-mp3")]
    Mp3(Box<tutti_mp3::Decoder<R>>),
}

/// Interleaved frames in the format a bank keeps the file's in.
enum Kept {
    I16(Vec<i16>),
    I24(Vec<I24>),
    I32(Vec<i32>),
    F32(Vec<f32>),
}

impl Kept {
    /// Nothing, in the format a bank keeps a file of `format` in: unsigned and signed 8-bit
    /// become 16-bit, a 64-bit float 32-bit.
    fn of(format: SampleFormat) -> Result<Self, SampleFileError> {
        Ok(match format {
            SampleFormat::I8 | SampleFormat::U8 | SampleFormat::I16 => Self::I16(Vec::new()),
            SampleFormat::I24 => Self::I24(Vec::new()),
            SampleFormat::I32 => Self::I32(Vec::new()),
            SampleFormat::F32 | SampleFormat::F64 => Self::F32(Vec::new()),
            _ => return Err(SampleFileError::Refused(SkipReason::Decode)),
        })
    }

    fn format(&self) -> SampleFormat {
        match self {
            Self::I16(_) => SampleFormat::I16,
            Self::I24(_) => SampleFormat::I24,
            Self::I32(_) => SampleFormat::I32,
            Self::F32(_) => SampleFormat::F32,
        }
    }

    fn clear(&mut self) {
        match self {
            Self::I16(v) => v.clear(),
            Self::I24(v) => v.clear(),
            Self::I32(v) => v.clear(),
            Self::F32(v) => v.clear(),
        }
    }

    fn push<S: tutti_buffers::Sample>(&mut self, block: &[S]) {
        match self {
            Self::I16(v) => v.extend(block.iter().map(|&s| s.convert_to::<i16>())),
            Self::I24(v) => v.extend(block.iter().map(|&s| s.convert_to::<I24>())),
            Self::I32(v) => v.extend(block.iter().map(|&s| s.convert_to::<i32>())),
            Self::F32(v) => v.extend(block.iter().map(|&s| s.convert_to::<f32>())),
        }
    }
}

/// A sample file of any format a bank decodes, open for reading spans of its frames in the format
/// the bank keeps them in: what reading the whole file gives, a span at a time.
///
/// The bank of a streamed instrument reads the resident part of each sample through one, and a
/// feeder the pages of the rest. Both decode as a whole load does, so a frame has the same bits
/// whichever of them read it.
///
/// Reading allocates, and may block on the reader: it is for a thread that may do both.
pub struct SampleFile<R: Read + Seek> {
    codec: Codec<R>,
    channels: ChannelCount,
    rate: SampleRate,
    frames: usize,
    /// The frames of the last read.
    read: Kept,
}

impl<R: Read + Seek> fmt::Debug for SampleFile<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SampleFile")
            .field("format", &self.read.format())
            .field("channels", &self.channels)
            .field("sample_rate", &self.rate)
            .field("frames", &self.frames)
            .finish_non_exhaustive()
    }
}

impl<R: Read + Seek> SampleFile<R> {
    /// Opens the file in `reader`, which is read as far as its format needs to know its
    /// length.
    ///
    /// # Errors
    ///
    /// [`SampleFileError::Refused`] for a file no bank plays, [`SampleFileError::Whole`] for one
    /// that is not read a span at a time, and [`SampleFileError::Read`] where it cannot be read.
    pub fn open(mut reader: R) -> Result<Self, SampleFileError> {
        // Enough for the first packet of an Ogg stream (RFC 3533 §6).
        let start = read_at(&mut reader, 0, 27 + 255 + 8)?;
        reader.seek(SeekFrom::Start(0)).map_err(failed)?;
        let unknown = SampleFileError::Refused(SkipReason::UnknownFormat);
        match start.as_slice() {
            [b'R', b'I', b'F', b'F', ..]
            | [b'R', b'F', b'6', b'4', ..]
            | [b'B', b'W', b'6', b'4', ..] => Self::wav(reader),
            [b'F', b'O', b'R', b'M', ..] => Self::aiff(reader),
            [b'f', b'L', b'a', b'C', ..] => Self::flac(reader),
            [b'O', b'g', b'g', b'S', ..] => {
                let packet = start
                    .get(26)
                    .and_then(|&segments| start.get(27 + usize::from(segments)..))
                    .unwrap_or_default();
                if packet.starts_with(b"\x7FFLAC") {
                    Self::flac(reader)
                } else if packet.starts_with(b"\x01vorbis") {
                    Self::vorbis(reader)
                } else {
                    Err(unknown)
                }
            }
            [b'I', b'D', b'3', ..] | [0xFF, 0xE0..=0xFF, ..] => Self::mp3(reader),
            _ => Err(unknown),
        }
    }

    fn new(
        codec: Codec<R>,
        spec: SignalSpec,
        format: SampleFormat,
        frames: Option<Frame>,
    ) -> Result<Self, SampleFileError> {
        let refused = SampleFileError::Refused;
        let channels = spec.channels.channels();
        if !(1..=2).contains(&channels.count()) {
            return Err(refused(SkipReason::Channels));
        }
        let frames = frames.ok_or(SampleFileError::Whole)?.get();
        let frames = u32::try_from(frames)
            .ok()
            .filter(|&frames| frames > 0)
            .ok_or(refused(SkipReason::Length))?;
        Ok(Self {
            codec,
            channels,
            rate: spec.sample_rate,
            frames: frames as usize,
            read: Kept::of(format)?,
        })
    }

    #[cfg(feature = "decode-wav")]
    fn wav(reader: R) -> Result<Self, SampleFileError> {
        let decoder = tutti_wav::Reader::new(reader).map_err(failed)?;
        let (spec, format, frames) = (decoder.spec(), decoder.sample_format(), decoder.frames());
        Self::new(Codec::Wav(Box::new(decoder)), spec, format, frames)
    }

    #[cfg(feature = "decode-aiff")]
    fn aiff(reader: R) -> Result<Self, SampleFileError> {
        let decoder = tutti_aiff::Reader::new(reader).map_err(failed)?;
        let (spec, format, frames) = (decoder.spec(), decoder.sample_format(), decoder.frames());
        Self::new(Codec::Aiff(Box::new(decoder)), spec, format, frames)
    }

    #[cfg(feature = "decode-flac")]
    fn flac(reader: R) -> Result<Self, SampleFileError> {
        let mut decoder = tutti_flac::Decoder::new(reader).map_err(failed)?;
        let (spec, format, frames) = (decoder.spec(), decoder.sample_format(), decoder.frames());
        followed(decoder.next_part())?;
        Self::new(Codec::Flac(Box::new(decoder)), spec, format, frames)
    }

    #[cfg(feature = "decode-vorbis")]
    fn vorbis(reader: R) -> Result<Self, SampleFileError> {
        let mut decoder = tutti_vorbis::Decoder::new(reader).map_err(failed)?;
        let (spec, frames) = (decoder.spec(), decoder.frames());
        followed(decoder.next_part())?;
        Self::new(
            Codec::Vorbis(Box::new(decoder)),
            spec,
            SampleFormat::F32,
            frames,
        )
    }

    #[cfg(feature = "decode-mp3")]
    fn mp3(reader: R) -> Result<Self, SampleFileError> {
        let mut decoder = tutti_mp3::Decoder::new(reader).map_err(failed)?;
        let (spec, frames) = (decoder.spec(), decoder.frames());
        followed(decoder.next_part())?;
        Self::new(
            Codec::Mp3(Box::new(decoder)),
            spec,
            SampleFormat::F32,
            frames,
        )
    }

    #[cfg(not(feature = "decode-wav"))]
    fn wav(_: R) -> Result<Self, SampleFileError> {
        Err(SampleFileError::Refused(SkipReason::CodecDisabled))
    }

    #[cfg(not(feature = "decode-aiff"))]
    fn aiff(_: R) -> Result<Self, SampleFileError> {
        Err(SampleFileError::Refused(SkipReason::CodecDisabled))
    }

    #[cfg(not(feature = "decode-flac"))]
    fn flac(_: R) -> Result<Self, SampleFileError> {
        Err(SampleFileError::Refused(SkipReason::CodecDisabled))
    }

    #[cfg(not(feature = "decode-vorbis"))]
    fn vorbis(_: R) -> Result<Self, SampleFileError> {
        Err(SampleFileError::Refused(SkipReason::CodecDisabled))
    }

    #[cfg(not(feature = "decode-mp3"))]
    fn mp3(_: R) -> Result<Self, SampleFileError> {
        Err(SampleFileError::Refused(SkipReason::CodecDisabled))
    }

    /// The format [`fill`](Self::fill) gives frames in: `i16`, [`I24`], `i32` or `f32`.
    #[must_use]
    pub fn format(&self) -> SampleFormat {
        self.read.format()
    }

    /// The channels, one or two.
    #[must_use]
    pub const fn channels(&self) -> ChannelCount {
        self.channels
    }

    /// The sample rate.
    #[must_use]
    pub const fn sample_rate(&self) -> SampleRate {
        self.rate
    }

    /// The frames the file states, at least one.
    #[must_use]
    pub const fn frames(&self) -> Samples {
        Samples::new(self.frames)
    }

    /// Writes the frames from `from` into the planes of `page`, as many as they have room for and
    /// the file has, and returns how many.
    ///
    /// # Errors
    ///
    /// [`SampleFileError::Ended`] where the file has fewer frames than it states,
    /// [`SampleFileError::Refused`] for a page of another format or more channels than the file
    /// has, and as [`open`](Self::open). The page is then to be cancelled.
    pub fn fill(
        &mut self,
        from: Samples,
        page: &mut WindowFilling<'_>,
    ) -> Result<Samples, SampleFileError> {
        fn planes<S: PageSample>(
            read: &[S],
            channels: usize,
            page: &mut WindowFilling<'_>,
        ) -> Result<(), SampleFileError> {
            for channel in 0..channels {
                let plane = page
                    .plane_mut::<S>(channel)
                    .ok_or(SampleFileError::Refused(SkipReason::Channels))?;
                let values = read[channel..].iter().step_by(channels);
                for (to, &value) in plane.iter_mut().zip(values) {
                    *to = value;
                }
            }
            Ok(())
        }
        let room = match self.read.format() {
            SampleFormat::I16 => page.plane_mut::<i16>(0).map(|p| p.len()),
            SampleFormat::I24 => page.plane_mut::<I24>(0).map(|p| p.len()),
            SampleFormat::I32 => page.plane_mut::<i32>(0).map(|p| p.len()),
            _ => page.plane_mut::<f32>(0).map(|p| p.len()),
        };
        let room = room.ok_or(SampleFileError::Refused(SkipReason::Decode))?;
        let from = from.get();
        let count = room.min(self.frames.saturating_sub(from));
        self.read_span(from..from + count)?;
        let channels = self.channels.count();
        match &self.read {
            Kept::I16(v) => planes(v, channels, page),
            Kept::I24(v) => planes(v, channels, page),
            Kept::I32(v) => planes(v, channels, page),
            Kept::F32(v) => planes(v, channels, page),
        }?;
        Ok(Samples::new(count))
    }

    /// Decodes the frames `span`, which the file states, into `self.read`.
    fn read_span(&mut self, span: Range<usize>) -> Result<(), SampleFileError> {
        self.read.clear();
        if span.is_empty() {
            return Ok(());
        }
        self.seek(Frame::new(span.start as u64))?;
        let mut left = span.len();
        while left > 0 {
            let got = self.block(left.min(BLOCK))?;
            if got == 0 {
                return Err(SampleFileError::Ended);
            }
            left -= got;
        }
        Ok(())
    }

    /// Moves the decoder to `to`, unless it is there: a decoder that goes on needs no pre-roll.
    fn seek(&mut self, to: Frame) -> Result<(), SampleFileError> {
        macro_rules! seek {
            ($decoder:ident) => {
                if $decoder.position() != to {
                    $decoder.seek(to).map_err(failed)?;
                }
            };
        }
        match &mut self.codec {
            #[cfg(feature = "decode-wav")]
            Codec::Wav(d) => {
                seek!(d);
                Ok(())
            }
            #[cfg(feature = "decode-aiff")]
            Codec::Aiff(d) => {
                seek!(d);
                Ok(())
            }
            #[cfg(feature = "decode-flac")]
            Codec::Flac(d) => {
                seek!(d);
                Ok(())
            }
            #[cfg(feature = "decode-vorbis")]
            Codec::Vorbis(d) => {
                seek!(d);
                Ok(())
            }
            #[cfg(feature = "decode-mp3")]
            Codec::Mp3(d) => {
                seek!(d);
                Ok(())
            }
        }
    }

    /// Decodes up to `frames` more frames onto `self.read`, and returns how many.
    fn block(&mut self, frames: usize) -> Result<usize, SampleFileError> {
        let channels = self.channels;
        let read = &mut self.read;
        // A block of `$sample` read by `$decoder`, the frames before an error counting.
        macro_rules! block {
            ($decoder:ident, $sample:ty, |$error:ident| $part:expr) => {{
                let mut block = alloc::vec![<$sample>::SILENCE; frames * channels.count()];
                let start = $decoder.position().get();
                let result = $decoder.decode(
                    tutti_buffers::InterleavedMut::new(&mut block, channels)
                        .map_err(|_| SampleFileError::Refused(SkipReason::Decode))?,
                );
                let got = ($decoder.position().get() - start) as usize;
                read.push(&block[..got * channels.count()]);
                match result {
                    Ok(_) => Ok(got),
                    Err($error) => Err($part),
                }
            }};
        }
        #[cfg(any(feature = "decode-wav", feature = "decode-aiff"))]
        // A block of whichever of the listed formats the file has.
        macro_rules! pcm {
            ($decoder:ident, $($format:ident => $sample:ty),+) => {
                match $decoder.sample_format() {
                    $(SampleFormat::$format => {
                        block!($decoder, $sample, |e| failed(e))
                    })+
                    _ => Err(SampleFileError::Refused(SkipReason::Decode)),
                }
            };
        }
        match &mut self.codec {
            #[cfg(feature = "decode-wav")]
            Codec::Wav(d) => {
                pcm!(d, U8 => u8, I16 => i16, I24 => I24, I32 => i32, F32 => f32, F64 => f64)
            }
            #[cfg(feature = "decode-aiff")]
            Codec::Aiff(d) => {
                pcm!(d, I8 => i8, I16 => i16, I24 => I24, I32 => i32, F32 => f32, F64 => f64)
            }
            // A part that ends has another one after it, or one of another format.
            #[cfg(feature = "decode-flac")]
            Codec::Flac(d) => match d.sample_format() {
                SampleFormat::I8 => block!(d, i8, |e| flac_error(e)),
                SampleFormat::I16 => block!(d, i16, |e| flac_error(e)),
                SampleFormat::I24 => block!(d, I24, |e| flac_error(e)),
                _ => block!(d, i32, |e| flac_error(e)),
            },
            #[cfg(feature = "decode-vorbis")]
            Codec::Vorbis(d) => block!(d, f32, |e| failed(e)),
            #[cfg(feature = "decode-mp3")]
            Codec::Mp3(d) => block!(d, f32, |e| failed(e)),
        }
    }
}

/// What a decoder says at its first frame of what follows its first part. Another part, or bytes
/// that are no part, are for the whole load to read or refuse.
#[cfg(any(
    feature = "decode-flac",
    feature = "decode-vorbis",
    feature = "decode-mp3"
))]
fn followed<E>(next: Result<bool, E>) -> Result<(), SampleFileError> {
    match next {
        Ok(false) => Ok(()),
        Ok(true) | Err(_) => Err(SampleFileError::Whole),
    }
}

#[cfg(feature = "decode-flac")]
fn flac_error(error: tutti_flac::DecodeError) -> SampleFileError {
    match error {
        tutti_flac::DecodeError::PartEnd => SampleFileError::Whole,
        error => failed(error),
    }
}

/// The bytes at `at`, `len` of them or those the file has.
fn read_at<R: Read + Seek>(reader: &mut R, at: u64, len: u64) -> Result<Vec<u8>, SampleFileError> {
    reader.seek(SeekFrom::Start(at)).map_err(failed)?;
    let mut bytes = Vec::new();
    Read::take(reader, len)
        .read_to_end(&mut bytes)
        .map_err(failed)?;
    Ok(bytes)
}
