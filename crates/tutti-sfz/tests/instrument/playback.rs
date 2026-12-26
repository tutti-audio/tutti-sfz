//! What a voice renders.

use crate::{Disk, Rig, close, ramp, wav};
use tutti_buffers::{Planes, PlanesMut};
use tutti_dsp_interpolation::{Modulation, Offset, WindowedSinc};
use tutti_dsp_sample::{BandLimit, Interpolation, ReadRate, SampleLayout, SampleReader};
use tutti_dsp_window::CosineWindow;
use tutti_sfz::Tuning;
use tutti_sfz::{
    Inputs, SincTables, SkipReason, Transport, Voice, VoiceOutputs, VoiceSettings, Window,
};
use tutti_units::{Beat, Bpm, Cents, SampleRate, Samples};

/// A rig of `text` with `x.wav`, a ramp of 1000 frames.
fn over_ramp(text: &str) -> Rig {
    Rig::flat(
        text,
        Disk(vec![("x.wav".into(), wav(&[&ramp(1000)], None, None))]),
    )
}

/// The first `frames` the region of key 60 renders.
fn played(text: &str, frames: usize) -> Vec<f32> {
    let mut rig = over_ramp(text);
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    rig.render(&mut voice, frames)
}

/// The ramp read from `start` at `rate` file frames a frame.
fn from(start: f64, rate: f64) -> impl Fn(usize) -> f64 {
    move |i| (start + i as f64 * rate) / 1000.0
}

/// Untransposed, the voice writes the file's frames; transposed, what `SampleReader` reads of
/// them, bit for bit.
///
/// Spec: sfz-synth/opcode/sample, sfz-synth/opcode/pitch_keycenter, sfz-synth/opcode/transpose
#[test]
fn a_voice_reads_its_sample_as_the_reader_does() {
    let data: Vec<f32> = (0..2000).map(|i| (i as f32 * 0.07).sin()).collect();
    let disk = || Disk(vec![("x.wav".into(), wav(&[&data], None, None))]);
    let mut rig = Rig::flat("<region> sample=x.wav pitch_keycenter=60", disk());
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    assert_eq!(rig.render(&mut voice, 1000), data[..1000]);

    let mut rig = Rig::flat(
        "<region> sample=x.wav pitch_keycenter=48 transpose=-5",
        disk(),
    );
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    let got = rig.render(&mut voice, 600);

    let layout = SampleLayout::new(Samples::new(2000)).unwrap();
    let mut want = vec![0.0_f32; 600];
    let still = [0.0_f32; 600];
    let cents = 1200.0 - 500.0;
    SampleReader::new(layout)
        .read(
            Planes::mono(&data[..]),
            Interpolation::<f32>::CubicHermite,
            ReadRate::clamped(f64::exp2(cents / 1200.0)),
            Modulation {
                law: Offset::Octaves,
                frames: &still,
            },
            &mut PlanesMut::mono(&mut want),
        )
        .unwrap();
    assert_eq!(got, want);
}

/// Mono goes to both sides, the two channels of stereo each to its own.
#[test]
fn channels_keep_their_sides() {
    let left = ramp(100);
    let right: Vec<f32> = left.iter().map(|x| -x).collect();
    let disk = Disk(vec![("x.wav".into(), wav(&[&left, &right], None, None))]);
    let mut rig = Rig::flat("<region> sample=x.wav", disk);
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    let got = rig.render_all(&mut voice, 100, Tuning::default());
    assert_eq!(got.0[0], left);
    assert_eq!(got.0[1], right);
}

/// Spec: sfz-synth/opcode/offset, sfz-synth/opcode/offset_ccN, sfz-synth/opcode/offset_onccN,
/// sfz-synth/opcode/offset_mode, sfz-synth/value/offset_mode/samples,
/// sfz-synth/value/offset_mode/percent, sfz-synth/opcode/end
#[test]
fn offset_and_end_bound_the_sample() {
    close(
        &played("<region> sample=x.wav offset=100", 8),
        from(100.0, 1.0),
    );
    close(
        &played("<region> sample=x.wav offset=10 offset_mode=percent", 8),
        from(100.0, 1.0),
    );
    close(
        &played("<region> sample=x.wav offset=10 offset_mode=samples", 8),
        from(10.0, 1.0),
    );
    for name in ["offset_cc1", "offset_oncc1"] {
        let mut rig = over_ramp(&format!("<region> sample=x.wav offset=5 {name}=200"));
        rig.cc(1, 127);
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        close(&rig.render(&mut voice, 8), from(205.0, 1.0));
    }
    // `end` is the last frame played.
    let got = played("<region> sample=x.wav offset=100 end=109", 20);
    close(&got[..10], from(100.0, 1.0));
    assert_eq!(got[10..], [0.0; 10]);
    assert_eq!(played("<region> sample=x.wav end=-1", 8), [0.0; 8]);
}

