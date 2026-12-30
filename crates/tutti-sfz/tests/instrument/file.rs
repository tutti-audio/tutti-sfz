//! A sample file read a span at a time gives what reading all of it gives, in every format a bank
//! decodes.

use std::ops::Range;

use tutti_audio_paging::{
    AnyPage, PageSample, PagedSample, SampleId, Window, WindowPlanner, WindowStep,
};
use tutti_buffers::{
    AudioBuf, ChannelCount, ChannelMap, I24, Interleaved, Origin, PlanesBuf, Sample, SampleFormat,
    SignalSpec,
};
use tutti_sfz::{SampleFile, SampleFileError, SkipReason, SliceReader};
use tutti_units::{SampleRate, Samples};

/// Frames of a test file: a few pages of any format.
pub(crate) const FRAMES: usize = 100_000;

/// The spans read, in this order: the last pages first, so that the decoder goes back.
const SPANS: [Range<usize>; 3] = [90_000..FRAMES, 0..10, 40_000..40_001];

/// A value that says which frame of which channel it is, in the low 8 bits of a sample and up.
pub(crate) fn pattern(channel: usize, frame: usize) -> i32 {
    ((frame * 7 + channel * 3) % 8_388_593) as i32 - 4_000_000
}

pub(crate) fn audio<S: Sample>(channels: usize, value: impl Fn(i32) -> S) -> AudioBuf<S> {
    let interleaved: Vec<S> = (0..FRAMES)
        .flat_map(|frame| (0..channels).map(move |channel| (channel, frame)))
        .map(|(channel, frame)| value(pattern(channel, frame)))
        .collect();
    let (count, map) = match channels {
        1 => (ChannelCount::MONO, ChannelMap::MONO),
        _ => (ChannelCount::STEREO, ChannelMap::STEREO),
    };
    AudioBuf::from_parts(
        PlanesBuf::from_interleaved(Interleaved::new(&interleaved, count).unwrap()),
        SignalSpec::new(map, SampleRate::HZ_48000),
        Origin::Stated,
    )
    .unwrap()
}

/// The planes of each page that the spans of `file` are read in, and where each starts.
fn pages<S: PageSample>(file: &mut SampleFile<SliceReader<'_>>) -> Vec<(usize, Vec<Vec<S>>)> {
    let shape = AnyPage::shape(file.format(), file.frames(), file.channels()).unwrap();
    let sample = PagedSample {
        sample: SampleId {
            instrument: 1,
            sample: 0,
        },
        shape,
        resident: &[],
    };
    let mut planner = WindowPlanner::new();
    let mut window = Window::new();
    let mut read = Vec::new();
    for span in SPANS {
        let span = Samples::new(span.start)..Samples::new(span.end);
        loop {
            let mut plan = planner.plan();
            plan.want(&sample, std::slice::from_ref(&span)).unwrap();
            let swap = match plan.step() {
                WindowStep::Load(loading) => {
                    let start = loading.frames().start;
                    let mut page = loading.fill(AnyPage::new(file.format()).unwrap()).unwrap();
                    let count = file.fill(start, &mut page).unwrap().get();
                    let planes: Vec<Vec<S>> = (0..file.channels().count())
                        .map(|c| page.plane_mut::<S>(c).unwrap()[..count].to_vec())
                        .collect();
                    read.push((start.get(), planes));
                    page.send()
                }
                WindowStep::Empty(emptying) => emptying.send(),
                WindowStep::Waiting | WindowStep::Sent => break,
            };
            let answer = window.install(swap);
            planner.answered(answer).unwrap();
        }
    }
    assert!(read.len() >= SPANS.len(), "{} pages", read.len());
    read
}

