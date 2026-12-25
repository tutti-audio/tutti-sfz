//! How loud a voice is and where it sits: envelope, gains, pan, width, position, crossfades and
//! the fade that turns it off. The sample is a constant, so a frame is the gain that was applied.

use std::f64::consts::{FRAC_1_SQRT_2, PI};
use tutti_sfz::Tuning;

use assert_no_alloc::assert_no_alloc;
use tutti_sfz::Voice;

use crate::{Disk, Rig, wav};

/// `x.wav` is 0.5 on one channel, `s.wav` 0.5 on the left and 0.25 on the right.
fn disk() -> Disk {
    let (left, right) = (vec![0.5_f32; 4000], vec![0.25_f32; 4000]);
    Disk(vec![
        ("x.wav".into(), wav(&[&left], None, None)),
        ("s.wav".into(), wav(&[&left, &right], None, None)),
    ])
}

/// A rig and the voice of a note of key 60 at `velocity`, velocity tracking off.
fn flat(text: &str, velocity: u8) -> (Rig, Voice<f32>) {
    let mut rig = Rig::flat(text, disk());
    let on = rig.on_at(60, velocity);
    let voice = rig.voice(&on);
    (rig, voice)
}

/// A rig and voice with the default gains, CC 7 at full and no default move of CC 10.
fn struck(text: &str, velocity: u8, controllers: &[(u16, u8)]) -> (Rig, Voice<f32>) {
    let mut rig = Rig::with(&format!("<control> set_hdcc7=1\n{text}"), disk());
    for &(number, value) in controllers {
        rig.cc(number, value);
    }
    let on = rig.on_at(60, velocity);
    let voice = rig.voice(&on);
    (rig, voice)
}

/// The next `frames` of the first output, left and right.
fn stereo(rig: &Rig, voice: &mut Voice<f32>, frames: usize) -> (Vec<f32>, Vec<f32>) {
    let mut planes = rig.render_all(voice, frames, Tuning::default()).0;
    planes.truncate(2);
    let right = planes.pop().unwrap_or_default();
    (planes.pop().unwrap_or_default(), right)
}

fn near(got: f32, want: f64) -> bool {
    (f64::from(got) - want).abs() < 2e-5
}

/// The first frame of each side is `(left, right)`.
fn sides(text: &str, velocity: u8, controllers: &[(u16, u8)], left: f64, right: f64) {
    let (rig, mut voice) = struck(text, velocity, controllers);
    let (l, r) = stereo(&rig, &mut voice, 8);
    assert!(
        near(l[0], left) && near(r[0], right),
        "{text} {controllers:?}: ({}, {}), expected ({left}, {right})",
        l[0],
        r[0]
    );
}

/// The gain of a mono region centered under `balance`, which leaves the center alone.
fn gain(opcodes: &str, velocity: u8, controllers: &[(u16, u8)], want: f64) {
    let text = format!("<region> sample=x.wav pan_law=balance {opcodes}");
    sides(&text, velocity, controllers, 0.5 * want, 0.5 * want);
}

fn db(x: f64) -> f64 {
    10_f64.powf(x / 20.0)
}

/// The level of each frame of an envelope as a part of the sample's 0.5.
fn levels(rig: &Rig, voice: &mut Voice<f32>, frames: usize) -> Vec<f64> {
    rig.render(voice, frames)
        .iter()
        .map(|&x| f64::from(x) / 0.5)
        .collect()
}

fn follows(text: &str, got: &[f64], want: impl Fn(usize) -> f64) {
    for (i, &x) in got.iter().enumerate() {
        let w = want(i);
        assert!((x - w).abs() < 2e-5, "{text}: frame {i}: {x}, expected {w}");
    }
}

/// `expm1(k x) / expm1(k)`: the way of a segment of shape `k`.
fn way(k: f64, x: f64) -> f64 {
    (k * x).exp_m1() / k.exp_m1()
}

/// Delay 48 frames, attack 96, hold 48, then a line down to half: with `decay_zero`, the default,
/// at the slope of a fall to nothing, and without it over the whole decay time.
///
/// Spec: sfz-synth/opcode/ampeg_delay, sfz-synth/opcode/ampeg_attack, sfz-synth/opcode/ampeg_hold,
/// sfz-synth/opcode/ampeg_decay, sfz-synth/opcode/ampeg_sustain, sfz-synth/opcode/ampeg_decay_zero,
/// sfz-synth/opcode/amp_delay, sfz-synth/opcode/amp_attack, sfz-synth/opcode/amp_hold,
/// sfz-synth/opcode/amp_decay, sfz-synth/opcode/amp_sustain
#[test]
fn the_amplitude_envelope_passes_through_its_stages() {
    for name in ["ampeg", "amp"] {
        for (zero, fall) in [(1, 48.0), (0, 96.0)] {
            let text = format!(
                "<region> sample=x.wav {name}_delay=0.001 {name}_attack=0.002 {name}_hold=0.001
                 {name}_decay=0.002 {name}_sustain=50 ampeg_decay_shape=0 ampeg_decay_zero={zero}"
            );
            let (rig, mut voice) = flat(&text, 100);
            let got = levels(&rig, &mut voice, 400);
            follows(&text, &got, |i| {
                let at = (i + 1) as f64;
                match at {
                    ..=48.0 => 0.0,
                    ..=144.0 => (at - 48.0) / 96.0,
                    ..=192.0 => 1.0,
                    _ => 1.0 - 0.5 * ((at - 192.0) / fall).min(1.0),
                }
            });
        }
    }
}

