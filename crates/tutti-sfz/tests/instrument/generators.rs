//! The sources no file holds, the noise added to a source and `stop_beats`: each against the
//! closed form of its samples.

use core::f64::consts::TAU;
use std::sync::{Arc, Weak};
use tutti_sfz::Tuning;

use assert_no_alloc::assert_no_alloc;
use tutti_buffers::AudioBuf;
use tutti_dsp_synthesis::{TableSize, Wavetable};
use tutti_sfz::{Bank, Inputs, SampleSource, Selector, SkipReason, SliceReader, Transport, Window};
use tutti_sfz_file::Text;
use tutti_units::{Beat, Bpm, SampleRate};

use crate::{Disk, NoSample, RATE, Rig, close, parse, strikes, unity, wav};

fn disk() -> Disk {
    Disk(vec![(
        "d.wav".into(),
        wav(&[&vec![0.5_f32; 16_000]], None, None),
    )])
}

/// The two sides of a note of `key` of the region `opcodes`, the controllers set first.
fn sides(opcodes: &str, key: u8, controllers: &[(u16, u8)], frames: usize) -> [Vec<f32>; 2] {
    let mut rig = Rig::flat(&format!("<region> {opcodes}"), disk());
    for &(number, value) in controllers {
        rig.cc(number, value);
    }
    let on = rig.on(key);
    let mut voice = rig.voice(&on);
    let mut planes = rig.render_all(&mut voice, frames, Tuning::default()).0;
    planes.truncate(2);
    planes.try_into().unwrap()
}

fn left(opcodes: &str, frames: usize) -> Vec<f32> {
    let [left, _] = sides(opcodes, 69, &[], frames);
    left
}

/// The cycles gone by at frame `n` of a tone of `hertz`.
fn cycles(hertz: f64, n: usize) -> f64 {
    hertz * n as f64 / f64::from(RATE)
}

fn sine(hertz: f64, n: usize) -> f64 {
    (TAU * cycles(hertz, n)).sin()
}

/// `*sine` sounds at its key's pitch from the start of a cycle, and `oscillator_phase` starts it
/// that many degrees on.
///
/// Spec: sfz-synth/opcode/oscillator_phase
#[test]
fn a_sine_sounds_at_its_keys_pitch_from_its_phase() {
    close(&left("sample=*sine", 4800), |n| sine(440.0, n));
    close(&left("sample=*sine oscillator_phase=90", 4800), |n| {
        (TAU * cycles(440.0, n)).cos()
    });
    close(&left("sample=*sine oscillator_phase=270", 4800), |n| {
        -(TAU * cycles(440.0, n)).cos()
    });
}

/// A negative phase is a random one, drawn for each voice.
///
/// Spec: sfz-synth/opcode/oscillator_phase
#[test]
fn a_negative_phase_is_drawn_for_each_voice() {
    let mut rig = Rig::flat("<region> sample=*sine oscillator_phase=-1", disk());
    let mut first = |key| {
        let on = rig.on(key);
        let mut voice = rig.voice(&on);
        rig.render(&mut voice, 1)[0]
    };
    let (a, b) = (first(69), first(69));
    assert!((a - b).abs() > 1e-3, "{a} {b}");
}

/// `*saw` rises from -1, `*square` is +1 for the first half of a cycle and `*triangle` turns at
/// the half.
#[test]
fn the_other_waves_have_their_shapes() {
    for wave in ["saw", "square", "triangle"] {
        let got = left(&format!("sample=*{wave}"), 1000);
        for (n, &x) in got.iter().enumerate() {
            let p = cycles(440.0, n).fract();
            // A step or a corner is smoothed over a frame on each side.
            let edge = [0.0, 0.5, 1.0].iter().any(|e| (p - e).abs() < 0.02);
            if edge {
                continue;
            }
            let want = match wave {
                "saw" => 2.0 * p - 1.0,
                "square" => {
                    if p < 0.5 {
                        1.0
                    } else {
                        -1.0
                    }
                }
                _ => 1.0 - 4.0 * (p - 0.5).abs(),
            };
            assert!((f64::from(x) - want).abs() < 1e-5, "{wave} {n}: {x}");
        }
    }
}

