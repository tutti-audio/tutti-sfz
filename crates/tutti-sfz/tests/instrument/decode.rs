//! Sample files of each format, encoded here, and what a bank reads of them.

use crate::{Disk, RATE, Rig, close};
use tutti_buffers::{AudioBuf, Planes};
use tutti_units::SampleRate;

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

/// An AIFF file, with its root key and its sustain loop (the `INST` and `MARK` chunks).
#[test]
fn an_aiff_file_reads_its_frames_root_key_and_loop() {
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
    let mut rig = rig(
        "x.aif",
        file,
        "<region> sample=x.aif pitch_keycenter=sample",
    );
    close(&played(&mut rig, 48, 40), |i| {
        frame(if i < 20 { i } else { 10 + (i - 20) % 10 })
    });
}