/// `offset_random` draws from 0 to its value, each note anew.
///
/// Spec: sfz-synth/opcode/offset_random
#[test]
fn offset_random_moves_the_start() {
    let mut rig = over_ramp("<region> sample=x.wav offset=100 offset_random=400");
    let starts: Vec<f32> = (0..16)
        .map(|_| {
            let on = rig.on(60);
            let mut voice = rig.voice(&on);
            rig.off(60);
            rig.render(&mut voice, 1)[0]
        })
        .collect();
    assert!(
        starts.iter().all(|&s| (0.0999..0.501).contains(&s)),
        "{starts:?}"
    );
    let lowest = starts.iter().copied().fold(1.0, f32::min);
    let highest = starts.iter().copied().fold(0.0, f32::max);
    assert!(highest - lowest > 0.1, "{starts:?}");
}

/// Spec: sfz-synth/opcode/loop_start, sfz-synth/opcode/loopstart, sfz-synth/opcode/loop_end,
/// sfz-synth/opcode/loopend, sfz-synth/opcode/loop_mode, sfz-synth/opcode/loopmode,
/// sfz-synth/value/loop_mode/loop_continuous, sfz-synth/value/loop_mode/no_loop,
/// sfz-synth/opcode/loop_startccN, sfz-synth/opcode/loop_start_onccN,
/// sfz-synth/opcode/loop_lengthccN, sfz-synth/opcode/loop_length_onccN
#[test]
fn a_loop_repeats_to_its_last_frame() {
    let looped = |i: usize| {
        let at = if i < 20 { i } else { 10 + (i - 20) % 10 };
        at as f64 / 1000.0
    };
    for text in [
        "<region> sample=x.wav loop_mode=loop_continuous loop_start=10 loop_end=19",
        "<region> sample=x.wav loopmode=loop_continuous loopstart=10 loopend=19",
    ] {
        close(&played(text, 50), looped);
    }
    close(
        &played(
            "<region> sample=x.wav loop_mode=no_loop loop_start=10 loop_end=19",
            50,
        ),
        from(0.0, 1.0),
    );
    for (start, length) in [
        ("loop_startcc1", "loop_lengthcc2"),
        ("loop_start_oncc1", "loop_length_oncc2"),
    ] {
        let mut rig = over_ramp(&format!(
            "<region> sample=x.wav loop_mode=loop_continuous loop_start=0 loop_end=9 {start}=10 {length}=0"
        ));
        rig.cc(1, 127);
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        // The loop starts at 10 and keeps its last frame, 9: nothing is left to loop, so the
        // sample plays through.
        close(&rig.render(&mut voice, 30), from(0.0, 1.0));
        let mut rig = over_ramp(&format!(
            "<region> sample=x.wav loop_mode=loop_continuous loop_start=10 loop_end=14 {start}=0 {length}=5"
        ));
        rig.cc(2, 127);
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        close(&rig.render(&mut voice, 50), looped);
    }
}

/// A file's own loop plays unless the text says otherwise, and `loop_end_offset` moves its end.
///
/// Spec: sfz-synth/opcode/loop_end_offset, sfz-synth/opcode/pitch_keycenter
#[test]
fn a_file_loop_and_root_key_are_read() {
    let disk = Disk(vec![(
        "x.wav".into(),
        wav(&[&ramp(100)], Some(48), Some((10, 19))),
    )]);
    let mut rig = Rig::flat(
        "<region> sample=x.wav key=48 pitch_keycenter=sample
         <region> sample=x.wav key=50 loop_end_offset=-1 pitch_keytrack=0",
        disk,
    );
    let on = rig.on(48);
    let mut voice = rig.voice(&on);
    // Key 48 is the file's root: no transposition.
    close(&rig.render(&mut voice, 40), |i| {
        (if i < 20 { i } else { 10 + (i - 20) % 10 }) as f64 / 1000.0
    });
    let on = rig.on(50);
    let mut voice = rig.voice(&on);
    close(&rig.render(&mut voice, 40), |i| {
        (if i < 19 { i } else { 10 + (i - 19) % 9 }) as f64 / 1000.0
    });
}

/// `loop_sustain` loops while the key is down and then plays on; `one_shot` ignores the key.
///
/// Spec: sfz-synth/value/loop_mode/loop_sustain, sfz-synth/value/loop_mode/one_shot
#[test]
fn release_ends_a_sustain_loop_and_leaves_a_one_shot() {
    let mut rig = over_ramp(
        "<region> sample=x.wav key=60 loop_mode=loop_sustain loop_start=10 loop_end=19 ampeg_release=10
         <region> sample=x.wav key=62 loop_mode=one_shot pitch_keytrack=0 end=99",
    );
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    rig.render(&mut voice, 25);
    voice.release(&rig.bank);
    let got = rig.render(&mut voice, 30);
    // Frame 25 read 15; the pass goes on to 19 and then into 20 and past.
    assert!((got[4] / got[3] - 19.0 / 18.0).abs() < 0.01, "{got:?}");
    assert!(got[12] > 0.025, "past the loop: {got:?}");

    let on = rig.on(62);
    let mut voice = rig.voice(&on);
    voice.release(&rig.bank);
    let got = rig.render(&mut voice, 200);
    close(&got[..100], from(0.0, 1.0));
    assert!(voice.is_ended());
}

