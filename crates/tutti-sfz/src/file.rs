//! [`SampleFile`]: a sample file read a span at a time.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;
use core::ops::Range;

use tutti_audio_file::io::{Read, Seek, SeekFrom};
use tutti_audio_paging::{PageSample, WindowFilling};
use tutti_buffers::{ChannelCount, I24, PlanesBuf, Sample as _, SampleFormat, SignalSpec};
use tutti_units::{Frame, SampleRate, Samples};

use crate::SkipReason;
use crate::bank::Stated;
use crate::file_error::{SampleFileError, failed};
use crate::frames::{Frames, Stored};

/// The frames to decode at a time.
const BLOCK: usize = 4096;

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
    fn from_format(format: SampleFormat) -> Result<Self, SampleFileError> {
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

/// A sound file open for reading a span of frames at a time.
///
/// It gives frames in the format a bank keeps them in. A streamed bank reads the starts of its
/// recordings through one, and you read the rest through one. Both decode as a whole load does, so
/// a frame has the same bits whichever read it.
///
/// Reading allocates and may block, so use it on a thread that may do both. See
/// [`SampleFile::open`] for an example.
pub struct SampleFile<R: Read + Seek> {
    codec: Codec<R>,
    channels: ChannelCount,
    rate: SampleRate,
    frames: usize,
    stated: Stated,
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
    /// Opens the file in `reader`, reading only as far as is needed to learn its length.
    ///
    /// # Errors
    ///
    /// - Returns [`SampleFileError::Refused`] for a file that no bank plays.
    /// - Returns [`SampleFileError::Whole`] for one that cannot be read a span at a time.
    /// - Returns [`SampleFileError::Read`] if it cannot be read.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::io::Cursor;
    /// use tutti_sfz::{SampleFile, SampleFileError, SkipReason};
    ///
    /// let refused = SampleFile::open(Cursor::new(b"not audio".to_vec()));
    /// assert!(matches!(
    ///     refused,
    ///     Err(SampleFileError::Refused(SkipReason::UnknownFormat)),
    /// ));
    /// # #[cfg(feature = "decode-wav")]
    /// # {
    /// # use tutti_buffers::AudioBuf;
    /// # use tutti_units::SampleRate;
    /// # let samples = [0_i16; 480];
    /// # let wav = tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &samples)).unwrap();
    /// // `wav` is a mono 16-bit file of 480 frames at 48 kHz.
    /// let file = SampleFile::open(Cursor::new(wav)).unwrap();
    /// assert_eq!(file.channels().count(), 1);
    /// assert_eq!(file.sample_rate(), SampleRate::HZ_48000);
    /// assert_eq!(file.frames().get(), 480);
    /// # }
    /// ```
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
        stated: Stated,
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
            stated,
            read: Kept::from_format(format)?,
        })
    }

    #[cfg(feature = "decode-wav")]
    fn wav(mut reader: R) -> Result<Self, SampleFileError> {
        let chunks = without_samples(&mut reader, *b"data", u32::from_le_bytes, u32::to_le_bytes)?;
        let mut stated = Stated::default();
        crate::bank::wav_instrument(&mut stated, &chunks);
        reader.seek(SeekFrom::Start(0)).map_err(failed)?;
        let decoder = tutti_wav::Reader::new(reader).map_err(failed)?;
        let (spec, format, frames) = (decoder.spec(), decoder.sample_format(), decoder.frames());
        Self::new(Codec::Wav(Box::new(decoder)), spec, format, frames, stated)
    }

    #[cfg(feature = "decode-aiff")]
    fn aiff(mut reader: R) -> Result<Self, SampleFileError> {
        let chunks = without_samples(&mut reader, *b"SSND", u32::from_be_bytes, u32::to_be_bytes)?;
        let mut stated = Stated::default();
        crate::bank::aiff_instrument(&mut stated, &chunks);
        stated.wavetable = crate::bank::is_aiff_wavetable(&chunks);
        reader.seek(SeekFrom::Start(0)).map_err(failed)?;
        let decoder = tutti_aiff::Reader::new(reader).map_err(failed)?;
        let (spec, format, frames) = (decoder.spec(), decoder.sample_format(), decoder.frames());
        Self::new(Codec::Aiff(Box::new(decoder)), spec, format, frames, stated)
    }

    #[cfg(feature = "decode-flac")]
    fn flac(reader: R) -> Result<Self, SampleFileError> {
        let mut decoder = tutti_flac::Decoder::new(reader).map_err(failed)?;
        let mut stated = Stated::default();
        crate::bank::flac_instrument(&mut stated, decoder.application_blocks());
        let (spec, format, frames) = (decoder.spec(), decoder.sample_format(), decoder.frames());
        followed(decoder.next_part())?;
        Self::new(Codec::Flac(Box::new(decoder)), spec, format, frames, stated)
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
            Stated::default(),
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
            Stated::default(),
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

    /// What the file states of itself besides its frames.
    pub(crate) const fn stated(&self) -> Stated {
        self.stated
    }

    /// The frames `spans` of the file, which it states, in order and apart.
    pub(crate) fn resident(&mut self, spans: &[Range<usize>]) -> Result<Frames, SampleFileError> {
        fn stored<S: tutti_buffers::Sample>(
            planes: &mut Vec<(usize, PlanesBuf<S>)>,
            start: usize,
            interleaved: &[S],
            channels: ChannelCount,
        ) -> Result<(), SampleFileError> {
            let block = tutti_buffers::Interleaved::new(interleaved, channels)
                .map_err(|_| SampleFileError::Refused(SkipReason::Decode))?;
            planes.push((start, PlanesBuf::from_interleaved(block)));
            Ok(())
        }
        let (length, channels) = (self.frames, self.channels);
        macro_rules! format {
            ($variant:ident) => {{
                let mut planes = Vec::with_capacity(spans.len());
                for span in spans {
                    self.read_span(span.clone())?;
                    if let Kept::$variant(read) = &self.read {
                        stored(&mut planes, span.start, read, channels)?;
                    }
                }
                Frames::$variant(Stored::resident(length, channels, planes))
            }};
        }
        Ok(match self.read {
            Kept::I16(_) => format!(I16),
            Kept::I24(_) => format!(I24),
            Kept::I32(_) => format!(I32),
            Kept::F32(_) => format!(F32),
        })
    }

    /// Returns the format that [`fill`](Self::fill) gives frames in: `i16`, [`I24`], `i32` or
    /// `f32`.
    #[must_use]
    pub fn format(&self) -> SampleFormat {
        self.read.format()
    }

    /// Returns the number of channels, one or two.
    #[must_use]
    pub const fn channels(&self) -> ChannelCount {
        self.channels
    }

    /// Returns the sample rate.
    #[must_use]
    pub const fn sample_rate(&self) -> SampleRate {
        self.rate
    }

    /// Returns the number of frames the file states, at least one.
    #[must_use]
    pub const fn frames(&self) -> Samples {
        Samples::new(self.frames)
    }

    /// Writes frames, starting at frame `from`, into `page`.
    ///
    /// Returns how many it wrote: as many as the page holds, fewer at the end of the file, and 0
    /// from the end on. See [`BankLoader::streamed`](crate::BankLoader#method.streamed) for an
    /// example.
    ///
    /// # Errors
    ///
    /// - Returns [`SampleFileError::Refused`] if `page` is of another format or has too few
    ///   channels.
    /// - Returns [`SampleFileError::Ended`] if the file ends before a frame it states.
    /// - Returns [`SampleFileError::Read`] if reading or decoding fails.
    ///
    /// After an error, cancel the page.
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

/// The RIFF or IFF file in `reader` with its chunk `samples` left empty: every other chunk as it
/// is, for the parsers of what a file states besides its samples. `size` and `bytes` are the byte
/// order of the container's sizes. A chunk that is not complete ends the search.
#[cfg(any(feature = "decode-wav", feature = "decode-aiff"))]
fn without_samples<R: Read + Seek>(
    reader: &mut R,
    samples: [u8; 4],
    size: fn([u8; 4]) -> u32,
    bytes: fn(u32) -> [u8; 4],
) -> Result<Vec<u8>, SampleFileError> {
    let mut file = read_at(reader, 0, 12)?;
    // RF64 states the size of the sample chunk in its `ds64` chunk (EBU Tech 3306).
    let mut long = None;
    let mut at = 12;
    loop {
        let header = read_at(reader, at, 8)?;
        let Ok(header) = <[u8; 8]>::try_from(header.as_slice()) else {
            break;
        };
        let [a, b, c, d, e, f, g, h] = header;
        let (id, stated) = ([a, b, c, d], size([e, f, g, h]));
        at += 8;
        let mut length = u64::from(stated);
        if id == samples {
            if stated == u32::MAX {
                length = long.unwrap_or(length);
            }
            file.extend_from_slice(&id);
            file.extend_from_slice(&bytes(0));
        } else {
            let body = read_at(reader, at, length)?;
            if body.len() as u64 != length {
                break;
            }
            if id == *b"ds64" {
                long = body
                    .get(8..16)
                    .and_then(|b| b.try_into().ok())
                    .map(u64::from_le_bytes);
            }
            file.extend_from_slice(&header);
            file.extend_from_slice(&body);
            file.resize(file.len() + body.len() % 2, 0);
        }
        at = at.saturating_add(length).saturating_add(length % 2);
    }
    if let (Ok(len), true) = (
        u32::try_from(file.len().saturating_sub(8)),
        !file.starts_with(b"RF64") && !file.starts_with(b"BW64") && file.len() >= 8,
    ) {
        file[4..8].copy_from_slice(&bytes(len));
    }
    Ok(file)
}
