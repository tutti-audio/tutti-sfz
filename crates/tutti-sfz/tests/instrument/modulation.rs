//! Envelopes, LFOs and variables: against their analytic values, against the static opcode that
//! says the same, and bit for bit against the tutti-dsp pieces they are built from.
//!
//! The controls are read every 64 frames: the gain reaches period `k`'s value at frame
//! `64 k + 63`, and the pitch of period `k` is that of all its frames.

use core::f64::consts::PI;
use tutti_sfz::Tuning;

use tutti_dsp_oscillator::{Lfo, LfoWave, SubWave};
use tutti_sfz::{MAX_FLEX_ENVELOPES, MAX_FLEX_POINTS, MAX_LFOS};
use tutti_units::{FrequencyRatio, Hz, Samples};

use crate::*;

const PERIOD: usize = 64;

/// Frames that look like white noise, the same every time.
fn noise(frames: usize) -> Vec<f32> {
    let mut x = 0x2545_f491_u32;
    (0..frames)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 8) as f32 / 16_777_216.0 - 0.5
        })
        .collect()
}

/// `d.wav` a constant 0.5, `r.wav` a ramp, `n.wav` noise, `s.wav` 0.5 left and 0.25 right.
fn disk() -> Disk {
    Disk(vec![
        ("d.wav".into(), wav(&[&vec![0.5_f32; 16_000]], None, None)),
        ("r.wav".into(), wav(&[&ramp(16_000)], None, None)),
        ("n.wav".into(), wav(&[&noise(8_000)], None, None)),
        (
            "s.wav".into(),
            wav(&[&vec![0.5_f32; 8_000], &vec![0.25_f32; 8_000]], None, None),
        ),
    ])
}

/// A note of key 60 at velocity 100 of the region `opcodes`, the controllers set first.
fn play(opcodes: &str, controllers: &[(u16, u8)]) -> (Rig, Voice<f32>) {
    let mut rig = Rig::flat(&format!("<region> {opcodes}"), disk());
    for &(number, value) in controllers {
        rig.cc(number, value);
    }
    let on = rig.on(60);
    let voice = rig.voice(&on);
    (rig, voice)
}

fn sound(opcodes: &str, controllers: &[(u16, u8)], frames: usize) -> Vec<Vec<f32>> {
    let (rig, mut voice) = play(opcodes, controllers);
    let mut planes = rig.render_all(&mut voice, frames, Tuning::default()).0;
    planes.truncate(2);
    planes
}

fn left(opcodes: &str, frames: usize) -> Vec<f32> {
    sound(opcodes, &[], frames).swap_remove(0)
}

/// `moved` with its controllers sounds bit for bit as `same`.
#[track_caller]
fn equals(sample: &str, moved: &str, controllers: &[(u16, u8)], same: &str) {
    let got = sound(&format!("sample={sample} {moved}"), controllers, 2048);
    let want = sound(&format!("sample={sample} {same}"), &[], 2048);
    assert!(got == want, "`{moved}` is not `{same}`");
}

/// `moved` does not sound as `other`, so an equality of it says something.
#[track_caller]
fn differs(sample: &str, moved: &str, other: &str) {
    let got = sound(&format!("sample={sample} {moved}"), &[], 2048);
    let want = sound(&format!("sample={sample} {other}"), &[], 2048);
    assert!(got != want, "`{moved}` is `{other}`");
}

/// The gain of period `k` over a constant 0.5: the frame at which the voice has reached it.
fn gains(out: &[f32]) -> Vec<f64> {
    out.as_chunks::<PERIOD>()
        .0
        .iter()
        .map(|c| f64::from(c[PERIOD - 1]) / 0.5)
        .collect()
}

#[track_caller]
fn near(got: f64, want: f64, what: &str) {
    assert!((got - want).abs() < 1e-5, "{what}: {got}, expected {want}");
}

fn decibels(x: f64) -> f64 {
    10_f64.powf(x / 20.0)
}

/// The frames of the ramp `r.wav` read with `cents(k)` over period `k`.
fn pitched(frames: usize, cents: impl Fn(usize) -> f64) -> Vec<f64> {
    let mut at = 0.0;
    (0..frames)
        .map(|n| {
            let value = at / 1000.0;
            at += (cents(n / PERIOD) / 1200.0).exp2();
            value
        })
        .collect()
}

#[track_caller]
fn reads(opcodes: &str, controllers: &[(u16, u8)], cents: impl Fn(usize) -> f64) {
    let got = sound(&format!("sample=r.wav {opcodes}"), controllers, 2048).swap_remove(0);
    for (n, (&x, want)) in got.iter().zip(pitched(2048, cents)).enumerate() {
        // The first and the last frames of a voice read past the sample's ends.
        if n > 1 {
            assert!(
                (f64::from(x) - want).abs() < 2e-5,
                "`{opcodes}` frame {n}: {x}, expected {want}"
            );
        }
    }
}

/// Spec: sfz-synth/opcode/pitcheg_depth, sfz-synth/opcode/pitch_depth,
/// sfz-synth/opcode/pitcheg_attack, sfz-synth/opcode/pitch_attack, sfz-synth/opcode/pitcheg_delay,
/// sfz-synth/opcode/pitch_delay, sfz-synth/opcode/pitcheg_hold, sfz-synth/opcode/pitch_hold,
/// sfz-synth/opcode/pitcheg_sustain, sfz-synth/opcode/pitch_sustain,
/// sfz-synth/opcode/pitcheg_start
#[test]
fn the_pitch_envelope_moves_the_read_rate() {
    // The level of period `k` is that of its first frame, `64 k + 1` frames in.
    let at = |k: usize| (64 * k + 1) as f64;
    // Delay 480 frames, then 0 to 1 over 960 frames, then a sustain at 1.
    for name in ["pitcheg", "pitch"] {
        reads(
            &format!("{name}_depth=1200 {name}_delay=0.01 {name}_attack=0.02 {name}_sustain=100"),
            &[],
            |k| 1200.0 * ((at(k) - 480.0) / 960.0).clamp(0.0, 1.0),
        );
    }
    // From the start level 50 %, a hold of 960 frames, then nothing.
    for name in ["pitcheg", "pitch"] {
        reads(&format!("{name}_depth=-600 {name}_hold=0.02"), &[], |k| {
            if at(k) <= 960.0 { -600.0 } else { 0.0 }
        });
    }
    reads(
        "pitcheg_depth=1200 pitcheg_start=50 pitcheg_attack=0.02 pitcheg_sustain=100",
        &[],
        |k| 1200.0 * (0.5 + 0.5 * (at(k) / 960.0)).min(1.0),
    );
}

/// Spec: sfz-synth/opcode/pitcheg_attack_shape, sfz-synth/opcode/pitcheg_decay_zero,
/// sfz-synth/opcode/pitcheg_decay_shape, sfz-synth/opcode/pitcheg_decay,
/// sfz-synth/opcode/pitch_decay
#[test]
fn the_pitch_envelope_has_the_shapes_of_ampeg() {
    let at = |k: usize| (64 * k + 1) as f64;
    let shaped = |s: f64, x: f64| (s * x).exp_m1() / s.exp_m1();
    reads(
        "pitcheg_depth=1200 pitcheg_attack=0.02 pitcheg_attack_shape=3 pitcheg_sustain=100",
        &[],
        |k| 1200.0 * shaped(3.0, (at(k) / 960.0).min(1.0)),
    );
    // Under `_zero`, which is the default, the fall to 50 % takes half of `_decay`, else all of
    // it.
    for name in ["pitcheg", "pitch"] {
        reads(
            &format!(
                "{name}_depth=1200 {name}_decay=0.02 {name}_sustain=50 pitcheg_decay_shape=0 \
                 pitcheg_decay_zero=0"
            ),
            &[],
            |k| 1200.0 * (1.0 - 0.5 * (at(k) / 960.0)).max(0.5),
        );
    }
    reads(
        "pitcheg_depth=1200 pitcheg_decay=0.02 pitcheg_sustain=50 pitcheg_decay_shape=0 \
         pitcheg_decay_zero=1",
        &[],
        |k| 1200.0 * (1.0 - at(k) / 960.0).max(0.5),
    );
}

