//! Sample files of each format, encoded here, and what a bank reads of them.

use crate::{Disk, RATE, Rig, close};
use tutti_buffers::{AudioBuf, Interleaved, Planes};
use tutti_sfz::SkipReason;
use tutti_units::{Frame, SampleRate};

/// 100 frames of 16-bit mono, frame `i` at `i / 1000` of full scale, near enough.
fn audio() -> AudioBuf<i16> {
    let data: Vec<i16> = (0..100).map(|i| (i * 32_768 / 1000) as i16).collect();
    let rate = SampleRate::new(f64::from(RATE)).unwrap();
    AudioBuf::from_planes(rate, Planes::mono(&data))
}

/// Frame `i` of [`audio`] as a float.
fn frame(i: usize) -> f64 {
    (i * 32_768 / 1000) as f64 / 32_768.0
}

fn rig(name: &str, file: Vec<u8>, text: &str) -> Rig {
    let rig = Rig::flat(text, Disk(vec![(name.into(), file)]));
    assert_eq!(rig.bank.skipped(), [], "{name}");
    rig
}

fn played(rig: &mut Rig, key: u8, frames: usize) -> Vec<f32> {
    let on = rig.on(key);
    let mut voice = rig.voice(&on);
    rig.render(&mut voice, frames)
}

#[test]
fn a_flac_file_reads_its_frames() {
    let file = tutti_flac::encode(&audio()).unwrap();
    let mut rig = rig("x.flac", file, "<region> sample=x.flac");
    close(&played(&mut rig, 60, 90), frame);
}

#[test]
fn an_aiff_file_of_8_bits_is_a_sample() {
    let data: Vec<i8> = (0..100).map(|i| i - 50).collect();
    let rate = SampleRate::new(f64::from(RATE)).unwrap();
    let file = tutti_aiff::encode(&AudioBuf::from_planes(rate, Planes::mono(&data))).unwrap();
    let mut rig = rig("x.aif", file, "<region> sample=x.aif");
    close(&played(&mut rig, 60, 90), |i| (i as f64 - 50.0) / 128.0);
}

/// An AIFF file of [`audio`] with base note 48 and a sustain loop of frames 10 to 20 (the `INST`
/// and `MARK` chunks).
fn aiff_with_loop() -> Vec<u8> {
    let mut file = tutti_aiff::encode(&audio()).unwrap();
    // Markers 1 and 2 at frames 10 and 20.
    file.extend_from_slice(b"MARK\0\0\0\x12\0\x02");
    file.extend_from_slice(b"\0\x01\0\0\0\x0A\0\0");
    file.extend_from_slice(b"\0\x02\0\0\0\x14\0\0");
    // Base note 48; a forward sustain loop between the markers; no release loop.
    file.extend_from_slice(b"INST\0\0\0\x14\x30\0\0\x7F\x01\x7F\0\0");
    file.extend_from_slice(b"\0\x01\0\x01\0\x02\0\0\0\0\0\0");
    let size = (file.len() - 8) as u32;
    file[4..8].copy_from_slice(&size.to_be_bytes());
    file
}

/// A WAV file of [`audio`] with base note 48 and a loop of frames 10 to 20 (the `smpl` chunk).
fn wav_with_loop() -> Vec<u8> {
    let audio = audio();
    let mut encoder = tutti_wav::Encoder::<i16>::new(audio.spec()).unwrap();
    let mut instrument = tutti_wav::Instrument::new(48);
    instrument
        .loops
        .push(tutti_wav::Loop::new(Frame::new(10)..Frame::new(20)));
    encoder.set_instrument(&instrument).unwrap();
    let mut file = encoder.header().as_bytes().to_vec();
    let samples: Vec<i16> = (0..100).map(|i| (i * 32_768 / 1000) as i16).collect();
    encoder
        .encode(Interleaved::mono(&samples), &mut file)
        .unwrap();
    let header = encoder.finish(&mut file);
    file[..header.as_bytes().len()].copy_from_slice(header.as_bytes());
    file
}

/// A FLAC file made from a WAV file with a wavetable editor's chunk is a wavetable too: the
/// bank asks for its table.
///
/// Spec: sfz-synth/opcode/oscillator
#[test]
fn a_flac_file_keeps_the_wavetable_chunk_of_the_file_it_was_made_from() {
    let mut wav = wav_with_loop();
    wav.extend_from_slice(b"uhWT\x0C\0\0\0\0\0\0\0\x01\0\0\0\x64\0\0\0");
    let size = (wav.len() - 8) as u32;
    wav[4..8].copy_from_slice(&size.to_le_bytes());
    let file = flac_keeping(&wav, b"riff", b"data", u32::from_le_bytes);
    // [`Disk`] gives a table for 64 frames only, so this one of 100 frames is left out.
    let disk = Disk(vec![("x.flac".into(), file)]);
    let rig = Rig::flat("<region> sample=x.flac", disk);
    let reasons: Vec<_> = rig.bank.skipped().iter().map(|s| s.reason).collect();
    assert_eq!(reasons, [SkipReason::Wavetable]);
}

