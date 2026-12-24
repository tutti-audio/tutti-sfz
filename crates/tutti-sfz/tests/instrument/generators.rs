//! The sources no file holds, the noise added to a source and `stop_beats`: each against the
//! closed form of its samples.

use core::f64::consts::TAU;

use tutti_sfz::Transport;
use tutti_units::{Beat, Bpm};

use crate::{Disk, RATE, Rig, close, wav};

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
    let mut planes = rig.render_all(&mut voice, frames, 0.0).0;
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