/// `loop_count=2` repeats the loop twice more; `count=3` plays the region three times whatever
/// the key does.
///
/// Spec: sfz-synth/opcode/loop_count, sfz-synth/opcode/loopcount, sfz-synth/opcode/count
#[test]
fn counts_of_loops_and_of_the_sample() {
    for name in ["loop_count", "loopcount"] {
        let got = played(
            &format!(
                "<region> sample=x.wav loop_mode=loop_continuous loop_start=0 loop_end=9 {name}=2 end=14"
            ),
            40,
        );
        close(&got[..35], |i| {
            (if i < 30 { i % 10 } else { i - 20 }) as f64 / 1000.0
        });
    }
    let mut rig = over_ramp("<region> sample=x.wav end=9 count=3");
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    voice.release(&rig.bank);
    let got = rig.render(&mut voice, 40);
    close(&got[..30], |i| (i % 10) as f64 / 1000.0);
    assert_eq!(got[30..], [0.0; 10]);
    assert!(voice.is_ended());
}

/// Spec: sfz-synth/opcode/loop_type, sfz-synth/opcode/looptype,
/// sfz-synth/value/loop_type/forward, sfz-synth/value/loop_type/backward,
/// sfz-synth/value/loop_type/alternate
#[test]
fn loop_types_turn_the_way_of_the_loop() {
    let text = |name: &str, kind: &str| {
        format!(
            "<region> sample=x.wav loop_mode=loop_continuous loop_start=10 loop_end=14 {name}={kind}"
        )
    };
    let read = |name, kind| -> Vec<u32> {
        played(&text(name, kind), 30)
            .iter()
            .map(|&x| (x * 1000.0).round() as u32)
            .collect()
    };
    for name in ["loop_type", "looptype"] {
        assert_eq!(
            read(name, "forward")[14..22],
            [14, 10, 11, 12, 13, 14, 10, 11]
        );
        assert_eq!(
            read(name, "backward")[14..22],
            [14, 13, 12, 11, 10, 14, 13, 12]
        );
        assert_eq!(
            read(name, "alternate")[14..24],
            [14, 13, 12, 11, 10, 11, 12, 13, 14, 13]
        );
    }
}

/// Frames before the loop's end fade into those before its start.
///
/// Spec: sfz-synth/opcode/loop_crossfade
#[test]
fn a_loop_crossfade_joins_the_ends() {
    // Ten frames at 48 kHz.
    let got = played(
        "<region> sample=x.wav loop_mode=loop_continuous loop_start=100 loop_end=199
         loop_crossfade=0.00020833",
        400,
    );
    let jumps = got
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f32::max);
    assert!(jumps < 0.02, "a plain loop jumps 0.099: {jumps}");
    close(&got[..190], from(0.0, 1.0));
    // The frames a period back, 100 below, come in on a raised cosine over frames 190 to 199.
    close(&got[190..200], |i| {
        let x = (i + 1) as f64 / 11.0;
        let incoming = (1.0 - (std::f64::consts::PI * x).cos()) / 2.0;
        ((190 + i) as f64 - 100.0 * incoming) / 1000.0
    });
}

/// A tuned loop sounds its own pitch once the voice is in it.
///
/// Spec: sfz-synth/opcode/loop_tune, sfz-synth/opcode/looptune
#[test]
fn loop_tune_changes_the_rate_inside_the_loop() {
    for name in ["loop_tune", "looptune"] {
        let got = played(
            &format!(
                "<region> sample=x.wav loop_mode=loop_continuous loop_start=100 loop_end=899 {name}=1200"
            ),
            200,
        );
        close(&got[..101], from(0.0, 1.0));
        close(&got[101..], |i| (102.0 + 2.0 * i as f64) / 1000.0);
    }
}

/// `direction=reverse` and a `reverse_loccN` in range read from the last frame back; offsets count
/// along the reversed sample.
///
/// Spec: sfz-synth/opcode/direction, sfz-synth/value/direction/forward,
/// sfz-synth/value/direction/reverse, sfz-synth/opcode/reverse_loccN,
/// sfz-synth/opcode/reverse_hiccN
#[test]
fn reverse_reads_backwards() {
    close(
        &played("<region> sample=x.wav direction=forward", 8),
        from(0.0, 1.0),
    );
    close(
        &played("<region> sample=x.wav direction=reverse", 8),
        from(999.0, -1.0),
    );
    close(
        &played("<region> sample=x.wav direction=reverse offset=10", 8),
        from(989.0, -1.0),
    );
    let mut rig = over_ramp("<region> sample=x.wav offset=100 reverse_locc1=64 reverse_hicc1=127");
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    close(&rig.render(&mut voice, 64), from(100.0, 1.0));
    rig.cc(1, 64);
    let got = rig.render(&mut voice, 8);
    assert!(got[2] > got[3] && got[3] > got[4], "{got:?}");
}