/// Three or more oscillators are a unison: each detuned by its part of `oscillator_detune`, and
/// crossing from the right side to the left.
///
/// Spec: sfz-synth/opcode/oscillator_multi, sfz-synth/opcode/oscillator_detune,
/// sfz-synth/opcode/oscillator_detune_onccN
#[test]
fn a_unison_spreads_its_oscillators_in_pitch_and_across_the_sides() {
    // The parts of the detune, from the page's table.
    let parts = [0.0, -1.0, 1.0, -0.25, 0.25, -0.5, 0.5, -0.75, 0.75];
    for voices in [3, 9] {
        let [l, r] = sides(
            &format!("sample=*sine oscillator_multi={voices} oscillator_detune=100"),
            69,
            &[],
            2048,
        );
        let mixed = |n: usize, side: fn(f64) -> f64| {
            (0..voices)
                .map(|i| {
                    let way = i as f64 / (voices - 1) as f64;
                    side(way) * sine(440.0 * 2f64.powf(parts[i] * 100.0 / 1200.0), n)
                })
                .sum::<f64>()
        };
        close(&l, |n| mixed(n, |way| way));
        close(&r, |n| mixed(n, |way| 1.0 - way));
        // A controller's detune adds to the opcode's before it is spread.
        let moved = sides(
            &format!("sample=*sine oscillator_multi={voices} oscillator_detune_oncc1=100"),
            69,
            &[(1, 127)],
            2048,
        );
        assert!(moved == [l, r], "{voices}");
    }
}

/// Two oscillators of `oscillator_mode=0` ring: the second, detuned and at the depth, times the
/// first. The depth's controllers multiply it.
///
/// Spec: sfz-synth/opcode/oscillator_mode, sfz-synth/opcode/oscillator_mod_depth,
/// sfz-synth/opcode/oscillator_mod_depth_onccN
#[test]
fn two_oscillators_ring_at_the_depth() {
    let ring = "sample=*sine oscillator_multi=2 oscillator_detune=1200";
    let product = |depth: f64| move |n| depth * sine(880.0, n) * sine(440.0, n);
    close(
        &left(&format!("{ring} oscillator_mod_depth=50"), 2048),
        product(0.5),
    );
    let moved = format!("{ring} oscillator_mod_depth=50 oscillator_mod_depth_oncc1=80");
    let [got, _] = sides(&moved, 69, &[(1, 127)], 2048);
    close(&got, product(0.4));
    let [got, _] = sides(&moved, 69, &[], 2048);
    close(&got, |_| 0.0);
}

/// `oscillator_mode=1` is phase modulation: the second oscillator times the depth is added to
/// the first's phase, in cycles.
///
/// Spec: sfz-synth/opcode/oscillator_mode
#[test]
fn mode_one_modulates_the_phase() {
    let got = left(
        "sample=*sine oscillator_mode=1 oscillator_mod_depth=40",
        2048,
    );
    close(&got, |n| {
        (TAU * (cycles(440.0, n) + 0.4 * sine(440.0, n))).sin()
    });
}

/// `oscillator_mode=2` is frequency modulation, `f (1 + depth * m)`, which runs the phase
/// backwards where the depth takes it below 0 Hz.
///
/// Spec: sfz-synth/opcode/oscillator_mode
#[test]
fn mode_two_modulates_the_frequency_through_zero() {
    for depth in [10, 250] {
        let carried: Vec<f64> = (0..2048)
            .scan(0.0_f64, |phase, n| {
                let x = (TAU * *phase).sin();
                let ratio = 1.0 + f64::from(depth) / 100.0 * sine(440.0, n);
                *phase += 440.0 * ratio / f64::from(RATE);
                Some(x)
            })
            .collect();
        let got = left(
            &format!("sample=*sine oscillator_mode=2 oscillator_mod_depth={depth}"),
            2048,
        );
        close(&got, |n| carried[n]);
    }
}

/// The smoothing of the depth's controller is a one-pole, moved once a period.
///
/// Spec: sfz-synth/opcode/oscillator_mod_smoothccN
#[test]
fn the_modulation_depth_moves_smoothed() {
    let mut rig = Rig::flat(
        "<region> sample=*sine oscillator_multi=2 oscillator_mod_depth=100 \
         oscillator_mod_depth_oncc1=100 oscillator_mod_smoothcc1=100",
        disk(),
    );
    let on = rig.on(69);
    let mut voice = rig.voice(&on);
    rig.render(&mut voice, 640);
    rig.cc(1, 127);
    let got = rig.render(&mut voice, 1280);
    let kept = (-64.0 / 4800.0_f64).exp();
    close(&got, |n| {
        let depth = 1.0 - kept.powi((n / 64) as i32 + 1);
        depth * sine(440.0, n + 640) * sine(440.0, n + 640)
    });
}