/// Spec: sfz-synth/opcode/pitcheg_release, sfz-synth/opcode/pitch_release,
/// sfz-synth/opcode/pitcheg_release_shape, sfz-synth/opcode/pitcheg_release_zero
#[test]
fn the_pitch_envelope_releases_with_the_key() {
    let cents_after = |opcodes: &str| {
        let (mut rig, mut voice) = play(
            // A release long and straight enough to leave the gain where it is.
            &format!(
                "sample=r.wav ampeg_release=100 ampeg_release_shape=0 pitcheg_depth=1200 {opcodes}"
            ),
            &[],
        );
        let before = rig.render(&mut voice, 640);
        let off = rig.off(60);
        assert!(!releases(&off).is_empty());
        voice.release(&rig.bank);
        let after = rig.render(&mut voice, 1280);
        // The read rate at the frames a period after each other, as cents.
        let slope =
            |x: &[f32], n: usize| 1200.0 * (f64::from(x[n + 32] - x[n]) * 1000.0 / 32.0).log2();
        assert!((slope(&before, 600) - 600.0).abs() < 0.1);
        [slope(&after, 200), slope(&after, 460), slope(&after, 1160)]
    };
    // From the sustain at 50 % to nothing in 960 frames (`_shape=0`), or in 480 under `_zero`.
    let base = "pitcheg_sustain=50 pitcheg_release=0.02 pitcheg_release_shape=0";
    let line = cents_after(base);
    for (got, frames) in line.iter().zip([192.0_f64, 448.0, 1152.0]) {
        let want = 600.0 * (1.0_f64 - frames / 960.0).max(0.0);
        assert!((got - want).abs() < 2.0, "{got}, expected {want}");
    }
    let zero = cents_after(&format!("{base} pitcheg_release_zero=1"));
    for (got, frames) in zero.iter().zip([192.0_f64, 448.0, 1152.0]) {
        let want = (600.0 - 1200.0 * frames / 960.0).max(0.0);
        assert!((got - want).abs() < 2.0, "{got}, expected {want}");
    }
    let alias = cents_after("pitch_sustain=50 pitch_release=0.02 pitcheg_release_shape=0");
    assert_eq!(alias, line);
    let bent = cents_after("pitcheg_sustain=50 pitcheg_release=0.02 pitcheg_release_shape=4");
    assert!(bent[0] > line[0] + 50.0, "{bent:?} {line:?}");
}

/// Spec: sfz-synth/opcode/pitcheg_vel2delay, sfz-synth/opcode/pitch_vel2delay,
/// sfz-synth/opcode/pitcheg_vel2attack, sfz-synth/opcode/pitch_vel2attack,
/// sfz-synth/opcode/pitcheg_vel2hold, sfz-synth/opcode/pitch_vel2hold,
/// sfz-synth/opcode/pitcheg_vel2decay, sfz-synth/opcode/pitch_vel2decay,
/// sfz-synth/opcode/pitcheg_vel2sustain, sfz-synth/opcode/pitch_vel2sustain,
/// sfz-synth/opcode/pitcheg_vel2release, sfz-synth/opcode/pitch_vel2release,
/// sfz-synth/opcode/pitcheg_vel2depth, sfz-synth/opcode/pitch_vel2depth,
/// sfz-synth/opcode/pitcheg_delay_onccN, sfz-synth/opcode/pitcheg_attack_onccN,
/// sfz-synth/opcode/pitcheg_hold_onccN, sfz-synth/opcode/pitcheg_decay_onccN,
/// sfz-synth/opcode/pitcheg_sustain_onccN, sfz-synth/opcode/pitcheg_release_onccN,
/// sfz-synth/opcode/pitcheg_start_onccN, sfz-synth/opcode/pitcheg_depth_onccN,
/// sfz-synth/opcode/pitcheg_depthccN
#[test]
fn velocity_and_controllers_move_the_pitch_envelope() {
    let base = "pitcheg_depth=1200 pitcheg_decay_shape=0";
    // `set_cc` 127 is 1; velocity 100 is 100/127, so 127 of an amount gives 100.
    let cases = [
        ("delay", "0.0127", "0.01", "pitcheg_sustain=100"),
        ("attack", "0.0127", "0.01", "pitcheg_sustain=100"),
        ("hold", "0.0127", "0.01", "pitcheg_sustain=0"),
        ("decay", "0.0127", "0.01", "pitcheg_sustain=0"),
        ("sustain", "63.5", "50", "pitcheg_decay=0.005"),
    ];
    for (field, per_127, value, other) in cases {
        let same = format!("{base} {other} pitcheg_{field}={value}");
        differs("r.wav", &same, &format!("{base} {other}"));
        for name in ["pitcheg", "pitch"] {
            equals(
                "r.wav",
                &format!("{base} {other} {name}_vel2{field}={per_127}"),
                &[],
                &same,
            );
        }
        equals(
            "r.wav",
            &format!("{base} {other} pitcheg_{field}_oncc1={value}"),
            &[(1, 127)],
            &same,
        );
    }
    let same = format!("{base} pitcheg_start=50 pitcheg_attack=0.02 pitcheg_sustain=100");
    equals(
        "r.wav",
        &format!("{base} pitcheg_attack=0.02 pitcheg_sustain=100 pitcheg_start_oncc1=50"),
        &[(1, 127)],
        &same,
    );
    for name in ["pitcheg", "pitch"] {
        equals(
            "r.wav",
            &format!("{name}_vel2depth=1270 pitcheg_sustain=100"),
            &[],
            "pitcheg_depth=1000 pitcheg_sustain=100",
        );
    }
    for moved in ["pitcheg_depth_oncc1=700", "pitcheg_depthcc1=700"] {
        equals(
            "r.wav",
            &format!("pitcheg_depth=500 pitcheg_sustain=100 {moved}"),
            &[(1, 127)],
            "pitcheg_depth=1200 pitcheg_sustain=100",
        );
    }
    // The release's time, read when the key comes up.
    let released = |opcodes: &str| {
        let (mut rig, mut voice) = play(
            &format!(
                "sample=r.wav ampeg_release=10 pitcheg_depth=1200 pitcheg_sustain=100 {opcodes}"
            ),
            &[(1, 127)],
        );
        rig.render(&mut voice, 640);
        rig.off(60);
        voice.release(&rig.bank);
        rig.render(&mut voice, 1280)
    };
    let same = released("pitcheg_release=0.01");
    assert_ne!(same, released(""));
    for moved in [
        "pitcheg_release_oncc1=0.01",
        "pitcheg_vel2release=0.0127",
        "pitch_vel2release=0.0127",
    ] {
        assert!(released(moved) == same, "{moved}");
    }
}

/// Spec: sfz-synth/opcode/pitcheg_delay_curveccN, sfz-synth/opcode/pitcheg_attack_curveccN,
/// sfz-synth/opcode/pitcheg_hold_curveccN, sfz-synth/opcode/pitcheg_decay_curveccN,
/// sfz-synth/opcode/pitcheg_sustain_curveccN, sfz-synth/opcode/pitcheg_release_curveccN,
/// sfz-synth/opcode/pitcheg_start_curveccN, sfz-synth/opcode/pitcheg_depth_curveccN,
/// sfz-synth/header/curve, sfz-synth/opcode/curve_index
#[test]
fn a_stated_curve_shapes_what_a_controller_moves() {
    // Curve 17 gives a half at 127, so each moves by half of what it says.
    let curve = "<curve> curve_index=17 v000=0 v127=0.5";
    let base = "pitcheg_depth=1200 pitcheg_decay_shape=0";
    let halves = |field: &str, stated: &str, half: &str, other: &str, release: bool| {
        let moved = format!(
            "{base} {other} pitcheg_{field}_oncc1={stated} pitcheg_{field}_curvecc1=17 {curve}"
        );
        let same = format!("{base} {other} pitcheg_{field}={half}");
        let sounds = |opcodes: &str, controllers: &[(u16, u8)]| {
            let (mut rig, mut voice) = play(
                &format!("sample=r.wav ampeg_release=10 {opcodes}"),
                controllers,
            );
            let mut out = rig.render(&mut voice, 640);
            if release {
                rig.off(60);
                voice.release(&rig.bank);
            }
            out.extend(rig.render(&mut voice, 1280));
            out
        };
        assert!(sounds(&moved, &[(1, 127)]) == sounds(&same, &[]), "{field}");
        let whole = format!("{base} {other} pitcheg_{field}={stated}");
        assert!(sounds(&same, &[]) != sounds(&whole, &[]), "{field}");
    };
    let resting = "pitcheg_sustain=100";
    halves("delay", "0.02", "0.01", resting, false);
    halves("attack", "0.02", "0.01", resting, false);
    halves("hold", "0.02", "0.01", "", false);
    halves("decay", "0.02", "0.01", "", false);
    halves("sustain", "100", "50", "pitcheg_decay=0.005", false);
    halves("release", "0.02", "0.01", resting, true);
    halves(
        "start",
        "100",
        "50",
        "pitcheg_attack=0.02 pitcheg_sustain=100",
        false,
    );
    equals(
        "r.wav",
        &format!("pitcheg_sustain=100 pitcheg_depth_oncc1=1200 pitcheg_depth_curvecc1=17 {curve}"),
        &[(1, 127)],
        "pitcheg_depth=600 pitcheg_sustain=100",
    );
}