/// Reads `bytes` a span at a time and checks each frame against `expected`, the interleaved
/// frames of the whole file in the format a bank keeps them in.
fn reads_as<S: PageSample + PartialEq + std::fmt::Debug>(
    name: &str,
    bytes: &[u8],
    format: SampleFormat,
    channels: usize,
    expected: &[S],
) {
    let mut file = SampleFile::open(SliceReader::new(bytes)).unwrap();
    assert_eq!(file.format(), format, "{name}");
    assert_eq!(file.channels().count(), channels, "{name}");
    assert_eq!(file.frames().get(), expected.len() / channels, "{name}");
    assert_eq!(file.sample_rate(), SampleRate::HZ_48000, "{name}");
    for (start, planes) in pages::<S>(&mut file) {
        for (channel, plane) in planes.iter().enumerate() {
            assert!(!plane.is_empty(), "{name}: an empty page at {start}");
            for (i, &value) in plane.iter().enumerate() {
                let want = expected[(start + i) * channels + channel];
                assert_eq!(value, want, "{name}: frame {} of {channel}", start + i);
            }
        }
    }
}

fn kept<S: Sample, K: Sample>(audio: &AudioBuf<S>) -> Vec<K> {
    let channels = audio.spec().channels.channels().count();
    let planes = audio.as_planes();
    (0..audio.frames().get())
        .flat_map(|frame| (0..channels).map(move |channel| (channel, frame)))
        .map(|(channel, frame)| planes.plane(channel)[frame].convert_to())
        .collect()
}

pub(crate) fn i24(v: i32) -> I24 {
    I24::new(v).unwrap()
}

/// Every PCM format of WAV and AIFF, mono and stereo: 8-bit is kept as 16-bit and a 64-bit float
/// as 32-bit.
#[test]
fn spans_of_a_pcm_file_are_those_of_the_whole() {
    for channels in [1, 2] {
        let u8s = audio(channels, |v| (v & 0xff) as u8);
        let i8s = audio(channels, |v| v as i8);
        let i16s = audio(channels, |v| v as i16);
        let i24s = audio(channels, i24);
        let i32s = audio(channels, |v| v * 256 + 1);
        let f32s = audio(channels, |v| v as f32 / 8_388_608.0);
        let f64s = audio(channels, |v| f64::from(v) / 8_388_609.0);
        macro_rules! check {
            ($crate_:ident, $audio:ident, $kept:ty, $format:ident) => {
                reads_as::<$kept>(
                    concat!(stringify!($crate_), " ", stringify!($audio)),
                    &$crate_::encode(&$audio).unwrap(),
                    SampleFormat::$format,
                    channels,
                    &kept(&$audio),
                );
            };
        }
        check!(tutti_wav, u8s, i16, I16);
        check!(tutti_wav, i16s, i16, I16);
        check!(tutti_wav, i24s, I24, I24);
        check!(tutti_wav, i32s, i32, I32);
        check!(tutti_wav, f32s, f32, F32);
        check!(tutti_wav, f64s, f32, F32);
        check!(tutti_aiff, i8s, i16, I16);
        check!(tutti_aiff, i16s, i16, I16);
        check!(tutti_aiff, i24s, I24, I24);
        check!(tutti_aiff, i32s, i32, I32);
        check!(tutti_aiff, f32s, f32, F32);
        check!(tutti_aiff, f64s, f32, F32);
        check!(tutti_flac, i16s, i16, I16);
        check!(tutti_flac, i24s, I24, I24);
        check!(tutti_flac, i32s, i32, I32);
    }
}

/// A WAV file of `data` in the compression `tag`, mono, with blocks of `block` bytes.
pub(crate) fn compressed(
    tag: u16,
    bits: u16,
    block: u16,
    per_block: Option<u16>,
    data: &[u8],
) -> Vec<u8> {
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&tag.to_le_bytes());
    fmt.extend_from_slice(&1_u16.to_le_bytes());
    fmt.extend_from_slice(&48_000_u32.to_le_bytes());
    fmt.extend_from_slice(&48_000_u32.to_le_bytes());
    fmt.extend_from_slice(&block.to_le_bytes());
    fmt.extend_from_slice(&bits.to_le_bytes());
    if let Some(frames) = per_block {
        fmt.extend_from_slice(&2_u16.to_le_bytes());
        fmt.extend_from_slice(&frames.to_le_bytes());
    }
    let mut body = b"WAVE".to_vec();
    for (id, chunk) in [(b"fmt ", &fmt[..]), (b"data", data)] {
        body.extend_from_slice(id);
        body.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
        body.extend_from_slice(chunk);
    }
    let mut file = b"RIFF".to_vec();
    file.extend_from_slice(&(body.len() as u32).to_le_bytes());
    file.extend(body);
    file
}

