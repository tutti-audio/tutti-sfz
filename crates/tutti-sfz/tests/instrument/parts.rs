//! Sample files of several parts.

#[cfg(feature = "decode-vorbis")]
use crate::RATE;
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

/// The bits of a frame header for 8, 16 and 24 bits a sample, and for 44.1 and 48 kHz
/// (RFC 9639 §9.1.2, §9.1.4).
const BITS_8: (u8, u32) = (0b001, 8);
const BITS_16: (u8, u32) = (0b100, 16);
const BITS_24: (u8, u32) = (0b110, 24);
const AT_44100: u8 = 0b1001;
const AT_48000: u8 = 0b1010;

/// One frame of 64 samples of a FLAC stream, and the format its header states.
#[derive(Clone, Copy)]
struct Block {
    rate: u8,
    channels: u8,
    bits: (u8, u32),
}

const LENGTH: usize = 64;
const MONO_16: Block = Block {
    rate: AT_48000,
    channels: 1,
    bits: BITS_16,
};

/// Sample `i` of a block, in the block's own bits. The lowest byte of a 24-bit one is not
/// zero, so that 16 bits do not hold it.
fn value(bits: u32, i: usize) -> i32 {
    let i = i as i32;
    match bits {
        8 => i - 32,
        16 => i * 100 - 3000,
        _ => i * 25_600 + 120 - 819_200,
    }
}

/// The CRC of `width` bits that FLAC (RFC 9639 §9.1.8, §9.3) and Ogg (RFC 3533 §6) take.
fn crc(bytes: &[u8], width: u32, polynomial: u64) -> u64 {
    bytes.iter().fold(0, |crc, &byte| {
        (0..8).fold(crc ^ (u64::from(byte) << (width - 8)), |crc, _| {
            let out = crc >> (width - 1) & 1;
            ((crc << 1) ^ (polynomial * out)) & ((1 << width) - 1)
        })
    })
}

/// A FLAC stream of these blocks, its STREAMINFO that of the first (RFC 9639 §8.2, §9):
/// verbatim subframes in frames numbered in turn. The format may change from one to the next.
fn flac(blocks: &[Block]) -> Vec<u8> {
    let first = blocks[0];
    let mut file = b"fLaC\x80\0\0\x22".to_vec();
    file.extend([0, LENGTH as u8, 0, LENGTH as u8, 0, 0, 0, 0, 0, 0]);
    let rate: u64 = if first.rate == AT_48000 {
        48_000
    } else {
        44_100
    };
    let total = (blocks.len() * LENGTH) as u64;
    let packed = rate << 44
        | u64::from(first.channels - 1) << 41
        | u64::from(first.bits.1 - 1) << 36
        | total;
    file.extend(packed.to_be_bytes());
    file.extend([0; 16]);
    for (number, block) in blocks.iter().enumerate() {
        let start = file.len();
        // Sync and fixed block size; the block size less 1 in a byte after the number.
        file.extend([0xFF, 0xF8, 0x60 | block.rate]);
        file.push((block.channels - 1) << 4 | block.bits.0 << 1);
        file.extend([number as u8, LENGTH as u8 - 1]);
        file.push(crc(&file[start..], 8, 0x07) as u8);
        for _ in 0..block.channels {
            // A verbatim subframe (§9.2.1).
            file.extend([0b0000_0010]);
            for i in 0..LENGTH {
                let bytes = value(block.bits.1, i).to_be_bytes();
                file.extend_from_slice(&bytes[4 - block.bits.1 as usize / 8..]);
            }
        }
        let check = crc(&file[start..], 16, 0x8005) as u16;
        file.extend(check.to_be_bytes());
    }
    file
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