/// `*noise` is white, uniform over full scale, with each side of its own.
#[test]
fn a_noise_generator_is_white_on_each_side() {
    let [l, r] = sides("sample=*noise", 60, &[], 16_000);
    for side in [&l, &r] {
        assert!(side.iter().all(|x| (-1.0..1.0).contains(x)));
        let power = side.iter().map(|&x| f64::from(x * x)).sum::<f64>() / 16_000.0;
        assert!((power - 1.0 / 3.0).abs() < 0.01, "{power}");
    }
    assert!(l != r);
}

/// `noise_level` adds white noise at that level to the source, the same on both sides unless
/// `noise_stereo`.
///
/// Spec: sfz-synth/opcode/noise_level, sfz-synth/opcode/noise_level_onccN, sfz-synth/opcode/noise_stereo,
/// sfz-synth/value/noise_stereo/on, sfz-synth/value/noise_stereo/off, sfz-synth/opcode/noise_filter,
/// sfz-synth/value/noise_filter/off
#[test]
fn noise_is_added_to_the_source_at_its_level() {
    let gain = 10f64.powf(-6.0 / 20.0);
    // Every note here is struck after the same controller, so each draws the same stream.
    let sides = |opcodes: &str, frames| sides(opcodes, 60, &[(1, 127)], frames);
    let left = |opcodes: &str| {
        let [left, _] = sides(opcodes, 2048);
        left
    };
    let [l, r] = sides("sample=*silence noise_level=-6", 16_000);
    assert!(l == r);
    assert!(l.iter().all(|&x| f64::from(x.abs()) <= gain));
    let power = l.iter().map(|&x| f64::from(x * x)).sum::<f64>() / 16_000.0;
    assert!((power / (gain * gain / 3.0) - 1.0).abs() < 0.03, "{power}");
    let quieter = left("sample=*silence noise_level=-26");
    close(&quieter, |n| f64::from(l[n]) / 10.0);
    let over = left("sample=d.wav noise_level=-6");
    close(&over, |n| 0.5 + f64::from(l[n]));
    for same in [
        "noise_level=-20 noise_level_oncc1=14",
        "noise_level=-6 noise_stereo=off noise_filter=off",
    ] {
        assert!(
            left(&format!("sample=*silence {same}")) == l[..2048],
            "{same}"
        );
    }
    let [wide_l, wide_r] = sides("sample=d.wav noise_level=-6 noise_stereo=on", 2048);
    assert!(wide_l == over && wide_r != wide_l);
}

/// `noise_filter=pink` makes the added noise pink: its frame-to-frame steps are far smaller than
/// white noise's, whose power is twice its samples'.
///
/// Spec: sfz-synth/opcode/noise_filter, sfz-synth/value/noise_filter/pink
#[test]
fn pink_noise_falls_with_frequency() {
    let steps = |opcodes: &str| {
        let got = left(&format!("sample=*silence noise_level=0 {opcodes}"), 16_000);
        let power = |x: &mut dyn Iterator<Item = f32>| x.map(|x| f64::from(x * x)).sum::<f64>();
        power(&mut got.windows(2).map(|w| w[1] - w[0])) / power(&mut got.iter().copied())
    };
    assert!((steps("") - 2.0).abs() < 0.1);
    assert!(steps("noise_filter=pink") < 0.5);
}

/// The envelopes and LFOs move the noise level in decibels, by their own depth and their
/// controllers'.
///
/// Spec: sfz-synth/opcode/egN_noiselevel, sfz-synth/opcode/egN_noiselevel_onccX, sfz-synth/opcode/lfoN_noiselevel,
/// sfz-synth/opcode/lfoN_noiselevel_onccX, sfz-synth/opcode/lfoN_noiselevel_stepccX
#[test]
fn envelopes_and_lfos_move_the_noise_level() {
    let made = |opcodes: &str| {
        let text = format!("sample=*silence noise_level=-20 {opcodes}");
        let [got, _] = sides(&text, 69, &[(1, 127)], 2048);
        got
    };
    let want = made("noise_level_oncc1=14");
    let lfo = "lfo01_steps=1 lfo01_step1=100";
    for generator in [
        "eg01_level0=1 eg01_noiselevel=14".into(),
        "eg01_level0=1 eg01_noiselevel_oncc1=14".into(),
        format!("{lfo} lfo01_noiselevel=14"),
        format!("{lfo} lfo01_noiselevel_oncc1=14"),
        // In steps of 7: all of the depth is its two steps.
        format!("{lfo} lfo01_noiselevel_oncc1=14 lfo01_noiselevel_stepcc1=7"),
    ] {
        assert!(made(&generator) == want, "{generator}");
    }
}