/// Spec: sfz-synth/opcode/tune, sfz-synth/opcode/pitch, sfz-synth/opcode/group_tune,
/// sfz-synth/opcode/master_tune, sfz-synth/opcode/global_tune,
/// sfz-synth/opcode/pitch_keytrack, sfz-synth/opcode/tune_keytrack,
/// sfz-synth/opcode/pitch_veltrack, sfz-synth/opcode/tune_veltrack,
/// sfz-synth/opcode/pitch_onccN, sfz-synth/opcode/tune_ccN, sfz-synth/opcode/tune_onccN,
/// sfz-synth/opcode/pitch_curveccN, sfz-synth/opcode/tune_curveccN
#[test]
fn pitch_adds_in_cents() {
    // The rate is read from the ramp's slope: 2^(cents/1200).
    let slope = |text: &str, key: u8, cc: u8| {
        let mut rig = over_ramp(text);
        rig.cc(1, cc);
        let on = rig.on_at(key, 127);
        let mut voice = rig.voice(&on);
        let got = rig.render(&mut voice, 101);
        1200.0 * f64::from((got[100] - got[0]) * 10.0).log2()
    };
    let is = |text: &str, key, cc, cents: f64| {
        let got = slope(text, key, cc);
        assert!(
            (got - cents).abs() < 0.05,
            "{text}: {got}, expected {cents}"
        );
    };
    let r = "<region> sample=x.wav pitch_keycenter=60";
    is(&format!("{r} tune=50"), 60, 0, 50.0);
    is(&format!("{r} pitch=-50"), 60, 0, -50.0);
    is(
        &format!("<global> global_tune=10 <master> master_tune=20 <group> group_tune=40 {r}"),
        60,
        0,
        70.0,
    );
    is(&format!("{r} pitch_keytrack=50"), 72, 0, 600.0);
    is(&format!("{r} tune_keytrack=-100"), 62, 0, -200.0);
    is(&format!("{r} pitch_veltrack=300"), 60, 0, 300.0);
    is(&format!("{r} tune_veltrack=-300"), 60, 0, -300.0);
    for name in ["pitch_oncc1", "tune_cc1", "tune_oncc1"] {
        is(&format!("{r} {name}=400"), 60, 127, 400.0);
    }
    // Curve 4 is the square.
    for curve in ["pitch_curvecc1", "tune_curvecc1"] {
        is(
            &format!("{r} tune_oncc1=1270 {curve}=4"),
            60,
            64,
            1270.0 * (64.0_f64 / 127.0).powi(2),
        );
    }
}

/// Spec: sfz-synth/opcode/pitch_random, sfz-synth/opcode/tune_random
#[test]
fn pitch_random_draws_up_to_its_value() {
    for name in ["pitch_random", "tune_random"] {
        let mut rig = over_ramp(&format!("<region> sample=x.wav {name}=1200"));
        let steps: Vec<f32> = (0..16)
            .map(|_| {
                let on = rig.on(60);
                let mut voice = rig.voice(&on);
                rig.off(60);
                let got = rig.render(&mut voice, 101);
                (got[100] - got[0]) * 10.0
            })
            .collect();
        assert!(
            steps.iter().all(|&s| (0.999..2.001).contains(&s)),
            "{steps:?}"
        );
        assert!(
            steps.iter().any(|&s| s < 1.4) && steps.iter().any(|&s| s > 1.6),
            "{steps:?}"
        );
    }
}