/// `ampeg_start` is where the attack begins, and a `_shape` bends its segment: positive slower
/// at first, negative faster.
///
/// Spec: sfz-synth/opcode/ampeg_start, sfz-synth/opcode/ampeg_attack_shape,
/// sfz-synth/opcode/ampeg_decay_shape
#[test]
fn a_start_level_and_shapes_bend_the_envelope() {
    let text = "<region> sample=x.wav ampeg_start=20 ampeg_attack=0.002";
    let (rig, mut voice) = flat(text, 100);
    follows(text, &levels(&rig, &mut voice, 120), |i| {
        0.2 + 0.8 * ((i + 1) as f64 / 96.0).min(1.0)
    });
    for k in [3.0, -3.0] {
        let text = format!("<region> sample=x.wav ampeg_attack=0.002 ampeg_attack_shape={k}");
        let (rig, mut voice) = flat(&text, 100);
        follows(&text, &levels(&rig, &mut voice, 95), |i| {
            way(k, (i + 1) as f64 / 96.0)
        });
        let text = format!(
            "<region> sample=x.wav ampeg_decay=0.002 ampeg_sustain=0 ampeg_decay_shape={k}"
        );
        let (rig, mut voice) = flat(&text, 100);
        follows(&text, &levels(&rig, &mut voice, 95), |i| {
            1.0 - way(k, (i + 1) as f64 / 96.0)
        });
    }
}

/// The default release falls 90 dB along a straight line in decibels over `ampeg_release`, from
/// whatever level; `ampeg_release_zero` keeps the slope of a fall from full instead. Another
/// `ampeg_release_shape` is that shape.
///
/// Spec: sfz-synth/opcode/ampeg_release, sfz-synth/opcode/ampeg_release_zero,
/// sfz-synth/opcode/ampeg_release_shape, sfz-synth/opcode/amp_release
#[test]
fn a_release_takes_its_time_or_its_slope() {
    // Released at half, 480 frames of release: the level 120 frames on.
    let floor = db(-90.0);
    let cases = [
        ("ampeg_release=0.01", 0.5 * (floor / 0.5_f64).powf(0.25)),
        ("amp_release=0.01", 0.5 * (floor / 0.5_f64).powf(0.25)),
        ("ampeg_release=0.01 ampeg_release_zero=1", 0.5 * db(-22.5)),
        (
            "ampeg_release=0.01 ampeg_release_shape=0",
            0.5 * (1.0 - 0.25),
        ),
        (
            "ampeg_release=0.01 ampeg_release_shape=-3",
            0.5 * (1.0 - way(-3.0, 0.25)),
        ),
        (
            // The part of the whole fall from full that is under half.
            "ampeg_release=0.01 ampeg_release_zero=1 ampeg_release_shape=-3",
            1.0 - way(-3.0, (0.5 * (-3.0_f64).exp_m1()).ln_1p() / -3.0 + 0.25),
        ),
    ];
    for (opcodes, want) in cases {
        let text = format!("<region> sample=x.wav ampeg_sustain=50 {opcodes}");
        let (rig, mut voice) = flat(&text, 100);
        rig.render(&mut voice, 100);
        voice.release(&rig.bank);
        let got = levels(&rig, &mut voice, 121);
        follows(&text, &got[..1], |_| 0.5);
        follows(&text, &got[120..], |_| want);
    }
}