/// The smoothing of a noise level's controller is a one-pole, moved once a period.
///
/// Spec: sfz-synth/opcode/noise_level_smoothccN, sfz-synth/opcode/lfoN_noiselevel_smoothccX
#[test]
fn a_noise_level_moves_smoothed() {
    for moved in [
        "noise_level_oncc1=20 noise_level_smoothcc1=100",
        "lfo01_steps=1 lfo01_step1=100 lfo01_noiselevel_oncc1=20 lfo01_noiselevel_smoothcc1=100",
    ] {
        let made = |opcodes: &str| {
            let mut rig = Rig::flat(
                &format!("<region> sample=*silence noise_level=-20 {opcodes}"),
                disk(),
            );
            let on = rig.on(69);
            let mut voice = rig.voice(&on);
            rig.render(&mut voice, 640);
            rig.cc(1, 127);
            rig.render(&mut voice, 1280)
        };
        let still = made("");
        let got = made(moved);
        let kept = (-64.0 / 4800.0_f64).exp();
        close(&got, |n| {
            let way = 1.0 - kept.powi((n / 64) as i32 + 1);
            f64::from(still[n]) * 10f64.powf(20.0 * way / 20.0)
        });
    }
}

/// `stop_beats` turns the voice off that many beats after the note-on, over the 6 ms of
/// `off_mode=fast`; with no tempo it does nothing.
///
/// Spec: sfz-synth/opcode/stop_beats
#[test]
fn a_region_stops_after_its_beats() {
    let play = |opcodes: &str, tempo: Option<f64>| {
        let mut rig = Rig::flat(&format!("<region> sample=d.wav {opcodes}"), disk());
        rig.world.transport = tempo.map(|tempo| Transport {
            tempo: Bpm::new(tempo).unwrap(),
            position: Beat::new(0.0),
            playing: true,
        });
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        (rig.render(&mut voice, 2000), voice.is_ended())
    };
    // 0.02 of a beat at 120 is 480 frames.
    let (got, ended) = play("stop_beats=0.02", Some(120.0));
    close(&got[..480], |_| 0.5);
    assert!(got[481] < 0.5 && got[481] > 0.0);
    assert!(got[800..].iter().all(|&x| x == 0.0));
    assert!(ended);
    // The delay counts toward it, and a stop before the delay is over sounds nothing.
    let (got, _) = play("delay_beats=0.01 stop_beats=0.02", Some(120.0));
    close(&got[..480], |n| if n < 240 { 0.0 } else { 0.5 });
    assert!(got[481] < 0.5);
    let (got, ended) = play("delay_beats=0.02 stop_beats=0.01", Some(120.0));
    assert!(ended && got.iter().all(|&x| x == 0.0));
    let (got, ended) = play("stop_beats=0.02", None);
    close(&got, |_| 0.5);
    assert!(!ended);
}

/// A disk whose `t.wav` is one cycle of a sine in 64 frames, its second channel another wave.
fn cycle() -> Disk {
    let sine: Vec<f32> = (0..64)
        .map(|i| (TAU * f64::from(i) / 64.0).sin() as f32)
        .collect();
    let other = vec![0.5_f32; 64];
    Disk(vec![("t.wav".into(), wav(&[&sine, &other], None, None))])
}

fn table_sides(opcodes: &str, key: u8, frames: usize) -> [Vec<f32>; 2] {
    let mut rig = Rig::flat(&format!("<region> sample=t.wav {opcodes}"), cycle());
    let on = rig.on(key);
    let mut voice = rig.voice(&on);
    let mut planes = rig.render_all(&mut voice, frames, Tuning::default()).0;
    planes.truncate(2);
    planes.try_into().unwrap()
}

/// The output of a 64-sample table against the exact wave: within the interpolation bound of one
/// harmonic, `4/81 w^3 + w^4 / 384`, of amplitude `gain`.
fn near_table(got: &[f32], gain: f64, want: impl Fn(usize) -> f64) {
    let w = TAU / 64.0;
    let bound = gain * (4.0 / 81.0 * w * w * w + w * w * w * w / 384.0) + 1e-5;
    for (n, &x) in got.iter().enumerate() {
        let want = want(n);
        assert!(
            (f64::from(x) - want).abs() <= bound,
            "frame {n}: {x}, expected {want}"
        );
    }
}