/// Spec: sfz-synth/opcode/pitcheg_dynamic
#[test]
fn a_dynamic_pitch_envelope_follows_its_controllers() {
    let moved = |dynamic: u8| {
        let (mut rig, mut voice) = play(
            &format!(
                "sample=r.wav pitcheg_depth=1200 pitcheg_sustain=0 pitcheg_sustain_oncc1=100 \
                 pitcheg_dynamic={dynamic}"
            ),
            &[],
        );
        rig.render(&mut voice, 640);
        rig.cc(1, 127);
        rig.render(&mut voice, 1280)
    };
    let slope = |x: &[f32]| f64::from(x[1200] - x[1000]) * 5.0;
    assert!((slope(&moved(0)) - 1.0).abs() < 1e-4);
    assert!((slope(&moved(1)) - 2.0).abs() < 1e-4);
}

/// Spec: sfz-synth/opcode/pitch_smoothccN, sfz-synth/opcode/tune_smoothccN,
/// sfz-synth/opcode/pitch_stepccN, sfz-synth/opcode/tune_stepccN
#[test]
fn a_controller_moves_the_pitch_smoothed_and_in_steps() {
    for name in ["pitch", "tune"] {
        let (mut rig, mut voice) = play(
            &format!("sample=r.wav {name}_oncc1=1200 {name}_smoothcc1=100"),
            &[],
        );
        let mut got = rig.render(&mut voice, 64);
        rig.cc(1, 127);
        got.extend(rig.render(&mut voice, 1984));
        // A one-pole of 100 ms, moved once a period.
        let left = (-64.0 / 4800.0_f64).exp();
        let want = pitched(2048, |k| 1200.0 * (1.0 - left.powi(k as i32)));
        for (n, (&x, w)) in got.iter().zip(want).enumerate().skip(2) {
            assert!(
                (f64::from(x) - w).abs() < 2e-5,
                "{name} {n}: {x}, expected {w}"
            );
        }
        // 0.9 of 1200 cents is 1080, which is 1000 in steps of 500.
        reads(
            &format!("{name}_oncc1=1200 {name}_stepcc1=500"),
            &[(1, 115)],
            |_| 1000.0,
        );
    }
}

/// Spec: sfz-synth/opcode/amplfo_freq, sfz-synth/opcode/amplfo_depth,
/// sfz-synth/opcode/amplfo_delay, sfz-synth/opcode/amplfo_fade
#[test]
fn the_amplitude_lfo_is_a_sine_after_its_delay() {
    let got = gains(&left("sample=d.wav amplfo_freq=10 amplfo_depth=6", 8192));
    let sine = |frames: f64| (2.0 * PI * 10.0 * frames / 48_000.0).sin();
    for (k, &g) in got.iter().enumerate() {
        near(g, decibels(6.0 * sine(64.0 * k as f64)), "period");
    }
    // Delayed 480 frames: nothing until the period that starts past it, and the cycle starts
    // where the delay ends.
    let got = gains(&left(
        "sample=d.wav amplfo_freq=10 amplfo_depth=6 amplfo_delay=0.01",
        4096,
    ));
    for (k, &g) in got.iter().enumerate() {
        let after = 64.0 * k as f64 - 480.0;
        let want = if after < 0.0 { 0.0 } else { sine(after) };
        near(g, decibels(6.0 * want), "delayed");
    }
    // Faded in over 1920 frames, in a line.
    let got = gains(&left(
        "sample=d.wav amplfo_freq=10 amplfo_depth=6 amplfo_fade=0.04",
        4096,
    ));
    for (k, &g) in got.iter().enumerate() {
        let at = 64.0 * k as f64;
        near(
            g,
            decibels(6.0 * sine(at) * (at / 1920.0).min(1.0)),
            "faded",
        );
    }
}

/// Spec: sfz-synth/opcode/pitchlfo_freq, sfz-synth/opcode/pitchlfo_depth,
/// sfz-synth/opcode/pitchlfo_delay, sfz-synth/opcode/pitchlfo_fade
#[test]
fn the_pitch_lfo_moves_the_read_rate_both_ways() {
    let sine = |frames: f64| (2.0 * PI * 20.0 * frames / 48_000.0).sin();
    reads("pitchlfo_freq=20 pitchlfo_depth=300", &[], |k| {
        300.0 * sine(64.0 * k as f64)
    });
    reads(
        "pitchlfo_freq=20 pitchlfo_depth=-300 pitchlfo_delay=0.01 pitchlfo_fade=0.01",
        &[],
        |k| {
            let after = 64.0 * k as f64 - 480.0;
            if after < 0.0 {
                0.0
            } else {
                -300.0 * sine(after) * (after / 480.0).min(1.0)
            }
        },
    );
}

/// Spec: sfz-synth/opcode/fillfo_freq, sfz-synth/opcode/fillfo_depth, sfz-synth/opcode/fillfo_delay,
/// sfz-synth/opcode/fillfo_fade, sfz-synth/opcode/lfoN_cutoff, sfz-synth/opcode/lfoN_freq,
/// sfz-synth/opcode/lfoN_delay, sfz-synth/opcode/lfoN_fade
#[test]
fn the_filter_lfo_moves_the_cutoff_as_an_assigned_one_does() {
    let base = "cutoff=1000 fil_type=lpf_2p";
    let moved =
        format!("{base} fillfo_freq=20 fillfo_depth=1200 fillfo_delay=0.01 fillfo_fade=0.01");
    let same = format!("{base} lfo01_freq=20 lfo01_cutoff=1200 lfo01_delay=0.01 lfo01_fade=0.01");
    equals("n.wav", &moved, &[], &same);
    differs("n.wav", &moved, base);
    for other in [
        "lfo01_freq=19 lfo01_cutoff=1200 lfo01_delay=0.01 lfo01_fade=0.01",
        "lfo01_freq=20 lfo01_cutoff=1200 lfo01_delay=0.02 lfo01_fade=0.01",
        "lfo01_freq=20 lfo01_cutoff=1200 lfo01_delay=0.01 lfo01_fade=0.02",
    ] {
        differs("n.wav", &moved, &format!("{base} {other}"));
    }
}

/// Spec: sfz-synth/opcode/amplfo_depthccN, sfz-synth/opcode/amplfo_depth_onccN,
/// sfz-synth/opcode/amplfo_depthchanaft, sfz-synth/opcode/amplfo_depthpolyaft,
/// sfz-synth/opcode/amplfo_freqccN, sfz-synth/opcode/amplfo_freqchanaft,
/// sfz-synth/opcode/amplfo_freqpolyaft, sfz-synth/opcode/pitchlfo_depthccN,
/// sfz-synth/opcode/pitchlfo_depth_onccN, sfz-synth/opcode/pitchlfo_depthchanaft,
/// sfz-synth/opcode/pitchlfo_depthpolyaft, sfz-synth/opcode/pitchlfo_freqccN,
/// sfz-synth/opcode/pitchlfo_freqchanaft, sfz-synth/opcode/pitchlfo_freqpolyaft,
/// sfz-synth/opcode/fillfo_depthccN, sfz-synth/opcode/fillfo_depth_onccN,
/// sfz-synth/opcode/fillfo_depthchanaft, sfz-synth/opcode/fillfo_depthpolyaft,
/// sfz-synth/opcode/fillfo_freqccN, sfz-synth/opcode/fillfo_freqchanaft,
/// sfz-synth/opcode/fillfo_freqpolyaft
#[test]
fn controllers_and_pressures_move_an_sfz_1_lfo() {
    for (lfo, sample, base) in [
        ("amplfo", "d.wav", ""),
        ("pitchlfo", "r.wav", ""),
        ("fillfo", "n.wav", "cutoff=1000 fil_type=lpf_2p"),
    ] {
        // A depth in the unit of the target, and a frequency.
        let depth = if lfo == "amplfo" { 6.0 } else { 600.0 };
        let half = depth / 2.0;
        let same = format!("{base} {lfo}_freq=20 {lfo}_depth={depth}");
        differs(sample, &same, base);
        let sounds = |opcodes: &str, controllers: &[(u16, u8)], pressure: u8| {
            let mut rig = Rig::flat(&format!("<region> sample={sample} {opcodes}"), disk());
            for &(number, value) in controllers {
                rig.cc(number, value);
            }
            rig.here().pressure = pressure;
            let channel = rig.channel;
            rig.selector
                .poly_pressure(channel, key(60), U7::new(pressure).unwrap());
            let on = rig.on(60);
            let mut voice = rig.voice(&on);
            rig.render(&mut voice, 2048)
        };
        let want = sounds(&same, &[], 0);
        for moved in [
            format!("{base} {lfo}_freq=20 {lfo}_depth={half} {lfo}_depthcc1={half}"),
            format!("{base} {lfo}_freq=20 {lfo}_depth={half} {lfo}_depth_oncc1={half}"),
        ] {
            assert!(sounds(&moved, &[(1, 127)], 0) == want, "{moved}");
        }
        for moved in [
            format!("{base} {lfo}_freq=20 {lfo}_depth={half} {lfo}_depthchanaft={half}"),
            format!("{base} {lfo}_freq=20 {lfo}_depth={half} {lfo}_depthpolyaft={half}"),
            format!("{base} {lfo}_freq=10 {lfo}_depth={depth} {lfo}_freqchanaft=10"),
            format!("{base} {lfo}_freq=10 {lfo}_depth={depth} {lfo}_freqpolyaft=10"),
        ] {
            assert!(sounds(&moved, &[], 127) == want, "{moved}");
            assert!(sounds(&moved, &[], 0) != want, "{moved}");
        }
        let moved = format!("{base} {lfo}_freq=10 {lfo}_depth={depth} {lfo}_freqcc1=10");
        assert!(sounds(&moved, &[(1, 127)], 0) == want, "{moved}");
        assert!(sounds(&moved, &[], 0) != want, "{moved}");
    }
}