/// Each setting of the envelope moved by velocity and by a controller, read through its curve.
/// Curve 2 falls from 1 to 0, so it gives the whole depth with the controller at rest.
///
/// Spec: sfz-synth/opcode/ampeg_delayccN, sfz-synth/opcode/ampeg_delay_onccN,
/// sfz-synth/opcode/ampeg_delay_curveccN, sfz-synth/opcode/ampeg_vel2delay,
/// sfz-synth/opcode/amp_vel2delay, sfz-synth/opcode/ampeg_attackccN,
/// sfz-synth/opcode/ampeg_attack_onccN, sfz-synth/opcode/ampeg_attack_curveccN,
/// sfz-synth/opcode/ampeg_vel2attack, sfz-synth/opcode/amp_vel2attack,
/// sfz-synth/opcode/ampeg_holdccN, sfz-synth/opcode/ampeg_hold_onccN,
/// sfz-synth/opcode/ampeg_hold_curveccN, sfz-synth/opcode/ampeg_vel2hold,
/// sfz-synth/opcode/amp_vel2hold, sfz-synth/opcode/ampeg_decayccN,
/// sfz-synth/opcode/ampeg_decay_onccN, sfz-synth/opcode/ampeg_decay_curveccN,
/// sfz-synth/opcode/ampeg_vel2decay, sfz-synth/opcode/amp_vel2decay,
/// sfz-synth/opcode/ampeg_sustainccN, sfz-synth/opcode/ampeg_sustain_onccN,
/// sfz-synth/opcode/ampeg_sustain_curveccN, sfz-synth/opcode/ampeg_vel2sustain,
/// sfz-synth/opcode/amp_vel2sustain, sfz-synth/opcode/ampeg_releaseccN,
/// sfz-synth/opcode/ampeg_release_onccN, sfz-synth/opcode/ampeg_release_curveccN,
/// sfz-synth/opcode/ampeg_vel2release, sfz-synth/opcode/amp_vel2release,
/// sfz-synth/opcode/ampeg_startccN, sfz-synth/opcode/ampeg_start_onccN,
/// sfz-synth/opcode/ampeg_start_curveccN
#[test]
fn velocity_and_controllers_move_the_envelope() {
    // The setting, its depth, the rest of the region, the frame to read and the level there.
    let cases = [
        ("delay", "0.001", "", 46, 0.0),
        ("attack", "0.001", "", 23, 0.5),
        (
            "hold",
            "0.001",
            "ampeg_decay=0.001 ampeg_decay_shape=0 ampeg_sustain=0",
            47,
            1.0,
        ),
        (
            "decay",
            "0.001",
            "ampeg_sustain=0 ampeg_decay_shape=0",
            23,
            0.5,
        ),
        ("sustain", "50", "ampeg_sustain=0", 4, 0.5),
        (
            "release",
            "0.001",
            "ampeg_release=0 ampeg_release_shape=0",
            24,
            0.5,
        ),
        ("start", "50", "ampeg_attack=0.002", 47, 0.75),
    ];
    for (setting, depth, rest, frame, want) in cases {
        let mut moves = vec![
            (format!("ampeg_{setting}cc1={depth}"), 127, 64),
            (format!("ampeg_{setting}_oncc1={depth}"), 127, 64),
            (
                format!("ampeg_{setting}cc1={depth} ampeg_{setting}_curvecc1=2"),
                0,
                64,
            ),
        ];
        if setting != "start" {
            moves.push((format!("ampeg_vel2{setting}={depth}"), 0, 127));
            moves.push((format!("amp_vel2{setting}={depth}"), 0, 127));
        }
        for (opcodes, controller, velocity) in moves {
            let text = format!("<region> sample=x.wav {rest} {opcodes}");
            let mut rig = Rig::flat(&text, disk());
            rig.cc(1, controller);
            let on = rig.on_at(60, velocity);
            let mut voice = rig.voice(&on);
            if setting == "release" {
                rig.render(&mut voice, 100);
                voice.release(&rig.bank);
            }
            let got = levels(&rig, &mut voice, frame + 1);
            // A velocity of 127 is the whole depth, and so is the controller as set.
            assert!(
                (got[frame] - want).abs() < 2e-5,
                "{text}: {}, expected {want}",
                got[frame]
            );
        }
    }
}

/// With `ampeg_dynamic` a controller moves a sounding envelope; without it the settings are
/// those of the note-on, and the release time that of the note-off.
///
/// Spec: sfz-synth/opcode/ampeg_dynamic
#[test]
fn a_dynamic_envelope_follows_its_controllers() {
    for (dynamic, sustained) in [(1, 0.25), (0, 1.0)] {
        let text = format!(
            "<region> sample=x.wav ampeg_sustain=100 ampeg_sustain_oncc1=-75 ampeg_dynamic={dynamic}"
        );
        let (mut rig, mut voice) = flat(&text, 100);
        follows(&text, &levels(&rig, &mut voice, 64), |_| 1.0);
        rig.cc(1, 127);
        // A new sustain level is reached in a line of 5 ms.
        follows(&text, &levels(&rig, &mut voice, 600)[320..], |_| sustained);
    }
    let text =
        "<region> sample=x.wav ampeg_release=0 ampeg_release_shape=0 ampeg_release_oncc1=0.01";
    let (mut rig, mut voice) = flat(text, 100);
    rig.render(&mut voice, 64);
    rig.cc(1, 127);
    rig.render(&mut voice, 64);
    voice.release(&rig.bank);
    follows(text, &levels(&rig, &mut voice, 241)[240..], |_| 0.5);
}

/// A decay to no level ends the voice.
#[test]
fn a_voice_that_decayed_to_nothing_has_ended() {
    let (rig, mut voice) = flat(
        "<region> sample=x.wav ampeg_decay=0.001 ampeg_sustain=0",
        100,
    );
    rig.render(&mut voice, 64);
    assert!(voice.is_ended());
}