/// `oscillator=on` plays a file's first channel as one cycle, at the key's pitch and past the
/// file's end.
///
/// Spec: sfz-synth/opcode/oscillator, sfz-synth/value/oscillator/on
#[test]
fn a_file_read_as_a_wavetable_is_one_cycle_at_the_keys_pitch() {
    for (key, hertz) in [(69, 440.0), (81, 880.0)] {
        let [l, r] = table_sides("oscillator=on oscillator_quality=2", key, 2048);
        near_table(&l, 1.0, |n| sine(hertz, n));
        assert_eq!(l, r);
    }
}

/// `oscillator=off`, and a region that says nothing, play the file as a sample, which ends.
///
/// Spec: sfz-synth/value/oscillator/off
#[test]
fn a_file_is_a_sample_with_oscillator_off() {
    for opcodes in ["oscillator=off", ""] {
        let [l, r] = table_sides(opcodes, 60, 2048);
        assert!(
            l[16] > 0.9 && r[16] == 0.5,
            "{opcodes}: {} {}",
            l[16],
            r[16]
        );
        assert!(l[100..].iter().all(|&x| x == 0.0), "{opcodes}");
    }
}

/// `file` with a chunk after its last one, the size in its header made to hold it or left.
fn with_chunk(mut file: Vec<u8>, id: &[u8; 4], body: &[u8], counted: bool) -> Vec<u8> {
    file.extend_from_slice(id);
    file.extend_from_slice(&(body.len() as u32).to_le_bytes());
    file.extend_from_slice(body);
    if body.len() % 2 == 1 {
        file.push(0);
    }
    if counted {
        let size = (file.len() - 8) as u32;
        file[4..8].copy_from_slice(&size.to_le_bytes());
    }
    file
}

/// [`cycle`]'s file as an RF64 file: the sizes of the file and of its samples in a `ds64`
/// chunk.
fn rf64(file: &[u8]) -> Vec<u8> {
    let data = file.windows(4).position(|w| w == b"data").unwrap();
    let data_len = u32::from_le_bytes(file[data + 4..data + 8].try_into().unwrap());
    let mut out = b"RF64\xFF\xFF\xFF\xFFWAVEds64\x1C\0\0\0".to_vec();
    // The file is 36 bytes longer, of which 8 are not counted.
    out.extend_from_slice(&(file.len() as u64 + 28).to_le_bytes());
    out.extend_from_slice(&u64::from(data_len).to_le_bytes());
    out.extend_from_slice(&[0; 12]);
    out.extend_from_slice(&file[12..data + 4]);
    out.extend_from_slice(&[0xFF; 4]);
    out.extend_from_slice(&file[data + 8..]);
    out
}

/// `file`, an AIFF file, with a chunk after its last one, the size in its header made to hold it
/// or left.
fn with_aiff_chunk(mut file: Vec<u8>, id: &[u8; 4], body: &[u8], counted: bool) -> Vec<u8> {
    file.extend_from_slice(id);
    file.extend_from_slice(&(body.len() as u32).to_be_bytes());
    file.extend_from_slice(body);
    if body.len() % 2 == 1 {
        file.push(0);
    }
    if counted {
        let size = (file.len() - 8) as u32;
        file[4..8].copy_from_slice(&size.to_be_bytes());
    }
    file
}

/// [`cycle`]'s wave as an AIFF file of 32-bit integers and as an AIFF-C file of 32-bit floats.
fn aiff_cycles() -> [Vec<u8>; 2] {
    let sine: Vec<f64> = (0..64).map(|i| (TAU * f64::from(i) / 64.0).sin()).collect();
    let rate = SampleRate::new(f64::from(RATE)).unwrap();
    let ints: Vec<i32> = sine.iter().map(|x| (x * 2_147_483_647.0) as i32).collect();
    let floats: Vec<f32> = sine.iter().map(|&x| x as f32).collect();
    let files = [
        tutti_aiff::encode(&AudioBuf::from_mono(rate, &ints)).unwrap(),
        tutti_aiff::encode(&AudioBuf::from_mono(rate, &floats)).unwrap(),
    ];
    assert_eq!([&files[0][8..12], &files[1][8..12]], [b"AIFF", b"AIFC"]);
    files
}