/// A companded frame is one byte; an IMA ADPCM block of 256 bytes states its first sample and
/// step, and 505 frames.
#[test]
fn spans_of_a_compressed_wav_file_are_those_of_the_whole() {
    let bytes: Vec<u8> = (0..FRAMES).map(|i| (i * 31 % 251) as u8).collect();
    let mut blocks = bytes[..256 * 200].to_vec();
    for block in blocks.chunks_mut(256) {
        // The step index, at most 88, and a byte that is 0.
        block[2] %= 89;
        block[3] = 0;
    }
    for (name, file) in [
        ("A-law", compressed(6, 8, 1, None, &bytes)),
        ("mu-law", compressed(7, 8, 1, None, &bytes)),
        ("IMA ADPCM", compressed(0x11, 4, 256, Some(505), &blocks)),
    ] {
        let tutti_buffers::AnyAudioBuf::I16(whole) = tutti_wav::decode(&file).unwrap() else {
            panic!("{name}: 16-bit");
        };
        reads_as::<i16>(name, &file, SampleFormat::I16, 1, &kept(&whole));
    }
}

#[cfg(feature = "decode-vorbis")]
#[test]
fn spans_of_a_vorbis_file_are_those_of_the_whole() {
    for channels in [1, 2] {
        let source = audio(channels, |v| (v % 1000) as f32 / 2000.0);
        let quality = tutti_vorbis::Quality::new(0.4).unwrap();
        let file = tutti_vorbis::encode(&source, quality).unwrap();
        let whole = tutti_vorbis::decode(&file).unwrap();
        reads_as::<f32>("vorbis", &file, SampleFormat::F32, channels, &kept(&whole));
    }
}

#[cfg(feature = "decode-mp3")]
#[test]
fn spans_of_an_mp3_file_are_those_of_the_whole() {
    for channels in [1, 2] {
        let source = audio(channels, |v| (v % 1000) as f32 / 2000.0);
        let file = tutti_mp3::encode(&source).unwrap();
        let whole = tutti_mp3::decode(&file).unwrap();
        reads_as::<f32>("mp3", &file, SampleFormat::F32, channels, &kept(&whole));
    }
}

fn refused(bytes: &[u8]) -> SampleFileError {
    SampleFile::open(SliceReader::new(bytes)).unwrap_err()
}

/// A file of several parts, or whose bytes end before what it states, is read whole: opening it
/// for spans says so, and a file no bank plays says why.
#[test]
fn a_file_not_read_a_span_at_a_time_says_so() {
    let source = audio(1, |v| v as i16);
    let mut wav = tutti_wav::encode(&source).unwrap();
    wav.truncate(wav.len() / 2);
    assert!(matches!(refused(&wav), SampleFileError::Whole), "truncated");

    let one = tutti_flac::encode(&source).unwrap();
    let chained = one.repeat(2);
    let file = SampleFile::open(SliceReader::new(&chained));
    assert!(
        matches!(file, Err(SampleFileError::Whole)),
        "appended FLAC: {file:?}"
    );
    #[cfg(feature = "decode-vorbis")]
    {
        let quality = tutti_vorbis::Quality::new(0.4).unwrap();
        let tone = audio(1, |v| (v % 1000) as f32 / 2000.0);
        let chained = tutti_vorbis::encode(&tone, quality).unwrap().repeat(2);
        let file = SampleFile::open(SliceReader::new(&chained));
        assert!(
            matches!(file, Err(SampleFileError::Whole)),
            "chained Ogg: {file:?}"
        );
    }
    assert!(matches!(
        refused(b"none of these"),
        SampleFileError::Refused(SkipReason::UnknownFormat)
    ));
}
