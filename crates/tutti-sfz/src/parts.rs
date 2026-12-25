//! Decoding of every part of a sample file that can have several.

use alloc::vec::Vec;
use tutti_buffers::{AnyAudioBuf, AudioBuf, Interleaved, InterleavedMut, Origin, PlanesBuf};
#[cfg(feature = "decode-flac")]
use tutti_buffers::{I24, SampleFormat};
use tutti_buffers::{Sample, SignalSpec};

use crate::SkipReason;

/// The frames to decode at a time.
const BLOCK: usize = 4096;

/// A decoder of a file of one part or several.
trait Parts {
    /// The format of the part.
    fn spec(&self) -> SignalSpec;
    /// The next frame of the part.
    fn position(&self) -> u64;
    /// Moves to the next part; `false` where there is none.
    fn next_part(&mut self) -> Result<bool, SkipReason>;
}

macro_rules! parts {
    ($codec:ident) => {
        impl Parts for $codec::Decoder<$codec::SliceReader<'_>> {
            fn spec(&self) -> SignalSpec {
                self.spec()
            }

            fn position(&self) -> u64 {
                self.position().get()
            }

            fn next_part(&mut self) -> Result<bool, SkipReason> {
                self.next_part().map_err(|_| SkipReason::Decode)
            }
        }
    };
}

#[cfg(feature = "decode-flac")]
parts!(tutti_flac);
#[cfg(feature = "decode-vorbis")]
parts!(tutti_vorbis);
#[cfg(feature = "decode-mp3")]
parts!(tutti_mp3);