/// Each wavetable editor's chunk, as long as sfizz asks for.
const MARKS: [(&[u8; 4], &[u8]); 4] = [
    (b"clm ", b"<!>2048 01000000"),
    (b"srge", &[1, 0, 0, 0, 64, 0, 0, 0]),
    (b"srgo", &[1, 0, 0, 0, 64, 0, 0, 0]),
    (b"uhWT", &[0, 0, 0, 0, 1, 0, 0, 0, 64, 0, 0, 0]),
];

/// Whether a region that says `opcodes` plays `file` past its 64 frames, as a wave.
fn is_a_wave(file: Vec<u8>, opcodes: &str) -> bool {
    let text = format!("<region> sample=t.wav oscillator_quality=2 {opcodes}");
    let mut rig = Rig::flat(&text, Disk(vec![("t.wav".into(), file)]));
    let on = rig.on(69);
    let mut voice = rig.voice(&on);
    let left = rig
        .render_all(&mut voice, 2048, Tuning::default())
        .0
        .swap_remove(0);
    if left[100..].iter().all(|&x| x == 0.0) {
        return false;
    }
    near_table(&left, 1.0, |n| sine(440.0, n));
    true
}

/// With `oscillator` unset, a file with a wavetable editor's chunk is a wave, and
/// `oscillator=off` still plays it as a sample.
///
/// Spec: sfz-synth/opcode/oscillator
#[test]
fn a_file_with_a_wavetable_chunk_is_a_wave() {
    let plain = cycle().0.remove(0).1;
    assert!(!is_a_wave(plain.clone(), ""));
    for (id, body) in MARKS {
        let name = id.escape_ascii();
        let marked = with_chunk(plain.clone(), id, body, true);
        assert!(is_a_wave(marked.clone(), ""), "{name}");
        assert!(!is_a_wave(marked, "oscillator=off"), "{name}");
        // A program that appends a chunk can leave the header's size as it was.
        let appended = with_chunk(plain.clone(), id, body, false);
        assert!(is_a_wave(appended, ""), "{name} past the end");
        assert!(
            is_a_wave(with_chunk(rf64(&plain), id, body, false), ""),
            "{name} in RF64"
        );
    }
}

/// An AIFF or AIFF-C file with a wavetable editor's chunk is a wave too, the editor's bytes as
/// in a WAV file (sfizz's `openAiff`).
///
/// Spec: sfz-synth/opcode/oscillator
#[test]
fn an_aiff_file_with_a_wavetable_chunk_is_a_wave() {
    for plain in aiff_cycles() {
        let form = plain[8..12].escape_ascii().to_string();
        assert!(!is_a_wave(plain.clone(), ""), "{form}");
        for (id, body) in MARKS {
            let name = format!("{form} {}", id.escape_ascii());
            let marked = with_aiff_chunk(plain.clone(), id, body, true);
            assert!(is_a_wave(marked.clone(), ""), "{name}");
            assert!(!is_a_wave(marked, "oscillator=off"), "{name}");
            let appended = with_aiff_chunk(plain.clone(), id, body, false);
            assert!(is_a_wave(appended, ""), "{name} past the end");
            let short = with_aiff_chunk(plain.clone(), id, &body[..body.len() - 1], true);
            assert!(!is_a_wave(short, ""), "{name} short");
        }
    }
}

/// A chunk that is too short, or a `clm ` with no cycle length, marks nothing, and nor does a
/// chunk that the file ends within.
///
/// Spec: sfz-synth/opcode/oscillator
#[test]
fn a_faulty_wavetable_chunk_marks_nothing() {
    let plain = cycle().0.remove(0).1;
    for (id, body) in MARKS {
        let name = id.escape_ascii();
        let short = with_chunk(plain.clone(), id, &body[..body.len() - 1], true);
        assert!(!is_a_wave(short, ""), "{name} short");
        let mut cut = with_chunk(plain.clone(), id, &[body, &[0; 4]].concat(), true);
        cut.truncate(cut.len() - 2);
        assert!(!is_a_wave(cut, ""), "{name} cut");
    }
    let wordless = with_chunk(plain.clone(), b"clm ", b"<!>wave 01000000", true);
    assert!(!is_a_wave(wordless, ""));
    // A `srge` chunk is read in place of a `srgo` chunk, even a faulty one.
    let both = with_chunk(plain, b"srge", &[0; 4], true);
    assert!(!is_a_wave(with_chunk(both, b"srgo", MARKS[2].1, true), ""));
}