/// `amp_veltrack` mixes the square of velocity/127 into the gain, downward when negative, and
/// `amp_velcurve_N` gives the curve by its points.
///
/// Spec: sfz-synth/opcode/amp_veltrack, sfz-synth/opcode/amp_veltrack_onccN,
/// sfz-synth/opcode/amp_veltrack_ccN, sfz-synth/opcode/amp_veltrack_curveccN,
/// sfz-synth/opcode/amp_velcurve_N
#[test]
fn velocity_sets_the_gain() {
    let c = (64.0_f64 / 127.0).powi(2);
    gain("", 64, &[], c);
    gain("amp_veltrack=50", 64, &[], 1.0 - 0.5 * (1.0 - c));
    gain("amp_veltrack=-100", 64, &[], 1.0 - c);
    gain("amp_veltrack=0", 64, &[], 1.0);
    gain("amp_veltrack_oncc1=-100", 64, &[(1, 127)], 1.0);
    gain("amp_veltrack=0 amp_veltrack_cc1=100", 64, &[(1, 127)], c);
    gain(
        "amp_veltrack=0 amp_veltrack_cc1=100 amp_veltrack_curvecc1=2",
        64,
        &[],
        c,
    );
    gain("amp_velcurve_64=0.25", 64, &[], 0.25);
    gain("amp_velcurve_64=0.25", 32, &[], 0.125);
    gain("amp_velcurve_64=0.25", 96, &[], 0.25 + 0.75 * 32.0 / 63.0);
}

/// Volumes add in decibels and amplitudes multiply, from every header and every controller;
/// `amp_keytrack` adds decibels a key from `amp_keycenter`.
///
/// Spec: sfz-synth/opcode/volume, sfz-synth/opcode/global_volume, sfz-synth/opcode/master_volume,
/// sfz-synth/opcode/group_volume, sfz-synth/opcode/gain_ccN, sfz-synth/opcode/gain_onccN,
/// sfz-synth/opcode/volume_onccN, sfz-synth/opcode/volume_curveccN, sfz-synth/opcode/amplitude,
/// sfz-synth/opcode/global_amplitude, sfz-synth/opcode/master_amplitude,
/// sfz-synth/opcode/group_amplitude, sfz-synth/opcode/amplitude_onccN,
/// sfz-synth/opcode/amplitude_ccN, sfz-synth/opcode/amplitude_curveccN,
/// sfz-synth/opcode/amp_keytrack, sfz-synth/opcode/amp_keycenter
#[test]
fn levels_combine() {
    let loud = |opcodes: &str, controllers: &[(u16, u8)], want: f64| {
        gain(&format!("amp_veltrack=0 {opcodes}"), 100, controllers, want);
    };
    loud("volume=-6", &[], db(-6.0));
    for name in ["gain_cc1", "gain_oncc1", "volume_cc1", "volume_oncc1"] {
        loud(&format!("volume=-6 {name}=4"), &[(1, 127)], db(-2.0));
    }
    loud("volume_oncc1=-4 volume_curvecc1=2", &[], db(-4.0));
    loud("amplitude=50", &[], 0.5);
    loud("amplitude=50 amplitude_oncc1=50", &[(1, 127)], 0.25);
    loud("amplitude=50 amplitude_cc1=50", &[(1, 127)], 0.25);
    loud("amplitude_oncc1=50 amplitude_curvecc1=2", &[], 0.5);
    loud("amp_keytrack=-1 amp_keycenter=54", &[], db(-6.0));
    sides(
        "<global> global_volume=-1 global_amplitude=50 <master> master_volume=-2 master_amplitude=50
         <group> group_volume=-3 group_amplitude=50
         <region> sample=x.wav pan_law=balance amp_veltrack=0",
        100,
        &[],
        0.5 * 0.125 * db(-6.0),
        0.5 * 0.125 * db(-6.0),
    );
}

/// `amp_random` adds up to its decibels for each note, and `amp_veltrack_random` up to its
/// tracking.
///
/// Spec: sfz-synth/opcode/amp_random, sfz-synth/opcode/gain_random,
/// sfz-synth/opcode/amp_veltrack_random
#[test]
fn randomness_is_drawn_for_each_note() {
    let quiet = (64.0_f64 / 127.0).powi(2);
    for (opcodes, low, high) in [
        ("amp_veltrack=0 amp_random=12", 1.0, db(12.0)),
        ("amp_veltrack=0 gain_random=12", 1.0, db(12.0)),
        ("amp_veltrack=0 amp_veltrack_random=100", quiet, 1.0),
    ] {
        let mut rig = Rig::with(
            &format!("<control> set_hdcc7=1\n<region> sample=x.wav pan_law=balance {opcodes}"),
            disk(),
        );
        let drawn: Vec<f64> = (0..2)
            .map(|_| {
                let on = rig.on_at(60, 64);
                let mut voice = rig.voice(&on);
                f64::from(rig.render(&mut voice, 1)[0]) / 0.5
            })
            .collect();
        assert!(
            drawn.iter().all(|&g| g >= low && g <= high),
            "{opcodes}: {drawn:?}"
        );
        assert!((drawn[0] - drawn[1]).abs() > 1e-4, "{opcodes}: {drawn:?}");
    }
}