/// The wheel reaches `bend_up` cents at its top and `bend_down` at its bottom, in steps of
/// `bend_step`, and the device's cents add to it.
///
/// Spec: sfz-synth/opcode/bend_up, sfz-synth/opcode/bendup, sfz-synth/opcode/bend_down,
/// sfz-synth/opcode/benddown, sfz-synth/opcode/bend_step, sfz-synth/opcode/bendstep,
/// sfz-synth/opcode/bend_stepup, sfz-synth/opcode/bend_stepdown
#[test]
fn the_wheel_bends_by_its_range() {
    let is = |opcodes: &str, wheel: f64, device: f64, cents: f64| {
        let mut rig = over_ramp(&format!("<region> sample=x.wav {opcodes}"));
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        rig.here().wheel = wheel;
        let device = Tuning {
            bend: Cents::new(device),
            ..Tuning::default()
        };
        let got = rig.render_all(&mut voice, 101, device).0.swap_remove(0);
        let got = 1200.0 * f64::from((got[100] - got[0]) * 10.0).log2();
        assert!(
            (got - cents).abs() < 0.05,
            "{opcodes} {wheel}: {got}, expected {cents}"
        );
    };
    is("", 1.0, 0.0, 200.0);
    is("", -1.0, 0.0, -200.0);
    is("bend_up=700 bend_down=-100", 0.5, 0.0, 350.0);
    is("bendup=700", 1.0, 0.0, 700.0);
    is("bend_down=-1200", -0.25, 0.0, -300.0);
    is("benddown=-1200", -1.0, 0.0, -1200.0);
    is("bend_step=100", 0.9, 0.0, 100.0);
    is("bendstep=100", -0.9, 0.0, -100.0);
    is("bend_stepup=150", 1.0, 0.0, 150.0);
    is("bend_stepdown=150", -1.0, 0.0, -150.0);
    is("", 1.0, 33.0, 233.0);
}

/// `bend_smooth` nears a new wheel position as a one-pole of that time constant.
///
/// Spec: sfz-synth/opcode/bend_smooth
#[test]
fn bend_smooth_follows_the_wheel_slowly() {
    let mut rig =
        over_ramp("<region> sample=x.wav bend_up=1200 bend_smooth=100 loop_mode=loop_continuous");
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    rig.render(&mut voice, 64);
    rig.here().wheel = 1.0;
    let got = rig.render(&mut voice, 64 * 4);
    let slope = |at: usize| f64::from(got[at + 1] - got[at]) * 1000.0;
    // Period n of the new position has bent 1200 (1 - e^(-n·64/4800)) cents.
    for period in [0_usize, 3] {
        let cents = 1200.0 * (1.0 - f64::exp(-((period + 1) as f64) * 64.0 / 4800.0));
        let want = f64::exp2(cents / 1200.0);
        assert!(
            (slope(period * 64 + 1) - want).abs() < 1e-3,
            "{period}: {}",
            slope(period * 64 + 1)
        );
    }
}

/// The frame a ramp from 100 first sounds at.
fn onset(rig: &mut Rig, cc: u8) -> usize {
    rig.cc(1, cc);
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    rig.off(60);
    let mut frames = Vec::new();
    for _ in 0..80 {
        frames.extend(rig.render(&mut voice, 500));
    }
    frames.iter().position(|&x| x != 0.0).unwrap()
}

/// Spec: sfz-synth/opcode/delay, sfz-synth/opcode/delay_ccN, sfz-synth/opcode/delay_onccN,
/// sfz-synth/opcode/delay_curveccN, sfz-synth/opcode/delay_samples,
/// sfz-synth/opcode/delay_samples_onccN, sfz-synth/opcode/delay_beats,
/// sfz-synth/opcode/delay_beats_onccN, sfz-synth/opcode/delay_beats_curveccN
#[test]
fn delays_add_in_seconds_frames_and_beats() {
    let at = |opcodes: &str, cc: u8| {
        let mut rig = over_ramp(&format!("<region> sample=x.wav offset=100 {opcodes}"));
        rig.world.transport = Some(Transport {
            tempo: Bpm::new(120.0).unwrap(),
            position: Beat::new(0.0),
            playing: true,
        });
        onset(&mut rig, cc)
    };
    assert_eq!(at("delay=0.01", 0), 480);
    assert_eq!(at("delay=0.01 delay_cc1=0.02", 127), 1440);
    assert_eq!(at("delay_oncc1=0.02", 127), 960);
    // Curve 4: the square of the value.
    assert_eq!(at("delay_oncc1=0.127 delay_curvecc1=4", 10), 38);
    assert_eq!(at("delay_samples=77", 0), 77);
    assert_eq!(at("delay_samples=7 delay_samples_oncc1=100", 127), 107);
    // A beat at 120 is half a second.
    assert_eq!(at("delay_beats=0.02", 0), 480);
    assert_eq!(at("delay_beats=0.02 delay_beats_oncc1=0.02", 127), 960);
    // 1.27 beats by (10/127)^2 is 189 frames.
    assert_eq!(at("delay_beats_oncc1=1.27 delay_beats_curvecc1=4", 10), 189);
}

/// Spec: sfz-synth/opcode/delay_random, sfz-synth/opcode/delay_beats_random
#[test]
fn random_delays_vary_by_note() {
    for opcode in ["delay_random=0.1", "delay_beats_random=0.2"] {
        let mut rig = over_ramp(&format!("<region> sample=x.wav offset=100 {opcode}"));
        rig.world.transport = Some(Transport {
            tempo: Bpm::new(120.0).unwrap(),
            position: Beat::new(0.0),
            playing: true,
        });
        let onsets: Vec<usize> = (0..8).map(|_| onset(&mut rig, 0)).collect();
        assert!(onsets.iter().all(|&n| n <= 4800), "{onsets:?}");
        let spread = onsets.iter().max().unwrap() - onsets.iter().min().unwrap();
        assert!(spread > 960, "{onsets:?}");
    }
}

