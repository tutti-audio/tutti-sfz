//! FLAC files built bit by bit here, for what the encoder does not write.

use crate::{Disk, Rig, close};
use tutti_sfz::SkipReason;

/// The bits of a frame header for 8, 16 and 24 bits a sample, and for 44.1 and 48 kHz
/// (RFC 9639 §9.1.2, §9.1.4).
pub(crate) const BITS_8: (u8, u32) = (0b001, 8);
pub(crate) const BITS_16: (u8, u32) = (0b100, 16);
pub(crate) const BITS_24: (u8, u32) = (0b110, 24);
pub(crate) const AT_44100: u8 = 0b1001;
pub(crate) const AT_48000: u8 = 0b1010;

/// One frame of 64 samples of a FLAC stream, and the format its header states.
#[derive(Clone, Copy)]
pub(crate) struct Block {
    pub(crate) rate: u8,
    pub(crate) channels: u8,
    pub(crate) bits: (u8, u32),
}

pub(crate) const LENGTH: usize = 64;
pub(crate) const MONO_16: Block = Block {
    rate: AT_48000,
    channels: 1,
    bits: BITS_16,
};

/// Sample `i` of a block, in the block's own bits. The lowest byte of a 24-bit one is not
/// zero, so that 16 bits do not hold it.
pub(crate) fn value(bits: u32, i: usize) -> i32 {
    let i = i as i32;
    match bits {
        4 => i % 16 - 8,
        8 => i - 32,
        12 => i * 50 - 1600,
        16 => i * 100 - 3000,
        20 => i * 8_000 - 250_000,
        32 => i * 25_000_000 - 800_000_000,
        _ => i * 25_600 + 120 - 819_200,
    }
}

/// The CRC of `width` bits that FLAC (RFC 9639 §9.1.8, §9.3) and Ogg (RFC 3533 §6) take.
pub(crate) fn crc(bytes: &[u8], width: u32, polynomial: u64) -> u64 {
    bytes.iter().fold(0, |crc, &byte| {
        (0..8).fold(crc ^ (u64::from(byte) << (width - 8)), |crc, _| {
            let out = crc >> (width - 1) & 1;
            ((crc << 1) ^ (polynomial * out)) & ((1 << width) - 1)
        })
    })
}

/// The STREAMINFO block of a stream of `blocks` blocks in the format of `first` (RFC 9639
/// §8.2): 34 bytes.
fn streaminfo(first: Block, blocks: usize) -> Vec<u8> {
    let mut info = vec![0, LENGTH as u8, 0, LENGTH as u8, 0, 0, 0, 0, 0, 0];
    let rate: u64 = if first.rate == AT_48000 {
        48_000
    } else {
        44_100
    };
    let packed = rate << 44
        | u64::from(first.channels - 1) << 41
        | u64::from(first.bits.1 - 1) << 36
        | (blocks * LENGTH) as u64;
    info.extend(packed.to_be_bytes());
    info.extend([0; 16]);
    info
}

/// Frame `number` of a stream, of `block` (§9): verbatim subframes.
fn frame(number: usize, block: Block) -> Vec<u8> {
    // Sync and fixed block size; the block size less 1 in a byte after the number.
    let mut frame = vec![0xFF, 0xF8, 0x60 | block.rate];
    frame.push((block.channels - 1) << 4 | block.bits.0 << 1);
    frame.extend([number as u8, LENGTH as u8 - 1]);
    frame.push(crc(&frame, 8, 0x07) as u8);
    for _ in 0..block.channels {
        // A verbatim subframe (§9.2.1).
        frame.extend([0b0000_0010]);
        // The samples, each of its depth. A frame pads only at its end, and 64 samples of any
        // depth here end at a whole byte.
        let bits = block.bits.1;
        let (mut pending, mut count) = (0_u64, 0);
        for i in 0..LENGTH {
            let sample = value(bits, i) as u64 & ((1 << bits) - 1);
            pending = pending << bits | sample;
            count += bits;
            while count >= 8 {
                count -= 8;
                frame.push((pending >> count) as u8);
            }
        }
    }
    let check = crc(&frame, 16, 0x8005) as u16;
    frame.extend(check.to_be_bytes());
    frame
}

/// A FLAC file of these blocks, its STREAMINFO that of the first, in frames numbered in turn.
/// The format may change from one to the next.
pub(crate) fn flac(blocks: &[Block]) -> Vec<u8> {
    let mut file = b"fLaC\x80\0\0\x22".to_vec();
    file.extend(streaminfo(blocks[0], blocks.len()));
    for (number, &block) in blocks.iter().enumerate() {
        file.extend(frame(number, block));
    }
    file
}