/// `smoothccN` moves a controller's value by a one-pole of that many milliseconds, a period of
/// 64 frames at a time.
///
/// Spec: sfz-synth/opcode/volume_smoothccN, sfz-synth/opcode/amplitude_smoothccN,
/// sfz-synth/opcode/pan_smoothccN
#[test]
fn a_smoothed_controller_arrives_late() {
    // How much of the way the value is after ten periods at 100 ms.
    let part = 1.0 - (-640.0_f64 / 4800.0).exp();
    let cases = [
        (
            "volume_oncc1=-12 volume_smoothcc1=100",
            db(-12.0 * part),
            1.0,
        ),
        ("amplitude_oncc1=100 amplitude_smoothcc1=100", part, part),
        ("pan_oncc1=100 pan_smoothcc1=100", 1.0 - part, 1.0),
    ];
    for (opcodes, left, right) in cases {
        let text = format!("<region> sample=x.wav pan_law=balance amp_veltrack=0 {opcodes}");
        let (mut rig, mut voice) = struck(&text, 100, &[]);
        rig.render(&mut voice, 64);
        rig.cc(1, 127);
        let (l, r) = stereo(&rig, &mut voice, 640);
        let right = if opcodes.starts_with("volume") {
            left * right
        } else {
            right
        };
        assert!(
            near(l[639], 0.5 * left) && near(r[639], 0.5 * right),
            "{opcodes}: ({}, {})",
            l[639],
            r[639]
        );
    }
}

/// The default mapping of CC 7 is smoothed by 10 ms.
#[test]
fn the_default_volume_is_smoothed_by_ten_milliseconds() {
    let text = "<region> sample=x.wav pan_law=balance amp_veltrack=0";
    let (mut rig, mut voice) = struck(text, 100, &[]);
    rig.render(&mut voice, 64);
    rig.cc(7, 0);
    // Ten periods of 64 frames at a time constant of 480.
    let left = (-640.0_f64 / 480.0).exp();
    let got = levels(&rig, &mut voice, 640);
    follows(text, &got[639..], |_| left * left);
}

/// `stepccN` holds a controller's contribution to whole steps.
///
/// Spec: sfz-synth/opcode/volume_stepccN, sfz-synth/opcode/pan_stepccN,
/// sfz-synth/opcode/position_stepccN, sfz-synth/opcode/width_stepccN
#[test]
fn a_stepped_controller_moves_in_steps() {
    gain(
        "amp_veltrack=0 volume_oncc1=12 volume_stepcc1=6",
        100,
        &[(1, 100)],
        db(6.0),
    );
    // 100 of 127 is 79 percent: one step of 50.
    sides(
        "<region> sample=x.wav pan_law=balance amp_veltrack=0 pan_oncc1=100 pan_stepcc1=50",
        100,
        &[(1, 100)],
        0.25,
        0.5,
    );
    let base = "<region> sample=s.wav pan_law=balance amp_veltrack=0";
    sides(
        &format!("{base} position_oncc1=100 position_stepcc1=50"),
        100,
        &[(1, 100)],
        0.25,
        0.25,
    );
    sides(
        &format!("{base} width=0 width_oncc1=100 width_stepcc1=50"),
        100,
        &[(1, 100)],
        0.4375,
        0.3125,
    );
}

/// `smoothccN` of the position and the width, which only a stereo sample has.
///
/// Spec: sfz-synth/opcode/position_smoothccN, sfz-synth/opcode/width_smoothccN
#[test]
fn position_and_width_are_smoothed() {
    let part = 1.0 - (-640.0_f64 / 4800.0).exp();
    for (opcodes, left, right) in [
        (
            "position_oncc1=100 position_smoothcc1=100",
            0.5 * (1.0 - part),
            0.25,
        ),
        (
            "width=0 width_oncc1=100 width_smoothcc1=100",
            0.375 + 0.125 * part,
            0.375 - 0.125 * part,
        ),
    ] {
        let text = format!("<region> sample=s.wav pan_law=balance amp_veltrack=0 {opcodes}");
        let (mut rig, mut voice) = struck(&text, 100, &[]);
        rig.render(&mut voice, 64);
        rig.cc(1, 127);
        let (l, r) = stereo(&rig, &mut voice, 640);
        assert!(
            near(l[639], left) && near(r[639], right),
            "{opcodes}: ({}, {})",
            l[639],
            r[639]
        );
    }
}