/// The value of a wave `p` cycles in, away from its jumps.
fn shape(wave: i32, p: f64) -> f64 {
    let p = p.fract();
    let pulse = |width: f64| if p < width { 1.0 } else { 0.0 };
    match wave {
        0 if p < 0.25 => 4.0 * p,
        0 if p < 0.75 => 2.0 - 4.0 * p,
        0 => 4.0 * p - 4.0,
        1 => (2.0 * PI * p).sin(),
        2 => pulse(0.75),
        3 => pulse(0.5),
        4 => pulse(0.25),
        5 => pulse(0.125),
        6 => 2.0 * p - 1.0,
        _ => 1.0 - 2.0 * p,
    }
}

/// The gains of a volume of 6 dB times `value(cycles)` at 10 Hz, the periods at a jump left out.
#[track_caller]
fn oscillates(opcodes: &str, phase: f64, value: impl Fn(f64) -> f64) {
    let got = gains(&left(
        &format!("sample=d.wav lfo01_freq=10 lfo01_volume=6 {opcodes}"),
        12_800,
    ));
    for (k, &g) in got.iter().enumerate() {
        let cycles = 10.0 * 64.0 * k as f64 / 48_000.0 + phase;
        // Where an eighth of a cycle starts a wave may jump.
        let eighths = cycles * 8.0;
        if (eighths - eighths.round()).abs() > 0.01 {
            near(
                g,
                decibels(6.0 * value(cycles)),
                &format!("`{opcodes}` period {k}"),
            );
        }
    }
}

/// Spec: sfz-synth/opcode/lfoN_wave, sfz-synth/opcode/lfoN_phase, sfz-synth/opcode/lfoN_volume
#[test]
fn an_lfo_has_the_waves_of_the_site() {
    // With no wave stated, the sine.
    oscillates("", 0.0, |p| shape(1, p));
    for wave in 0..=7 {
        oscillates(&format!("lfo01_wave={wave}"), 0.0, |p| shape(wave, p));
        oscillates(&format!("lfo01_wave={wave} lfo01_phase=0.3"), 0.3, |p| {
            shape(wave, p)
        });
    }
}

/// A random wave holds a level through a cycle, or through half of one.
///
/// Spec: sfz-synth/opcode/lfoN_wave
#[test]
fn a_random_wave_holds_a_level() {
    // A cycle of 4800 frames, and half of one.
    for (wave, holds) in [(-1, 4800), (12, 2400)] {
        let got = gains(&left(
            &format!("sample=d.wav lfo01_freq=10 lfo01_volume=6 lfo01_wave={wave}"),
            12_800,
        ));
        let mut levels = Vec::new();
        for part in 0..12_800 / holds {
            // The periods inside the part, away from its ends.
            let inner: Vec<f64> = got
                .iter()
                .enumerate()
                .filter(|(k, _)| 64 * k / holds == part && 64 * k % holds >= 64)
                .filter(|(k, _)| 64 * (k + 1) / holds == part)
                .map(|(_, &g)| g)
                .collect();
            assert!(!inner.is_empty());
            assert!(inner.iter().all(|&g| (g - inner[0]).abs() < 1e-5), "{wave}");
            levels.push(inner[0]);
        }
        assert!(
            levels.windows(2).any(|w| (w[0] - w[1]).abs() > 1e-3),
            "{wave}: {levels:?}"
        );
    }
}

/// Spec: sfz-synth/opcode/lfoN_waveX, sfz-synth/opcode/lfoN_offset, sfz-synth/opcode/lfoN_offsetX,
/// sfz-synth/opcode/lfoN_ratio, sfz-synth/opcode/lfoN_ratioX, sfz-synth/opcode/lfoN_scale,
/// sfz-synth/opcode/lfoN_scaleX
#[test]
fn an_lfo_sums_its_sub_waves() {
    oscillates(
        "lfo01_wave=1 lfo01_ratio=2 lfo01_scale=0.5 lfo01_offset=0.25 lfo01_wave2=6 \
         lfo01_ratio2=4 lfo01_scale2=0.3 lfo01_offset2=-0.1",
        0.0,
        |p| 0.25 + 0.5 * shape(1, 2.0 * p) - 0.1 + 0.3 * shape(6, 4.0 * p),
    );
    // Only a second wave: the first is still the sine.
    oscillates("lfo01_wave2=0 lfo01_scale2=0.5", 0.0, |p| {
        shape(1, p) + 0.5 * shape(0, p)
    });
}

/// The LFO is `tutti-dsp-oscillator`'s, its waves mixed by it.
///
/// Spec: sfz-synth/opcode/lfoN_waveX
#[test]
fn the_waves_are_those_of_the_dsp_oscillator() {
    let got = gains(&left(
        "sample=d.wav lfo01_freq=7 lfo01_volume=6 lfo01_wave=0 lfo01_wave2=6 lfo01_ratio2=3 \
         lfo01_fade=0.03 lfo01_phase=0.1",
        8192,
    ));
    let rate = SampleRate::new(48_000.0).unwrap();
    let mut lfo = Lfo::new(LfoWave::Sine, Hz::new(7.0), rate).with_fade_in(Seconds::new(0.03));
    lfo.locate(0.1);
    let waves = [
        SubWave::new(LfoWave::Triangle),
        SubWave {
            ratio: FrequencyRatio::new(3.0).unwrap(),
            ..SubWave::new(LfoWave::Sawtooth)
        },
    ];
    for (k, &g) in got.iter().enumerate() {
        near(g, decibels(6.0 * lfo.mix(&waves)), &format!("period {k}"));
        lfo.advance(Samples::new(64));
    }
}

/// Spec: sfz-synth/opcode/lfoN_count
#[test]
fn an_lfo_stops_after_its_count() {
    let got = gains(&left(
        "sample=d.wav lfo01_freq=20 lfo01_volume=6 lfo01_count=2",
        8192,
    ));
    // Two cycles of 2400 frames.
    for (k, &g) in got.iter().enumerate() {
        let at = 64.0 * k as f64;
        let value = if at < 4800.0 {
            (2.0 * PI * 20.0 * at / 48_000.0).sin()
        } else {
            0.0
        };
        near(g, decibels(6.0 * value), "period");
    }
}

/// Spec: sfz-synth/opcode/lfoN_steps, sfz-synth/opcode/lfoN_stepX, sfz-synth/opcode/lfoN_stepX_onccY
#[test]
fn steps_take_the_place_of_the_wave() {
    let levels = [1.0, -0.5, 0.0, 0.25];
    for stated in [
        "lfo01_step1=100 lfo01_step2=-50 lfo01_step4=25",
        "lfo01_step1=100 lfo01_step2=-50 lfo01_step4=0 lfo01_step4_oncc1=25",
    ] {
        let got = sound(
            &format!("sample=d.wav lfo01_freq=10 lfo01_volume=6 lfo01_steps=4 {stated}"),
            &[(1, 127)],
            9600,
        )
        .swap_remove(0);
        for (k, g) in gains(&got).into_iter().enumerate() {
            let cycles = 10.0 * 64.0 * k as f64 / 48_000.0;
            let quarters = cycles * 4.0;
            if (quarters - quarters.round()).abs() > 0.01 {
                near(g, decibels(6.0 * levels[quarters as usize % 4]), stated);
            }
        }
    }
}

/// Spec: sfz-synth/opcode/lfoN_smooth, sfz-synth/opcode/lfoN_smooth_onccX
#[test]
fn a_smoothed_lfo_moves_as_a_one_pole() {
    // In milliseconds, as `smoothccN` is.
    for stated in ["lfo01_smooth=20", "lfo01_smooth_oncc1=20"] {
        let got = gains(
            &sound(
                &format!("sample=d.wav lfo01_freq=10 lfo01_volume=6 {stated}"),
                &[(1, 127)],
                8192,
            )
            .swap_remove(0),
        );
        let left = (-64.0 / 960.0_f64).exp();
        let mut smoothed = 0.0;
        for (k, &g) in got.iter().enumerate() {
            let raw = (2.0 * PI * 10.0 * 64.0 * k as f64 / 48_000.0).sin();
            smoothed = raw + (smoothed - raw) * left;
            near(g, decibels(6.0 * smoothed), stated);
        }
    }
}