/// A FLAC file made from an AIFF file with a wavetable editor's chunk is not one, as sfizz reads
/// only the `riff` blocks of a FLAC file (`openFlac`): the bank takes it as a sample.
#[test]
fn a_flac_file_made_from_an_aiff_file_is_a_sample() {
    let mut aiff = aiff_with_loop();
    aiff.extend_from_slice(b"uhWT\0\0\0\x0C\0\0\0\0\x01\0\0\0\x64\0\0\0");
    let size = (aiff.len() - 8) as u32;
    aiff[4..8].copy_from_slice(&size.to_be_bytes());
    let skipped = |name: &str, file: Vec<u8>| {
        let text = format!("<region> sample={name}");
        let rig = Rig::flat(&text, Disk(vec![(name.into(), file)]));
        rig.bank
            .skipped()
            .iter()
            .map(|s| s.reason)
            .collect::<Vec<_>>()
    };
    // The AIFF file itself is marked: [`Disk`] has no table of its 100 frames.
    assert_eq!(skipped("x.aif", aiff.clone()), [SkipReason::Wavetable]);
    let file = flac_keeping(&aiff, b"aiff", b"SSND", u32::from_be_bytes);
    assert_eq!(skipped("x.flac", file), []);
}

/// A FLAC file of [`audio`] that keeps the chunks of `original` as `flac
/// --keep-foreign-metadata` does: APPLICATION blocks (RFC 9639 §8.4) of identifier `id`, the
/// first with the 12 bytes the file starts with and each other with one chunk, that of the
/// samples with its 8-byte header only.
fn flac_keeping(
    original: &[u8],
    id: &[u8; 4],
    samples: &[u8],
    size: fn([u8; 4]) -> u32,
) -> Vec<u8> {
    let mut chunks = vec![original[..12].to_vec()];
    let mut at = 12;
    while at < original.len() {
        let len = size(original[at + 4..at + 8].try_into().unwrap()) as usize;
        let whole = 8 + len + len % 2;
        let kept = if &original[at..at + 4] == samples {
            8
        } else {
            whole
        };
        chunks.push(original[at..at + kept].to_vec());
        at += whole;
    }
    let mut file = tutti_flac::encode(&audio()).unwrap();
    // The first block, STREAMINFO, ends at byte 42: its header's first bit says it is the last.
    let last = file[4] & 0x80;
    file[4] &= 0x7F;
    let mut blocks = Vec::new();
    for (n, chunk) in chunks.iter().enumerate() {
        let flag = if n + 1 == chunks.len() { last } else { 0 };
        // Block type 2, APPLICATION, and a 24-bit length.
        blocks.push(flag | 2);
        blocks.extend_from_slice(&((chunk.len() + 4) as u32).to_be_bytes()[1..]);
        blocks.extend_from_slice(id);
        blocks.extend_from_slice(chunk);
    }
    file.splice(42..42, blocks);
    file
}

/// Frames 0 to 20, then the loop of frames 10 to 20.
fn looped(i: usize) -> f64 {
    frame(if i < 20 { i } else { 10 + (i - 20) % 10 })
}

/// An AIFF file, with its root key and its sustain loop.
#[test]
fn an_aiff_file_reads_its_frames_root_key_and_loop() {
    let mut rig = rig(
        "x.aif",
        aiff_with_loop(),
        "<region> sample=x.aif pitch_keycenter=sample",
    );
    close(&played(&mut rig, 48, 40), looped);
}

/// A FLAC file made from a WAV or an AIFF file takes the root key and the loop that file states.
///
/// Spec: sfz-synth/opcode/pitch_keycenter#flac, sfz-synth/opcode/loop_mode#flac
#[test]
fn a_flac_file_reads_the_root_key_and_loop_of_the_file_it_was_made_from() {
    let wav = flac_keeping(&wav_with_loop(), b"riff", b"data", u32::from_le_bytes);
    let aiff = flac_keeping(&aiff_with_loop(), b"aiff", b"SSND", u32::from_be_bytes);
    for (kind, file) in [("riff", wav), ("aiff", aiff)] {
        let mut rig = rig(
            "x.flac",
            file,
            "<region> sample=x.flac pitch_keycenter=sample",
        );
        // At its root key the file plays at its own pitch.
        let got = played(&mut rig, 48, 40);
        assert_eq!(got.len(), 40, "{kind}");
        close(&got, looped);
    }
}