/// `mma`, the default, keeps the power of a mono sample constant, 3 dB down at the center;
/// `balance` leaves the near side alone. The position of a sample comes from the opcode, the
/// key, the velocity and controllers.
///
/// Spec: sfz-synth/opcode/pan, sfz-synth/opcode/pan_law, sfz-synth/opcode/pan_onccN,
/// sfz-synth/opcode/pan_ccN, sfz-synth/opcode/pan_curveccN, sfz-synth/opcode/pan_keytrack,
/// sfz-synth/opcode/pan_keycenter, sfz-synth/opcode/pan_veltrack,
/// sfz-synth/value/pan_law/mma,
/// sfz-synth/value/pan_law/balance
#[test]
fn a_mono_sample_is_panned() {
    let pan = |opcodes: &str, controllers: &[(u16, u8)], left: f64, right: f64| {
        let text = format!("<region> sample=x.wav amp_veltrack=0 {opcodes}");
        sides(&text, 127, controllers, 0.5 * left, 0.5 * right);
    };
    let eighth = PI / 8.0;
    pan("", &[], FRAC_1_SQRT_2, FRAC_1_SQRT_2);
    pan("pan_law=mma pan=-50", &[], eighth.cos(), eighth.sin());
    pan("pan=100", &[], 0.0, 1.0);
    pan("pan_law=balance pan=50", &[], 0.5, 1.0);
    for name in ["pan_cc1", "pan_oncc1"] {
        pan(
            &format!("pan_law=balance {name}=-50"),
            &[(1, 127)],
            1.0,
            0.5,
        );
    }
    pan(
        "pan_law=balance pan_oncc1=-50 pan_curvecc1=2",
        &[],
        1.0,
        0.5,
    );
    // Six keys above the center at 10 a key, and 127 of 127 velocity.
    pan(
        "pan_law=balance pan_keytrack=10 pan_keycenter=54",
        &[],
        0.4,
        1.0,
    );
    pan("pan_law=balance pan_veltrack=-30", &[], 1.0, 0.7);
}

/// `width` scales what the sides of a stereo sample do not share, 0 to mono and below 0
/// swapped, and `position` then moves the pair.
///
/// Spec: sfz-synth/opcode/width, sfz-synth/opcode/width_onccN, sfz-synth/opcode/width_curveccN,
/// sfz-synth/opcode/position, sfz-synth/opcode/position_onccN,
/// sfz-synth/opcode/position_curveccN, sfz-synth/opcode/position_keycenter,
/// sfz-synth/opcode/position_keytrack, sfz-synth/opcode/position_veltrack
#[test]
fn a_stereo_sample_has_a_width_and_a_position() {
    let with = |opcodes: &str, controllers: &[(u16, u8)], left: f64, right: f64| {
        let text = format!("<region> sample=s.wav pan_law=balance amp_veltrack=0 {opcodes}");
        sides(&text, 127, controllers, left, right);
    };
    with("", &[], 0.5, 0.25);
    with("width=0", &[], 0.375, 0.375);
    with("width=50", &[], 0.4375, 0.3125);
    with("width=-100", &[], 0.25, 0.5);
    with("width=0 width_oncc1=50", &[(1, 127)], 0.4375, 0.3125);
    with(
        "width=0 width_oncc1=50 width_curvecc1=2",
        &[],
        0.4375,
        0.3125,
    );
    with("position=50", &[], 0.25, 0.25);
    with("position_oncc1=-100", &[(1, 127)], 0.5, 0.0);
    with("position_oncc1=-100 position_curvecc1=2", &[], 0.5, 0.0);
    with("position_keytrack=10 position_keycenter=54", &[], 0.2, 0.25);
    with("position_veltrack=-60", &[], 0.5, 0.1);
    // Under `mma` the center is 3 dB down, as a mono sample's, and hard over is one side whole.
    let mma = |opcodes: &str, left: f64, right: f64| {
        let text = format!("<region> sample=s.wav amp_veltrack=0 {opcodes}");
        sides(&text, 127, &[], left, right);
    };
    mma("", 0.5 * FRAC_1_SQRT_2, 0.25 * FRAC_1_SQRT_2);
    mma("width=0 position=-100", 0.375, 0.0);
}

/// `pan_random` and `position_random` move each note by up to their amount.
///
/// Spec: sfz-synth/opcode/pan_random, sfz-synth/opcode/position_random
#[test]
fn a_place_is_drawn_for_each_note() {
    for (sample, opcode, near_side) in [
        ("x.wav", "pan_random", 0.5),
        ("s.wav", "position_random", 0.25),
    ] {
        let mut rig = Rig::flat(&format!("<region> sample={sample} {opcode}=100"), disk());
        let drawn: Vec<(f32, f32)> = (0..2)
            .map(|_| {
                let on = rig.on(60);
                let mut voice = rig.voice(&on);
                let (l, r) = stereo(&rig, &mut voice, 1);
                (l[0], r[0])
            })
            .collect();
        for &(l, r) in &drawn {
            assert!(near(r, near_side) && l < 0.5, "{opcode}: {drawn:?}");
        }
        assert!(
            (drawn[0].0 - drawn[1].0).abs() > 1e-4,
            "{opcode}: {drawn:?}"
        );
    }
}