/// Spec: sfz-synth/opcode/lfoN_freq_onccX, sfz-synth/opcode/lfoN_delay_onccX,
/// sfz-synth/opcode/lfoN_fade_onccX, sfz-synth/opcode/lfoN_phase_onccX,
/// sfz-synth/opcode/lfoN_wave_onccX
#[test]
fn controllers_move_an_lfo() {
    let base = "lfo01_volume=6 lfo01_freq=20";
    for (moved, same, other) in [
        (
            "lfo01_freq=10 lfo01_freq_oncc1=10",
            "lfo01_freq=20",
            "lfo01_freq=10",
        ),
        ("lfo01_delay_oncc1=0.01", "lfo01_delay=0.01", ""),
        ("lfo01_fade_oncc1=0.01", "lfo01_fade=0.01", ""),
        ("lfo01_phase_oncc1=0.3", "lfo01_phase=0.3", ""),
        ("lfo01_wave=1 lfo01_wave_oncc1=5", "lfo01_wave=6", ""),
    ] {
        equals(
            "d.wav",
            &format!("{base} {moved}"),
            &[(1, 127)],
            &format!("{base} {same}"),
        );
        differs(
            "d.wav",
            &format!("{base} {same}"),
            &format!("{base} {other}"),
        );
    }
}

/// The targets of an LFO or a flex envelope, each with the static opcode a level of 1 amounts to,
/// its sample, and the settings both need.
const TARGETS: &[(&str, &str, &str, &str, &str, &str)] = &[
    ("volume", "6", "volume=6", "d.wav", "", ""),
    ("amplitude", "50", "amplitude=50", "d.wav", "", ""),
    ("pan", "50", "pan=50", "d.wav", "", ""),
    ("width", "-50", "width=50", "s.wav", "", ""),
    ("pitch", "700", "transpose=7", "r.wav", "", ""),
    ("cutoff", "1200", "cutoff=2000", "n.wav", "cutoff=1000", ""),
    (
        "cutoff2",
        "1200",
        "cutoff2=2000",
        "n.wav",
        "cutoff2=1000",
        "",
    ),
    ("resonance", "6", "resonance=6", "n.wav", "cutoff=1000", ""),
    (
        "resonance2",
        "6",
        "resonance2=6",
        "n.wav",
        "cutoff2=1000",
        "",
    ),
    (
        "eq1freq",
        "500",
        "eq1_freq=1500",
        "n.wav",
        "eq1_freq=1000 eq1_gain=12",
        "",
    ),
    (
        "eq1bw",
        "1",
        "eq1_bw=2",
        "n.wav",
        "eq1_bw=1 eq1_freq=1000 eq1_gain=12",
        "",
    ),
    (
        "eq1gain",
        "6",
        "eq1_gain=12",
        "n.wav",
        "eq1_gain=6 eq1_freq=1000",
        "",
    ),
];

/// `generator` is the text of one at a constant 1, whose targets are `{prefix}{target}`.
fn moves_every_target(prefix: &str, generator: &str) {
    for &(target, depth, same, sample, base, _) in TARGETS {
        // What `same` states takes the place of what `base` states of it.
        let name = same.split('=').next().unwrap();
        let without: Vec<&str> = base
            .split(' ')
            .filter(|o| !o.starts_with(&format!("{name}=")))
            .collect();
        let same = format!("{} {same}", without.join(" "));
        differs(sample, &same, base);
        let base = if target == "width" { "width=100" } else { base };
        // `width` is moved from 100 down to 50.
        equals(
            sample,
            &format!("{base} {generator} {prefix}{target}={depth}"),
            &[],
            &same,
        );
        equals(
            sample,
            &format!("{base} {generator} {prefix}{target}=0 {prefix}{target}_oncc1={depth}"),
            &[(1, 127)],
            &same,
        );
    }
}

/// Spec: sfz-synth/opcode/lfoN_volume, sfz-synth/opcode/lfoN_volume_onccX,
/// sfz-synth/opcode/lfoN_amplitude, sfz-synth/opcode/lfoN_amplitude_onccX,
/// sfz-synth/opcode/lfoN_pan, sfz-synth/opcode/lfoN_pan_onccX, sfz-synth/opcode/lfoN_width,
/// sfz-synth/opcode/lfoN_width_onccX, sfz-synth/opcode/lfoN_pitch,
/// sfz-synth/opcode/lfoN_pitch_onccX, sfz-synth/opcode/lfoN_cutoff,
/// sfz-synth/opcode/lfoN_cutoff_onccX, sfz-synth/opcode/lfoN_cutoff2,
/// sfz-synth/opcode/lfoN_cutoff2_onccX, sfz-synth/opcode/lfoN_resonance,
/// sfz-synth/opcode/lfoN_resonance_onccX, sfz-synth/opcode/lfoN_resonance2,
/// sfz-synth/opcode/lfoN_resonance2_onccX, sfz-synth/opcode/lfoN_eqXfreq,
/// sfz-synth/opcode/lfoN_eqXfreq_onccY, sfz-synth/opcode/lfoN_eqXbw,
/// sfz-synth/opcode/lfoN_eqXbw_onccY, sfz-synth/opcode/lfoN_eqXgain,
/// sfz-synth/opcode/lfoN_eqXgain_onccY
#[test]
fn an_lfo_moves_every_target() {
    moves_every_target("lfo01_", "lfo01_steps=1 lfo01_step1=100");
}

/// Spec: sfz-synth/opcode/egN_volume, sfz-synth/opcode/egN_volume_onccX,
/// sfz-synth/opcode/egN_amplitude, sfz-synth/opcode/egN_amplitude_onccX,
/// sfz-synth/opcode/egN_pan, sfz-synth/opcode/egN_pan_onccX, sfz-synth/opcode/egN_width,
/// sfz-synth/opcode/egN_width_onccX, sfz-synth/opcode/egN_pitch, sfz-synth/opcode/egN_pitch_onccX,
/// sfz-synth/opcode/egN_cutoff, sfz-synth/opcode/egN_cutoff_onccX, sfz-synth/opcode/egN_cutoff2,
/// sfz-synth/opcode/egN_cutoff2_onccX, sfz-synth/opcode/egN_resonance,
/// sfz-synth/opcode/egN_resonance_onccX, sfz-synth/opcode/egN_resonance2,
/// sfz-synth/opcode/egN_resonance2_onccX, sfz-synth/opcode/egN_eqXfreq,
/// sfz-synth/opcode/egN_eqXfreq_onccY, sfz-synth/opcode/egN_eqXbw,
/// sfz-synth/opcode/egN_eqXbw_onccY, sfz-synth/opcode/egN_eqXgain,
/// sfz-synth/opcode/egN_eqXgain_onccY
#[test]
fn a_flex_envelope_moves_every_target() {
    moves_every_target("eg01_", "eg01_level0=1");
}

/// Spec: sfz-synth/opcode/lfoN_volume_smoothccX, sfz-synth/opcode/lfoN_volume_stepccX,
/// sfz-synth/opcode/lfoN_amplitude_smoothccX, sfz-synth/opcode/lfoN_amplitude_stepccX,
/// sfz-synth/opcode/lfoN_pan_smoothccX, sfz-synth/opcode/lfoN_pan_stepccX,
/// sfz-synth/opcode/lfoN_width_smoothccX, sfz-synth/opcode/lfoN_width_stepccX,
/// sfz-synth/opcode/lfoN_pitch_smoothccX, sfz-synth/opcode/lfoN_pitch_stepccX,
/// sfz-synth/opcode/lfoN_cutoff_smoothccX, sfz-synth/opcode/lfoN_cutoff_stepccX,
/// sfz-synth/opcode/lfoN_cutoff2_smoothccX, sfz-synth/opcode/lfoN_cutoff2_stepccX,
/// sfz-synth/opcode/lfoN_resonance_smoothccX, sfz-synth/opcode/lfoN_resonance_stepccX,
/// sfz-synth/opcode/lfoN_resonance2_smoothccX, sfz-synth/opcode/lfoN_resonance2_stepccX,
/// sfz-synth/opcode/lfoN_eqXfreq_smoothccY, sfz-synth/opcode/lfoN_eqXfreq_stepccY,
/// sfz-synth/opcode/lfoN_eqXbw_smoothccY, sfz-synth/opcode/lfoN_eqXbw_stepccY,
/// sfz-synth/opcode/lfoN_eqXgain_smoothccY, sfz-synth/opcode/lfoN_eqXgain_stepccY
#[test]
fn a_depth_moves_smoothed_and_in_steps() {
    let generator = "lfo01_steps=1 lfo01_step1=100";
    for &(target, depth, _, sample, base, _) in TARGETS {
        let depth: f64 = depth.parse().unwrap();
        let prefix = format!("lfo01_{target}");
        // In steps of 0.4 of the depth: all of it is 2 steps, 0.8.
        let step = depth.abs() * 0.4;
        equals(
            sample,
            &format!("{base} {generator} {prefix}_oncc1={depth} {prefix}_stepcc1={step}"),
            &[(1, 127)],
            &format!("{base} {generator} {prefix}={}", depth * 0.8),
        );
        // A controller moved mid-note reaches the depth slowly.
        let sounds = |opcodes: &str| {
            let (mut rig, mut voice) = play(&format!("sample={sample} {base} {opcodes}"), &[]);
            let mut out = rig.render_all(&mut voice, 64, Tuning::default()).0;
            rig.cc(1, 127);
            let after = rig.render_all(&mut voice, 1984, Tuning::default()).0;
            for (plane, after) in out.iter_mut().zip(after) {
                plane.extend(after);
            }
            out.truncate(2);
            out
        };
        let at_once = sounds(&format!("{generator} {prefix}_oncc1={depth}"));
        let slow = sounds(&format!(
            "{generator} {prefix}_oncc1={depth} {prefix}_smoothcc1=100"
        ));
        let none = sounds(&format!("{generator} {prefix}=0"));
        assert!(slow != at_once && slow != none, "{target}");
    }
    // A one-pole of 100 ms, moved once a period.
    let (mut rig, mut voice) = play(
        "sample=d.wav lfo01_steps=1 lfo01_step1=100 lfo01_volume_oncc1=6 lfo01_volume_smoothcc1=100",
        &[],
    );
    rig.render(&mut voice, 64);
    rig.cc(1, 127);
    let got = gains(&rig.render(&mut voice, 1984));
    let left = (-64.0 / 4800.0_f64).exp();
    for (k, &g) in got.iter().enumerate() {
        near(
            g,
            decibels(6.0 * (1.0 - left.powi(k as i32 + 1))),
            "smoothed",
        );
    }
}