/// A note waits for the next multiple of `sync_beats` in the song.
///
/// Spec: sfz-synth/opcode/sync_beats, sfz-synth/opcode/sync_offset
#[test]
fn sync_waits_for_the_song_position() {
    let mut rig = over_ramp("<region> sample=x.wav offset=100 sync_beats=4 sync_offset=1");
    rig.world.transport = Some(Transport {
        tempo: Bpm::new(120.0).unwrap(),
        position: Beat::new(7.5),
        playing: true,
    });
    // On to beat 8, and one beat more: 1.5 beats of 24000 frames.
    assert_eq!(onset(&mut rig, 0), 36_000);
}

/// A release before the delay has passed leaves nothing to sound.
#[test]
fn a_release_in_the_delay_cancels_the_note() {
    let mut rig = over_ramp("<region> sample=x.wav delay=0.01");
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    rig.render(&mut voice, 100);
    voice.release(&rig.bank);
    assert!(voice.is_ended());
}

/// Spec: sfz-synth/opcode/sample_fadeout
#[test]
fn sample_fadeout_ends_in_silence() {
    // 0.001 s is 48 frames.
    let got = played("<region> sample=x.wav sample_fadeout=0.001 end=199", 220);
    close(&got[..152], from(0.0, 1.0));
    close(&got[152..200], |i| {
        (152 + i) as f64 / 1000.0 * (48 - i) as f64 / 48.0
    });
}

/// Spec: sfz-synth/opcode/output, sfz-synth/opcode/effect1, sfz-synth/opcode/effect2,
/// sfz-synth/opcode/effect3, sfz-synth/opcode/effect4
#[test]
fn output_and_sends_take_the_signal() {
    let mut rig = over_ramp(
        "<region> sample=x.wav offset=100 output=1 effect1=50 effect2=25 effect3=100 effect4=0",
    );
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    let got = rig.render_all(&mut voice, 8, Tuning::default()).0;
    assert_eq!(got[0], [0.0; 8], "not the first output");
    close(&got[2], from(100.0, 1.0));
    for (plane, level) in [(4, 0.5), (6, 0.25), (8, 1.0), (10, 0.0)] {
        close(&got[plane], |i| level * (100 + i) as f64 / 1000.0);
    }
}

/// Past the last output the numbers wrap round (as sfizz): of the rig's two, `output=2` is the
/// first and `output=3` the second.
///
/// Spec: sfz-synth/opcode/output
#[test]
fn an_output_past_the_last_wraps_round() {
    for (output, sounding, silent) in [(2, 0, 2), (3, 2, 0)] {
        let mut rig = over_ramp(&format!("<region> sample=x.wav offset=100 output={output}"));
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        let got = rig.render_all(&mut voice, 8, Tuning::default()).0;
        close(&got[sounding], from(100.0, 1.0));
        assert_eq!(got[silent], [0.0; 8], "output={output}");
    }
}

/// The outputs an instrument uses are those of the regions that can sound, and one at least.
#[test]
fn a_bank_counts_the_outputs_it_uses() {
    let outputs = |text: &str| Rig::new(text).bank.outputs();
    assert_eq!(outputs("<region> sample=*silence"), 1);
    assert_eq!(
        outputs(
            "<region> sample=*silence output=3 <region> sample=*sine output=1
             <region> sample=none.wav output=7"
        ),
        4
    );
}

/// The frames a voice renders do not depend on the sizes of the calls.
#[test]
fn the_cut_into_calls_changes_nothing() {
    let text = "<region> sample=x.wav delay=0.002 bend_smooth=20 loop_mode=loop_continuous
         loop_start=100 loop_end=399 loop_tune=300 transpose=3 sample_quality=1";
    let render = |sizes: &[usize]| {
        let mut rig = over_ramp(text);
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        let mut got = Vec::new();
        rig.render(&mut voice, 96 + 64);
        rig.here().wheel = 0.7;
        for &n in sizes.iter().cycle() {
            got.extend(rig.render(&mut voice, n.min(2000 - got.len())));
            if got.len() == 2000 {
                return got;
            }
        }
        unreachable!()
    };
    assert_eq!(render(&[2000]), render(&[1, 63, 64, 65, 7]));
}