/// The unison, ring and frequency modulation of the generators are a table's too.
#[test]
fn a_table_takes_the_oscillator_opcodes() {
    // Three oscillators a semitone apart: the middle one on both sides at half, the outer ones
    // on one side each.
    let [l, r] = table_sides(
        "oscillator=on oscillator_quality=2 oscillator_multi=3 oscillator_detune=100",
        69,
        1024,
    );
    let at = |cents: f64, n| sine(440.0 * (cents / 1200.0).exp2(), n);
    near_table(&l, 1.5, |n| 0.5 * at(-100.0, n) + at(100.0, n));
    near_table(&r, 1.5, |n| at(0.0, n) + 0.5 * at(-100.0, n));
    let [ring, _] = table_sides(
        "oscillator=on oscillator_quality=2 oscillator_multi=2 oscillator_mod_depth=100",
        69,
        1024,
    );
    near_table(&ring, 2.0, |n| sine(440.0, n) * sine(440.0, n));
    let carried: Vec<f64> = (0..1024)
        .scan(0.0_f64, |phase, n| {
            let x = (TAU * *phase).sin();
            *phase += 440.0 * (1.0 + 0.1 * sine(440.0, n)) / f64::from(RATE);
            Some(x)
        })
        .collect();
    let [moved, _] = table_sides(
        "oscillator=on oscillator_quality=2 oscillator_mode=2 oscillator_mod_depth=10",
        69,
        1024,
    );
    // The modulator's error adds up in the carrier's phase.
    for (n, (&x, &want)) in moved.iter().zip(&carried).enumerate() {
        assert!((f64::from(x) - want).abs() < 1e-3, "frame {n}: {x} {want}");
    }
}

/// A source with no table for a file leaves its region out, and names why.
#[test]
fn a_region_with_no_table_is_left_out() {
    let rig = Rig::flat("<region> sample=d.wav oscillator=on", disk());
    let skipped: Vec<_> = rig.bank.skipped().iter().map(|s| s.reason).collect();
    assert_eq!(skipped, [SkipReason::Wavetable]);
}

/// [`cycle`], keeping an eye on the table it hands out without a share in it.
struct Lending(Disk, Weak<Wavetable<f32>>);

impl SampleSource for Lending {
    type Reader<'a> = SliceReader<'a>;
    type Error = NoSample;

    fn open(&self, path: &Text) -> Result<SliceReader<'_>, NoSample> {
        self.0.open(path)
    }

    fn wavetable(&mut self, path: &Text, cycle: &[f32]) -> Option<Arc<Wavetable<f32>>> {
        let table = self.0.wavetable(path, cycle)?;
        self.1 = Arc::downgrade(&table);
        Some(table)
    }
}

/// A voice holds no share in its bank's tables: the bank dropped, its table is gone while the
/// voice still has it to play, and starting the voice again over another bank frees nothing,
/// which `assert_no_alloc` would count.
#[test]
fn a_voice_frees_no_table() {
    let mut rig = Rig::flat("<region> sample=*sine", disk());
    let mut source = Lending(cycle(), Weak::new());
    let text = unity("<region> sample=t.wav oscillator=on");
    let lent = Bank::new(&parse(&text), &mut source).unwrap();
    let other = std::mem::replace(&mut rig.bank, lent);
    rig.selector = Selector::new(&rig.bank, 1);
    let on = rig.on(69);
    let mut voice = rig.voice(&on);
    rig.render(&mut voice, 256);
    assert!(source.1.upgrade().is_some());

    rig.bank = other;
    assert!(source.1.upgrade().is_none());
    let mut next = Rig::flat("<region> sample=*sine", disk());
    let strike = strikes(&next.on(69))[0];
    let inputs = Inputs {
        instrument: next.selector.state(),
        world: &next.world,
        sinc: &next.sinc,
        window: &Window::new(),
    };
    assert_no_alloc(|| voice.start(&next.bank, strike, &inputs));
    close(&next.render(&mut voice, 256), |n| sine(440.0, n));
}

/// A table starts at `oscillator_phase`, and a negative one is drawn for each voice.
///
/// Spec: sfz-synth/opcode/oscillator_phase
#[test]
fn a_table_starts_at_its_phase() {
    let [l, _] = table_sides(
        "oscillator=on oscillator_quality=2 oscillator_phase=90",
        69,
        1024,
    );
    near_table(&l, 1.0, |n| (TAU * cycles(440.0, n)).cos());
    let mut rig = Rig::flat(
        "<region> sample=t.wav oscillator=on oscillator_phase=-1",
        cycle(),
    );
    let mut first = || {
        let on = rig.on(69);
        let mut voice = rig.voice(&on);
        rig.render(&mut voice, 1)[0]
    };
    let (a, b) = (first(), first());
    assert!((a - b).abs() > 1e-3, "{a} {b}");
}