/// Spec: sfz-synth/opcode/lfoN_freq_smoothccX, sfz-synth/opcode/lfoN_freq_stepccX
#[test]
fn an_lfo_frequency_moves_smoothed_and_in_steps() {
    let base = "lfo01_volume=6";
    equals(
        "d.wav",
        &format!("{base} lfo01_freq_oncc1=20 lfo01_freq_stepcc1=8"),
        &[(1, 127)],
        &format!("{base} lfo01_freq=16"),
    );
    let (mut rig, mut voice) = play(
        &format!("sample=d.wav {base} lfo01_freq_oncc1=20 lfo01_freq_smoothcc1=50"),
        &[],
    );
    rig.render(&mut voice, 64);
    rig.cc(1, 127);
    let got = gains(&rig.render(&mut voice, 4032));
    let left = (-64.0 / 2400.0_f64).exp();
    let mut cycles = 0.0;
    for (k, &g) in got.iter().enumerate() {
        near(g, decibels(6.0 * (2.0 * PI * cycles).sin()), "period");
        let frequency = 20.0 * (1.0 - left.powi(k as i32 + 1));
        cycles += frequency * 64.0 / 48_000.0;
    }
}

/// The gains of `lfo02_volume=6` at 10 Hz plus what `frequency(k)` adds in period `k`.
#[track_caller]
fn second(opcodes: &str, value: impl Fn(usize) -> (f64, f64)) {
    let got = gains(&left(&format!("sample=d.wav {opcodes}"), 8192));
    let mut cycles = 0.0;
    for (k, &g) in got.iter().enumerate() {
        let (frequency, scale) = value(k);
        let want = scale * (2.0 * PI * cycles).sin();
        near(g, decibels(6.0 * want), &format!("`{opcodes}` period {k}"));
        cycles += frequency * 64.0 / 48_000.0;
    }
}

/// Spec: sfz-synth/opcode/lfoN_freq_lfoX, sfz-synth/opcode/lfoN_freq_lfoX_onccY
#[test]
fn a_lower_lfo_moves_a_higher_ones_frequency_in_the_same_period() {
    let one = |k: usize| (2.0 * PI * 3.0 * 64.0 * k as f64 / 48_000.0).sin();
    let base = "lfo01_freq=3 lfo02_freq=10 lfo02_volume=6";
    for moved in [
        "lfo01_freq_lfo02=5",
        "lfo01_freq_lfo02=0 lfo01_freq_lfo02_oncc1=5",
    ] {
        let got = sound(&format!("sample=d.wav {base} {moved}"), &[(1, 127)], 8192);
        let want = sound(&format!("sample=d.wav {base} {moved}"), &[(1, 127)], 8192);
        assert_eq!(got, want);
    }
    second(&format!("{base} lfo01_freq_lfo02=5"), |k| {
        (10.0 + 5.0 * one(k), 1.0)
    });
    equals(
        "d.wav",
        &format!("{base} lfo01_freq_lfo02=0 lfo01_freq_lfo02_oncc1=5"),
        &[(1, 127)],
        &format!("{base} lfo01_freq_lfo02=5"),
    );
    // A higher one moves a lower one from the next period on.
    let base = "lfo02_freq=10 lfo02_volume=6 lfo03_freq=3 lfo03_freq_lfo02=5";
    let three = |k: usize| (2.0 * PI * 3.0 * 64.0 * k as f64 / 48_000.0).sin();
    second(base, |k| {
        (10.0 + if k == 0 { 0.0 } else { 5.0 * three(k - 1) }, 1.0)
    });
}

/// Spec: sfz-synth/opcode/egN_freq_lfoX, sfz-synth/opcode/egN_depth_lfoX,
/// sfz-synth/opcode/egN_depthadd_lfoX, sfz-synth/opcode/lfoN_depth_lfoX,
/// sfz-synth/opcode/lfoN_depthadd_lfoX
#[test]
fn an_envelope_or_an_lfo_scales_an_lfo() {
    let base = "lfo02_freq=10 lfo02_volume=6";
    second(&format!("{base} eg01_level0=1 eg01_freq_lfo02=5"), |_| {
        (15.0, 1.0)
    });
    // A level of 1 times 150 % is 1.5 of the LFO's effect; `depthadd` adds to it.
    second(
        &format!("{base} eg01_level0=1 eg01_depth_lfo02=150"),
        |_| (10.0, 1.5),
    );
    second(
        &format!("{base} eg01_level0=1 eg01_depthadd_lfo02=50"),
        |_| (10.0, 1.5),
    );
    second(
        &format!("{base} eg01_level0=0.5 eg01_depth_lfo02=200 eg01_depthadd_lfo02=50"),
        |_| (10.0, 1.25),
    );
    // A constant LFO 01 does as the envelope does.
    let constant = "lfo01_steps=1 lfo01_step1=100";
    second(&format!("{base} {constant} lfo01_depth_lfo02=150"), |_| {
        (10.0, 1.5)
    });
    second(
        &format!("{base} {constant} lfo01_depthadd_lfo02=50"),
        |_| (10.0, 1.5),
    );
}

/// Frame `n` of a voice whose amplitude is a flex envelope is its level `n + 1` frames in.
///
/// Spec: sfz-synth/opcode/egN_ampeg, sfz-synth/opcode/egN_timeX, sfz-synth/opcode/egN_levelX,
/// sfz-synth/opcode/egN_sustain, sfz-synth/opcode/egN_points
#[test]
fn a_flex_envelope_takes_the_place_of_ampeg() {
    // 480 frames up, 960 to a half, rest there; released, 480 down.
    let envelope = "eg01_ampeg=1 eg01_time1=0.01 eg01_level1=1 eg01_time2=0.02 eg01_level2=0.5 \
                    eg01_sustain=2 eg01_time3=0.01 eg01_level3=0 ampeg_attack=1";
    let (mut rig, mut voice) = play(&format!("sample=d.wav {envelope} eg01_points=2"), &[]);
    let got = rig.render(&mut voice, 2048);
    close(&got, |n| {
        let n = (n + 1) as f64;
        0.5 * if n <= 480.0 {
            n / 480.0
        } else {
            (1.0 - 0.5 * (n - 480.0) / 960.0).max(0.5)
        }
    });
    rig.off(60);
    voice.release(&rig.bank);
    let after = rig.render(&mut voice, 960);
    close(&after[..480], |n| 0.25 * (1.0 - n as f64 / 480.0));
    assert!(after[480..].iter().all(|&x| x == 0.0));
    assert!(voice.is_ended());
}

/// Spec: sfz-synth/opcode/egN_sustain
#[test]
fn a_flex_envelope_without_a_sustain_rests_at_point_zero() {
    let (mut rig, mut voice) = play(
        "sample=d.wav eg01_ampeg=1 eg01_level0=0.5 eg01_time1=0.01 eg01_level1=1 \
         eg01_time2=0.01 eg01_level2=0",
        &[],
    );
    close(&rig.render(&mut voice, 1024), |_| 0.25);
    rig.off(60);
    voice.release(&rig.bank);
    let after = rig.render(&mut voice, 960);
    close(&after[..480], |n| 0.25 + 0.25 * n as f64 / 480.0);
    close(&after[480..], |n| 0.5 * (1.0 - n as f64 / 480.0));
}