/// A WAV file of integer PCM, mono.
fn pcm(bits: u16, data: &[u8]) -> Vec<u8> {
    let mut file = wav(&[&[0.0]], None, None)[..12].to_vec();
    let frame = u32::from(bits / 8);
    for (id, body) in [
        (
            b"fmt ",
            [
                &1_u16.to_le_bytes()[..],
                &1_u16.to_le_bytes(),
                &crate::RATE.to_le_bytes(),
                &(crate::RATE * frame).to_le_bytes(),
                &(bits / 8).to_le_bytes(),
                &bits.to_le_bytes(),
            ]
            .concat(),
        ),
        (b"data", data.to_vec()),
    ] {
        file.extend_from_slice(id);
        file.extend_from_slice(&(body.len() as u32).to_le_bytes());
        file.extend_from_slice(&body);
    }
    let size = (file.len() - 8) as u32;
    file[4..8].copy_from_slice(&size.to_le_bytes());
    file
}

/// Each sample format a WAV file has reads at its full scale.
#[test]
fn integer_formats_read_at_full_scale() {
    let half: [(u16, Vec<u8>); 4] = [
        (8, [192; 8].to_vec()),
        (16, 16_384_i16.to_le_bytes().repeat(8)),
        (24, [0, 0, 0x40].repeat(8)),
        (32, (1_i32 << 30).to_le_bytes().repeat(8)),
    ];
    for (bits, data) in half {
        let disk = Disk(vec![("x.wav".into(), pcm(bits, &data))]);
        let mut rig = Rig::flat("<region> sample=x.wav", disk);
        assert_eq!(rig.bank.skipped(), [], "{bits}");
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        close(&rig.render(&mut voice, 4), |_| 0.5);
    }
}

/// `*silence` sounds nothing until it is released; a release region is quieter by `rt_decay`.
#[test]
fn silence_waits_and_release_decay_is_a_gain() {
    let mut rig = Rig::new("<region> sample=*silence");
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    assert_eq!(rig.render(&mut voice, 100), [0.0; 100]);
    assert!(!voice.is_ended());
    voice.release(&rig.bank);
    rig.render(&mut voice, 200);
    assert!(voice.is_ended());

    let mut rig = over_ramp("<region> sample=x.wav offset=500 trigger=release rt_decay=6");
    rig.on(60);
    rig.world.now = 1.0;
    let off = rig.off(60);
    let mut voice = rig.voice(&off);
    let gain = f64::powf(10.0, -6.0 / 20.0);
    close(&rig.render(&mut voice, 8), |i| {
        gain * (500 + i) as f64 / 1000.0
    });
}

/// The sinc a test builds for itself, of `crossings` each side.
fn sinc(crossings: f64) -> BandLimit<f32> {
    let kernel = WindowedSinc::new(1.0, crossings, CosineWindow::BLACKMAN_HARRIS).unwrap();
    BandLimit::new(&kernel, ReadRate::new(4.0).unwrap()).unwrap()
}

/// 1 is the reader's linear read, 2 its cubic, 3 to 10 its windowed sinc of 4 to 36 crossings a
/// side, bit for bit.
///
/// Spec: sfz-synth/opcode/sample_quality
#[test]
fn sample_quality_picks_the_interpolation() {
    let data: Vec<f32> = (0..1000).map(|i| (i as f32 * 1.3).sin()).collect();
    let crossings = [4.0, 6.0, 8.0, 12.0, 18.0, 24.0, 30.0, 36.0];
    for quality in 1..=10_usize {
        let disk = Disk(vec![("x.wav".into(), wav(&[&data], None, None))]);
        let text = format!("<region> sample=x.wav transpose=5 sample_quality={quality}");
        let mut rig = Rig::flat(&text, disk);
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        let got = rig.render(&mut voice, 300);
        let table = (quality > 2).then(|| sinc(crossings[quality - 3]));
        let interpolation = match &table {
            Some(table) => Interpolation::Sinc(table),
            None if quality == 1 => Interpolation::Linear,
            None => Interpolation::CubicHermite,
        };
        let layout = SampleLayout::new(Samples::new(1000)).unwrap();
        let mut want = vec![0.0_f32; 300];
        SampleReader::new(layout)
            .read(
                Planes::mono(&data[..]),
                interpolation,
                ReadRate::clamped(f64::exp2(500.0 / 1200.0)),
                Modulation {
                    law: Offset::Octaves,
                    frames: &[0.0_f32; 300],
                },
                &mut PlanesMut::mono(&mut want),
            )
            .unwrap();
        assert_eq!(got, want, "quality {quality}");
    }
}

/// An octave up, 0.4 cycles a frame would fold to 0.2 cycles an output frame: the widest sinc
/// takes it out, the cubic does not.
#[test]
fn a_sinc_takes_out_what_would_fold() {
    let data: Vec<f32> = (0..2000)
        .map(|i| (i as f32 * 0.4 * core::f32::consts::TAU).sin())
        .collect();
    let loudest = |quality: u8| {
        let disk = Disk(vec![("x.wav".into(), wav(&[&data], None, None))]);
        let text = format!("<region> sample=x.wav transpose=12 sample_quality={quality}");
        let mut rig = Rig::flat(&text, disk);
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        let got = rig.render(&mut voice, 800);
        got[100..700].iter().fold(0.0_f32, |a, &x| a.max(x.abs()))
    };
    assert!(loudest(2) > 0.3, "{}", loudest(2));
    assert!(loudest(10) < 1e-3, "{}", loudest(10));
}