/// CC 7 turns an instrument down by the square of its value and CC 10 pans it, unless the
/// instrument reads that controller itself.
#[test]
fn volume_and_pan_controllers_apply_until_the_file_reads_them() {
    let seven = (64.0_f64 / 127.0).powi(2);
    gain("amp_veltrack=0", 100, &[(7, 64)], seven);
    gain(
        "amp_veltrack=0 amplitude_oncc7=100",
        100,
        &[(7, 64)],
        64.0 / 127.0,
    );
    let pan = 2.0 * (32.0 / 127.0) - 1.0;
    let text = "<region> sample=x.wav pan_law=balance amp_veltrack=0";
    sides(text, 100, &[(10, 32)], 0.5, 0.5 * (1.0 + pan));
    sides(&format!("{text} pan_oncc10=0"), 100, &[(10, 32)], 0.5, 0.5);
    // A `varNN` reads it too.
    gain(
        "amp_veltrack=0 var01_oncc7=100 var01_pitch=0",
        100,
        &[(7, 64)],
        1.0,
    );
    sides(
        &format!("{text} var01_oncc10=100 var01_pitch=0"),
        100,
        &[(10, 32)],
        0.5,
        0.5,
    );
    // A region with no sample to sound reads nothing.
    gain(
        "amp_veltrack=0 <region> sample=none.wav amplitude_oncc7=100",
        100,
        &[(7, 64)],
        seven,
    );
}

/// `phase=invert` turns the sample over.
///
/// Spec: sfz-synth/opcode/phase, sfz-synth/value/phase/normal,
/// sfz-synth/value/phase/invert
#[test]
fn an_inverted_phase_negates() {
    gain("amp_veltrack=0 phase=normal", 100, &[], 1.0);
    gain("amp_veltrack=0 phase=invert", 100, &[], -1.0);
}

/// A fade over keys, velocities or a controller: nothing at one end and whole at the other,
/// `power` (the default) by its square root and `gain` in a line.
///
/// Spec: sfz-synth/opcode/xfin_lokey, sfz-synth/opcode/xfin_hikey, sfz-synth/opcode/xfout_lokey,
/// sfz-synth/opcode/xfout_hikey, sfz-synth/opcode/xfin_lovel, sfz-synth/opcode/xfin_hivel,
/// sfz-synth/opcode/xfout_lovel, sfz-synth/opcode/xfout_hivel, sfz-synth/opcode/xfin_loccN,
/// sfz-synth/opcode/xfin_hiccN, sfz-synth/opcode/xfout_loccN, sfz-synth/opcode/xfout_hiccN,
/// sfz-synth/opcode/xf_keycurve, sfz-synth/opcode/xf_velcurve, sfz-synth/opcode/xf_cccurve,
/// sfz-synth/value/xf_keycurve/gain,
/// sfz-synth/value/xf_keycurve/power,
/// sfz-synth/value/xf_velcurve/gain,
/// sfz-synth/value/xf_velcurve/power,
/// sfz-synth/value/xf_cccurve/gain,
/// sfz-synth/value/xf_cccurve/power
#[test]
fn crossfades_shape_the_gain() {
    // Key 60, velocity 70 and CC 1 at 70 are a quarter of the way in, three quarters out.
    let cases: [(&str, &str, &[(u16, u8)]); 3] = [
        ("xfin_lokey=50 xfin_hikey=90", "xf_keycurve", &[]),
        ("xfin_lovel=60 xfin_hivel=100", "xf_velcurve", &[]),
        ("xfin_locc1=60 xfin_hicc1=100", "xf_cccurve", &[(1, 70)]),
    ];
    for (fade, curve, controllers) in cases {
        for (name, part) in [("fade in", 0.25), ("fade out", 0.75)] {
            let fade = if name == "fade in" {
                fade.to_string()
            } else {
                fade.replace("xfin", "xfout")
            };
            let base = format!("amp_veltrack=0 {fade}");
            gain(&base, 70, controllers, f64::sqrt(part));
            gain(
                &format!("{base} {curve}=power"),
                70,
                controllers,
                f64::sqrt(part),
            );
            gain(&format!("{base} {curve}=gain"), 70, controllers, part);
        }
    }
    gain("amp_veltrack=0 xfin_lovel=80 xfin_hivel=100", 70, &[], 0.0);
    gain(
        "amp_veltrack=0 xfout_lovel=80 xfout_hivel=100",
        70,
        &[],
        1.0,
    );
}