/// Spec: sfz-synth/opcode/egN_shapeX
#[test]
fn a_shape_bends_the_segment_that_ends_at_its_point() {
    for shape in [-10.36, 3.0] {
        let got = left(
            &format!(
                "sample=d.wav eg01_ampeg=1 eg01_time1=0.02 eg01_level1=1 eg01_sustain=1 eg01_shape1={shape}"
            ),
            960,
        );
        close(&got, |n| {
            let x = (n + 1) as f64 / 960.0;
            0.5 * (shape * x).exp_m1() / f64::exp_m1(shape)
        });
    }
}

/// The built-in curve 4 is a square, so a segment along it is `x * x` of its way; the release
/// goes on from the level the curve reached, along its own.
///
/// Spec: sfz-synth/opcode/egN_curveX
#[test]
fn a_curve_shapes_the_segment_that_ends_at_its_point() {
    let envelope = "sample=d.wav eg01_ampeg=1 eg01_time1=0.02 eg01_level1=1 eg01_sustain=1 \
                    eg01_time2=0.01 eg01_level2=0 eg01_curve1=4 eg01_curve2=4";
    let (mut rig, mut voice) = play(envelope, &[]);
    close(&rig.render(&mut voice, 480), |n| {
        let x = (n + 1) as f64 / 960.0;
        0.5 * x * x
    });
    rig.off(60);
    voice.release(&rig.bank);
    // The level of frame 480, one frame on from the last read.
    let from = (481.0_f64 / 960.0).powi(2);
    close(&rig.render(&mut voice, 480), |n| {
        let y = n as f64 / 480.0;
        0.5 * from * (1.0 - y * y)
    });
}

/// A segment follows a curve of the instrument's own; a stated shape takes a curve's place.
///
/// Spec: sfz-synth/opcode/egN_curveX
#[test]
fn a_segment_follows_the_instruments_curves_unless_a_shape_is_stated() {
    let rise = "sample=d.wav eg01_ampeg=1 eg01_time1=0.02 eg01_level1=1 eg01_sustain=1";
    let text = format!("{rise} eg01_curve1=7 <curve> curve_index=7 v000=0 v127=0.5");
    // The curve stops halfway, and the segment still ends at its point's level.
    close(&left(&text, 959), |n| 0.25 * (n + 1) as f64 / 960.0);
    close(&left(&text, 961)[959..], |_| 0.5);
    let shaped = format!("{rise} eg01_curve1=4 eg01_shape1=0");
    close(&left(&shaped, 960), |n| 0.5 * (n + 1) as f64 / 960.0);
}

/// New points taken mid-segment go on from the level the curve reached.
///
/// Spec: sfz-synth/opcode/egN_curveX
#[test]
fn a_curved_segment_moved_mid_way_goes_on_from_its_level() {
    let envelope = "sample=d.wav eg01_ampeg=1 eg01_dynamic=1 eg01_time1=0.02 eg01_level1=1 \
                    eg01_sustain=1 eg01_curve1=4 eg01_level1_oncc1=-0.5";
    let (mut rig, mut voice) = play(envelope, &[]);
    // Seven periods of 64 frames.
    rig.render(&mut voice, 448);
    rig.cc(1, 127);
    let from = (449.0_f64 / 960.0).powi(2);
    close(&rig.render(&mut voice, 448), |m| {
        let y = m as f64 / 511.0;
        0.5 * (from + (0.5 - from) * y * y)
    });
}

/// Spec: sfz-synth/opcode/egN_loop, sfz-synth/opcode/egN_loop_count
#[test]
fn a_loop_goes_back_to_its_point_while_the_key_is_down() {
    // Up to 1 in 480, to 0.5 in 480, rest at point 2; the loop goes back to point 1.
    let base = "sample=d.wav eg01_ampeg=1 eg01_time1=0.01 eg01_level1=1 eg01_time2=0.01 \
                eg01_level2=0.5 eg01_sustain=2 eg01_loop=1";
    // The level at frame `n`, `n + 1` frames in, after `times` turns.
    let level = |n: usize, times: usize| {
        let n = (n + 1) as f64;
        if n <= 480.0 {
            return n / 480.0;
        }
        let turn = ((n - 960.0).max(0.0) / 960.0).ceil() as usize;
        if turn > times {
            return 0.5;
        }
        // Within a turn: 480 up from 0.5 to 1, then 480 down.
        let into = if turn == 0 {
            n
        } else {
            n - 960.0 * turn as f64
        };
        if into <= 480.0 {
            if turn == 0 {
                into / 480.0
            } else {
                0.5 + 0.5 * into / 480.0
            }
        } else {
            1.0 - 0.5 * (into - 480.0) / 480.0
        }
    };
    close(&left(base, 4096), |n| 0.5 * level(n, usize::MAX));
    close(&left(&format!("{base} eg01_loop_count=2"), 4096), |n| {
        0.5 * level(n, 2)
    });
}

/// Spec: sfz-synth/opcode/egN_timeX_onccY, sfz-synth/opcode/egN_levelX_onccY,
/// sfz-synth/opcode/egN_dynamic
#[test]
fn controllers_move_the_points() {
    let base = "eg01_ampeg=1 eg01_sustain=1";
    for (moved, same) in [
        (
            "eg01_time1=0.01 eg01_time1_oncc1=0.01 eg01_level1=1",
            "eg01_time1=0.02 eg01_level1=1",
        ),
        (
            "eg01_time1=0.01 eg01_level1=0.5 eg01_level1_oncc1=0.5",
            "eg01_time1=0.01 eg01_level1=1",
        ),
    ] {
        equals(
            "d.wav",
            &format!("{base} {moved}"),
            &[(1, 127)],
            &format!("{base} {same}"),
        );
    }
    // Moved while the envelope rests: only under `_dynamic` does it follow.
    let level = |dynamic: u8| {
        let (mut rig, mut voice) = play(
            &format!(
                "sample=d.wav {base} eg01_level1=0.5 eg01_level1_oncc1=0.5 eg01_dynamic={dynamic}"
            ),
            &[],
        );
        rig.render(&mut voice, 640);
        rig.cc(1, 127);
        rig.render(&mut voice, 640)[600]
    };
    assert_eq!(level(0), 0.25);
    assert_eq!(level(1), 0.5);
}

/// Spec: sfz-synth/opcode/egN_pan_curve, sfz-synth/opcode/egN_pan_curveccX,
/// sfz-synth/header/curve
#[test]
fn a_curve_shapes_a_flex_envelope_or_its_depth() {
    let curve = "<curve> curve_index=17 v000=0 v127=0.5";
    equals(
        "d.wav",
        &format!("eg01_level0=1 eg01_pan=100 eg01_pan_curve=17 {curve}"),
        &[],
        "pan=50",
    );
    equals(
        "d.wav",
        &format!("eg01_level0=1 eg01_pan=0 eg01_pan_oncc1=100 eg01_pan_curvecc1=17 {curve}"),
        &[(1, 127)],
        "pan=50",
    );
}

/// Spec: sfz-synth/opcode/lfoN_pitch_curveccX, sfz-synth/opcode/vNNN, sfz-synth/header/curve
#[test]
fn the_points_of_a_curve_shape_a_depth() {
    // CC 1 at 64 of 127 reads point 64.
    let curve = "<curve> curve_index=17 v000=0 v064=0.5 v127=0.5";
    equals(
        "r.wav",
        &format!(
            "lfo01_steps=1 lfo01_step1=100 lfo01_pitch=0 lfo01_pitch_oncc1=1200 \
             lfo01_pitch_curvecc1=17 {curve}"
        ),
        &[(1, 64)],
        "transpose=6",
    );
    equals(
        "d.wav",
        &format!("volume_oncc1=6 volume_curvecc1=17 {curve}"),
        &[(1, 64)],
        "volume=3",
    );
}

/// Spec: sfz-synth/opcode/egN_rectify, sfz-synth/opcode/egN_rectify_onccX
#[test]
fn rectify_folds_the_negative_side_up() {
    let input = noise(8_000);
    for (stated, amount) in [
        ("eg01_rectify=100", 1.0),
        ("eg01_rectify=50", 0.5),
        ("eg01_rectify=0 eg01_rectify_oncc1=100", 1.0),
    ] {
        let got = sound(
            &format!("sample=n.wav eg01_level0=1 {stated}"),
            &[(1, 127)],
            2048,
        )
        .swap_remove(0);
        for (n, (&y, &x)) in got.iter().zip(&input).enumerate() {
            let want = if x < 0.0 {
                x * (1.0 - 2.0 * amount as f32)
            } else {
                x
            };
            assert_eq!(y, want, "{stated} {n}");
        }
    }
}