/// A page of the stream `serial` with one packet (RFC 3533 §6): `flags` 2 for its first and 4
/// for its last.
fn page(serial: u32, sequence: u32, flags: u8, position: u64, packet: &[u8]) -> Vec<u8> {
    let mut table = vec![255; packet.len() / 255];
    table.push((packet.len() % 255) as u8);
    let mut page = b"OggS".to_vec();
    page.extend([0, flags]);
    page.extend(position.to_le_bytes());
    page.extend(serial.to_le_bytes());
    page.extend(sequence.to_le_bytes());
    page.extend([0; 4]);
    page.push(table.len() as u8);
    page.extend(table);
    page.extend(packet);
    let checksum = crc(&page, 32, 0x04C1_1DB7) as u32;
    page[22..26].copy_from_slice(&checksum.to_le_bytes());
    page
}

/// [`flac`] of blocks of one format in the Ogg mapping (RFC 9639 §10.1): the first packet, a
/// Vorbis comment block with nothing in it, then a frame a page.
pub(crate) fn ogg_flac(serial: u32, blocks: &[Block]) -> Vec<u8> {
    // The mapping's name and version 1.0, one more header packet, and the native start.
    let mut first = b"\x7FFLAC\x01\0\0\x01fLaC\0\0\0\x22".to_vec();
    first.extend(streaminfo(blocks[0], blocks.len()));
    let mut file = page(serial, 0, 2, 0, &first);
    file.extend(page(serial, 1, 0, 0, b"\x84\0\0\x08\0\0\0\0\0\0\0\0"));
    for (number, &block) in blocks.iter().enumerate() {
        let flags = if number + 1 == blocks.len() { 4 } else { 0 };
        let position = ((number + 1) * LENGTH) as u64;
        let packet = frame(number, block);
        file.extend(page(serial, number as u32 + 2, flags, position, &packet));
    }
    file
}

/// Every bit depth FLAC has is a sample, at its own scale (RFC 9639 §9.1.4): 4 to 8 bits are
/// decoded to 8-bit integers by the decoder and are no less a sample.
#[test]
fn a_flac_file_of_any_bit_depth_is_a_sample() {
    // The codes of the depths; that of 4 bits is STREAMINFO's.
    for bits in [
        (0, 4),
        BITS_8,
        (0b010, 12),
        BITS_16,
        (0b101, 20),
        (0b111, 32),
    ] {
        let block = Block { bits, ..MONO_16 };
        let text = "<region> sample=x.flac";
        let mut rig = Rig::flat(text, Disk(vec![("x.flac".into(), flac(&[block]))]));
        assert_eq!(rig.bank.skipped(), [], "{} bits", bits.1);
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        close(&rig.render(&mut voice, LENGTH - 8), |at| {
            f64::from(value(bits.1, at)) / (1_u64 << (bits.1 - 1)) as f64
        });
    }
}

/// An Ogg file goes to the decoder its first packet names: a FLAC stream (RFC 9639 §10.1) is
/// read, and so is each stream chained after it.
#[test]
fn a_flac_stream_in_ogg_is_a_sample() {
    let wide = Block {
        bits: BITS_24,
        ..MONO_16
    };
    let chain = [ogg_flac(1, &[MONO_16, MONO_16]), ogg_flac(2, &[wide])].concat();
    let mut rig = Rig::flat("<region> sample=x.oga", Disk(vec![("x.oga".into(), chain)]));
    assert_eq!(rig.bank.skipped(), []);
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    close(&rig.render(&mut voice, 3 * LENGTH - 8), |at| {
        let bits = if at < 2 * LENGTH { 16 } else { 24 };
        f64::from(value(bits, at % LENGTH)) / f64::from(1 << (bits - 1))
    });
}

#[test]
fn an_ogg_stream_of_another_codec_is_of_an_unknown_format() {
    for packet in [&b"OpusHead\x01\x01"[..], b"\x7FFLA", b""] {
        let file = page(1, 0, 2, 0, packet);
        let rig = Rig::flat("<region> sample=x.ogg", Disk(vec![("x.ogg".into(), file)]));
        let reasons: Vec<_> = rig.bank.skipped().iter().map(|s| s.reason).collect();
        assert_eq!(reasons, [SkipReason::UnknownFormat], "{packet:?}");
    }
}
