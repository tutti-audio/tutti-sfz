//! FLAC files built bit by bit here, for what the encoder does not write.

use crate::{Disk, Rig, close};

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

/// A FLAC stream of these blocks, its STREAMINFO that of the first (RFC 9639 §8.2, §9):
/// verbatim subframes in frames numbered in turn. The format may change from one to the next.
pub(crate) fn flac(blocks: &[Block]) -> Vec<u8> {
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
            // The samples, each of its depth, the subframe filled to a whole byte with zeros.
            // A frame pads only at its end, so the depths here keep a subframe of 64 samples
            // at whole bytes.
            let bits = block.bits.1;
            let (mut pending, mut count) = (0_u64, 0);
            for i in 0..LENGTH {
                let sample = value(bits, i) as u64 & ((1 << bits) - 1);
                pending = pending << bits | sample;
                count += bits;
                while count >= 8 {
                    count -= 8;
                    file.push((pending >> count) as u8);
                }
            }
        }
        let check = crc(&file[start..], 16, 0x8005) as u16;
        file.extend(check.to_be_bytes());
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