/// `bitred` rounds to `(101 - bitred) 3/4` steps a unit; `decim` holds each value for
/// `c (a^(b decim) - 1)` seconds (sfizz's `lofi`).
///
/// Spec: sfz-synth/opcode/egN_bitred, sfz-synth/opcode/egN_bitred_onccX,
/// sfz-synth/opcode/egN_decim, sfz-synth/opcode/egN_decim_onccX, sfz-synth/opcode/lfoN_bitred,
/// sfz-synth/opcode/lfoN_bitred_onccX, sfz-synth/opcode/lfoN_decim,
/// sfz-synth/opcode/lfoN_decim_onccX
#[test]
fn bitred_and_decim_quantize_and_hold() {
    let input = noise(8_000);
    // At 50, 38.25 steps a unit, and a hold of 30 frames at 48 kHz.
    for (prefix, generator) in [
        ("eg01_", "eg01_level0=1"),
        ("lfo01_", "lfo01_steps=1 lfo01_step1=100"),
    ] {
        for (bitred, decim) in [(50, 0), (0, 50), (50, 50)] {
            let q = if bitred == 0 { 2_147_483_648.0 } else { 38.25 };
            let hold = if decim == 0 { 1 } else { 30 };
            for stated in [
                format!("{prefix}bitred={bitred} {prefix}decim={decim}"),
                format!(
                    "{prefix}bitred=0 {prefix}bitred_oncc1={bitred} {prefix}decim=0 \
                     {prefix}decim_oncc1={decim}"
                ),
            ] {
                let got = sound(
                    &format!("sample=n.wav {generator} {stated}"),
                    &[(1, 127)],
                    2048,
                )
                .swap_remove(0);
                for (n, &y) in got.iter().enumerate() {
                    let x = f64::from(input[n / hold * hold]);
                    let want = ((x * q).round_ties_even() / q) as f32;
                    assert_eq!(y, want, "{stated} {n}");
                }
            }
        }
    }
}

/// Spec: sfz-synth/opcode/lfoN_bitred_smoothccX, sfz-synth/opcode/lfoN_bitred_stepccX,
/// sfz-synth/opcode/lfoN_decim_smoothccX, sfz-synth/opcode/lfoN_decim_stepccX
#[test]
fn the_lofi_depths_move_smoothed_and_in_steps() {
    let generator = "sample=n.wav lfo01_steps=1 lfo01_step1=100";
    for name in ["bitred", "decim"] {
        equals(
            "n.wav",
            &format!(
                "lfo01_steps=1 lfo01_step1=100 lfo01_{name}_oncc1=100 lfo01_{name}_stepcc1=40"
            ),
            &[(1, 127)],
            &format!("lfo01_steps=1 lfo01_step1=100 lfo01_{name}=80"),
        );
        let sounds = |opcodes: &str| {
            let (mut rig, mut voice) = play(&format!("{generator} {opcodes}"), &[]);
            let mut out = rig.render(&mut voice, 64);
            rig.cc(1, 127);
            out.extend(rig.render(&mut voice, 1984));
            out
        };
        let at_once = sounds(&format!("lfo01_{name}_oncc1=80"));
        let slow = sounds(&format!("lfo01_{name}_oncc1=80 lfo01_{name}_smoothcc1=100"));
        assert!(slow != at_once && slow != sounds(""), "{name}");
    }
}

/// Spec: sfz-synth/opcode/varNN_onccX, sfz-synth/opcode/varNN_curveccX, sfz-synth/opcode/varNN_any,
/// sfz-synth/opcode/varNN_mod, sfz-synth/value/varNN_mod/add, sfz-synth/value/varNN_mod/mult
#[test]
fn a_variable_sums_or_multiplies_its_controllers() {
    let cc = [(1, 127), (2, 127)];
    let halves = "var01_oncc1=0.5 var01_oncc2=0.5";
    equals(
        "d.wav",
        &format!("{halves} var01_volume=6"),
        &cc,
        "volume=6",
    );
    equals(
        "d.wav",
        &format!("{halves} var01_mod=add var01_volume=6"),
        &cc,
        "volume=6",
    );
    equals(
        "d.wav",
        &format!("{halves} var01_mod=mult var01_volume=6"),
        &cc,
        "volume=1.5",
    );
    equals(
        "d.wav",
        "var01_oncc1=1 var01_curvecc1=17 var01_volume=6 <curve> curve_index=17 v000=0 v127=0.5",
        &cc,
        "volume=3",
    );
    equals("r.wav", "var01_oncc1=1 var01_pitch=700", &cc, "transpose=7");
    equals(
        "n.wav",
        "var01_oncc1=1 cutoff=1000 var01_cutoff=1200",
        &cc,
        "cutoff=2000",
    );
}

/// Spec: sfz-synth/opcode/any_mod, sfz-synth/value/any_mod/add, sfz-synth/value/any_mod/mult
#[test]
fn a_mod_opcode_says_how_a_modulation_combines() {
    let cc = [(1, 127)];
    equals(
        "d.wav",
        "volume=3 volume_oncc1=2 volume_mod=add",
        &cc,
        "volume=5",
    );
    equals(
        "d.wav",
        "volume=3 volume_oncc1=2 volume_mod=mult",
        &cc,
        "volume=6",
    );
    equals(
        "d.wav",
        "amplitude=50 amplitude_oncc1=50 amplitude_mod=add",
        &cc,
        "amplitude=100",
    );
    equals(
        "d.wav",
        "amplitude=50 amplitude_oncc1=50 amplitude_mod=mult",
        &cc,
        "amplitude=25",
    );
}

/// Spec: sfz-synth/opcode/eqN_dynamic
#[test]
fn a_band_reads_its_controllers_once_unless_dynamic() {
    let base = "sample=n.wav eq1_freq=1000 eq1_gain=3 eq1_gain_oncc1=9";
    let moved = |dynamic: u8| {
        let (mut rig, mut voice) = play(&format!("{base} eq1_dynamic={dynamic}"), &[]);
        rig.render(&mut voice, 640);
        rig.cc(1, 127);
        rig.render(&mut voice, 640)
    };
    let still = |gain: u8| {
        let (rig, mut voice) = play(&format!("sample=n.wav eq1_freq=1000 eq1_gain={gain}"), &[]);
        rig.render(&mut voice, 640);
        rig.render(&mut voice, 640)
    };
    assert!(moved(0) == still(3));
    let dynamic = moved(1);
    assert!(dynamic[64..] != still(3)[64..]);
    // An envelope moves the band either way.
    let generated = format!("{base} eg01_level0=1 eg01_eq1gain=9 eq1_dynamic=0");
    let got = sound(&generated, &[], 1024);
    let want = sound("sample=n.wav eq1_freq=1000 eq1_gain=12", &[], 1024);
    assert!(got == want);
}

#[test]
fn a_region_with_more_generators_than_a_voice_runs_is_listed() {
    let flex: String = (1..=MAX_FLEX_ENVELOPES + 1)
        .map(|n| format!("eg{n:02}_volume=1 eg{n:02}_time1=1 "))
        .collect();
    let points: String = (1..=MAX_FLEX_POINTS)
        .map(|n| format!("eg01_time{n}=1 "))
        .collect();
    let lfos: String = (1..=MAX_LFOS - 2)
        .map(|n| format!("lfo{n:02}_freq=1 "))
        .collect();
    let rig = Rig::flat(
        &format!(
            "<region> sample=d.wav {flex} <region> sample=d.wav eg01_volume=1 {points} \
             <region> sample=d.wav {lfos} <region> sample=d.wav eg01_volume=1"
        ),
        disk(),
    );
    let out: Vec<usize> = rig.bank.generators_left_out().map(usize::from).collect();
    assert_eq!(out, [0, 1, 2]);
    // Such a region sounds with what a voice runs, and allocates nothing for it.
    for first in [
        format!("sample=d.wav {flex}"),
        format!("sample=d.wav {lfos}"),
    ] {
        let (rig, mut voice) = play(&first, &[]);
        rig.render(&mut voice, 256);
    }
}

/// An envelope's settings follow a smoothed controller as smoothly.
#[test]
fn a_controller_moves_an_envelope_smoothed() {
    let (mut rig, mut voice) = play(
        "sample=d.wav ampeg_dynamic=1 ampeg_sustain=0 ampeg_sustain_oncc1=100 \
         ampeg_sustain_smoothcc1=100 ampeg_decay=0",
        &[],
    );
    rig.render(&mut voice, 64);
    rig.cc(1, 127);
    let got = gains(&rig.render(&mut voice, 4800));
    // A one-pole of 100 ms: under a tenth of the way after one period, over a half after 100 ms.
    assert!(got[1] < 0.1, "{}", got[1]);
    assert!(got[74] > 0.5 && got[74] < 0.7, "{}", got[74]);
}
