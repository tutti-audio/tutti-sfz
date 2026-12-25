//! Sample files of several parts.

#[cfg(feature = "decode-vorbis")]
use crate::RATE;
use crate::flac::{AT_44100, BITS_8, BITS_24, Block, LENGTH, MONO_16, crc, flac, value};
use crate::{Disk, Rig, close};
use tutti_sfz::SkipReason;

/// Why a bank skips the one region on `file`, if it does.
fn skipped(name: &str, file: Vec<u8>) -> Vec<SkipReason> {
    let text = format!("<region> sample={name}");
    let rig = Rig::flat(&text, Disk(vec![(name.into(), file)]));
    rig.bank.skipped().iter().map(|s| s.reason).collect()
}

/// The first `frames` frames the region on `file` plays.
fn played(name: &str, file: Vec<u8>, frames: usize) -> Vec<f32> {
    let text = format!("<region> sample={name}");
    let mut rig = Rig::flat(&text, Disk(vec![(name.into(), file)]));
    assert_eq!(rig.bank.skipped(), [], "{name}");
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    rig.render(&mut voice, frames)
}

/// Every part of a FLAC file whose bit depth changes is read, each at its own scale and with
/// all of its bits, a narrower one after a wider one too.
#[test]
fn a_flac_file_whose_bit_depth_changes_reads_every_part() {
    let wide = Block {
        bits: BITS_24,
        ..MONO_16
    };
    let narrow = Block {
        bits: BITS_8,
        ..MONO_16
    };
    for blocks in [[MONO_16, wide, narrow], [wide, narrow, MONO_16]] {
        let got = played("x.flac", flac(&blocks), 3 * LENGTH - 8);
        close(&got, |at| {
            let bits = blocks[at / LENGTH].bits.1;
            f64::from(value(bits, at % LENGTH)) / f64::from(1 << (bits - 1))
        });
    }
}

/// A part at another rate or with another channel count skips the region by name.
#[test]
fn a_flac_file_whose_rate_or_channels_change_is_skipped() {
    let rate = Block {
        rate: AT_44100,
        ..MONO_16
    };
    let channels = Block {
        channels: 2,
        ..MONO_16
    };
    for later in [rate, channels] {
        assert_eq!(
            skipped("x.flac", flac(&[MONO_16, later])),
            [SkipReason::PartFormat]
        );
    }
}

/// A mono Ogg Vorbis stream of `frames` samples of a sine at `rate`.
#[cfg(feature = "decode-vorbis")]
fn ogg(rate: u32, channels: usize, frames: usize, frequency: f32) -> Vec<u8> {
    use tutti_buffers::{AudioBuf, ChannelCount, Interleaved, PlanesBuf};
    use tutti_units::SampleRate;

    let data: Vec<f32> = (0..frames * channels)
        .map(|i| {
            let at = (i / channels) as f32 / rate as f32;
            0.25 * (core::f32::consts::TAU * frequency * at).sin()
        })
        .collect();
    let count = ChannelCount::from_count(channels as u16);
    let planes = PlanesBuf::from_interleaved(Interleaved::new(&data, count).unwrap());
    let rate = SampleRate::new(f64::from(rate)).unwrap();
    let audio = AudioBuf::from_planes(rate, planes.as_planes());
    let quality = tutti_vorbis::Quality::new(0.5).unwrap();
    tutti_vorbis::encode(&audio, quality).unwrap()
}

/// The streams of a chained Ogg file (RFC 3533 §4, Vorbis I §A.1.1) are one sample, one after
/// the other.
#[cfg(feature = "decode-vorbis")]
#[test]
fn a_chained_ogg_file_reads_every_stream() {
    let streams = [ogg(RATE, 1, 500, 400.0), ogg(RATE, 1, 700, 900.0)];
    let expected: Vec<f32> = streams
        .iter()
        .flat_map(|stream| {
            let audio = tutti_vorbis::decode(stream).unwrap();
            audio.as_planes().get_plane(0).unwrap().to_vec()
        })
        .collect();
    assert_eq!(expected.len(), 1200);
    let got = played("x.ogg", streams.concat(), 1180);
    close(&got, |at| f64::from(expected[at]));
}

#[cfg(feature = "decode-vorbis")]
#[test]
fn a_chain_whose_later_stream_cannot_follow_is_skipped() {
    let first = ogg(RATE, 1, 500, 400.0);
    for later in [ogg(RATE / 2, 1, 500, 400.0), ogg(RATE, 2, 500, 400.0)] {
        let chain = [first.clone(), later].concat();
        assert_eq!(skipped("x.ogg", chain), [SkipReason::PartFormat]);
    }
    // A later stream the decoder refuses, and one that is cut off.
    let chain = [first.clone(), unknown_version(ogg(RATE, 1, 500, 900.0))].concat();
    assert_eq!(skipped("x.ogg", chain), [SkipReason::Decode]);
    let mut chain = [first.clone(), ogg(RATE, 1, 500, 900.0)].concat();
    chain.truncate(chain.len() - 10);
    assert_eq!(skipped("x.ogg", chain), [SkipReason::Decode]);
}

/// A stream of [`ogg`] whose first page is sound Ogg and states a Vorbis version there is none
/// of (Vorbis I §4.2.2), its checksum made to match again.
#[cfg(feature = "decode-vorbis")]
fn unknown_version(mut stream: Vec<u8>) -> Vec<u8> {
    // The header of the page, its one segment size, then `\x01vorbis` and the version.
    let page = 27 + 1 + usize::from(stream[27]);
    stream[27 + 1 + 7] = 1;
    stream[22..26].fill(0);
    let checksum = crc(&stream[..page], 32, 0x04C1_1DB7) as u32;
    stream[22..26].copy_from_slice(&checksum.to_le_bytes());
    stream
}

/// Three frames of MPEG-1 Layer III silence, mono at 128 kbit/s: `header` is the third byte of
/// their headers and `length` their bytes.
#[cfg(feature = "decode-mp3")]
fn mp3(header: u8, length: usize) -> Vec<u8> {
    let mut frame = vec![0; length];
    frame[..4].copy_from_slice(&[0xFF, 0xFB, header, 0xC0]);
    frame.repeat(3)
}

#[cfg(feature = "decode-mp3")]
#[test]
fn an_mp3_file_whose_rate_changes_is_skipped() {
    // 44.1 kHz and then 48 kHz.
    let file = [mp3(0x90, 417), mp3(0x94, 384)].concat();
    assert_eq!(skipped("x.mp3", file), [SkipReason::PartFormat]);
    let rig = Rig::flat(
        "<region> sample=x.mp3",
        Disk(vec![("x.mp3".into(), mp3(0x94, 384))]),
    );
    assert_eq!(rig.bank.skipped(), []);
}

#[test]
fn a_flac_file_with_a_second_file_behind_it_is_skipped() {
    use tutti_buffers::{AudioBuf, Planes};
    use tutti_units::SampleRate;
    // RFC 9639 has one stream a file, so what follows the stated frames is no part of it.
    let audio = AudioBuf::from_planes(SampleRate::HZ_48000, Planes::mono(&[1_000i16; 100]));
    let one = tutti_flac::encode(&audio).unwrap();
    assert_eq!(skipped("x.flac", one.clone()), []);
    let two = [one.clone(), one].concat();
    assert_eq!(skipped("x.flac", two), [SkipReason::Decode]);
}