/// A controller's crossfade moves a sounding voice, in a line across the next 64 frames.
#[test]
fn a_controller_crossfade_is_live() {
    let text = "<region> sample=x.wav pan_law=balance amp_veltrack=0 xfin_locc1=0 xfin_hicc1=127
                xf_cccurve=gain";
    let (mut rig, mut voice) = struck(text, 100, &[]);
    assert!(rig.render(&mut voice, 64).iter().all(|&x| x == 0.0));
    rig.cc(1, 127);
    let got = levels(&rig, &mut voice, 128);
    follows(text, &got, |i| ((i + 1) as f64 / 64.0).min(1.0));
}

/// A voice turned off before its delay is over does not sound.
#[test]
fn a_voice_turned_off_in_its_delay_has_ended() {
    let (rig, mut voice) = flat("<region> sample=x.wav delay=0.01", 100);
    voice.turn_off(&rig.bank);
    assert!(voice.is_ended());
}

/// A voice turned off fades over 6 ms as `off_mode=fast`, the default, over `off_time` by
/// `off_curve` and `off_shape` as `time`, and by its release as `normal`.
///
/// Spec: sfz-synth/opcode/off_mode, sfz-synth/value/off_mode/fast,
/// sfz-synth/value/off_mode/time, sfz-synth/value/off_mode/normal,
/// sfz-synth/opcode/off_time, sfz-synth/opcode/off_shape, sfz-synth/opcode/off_curve,
/// sfz-synth/value/off_curve/-2, sfz-synth/value/off_curve/-1,
/// sfz-synth/value/off_curve/0, sfz-synth/value/off_curve/1,
/// sfz-synth/value/off_curve/10
#[test]
fn a_voice_turned_off_fades() {
    type Fade = fn(f64) -> f64;
    let cases: [(&str, usize, Fade); 9] = [
        ("", 288, |x| 1.0 - way(-10.3616, x)),
        ("off_mode=fast ampeg_release=1", 288, |x| {
            1.0 - way(-10.3616, x)
        }),
        ("off_mode=time off_time=0.01", 480, |x| {
            1.0 - way(-10.3616, x)
        }),
        (
            "off_mode=time off_time=0.01 off_curve=10 off_shape=-3",
            480,
            |x| 1.0 - way(-3.0, x),
        ),
        ("off_mode=time off_time=0.01 off_curve=-2", 480, |_| 1.0),
        ("off_mode=time off_time=0.01 off_curve=-1", 480, |x| 1.0 - x),
        (
            "off_mode=time off_time=0.01 off_curve=0 off_shape=2",
            480,
            |x| 1.0 - x * x,
        ),
        (
            "off_mode=time off_time=0.01 off_curve=1 off_shape=20",
            480,
            |x| 1.0 - (20_f64.powf(x) - 1.0) / 19.0,
        ),
        (
            "off_mode=normal ampeg_release=0.01 ampeg_release_shape=0 loop_mode=one_shot",
            480,
            |x| 1.0 - x,
        ),
    ];
    for (opcodes, frames, fade) in cases {
        let text = format!("<region> sample=x.wav {opcodes}");
        let (rig, mut voice) = flat(&text, 100);
        rig.render(&mut voice, 100);
        assert_no_alloc(|| voice.turn_off(&rig.bank));
        let got = levels(&rig, &mut voice, frames + 64);
        // The release of `normal` begins at the level it has; a fade's first frame is one step.
        let step = usize::from(!opcodes.contains("normal"));
        follows(&text, &got[..frames - 1], |i| {
            fade((i + step) as f64 / frames as f64)
        });
        follows(&text, &got[frames..], |_| 0.0);
        assert!(voice.is_ended(), "{text}");
    }
}

/// The level is the gain on the last frame: `volume`, `amplitude`, `ampeg_sustain` and the fade
/// of `off_by`, not `pan`.
#[test]
fn level_is_the_gain_of_the_last_frame() {
    let text = "<region> sample=x.wav volume=-6 amplitude=50 ampeg_sustain=25 pan=50 \
                off_mode=time off_time=0.01 off_curve=-1";
    let (rig, mut voice) = flat(text, 100);
    let level = |voice: &Voice<f32>| voice.level().get();
    let near = |got: f64, want: f64| {
        assert!((got - want).abs() < 1e-6, "{got}, expected {want}");
    };
    let full = db(-6.0) * 0.5 * 0.25;
    near(level(&voice), 0.0);
    rig.render(&mut voice, 100);
    near(level(&voice), full);
    // A linear fade of 480 frames: 120 of them done leaves three quarters.
    assert_no_alloc(|| voice.turn_off(&rig.bank));
    rig.render(&mut voice, 120);
    near(level(&voice), full * 0.75);
    rig.render(&mut voice, 400);
    assert!(voice.is_ended());
    near(level(&voice), 0.0);
}

#[test]
fn level_is_zero_through_a_delay() {
    let (rig, mut voice) = flat("<region> sample=x.wav delay=0.01", 100);
    rig.render(&mut voice, 400);
    assert_eq!(voice.level().get(), 0.0);
    rig.render(&mut voice, 400);
    assert_eq!(voice.level().get(), 1.0);
}