/// Appends the frames of `decoder`'s part to `samples`, by `decode`, which says whether the
/// part ends with another one after it. Returns what it says.
fn read_part<D: Parts, S: Sample>(
    decoder: &mut D,
    samples: &mut Vec<S>,
    decode: impl Fn(&mut D, InterleavedMut<'_, S>) -> Result<bool, SkipReason>,
) -> Result<bool, SkipReason> {
    let channels = decoder.spec().channels.channels();
    loop {
        let start = samples.len();
        let position = decoder.position();
        samples.resize(start + BLOCK * channels.count(), S::SILENCE);
        let block =
            InterleavedMut::new(&mut samples[start..], channels).map_err(|_| SkipReason::Decode)?;
        let more = decode(decoder, block)?;
        // A part that ends within the block leaves frames in it.
        let frames = (decoder.position() - position) as usize;
        samples.truncate(start + frames * channels.count());
        if more || frames == 0 {
            return Ok(more);
        }
    }
}

/// Moves `decoder` to its next part, which is to have the rate and channel count of `first`.
fn follow(decoder: &mut impl Parts, first: SignalSpec) -> Result<bool, SkipReason> {
    if !decoder.next_part()? {
        return Ok(false);
    }
    let spec = decoder.spec();
    if spec.sample_rate != first.sample_rate
        || spec.channels.channels() != first.channels.channels()
    {
        return Err(SkipReason::PartFormat);
    }
    Ok(true)
}

/// The buffer of interleaved `samples` in the format `spec`.
fn buffer<S: Sample>(samples: &[S], spec: SignalSpec) -> Result<AudioBuf<S>, SkipReason> {
    let samples =
        Interleaved::new(samples, spec.channels.channels()).map_err(|_| SkipReason::Decode)?;
    AudioBuf::from_parts(PlanesBuf::from_interleaved(samples), spec, Origin::Stated)
        .map_err(|_| SkipReason::Decode)
}

/// Every part of a decoder of 32-bit floats.
#[cfg(any(feature = "decode-vorbis", feature = "decode-mp3"))]
fn floats<D: Parts>(
    mut decoder: D,
    decode: impl Fn(&mut D, InterleavedMut<'_, f32>) -> Result<bool, SkipReason>,
) -> Result<AnyAudioBuf, SkipReason> {
    let first = decoder.spec();
    let mut samples = Vec::new();
    while read_part(&mut decoder, &mut samples, &decode)? && follow(&mut decoder, first)? {}
    buffer(&samples, first).map(Into::into)
}

/// Every part of an Ogg Vorbis file.
#[cfg(feature = "decode-vorbis")]
pub(crate) fn vorbis(file: &[u8]) -> Result<AnyAudioBuf, SkipReason> {
    use tutti_vorbis::{DecodeError, Decoder, SliceReader};

    let decoder = Decoder::new(SliceReader::new(file)).map_err(|_| SkipReason::Decode)?;
    floats(decoder, |decoder, block| match decoder.decode(block) {
        Ok(_) => Ok(false),
        Err(DecodeError::PartEnd) => Ok(true),
        Err(_) => Err(SkipReason::Decode),
    })
}

/// Every part of an MP3 file.
#[cfg(feature = "decode-mp3")]
pub(crate) fn mp3(file: &[u8]) -> Result<AnyAudioBuf, SkipReason> {
    use tutti_mp3::{DecodeError, Decoder, SliceReader};

    let decoder = Decoder::new(SliceReader::new(file)).map_err(|_| SkipReason::Decode)?;
    floats(decoder, |decoder, block| match decoder.decode(block) {
        Ok(_) => Ok(false),
        Err(DecodeError::PartEnd) => Ok(true),
        Err(_) => Err(SkipReason::Decode),
    })
}

/// Every part of a FLAC file, in the widest sample format of them. A narrower sample is in the
/// most significant bits of a wider one, so no part loses any.
#[cfg(feature = "decode-flac")]
pub(crate) fn flac(file: &[u8]) -> Result<AnyAudioBuf, SkipReason> {
    let mut decoder = tutti_flac::Decoder::new(tutti_flac::SliceReader::new(file))
        .map_err(|_| SkipReason::Decode)?;
    let first = decoder.spec();
    let mut widest = SampleFormat::I8;
    // Every part as 32-bit samples.
    let mut samples = Vec::new();
    loop {
        let format = decoder.sample_format();
        if width(format) > width(widest) {
            widest = format;
        }
        let more = match format {
            SampleFormat::I8 => flac_part::<i8>(&mut decoder, &mut samples),
            SampleFormat::I16 => flac_part::<i16>(&mut decoder, &mut samples),
            SampleFormat::I24 => flac_part::<I24>(&mut decoder, &mut samples),
            _ => flac_part::<i32>(&mut decoder, &mut samples),
        }?;
        if !(more && follow(&mut decoder, first)?) {
            break;
        }
    }
    match widest {
        SampleFormat::I8 => narrowed::<i8>(&samples, first).map(Into::into),
        SampleFormat::I16 => narrowed::<i16>(&samples, first).map(Into::into),
        SampleFormat::I24 => narrowed::<I24>(&samples, first).map(Into::into),
        _ => buffer(&samples, first).map(Into::into),
    }
}

/// The bytes of a sample of one of the integer formats of a FLAC file.
#[cfg(feature = "decode-flac")]
fn width(format: SampleFormat) -> u8 {
    match format {
        SampleFormat::I8 => 1,
        SampleFormat::I16 => 2,
        SampleFormat::I24 => 3,
        _ => 4,
    }
}

/// Appends the part of a FLAC file whose samples are `S` to `samples`.
#[cfg(feature = "decode-flac")]
fn flac_part<S: Sample>(
    decoder: &mut tutti_flac::Decoder<tutti_flac::SliceReader<'_>>,
    samples: &mut Vec<i32>,
) -> Result<bool, SkipReason> {
    let mut part: Vec<S> = Vec::new();
    let more = read_part(decoder, &mut part, |decoder, block| {
        match decoder.decode(block) {
            Ok(_) => Ok(false),
            Err(tutti_flac::DecodeError::PartEnd) => Ok(true),
            Err(_) => Err(SkipReason::Decode),
        }
    })?;
    samples.extend(part.iter().map(|v| v.convert_to::<i32>()));
    Ok(more)
}

/// `samples` in a format that holds every one of them.
#[cfg(feature = "decode-flac")]
fn narrowed<S: Sample>(samples: &[i32], spec: SignalSpec) -> Result<AudioBuf<S>, SkipReason> {
    let samples: Vec<S> = samples.iter().map(|v| v.convert_to()).collect();
    buffer(&samples, spec)
}