/// A table takes phase modulation as phase modulation, and frequency modulation backwards
/// through 0 Hz.
///
/// Spec: sfz-synth/opcode/oscillator_mode
#[test]
fn a_table_is_modulated_in_phase_and_through_zero() {
    let [moved, _] = table_sides(
        "oscillator=on oscillator_quality=2 oscillator_mode=1 oscillator_mod_depth=40",
        69,
        1024,
    );
    // The modulator's error is in the phase too, `0.4 * 2 pi` of it.
    near_table(&moved, 1.0 + 0.4 * TAU, |n| {
        (TAU * (cycles(440.0, n) + 0.4 * sine(440.0, n))).sin()
    });
    let carried: Vec<f64> = (0..1024)
        .scan(0.0_f64, |phase, n| {
            let x = (TAU * *phase).sin();
            *phase += 440.0 * (1.0 + 2.5 * sine(440.0, n)) / f64::from(RATE);
            Some(x)
        })
        .collect();
    let [through, _] = table_sides(
        "oscillator=on oscillator_quality=2 oscillator_mode=2 oscillator_mod_depth=250",
        69,
        1024,
    );
    for (n, (&x, &want)) in through.iter().zip(&carried).enumerate() {
        assert!((f64::from(x) - want).abs() < 2e-3, "frame {n}: {x} {want}");
    }
}

/// `oscillator_quality` 0 reads the sample nearest and 1 a line between two, which is what a
/// region that says nothing reads; 2 is a cubic.
///
/// Spec: sfz-synth/opcode/oscillator_quality
#[test]
fn a_table_is_read_as_its_quality_says() {
    let sample = |i: usize| f64::from((TAU * (i % 64) as f64 / 64.0).sin() as f32);
    let at = |n: usize| cycles(440.0, n) * 64.0;
    let read = |quality: &str| {
        let [l, _] = table_sides(&format!("oscillator=on {quality}"), 69, 1024);
        l
    };
    close(&read("oscillator_quality=0"), |n| {
        sample(at(n).round() as usize)
    });
    for quality in ["oscillator_quality=1", ""] {
        close(&read(quality), |n| {
            let (i, t) = (at(n) as usize, at(n).fract());
            sample(i) + t * (sample(i + 1) - sample(i))
        });
    }
    near_table(&read("oscillator_quality=2"), 1.0, |n| sine(440.0, n));
}

/// [`cycle`], with a table whose mip level `j` is the cycle at `(j + 1) / 10`, so that a level
/// is told by its loudness.
struct Levelled(Disk);

impl SampleSource for Levelled {
    type Reader<'a> = SliceReader<'a>;
    type Error = NoSample;

    fn open(&self, path: &Text) -> Result<SliceReader<'_>, NoSample> {
        self.0.open(path)
    }

    fn wavetable(&mut self, _: &Text, cycle: &[f32]) -> Option<Arc<Wavetable<f32>>> {
        let levels = (1..=5_u8)
            .flat_map(|level| cycle.iter().map(move |x| x * f32::from(level) / 10.0))
            .collect();
        Wavetable::from_levels(TableSize::new(64)?, levels)
            .ok()
            .map(Arc::new)
    }
}

/// `oscillator_quality` 3 blends two mip levels, by the octave the pitch is in; below it one
/// level is read. Key 83 is 987.77 Hz, between a 64-sample table's 750 Hz and 1500 Hz.
///
/// Spec: sfz-synth/opcode/oscillator_quality
#[test]
fn quality_three_blends_two_levels() {
    let hertz = 440.0 * (14.0_f64 / 12.0).exp2();
    for (quality, gain) in [(2, 0.1), (3, 0.1 * (1.0 + (hertz / 750.0).log2()))] {
        let text = unity(&format!(
            "<region> sample=t.wav oscillator=on oscillator_quality={quality}"
        ));
        let mut rig = Rig::flat("<region> sample=*sine", disk());
        rig.bank = Bank::new(&parse(&text), &mut Levelled(cycle())).unwrap();
        rig.selector = Selector::new(&rig.bank, 1);
        let on = rig.on(83);
        let mut voice = rig.voice(&on);
        let got = rig.render(&mut voice, 512);
        near_table(&got, 1.0, |n| gain * sine(hertz, n));
    }
}