/// A voice of `f64` renders what one of `f32` does, from data of either kind.
#[test]
fn a_voice_of_f64_reads_the_same() {
    for quality in [2, 5] {
        for file in [
            wav(&[&ramp(500)], None, None),
            pcm(
                16,
                &(0..500_i16)
                    .flat_map(|i| (i * 30).to_le_bytes())
                    .collect::<Vec<_>>(),
            ),
        ] {
            let text = format!("<region> sample=x.wav transpose=3 sample_quality={quality}");
            let mut rig = Rig::flat(&text, Disk(vec![("x.wav".into(), file)]));
            let on = rig.on(60);
            let mut single = rig.voice(&on);
            let want = rig.render(&mut single, 200);

            let tables = SincTables::<f64>::new(&rig.bank).unwrap();
            let inputs = Inputs {
                instrument: rig.selector.state(),
                world: &rig.world,
                sinc: &tables,
                window: &Window::new(),
            };
            let mut voice = Voice::<f64>::new(VoiceSettings {
                sample_rate: SampleRate::new(f64::from(crate::RATE)).unwrap(),
            });
            voice.start(&rig.bank, crate::strikes(&on)[0], &inputs);
            let mut left = [0.0_f64; 200];
            let mut right = [0.0_f64; 200];
            let mut outputs = [[&mut left[..], &mut right[..]]];
            let sends = [(); 4].map(|()| [&mut [][..], &mut [][..]]);
            assert_no_alloc::assert_no_alloc(|| {
                voice.render(
                    &rig.bank,
                    &inputs,
                    Tuning::default(),
                    VoiceOutputs {
                        outputs: &mut outputs,
                        sends,
                    },
                );
            });
            for (i, (&x, &y)) in left.iter().zip(&want).enumerate() {
                assert!((x - f64::from(y)).abs() < 1e-6, "{quality} {i}: {x} {y}");
            }
        }
    }
}

/// A region with no file is listed and no note starts it.
///
/// Spec: sfz-synth/opcode/default_path, sfz-synth/header/sample, sfz-synth/directive/include
#[test]
fn files_are_found_by_their_path_or_listed() {
    use tutti_sfz_testing::encode_data;
    let file = wav(&[&ramp(20)], None, None);
    let mut text = b"<control> default_path=d/ <region> sample=x.wav <region> sample=gone.wav
        <sample> name=in.wav data="
        .to_vec();
    text.extend_from_slice(&encode_data(&file, 64));
    text.extend_from_slice(b" #include \"more.sfz\"");
    let mut includes = tutti_sfz_testing::Files(&[("more.sfz", "<region> sample=in.wav")]);
    let limits = tutti_sfz_file::Limits::default();
    let sfz = tutti_sfz_file::parse(&text, &mut includes, &limits).unwrap();
    let mut disk = Disk(vec![("d/x.wav".into(), file)]);
    let bank = tutti_sfz::Bank::new(&sfz, &mut disk).unwrap();
    let skipped: Vec<_> = bank
        .skipped()
        .iter()
        .map(|s| (usize::from(s.region), s.reason))
        .collect();
    assert_eq!(skipped, [(1, SkipReason::Missing)]);
    assert_eq!(bank.len(), 3);
}

/// The device's retune of the key goes through `pitch_keytrack`, a bend does not, and the
/// file's `tune` is added to both: by hand, `retune * keytrack / 100 + bend + tune` cents. The
/// format says nothing of a device's tuning; `sfizz` retunes the key's number before
/// `(key - pitch_keycenter) * pitch_keytrack`.
#[test]
fn a_retuned_key_goes_through_keytracking() {
    let is = |opcodes: &str, key: f64, bend: f64, cents: f64| {
        let mut rig = over_ramp(&format!("<region> sample=x.wav {opcodes}"));
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        let tuning = Tuning {
            key: Cents::new(key),
            bend: Cents::new(bend),
        };
        let got = rig.render_all(&mut voice, 101, tuning).0.swap_remove(0);
        let got = 1200.0 * f64::from((got[100] - got[0]) * 10.0).log2();
        assert!(
            (got - cents).abs() < 0.05,
            "{opcodes} {key} {bend}: {got}, expected {cents}"
        );
    };
    is("", 200.0, 0.0, 200.0);
    is("pitch_keytrack=50", 200.0, 0.0, 100.0);
    is("pitch_keytrack=0", 200.0, 0.0, 0.0);
    is("pitch_keytrack=0", 200.0, 30.0, 30.0);
    is("pitch_keytrack=-100", 200.0, 0.0, -200.0);
    is("tune=10", 200.0, 30.0, 240.0);
}
