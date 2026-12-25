//! The filters and the equalizer, against the responses of their analog prototypes through the
//! bilinear transform, and bit for bit against the tutti-dsp pieces they are built from.

use core::f64::consts::PI;
use tutti_sfz::Tuning;

use tutti_dsp_section::{
    Section, Svf, SvfCoefficients, SvfState, TptFirstOrder, TptFirstOrderState,
};
use tutti_sfz::MAX_BANDS;
use tutti_units::{Hz, Q, SampleRate};

use crate::*;

const FRAMES: usize = 8192;

/// A period of the voice's controls.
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

/// `i.wav` an impulse, `n.wav` noise, `d.wav` a constant, `s.wav` an impulse on the left and
/// silence on the right.
fn disk() -> Disk {
    let mut impulse = vec![0.0_f32; 2 * FRAMES];
    impulse[0] = 1.0;
    let silent = vec![0.0_f32; 2 * FRAMES];
    Disk(vec![
        ("i.wav".into(), wav(&[&impulse], None, None)),
        ("n.wav".into(), wav(&[&noise(FRAMES)], None, None)),
        ("d.wav".into(), wav(&[&vec![0.5_f32; FRAMES]], None, None)),
        ("s.wav".into(), wav(&[&impulse, &silent], None, None)),
    ])
}

/// What a note of key 60 at `velocity` sounds of the region `opcodes`, controllers set first.
fn sound(opcodes: &str, velocity: u8, controllers: &[(u16, u8)], frames: usize) -> Vec<f32> {
    let mut rig = Rig::flat(&format!("<region> {opcodes}"), disk());
    for &(number, value) in controllers {
        rig.cc(number, value);
    }
    let on = rig.on_at(60, velocity);
    let mut voice = rig.voice(&on);
    rig.render(&mut voice, frames)
}

/// The impulse response of the region `opcodes`.
fn impulse(opcodes: &str) -> Vec<f32> {
    sound(&format!("sample=i.wav {opcodes}"), 100, &[], FRAMES)
}

/// The gain at `frequency` of the response `h`.
fn magnitude(h: &[f32], frequency: f64) -> f64 {
    let w = 2.0 * PI * frequency / f64::from(RATE);
    let (mut re, mut im) = (0.0, 0.0);
    for (n, &x) in h.iter().enumerate() {
        re += f64::from(x) * (w * n as f64).cos();
        im -= f64::from(x) * (w * n as f64).sin();
    }
    re.hypot(im)
}

/// `frequency` over `cutoff`, both warped as the bilinear transform warps them.
fn warped(frequency: f64, cutoff: f64) -> f64 {
    let warp = |f: f64| (PI * f / f64::from(RATE)).tan();
    warp(frequency) / warp(cutoff)
}

fn db(x: f64) -> f64 {
    10_f64.powf(x / 20.0)
}

/// The gain of `opcodes` is `want` of the warped frequency over `cutoff`, at frequencies under,
/// at and over it.
fn responds(opcodes: &str, cutoff: f64, want: impl Fn(f64) -> f64) {
    let h = impulse(opcodes);
    for frequency in [
        cutoff / 5.0,
        cutoff / 2.0,
        cutoff,
        cutoff * 2.0,
        cutoff * 7.0,
    ] {
        let got = magnitude(&h, frequency);
        let w = want(warped(frequency, cutoff));
        assert!(
            (got - w).abs() < 1e-3 * w.max(1.0),
            "{opcodes} at {frequency}: {got}, expected {w}"
        );
    }
}

/// `|1 - x^2 + j x / q|`, the denominator of a second-order prototype.
fn poles(x: f64, q: f64) -> f64 {
    (1.0 - x * x).hypot(x / q)
}

/// Spec: sfz-synth/opcode/cutoff, sfz-synth/opcode/fil_type, sfz-synth/opcode/filtype,
/// sfz-synth/value/fil_type/lpf_1p, sfz-synth/value/fil_type/hpf_1p,
/// sfz-synth/value/fil_type/bpf_1p, sfz-synth/value/fil_type/brf_1p,
/// sfz-synth/value/fil_type/apf_1p
#[test]
fn the_first_order_types_have_their_responses() {
    let at = |kind: &str, want: &dyn Fn(f64) -> f64| {
        responds(
            &format!("cutoff=1000 fil_type={kind} resonance=12"),
            1000.0,
            want,
        );
    };
    at("lpf_1p", &|x| 1.0 / 1.0_f64.hypot(x));
    at("hpf_1p", &|x| x / 1.0_f64.hypot(x));
    at("apf_1p", &|_| 1.0);
    at("bpf_1p", &|x| x / (1.0 + x * x));
    // The input plus itself through the all-pass twice: 0 at the cutoff, 2 far from it.
    at("brf_1p", &|x| 2.0 * (1.0 - x * x).abs() / (1.0 + x * x));
    responds("cutoff=1000 filtype=hpf_1p", 1000.0, |x| {
        x / 1.0_f64.hypot(x)
    });
}

/// Spec: sfz-synth/value/fil_type/lpf_2p, sfz-synth/value/fil_type/hpf_2p,
/// sfz-synth/value/fil_type/bpf_2p, sfz-synth/value/fil_type/brf_2p,
/// sfz-synth/value/fil_type/lpf_2p_sv, sfz-synth/value/fil_type/hpf_2p_sv,
/// sfz-synth/value/fil_type/bpf_2p_sv, sfz-synth/value/fil_type/brf_2p_sv,
/// sfz-synth/value/fil_type/lpf_4p, sfz-synth/value/fil_type/hpf_4p,
/// sfz-synth/value/fil_type/lpf_6p, sfz-synth/value/fil_type/hpf_6p,
/// sfz-synth/opcode/resonance
#[test]
fn the_second_order_types_stand_their_resonance_over_the_cutoff() {
    let q = db(6.0);
    let low = |x: f64| 1.0 / poles(x, q);
    let high = |x: f64| x * x / poles(x, q);
    let at = |kind: &str, want: &dyn Fn(f64) -> f64| {
        responds(
            &format!("cutoff=1000 resonance=6 fil_type={kind}"),
            1000.0,
            want,
        );
    };
    for suffix in ["", "_sv"] {
        at(&format!("lpf_2p{suffix}"), &low);
        at(&format!("hpf_2p{suffix}"), &high);
        at(&format!("bpf_2p{suffix}"), &|x| x / q / poles(x, q));
        at(&format!("brf_2p{suffix}"), &|x| {
            (1.0 - x * x).abs() / poles(x, q)
        });
    }
    at("lpf_4p", &|x| low(x).powi(2));
    at("hpf_4p", &|x| high(x).powi(2));
    at("lpf_6p", &|x| low(x).powi(3));
    at("hpf_6p", &|x| high(x).powi(3));
    // The default type, at no resonance: `Q` 1.
    responds("cutoff=1000", 1000.0, |x| 1.0 / poles(x, 1.0));
}

/// Spec: sfz-synth/opcode/fil_gain, sfz-synth/opcode/fil2_gain, sfz-synth/value/fil_type/lsh,
/// sfz-synth/value/fil_type/hsh, sfz-synth/value/fil_type/peq, sfz-synth/value/fil_type/pkf_2p
#[test]
fn the_shelves_and_the_peak_take_fil_gain() {
    // `A` of the Audio EQ Cookbook; the resonance of 6 dB is the `Q`.
    let (q, a) = (db(6.0), 10_f64.powf(9.0 / 40.0));
    let peak = move |x: f64| (1.0 - x * x).hypot(x * a / q) / (1.0 - x * x).hypot(x / (a * q));
    let shelf = move |x: f64, low: bool| {
        let across = a.sqrt() / q * x;
        let (one, other) = ((a - x * x).hypot(across), (1.0 - a * x * x).hypot(across));
        a * if low { one / other } else { other / one }
    };
    let set = |kind: &str| format!("cutoff=1000 resonance=6 fil_gain=9 fil_type={kind}");
    responds(&set("peq"), 1000.0, peak);
    responds(&set("pkf_2p"), 1000.0, peak);
    responds(&set("lsh"), 1000.0, |x| shelf(x, true));
    responds(&set("hsh"), 1000.0, |x| shelf(x, false));
    responds(
        "cutoff2=1000 resonance2=6 fil2_gain=9 fil2_type=peq",
        1000.0,
        peak,
    );
}

/// `pink` falls 3 dB with every doubling of the frequency, whatever the cutoff says.
///
/// Spec: sfz-synth/value/fil_type/pink
#[test]
fn pink_falls_three_decibels_an_octave() {
    let h = impulse("cutoff=1000 fil_type=pink");
    let fall = 20.0 * (magnitude(&h, 3200.0) / magnitude(&h, 200.0)).log10();
    assert!((fall + 12.0).abs() < 1.0, "four octaves fall {fall} dB");
    assert_eq!(h, impulse("cutoff=50 fil_type=pink"));
}

/// Two filters run one after the other, and a region that gives no cutoff has none.
///
/// Spec: sfz-synth/opcode/cutoff2, sfz-synth/opcode/fil2_type, sfz-synth/opcode/resonance2
#[test]
fn the_second_filter_follows_the_first() {
    responds(
        "cutoff=1000 cutoff2=1000 resonance=6 resonance2=12 fil2_type=hpf_2p",
        1000.0,
        |x| x * x / poles(x, db(6.0)) / poles(x, db(12.0)),
    );
    let dry = sound("sample=n.wav", 100, &[], 512);
    assert_eq!(dry, noise(FRAMES)[..512]);
    assert_eq!(
        sound("sample=n.wav fil_type=hpf_2p resonance=6", 100, &[], 512),
        dry
    );
}

/// What the tutti-dsp pieces make of `input` when each period moves to the next of `designs` in a
/// line, the first period starting at the first.
fn composed<S>(input: &[f32], designs: impl Fn(usize) -> S) -> Vec<f32>
where
    S: Section<Sample = f32> + PartialEq,
{
    let mut state = S::State::default();
    let mut from = designs(0);
    let mut out = Vec::new();
    for (period, frames) in input.chunks(PERIOD).enumerate() {
        let to = designs(period);
        for (i, &x) in frames.iter().enumerate() {
            let section = if from == to {
                to
            } else {
                from.lerp(&to, i as u32 + 1, PERIOD as u32)
            };
            out.push(section.tick(&mut state, x));
        }
        from = to;
    }
    out
}

fn rate() -> SampleRate {
    SampleRate::new(f64::from(RATE)).unwrap()
}

fn lowpass(cutoff: f64) -> SvfCoefficients<f32> {
    Svf::<f32>::lowpass_clamped(Hz::new(cutoff), Q::new(1.0).unwrap(), rate()).into()
}

fn one_pole(cutoff: f64) -> TptFirstOrder<f32> {
    TptFirstOrder::lowpass(Hz::new(cutoff), rate()).unwrap()
}

#[test]
fn a_still_filter_is_the_dsp_section_bit_for_bit() {
    let input = noise(512);
    let mut state = SvfState::default();
    let want: Vec<f32> = input
        .iter()
        .map(|&x| lowpass(700.0).tick(&mut state, x))
        .collect();
    assert_eq!(sound("sample=n.wav cutoff=700", 100, &[], 512), want);
    let mut state = TptFirstOrderState::default();
    let want: Vec<f32> = input
        .iter()
        .map(|&x| one_pole(700.0).tick(&mut state, x))
        .collect();
    let got = sound("sample=n.wav cutoff=700 fil_type=lpf_1p", 100, &[], 512);
    assert_eq!(got, want);
}

/// A controller moved while the note sounds reaches the cutoff at the next period, and the
/// coefficients move to it in a line across that period.
///
/// Spec: sfz-synth/opcode/cutoff_ccN, sfz-synth/opcode/cutoff_onccN
#[test]
fn a_moved_cutoff_is_reached_over_a_period() {
    for name in ["cutoff_cc1", "cutoff_oncc1"] {
        let text = format!("<region> sample=n.wav cutoff=700 {name}=1200");
        let mut rig = Rig::flat(&text, disk());
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        let mut got = rig.render(&mut voice, 2 * PERIOD);
        rig.cc(1, 127);
        got.extend(rig.render(&mut voice, 3 * PERIOD));
        let cutoff = |period| if period < 2 { 700.0 } else { 1400.0 };
        assert_eq!(
            got,
            composed(&noise(5 * PERIOD), |p| lowpass(cutoff(p))),
            "{name}"
        );
    }
}

/// `opcodes`, under `velocity` and `controllers`, sounds as `same` does, which is not as the
/// region without them does.
fn equals(opcodes: &str, velocity: u8, controllers: &[(u16, u8)], same: &str) {
    let got = sound(
        &format!("sample=i.wav {opcodes}"),
        velocity,
        controllers,
        FRAMES,
    );
    let want = impulse(same);
    for (i, (&g, &w)) in got.iter().zip(&want).enumerate() {
        assert!(
            (g - w).abs() < 1e-5,
            "{opcodes} {controllers:?} against {same}: frame {i}: {g}, expected {w}"
        );
    }
}

/// Spec: sfz-synth/opcode/fil_keytrack, sfz-synth/opcode/fil_keycenter,
/// sfz-synth/opcode/fil2_keytrack, sfz-synth/opcode/fil2_keycenter,
/// sfz-synth/opcode/fil_veltrack, sfz-synth/opcode/fil2_veltrack
#[test]
fn the_key_and_the_velocity_move_the_cutoff_in_cents() {
    let base = "cutoff=1000";
    // Key 60, an octave over the keycenter of 48, at 100 cents a key.
    equals(
        "cutoff=500 fil_keytrack=100 fil_keycenter=48",
        100,
        &[],
        base,
    );
    equals(
        "cutoff=2000 fil_keytrack=100 fil_keycenter=72",
        100,
        &[],
        base,
    );
    // Full velocity, and 64 of 127 of 2400 cents.
    equals("cutoff=500 fil_veltrack=1200", 127, &[], base);
    let moved = format!(
        "cutoff={}",
        500.0 * (2400.0 * 64.0 / 127.0 / 1200.0_f64).exp2()
    );
    equals("cutoff=500 fil_veltrack=2400", 64, &[], &moved);
    let second = "cutoff2=1000";
    equals(
        "cutoff2=500 fil2_keytrack=100 fil2_keycenter=48",
        100,
        &[],
        second,
    );
    equals("cutoff2=500 fil2_veltrack=1200", 127, &[], second);
    assert_ne!(impulse("cutoff=500"), impulse(base));
}

/// Spec: sfz-synth/opcode/cutoff_curveccN, sfz-synth/opcode/cutoff_stepccN,
/// sfz-synth/opcode/cutoff_chanaft, sfz-synth/opcode/cutoff_polyaft,
/// sfz-synth/opcode/cutoff2_ccN, sfz-synth/opcode/cutoff2_onccN,
/// sfz-synth/opcode/cutoff2_curveccN, sfz-synth/opcode/cutoff2_stepccN,
/// sfz-synth/opcode/cutoff2_chanaft, sfz-synth/opcode/cutoff2_polyaft
#[test]
fn controllers_and_pressures_move_the_cutoff() {
    for (cutoff, stem) in [("cutoff", "cutoff"), ("cutoff2", "cutoff2")] {
        let at = |hertz: f64| format!("{cutoff}={hertz}");
        for name in ["_cc1", "_oncc1"] {
            equals(
                &format!("{cutoff}=500 {stem}{name}=1200"),
                100,
                &[(1, 127)],
                &at(1000.0),
            );
        }
        // Curve 1 runs from -1 to 1, so a controller at 0 gives the whole depth downwards.
        equals(
            &format!("{cutoff}=2000 {stem}_cc1=1200 {stem}_curvecc1=1"),
            100,
            &[],
            &at(1000.0),
        );
        // 90 of 127 of 2400 cents is 1700.8, in steps of 1200 toward zero.
        equals(
            &format!("{cutoff}=500 {stem}_cc1=2400 {stem}_stepcc1=1200"),
            100,
            &[(1, 90)],
            &at(1000.0),
        );
        let text = format!("<region> sample=i.wav {cutoff}=500 {stem}_chanaft=1200");
        let mut rig = Rig::flat(&text, disk());
        rig.here().pressure = 127;
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        assert_eq!(rig.render(&mut voice, FRAMES), impulse(&at(1000.0)));
        let text = format!("<region> sample=i.wav {cutoff}=500 {stem}_polyaft=1200");
        let mut rig = Rig::flat(&text, disk());
        let channel = rig.channel;
        rig.selector
            .poly_pressure(channel, key(60), U7::new(127).unwrap());
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        assert_eq!(rig.render(&mut voice, FRAMES), impulse(&at(1000.0)));
    }
}

/// Under `fil_mode=hz` a depth is added to the frequency.
///
/// Spec: sfz-synth/opcode/fil_mode, sfz-synth/opcode/fil2_mode
#[test]
fn a_mode_of_hertz_adds_the_depth_to_the_frequency() {
    equals(
        "cutoff=500 fil_mode=hz cutoff_cc1=700",
        100,
        &[(1, 127)],
        "cutoff=1200",
    );
    equals(
        "cutoff=500 fil_mode=cents cutoff_cc1=1200",
        100,
        &[(1, 127)],
        "cutoff=1000",
    );
    equals(
        "cutoff2=500 fil2_mode=hz cutoff2_cc1=700",
        100,
        &[(1, 127)],
        "cutoff2=1200",
    );
}

/// A smoothed controller moves the cutoff toward its value by a one-pole, not at once.
///
/// Spec: sfz-synth/opcode/cutoff_smoothccN, sfz-synth/opcode/cutoff2_smoothccN,
/// sfz-synth/opcode/resonance_smoothccN, sfz-synth/opcode/resonance2_smoothccN
#[test]
fn a_smoothed_controller_moves_the_filter_slowly() {
    // 10 ms: each period of 64 frames keeps `exp(-64 / 480)` of the way still to go.
    let keep = (-(PERIOD as f64) / 480.0).exp();
    let way = |period: usize| {
        if period < 2 {
            0.0
        } else {
            1.0 - keep.powi(period as i32 - 1)
        }
    };
    for (opcodes, resonance) in [
        ("cutoff=700 cutoff_cc1=1200 cutoff_smoothcc1=10", false),
        ("cutoff2=700 cutoff2_cc1=1200 cutoff2_smoothcc1=10", false),
        ("cutoff=700 resonance_cc1=12 resonance_smoothcc1=10", true),
        (
            "cutoff2=700 resonance2_cc1=12 resonance2_smoothcc1=10",
            true,
        ),
    ] {
        let mut rig = Rig::flat(&format!("<region> sample=n.wav {opcodes}"), disk());
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        let mut got = rig.render(&mut voice, 2 * PERIOD);
        rig.cc(1, 127);
        got.extend(rig.render(&mut voice, 6 * PERIOD));
        let want = composed(&noise(8 * PERIOD), |p| {
            if resonance {
                let q = Q::new(db(12.0 * way(p))).unwrap();
                Svf::<f32>::lowpass_clamped(Hz::new(700.0), q, rate()).into()
            } else {
                lowpass(700.0 * way(p).exp2())
            }
        });
        for (i, (g, w)) in got.iter().zip(&want).enumerate() {
            assert!(
                (g - w).abs() < 1e-6,
                "{opcodes}: frame {i}: {g}, expected {w}"
            );
        }
    }
}

/// Spec: sfz-synth/opcode/resonance_ccN, sfz-synth/opcode/resonance_onccN,
/// sfz-synth/opcode/resonance_curveccN, sfz-synth/opcode/resonance_stepccN,
/// sfz-synth/opcode/resonance2_ccN, sfz-synth/opcode/resonance2_onccN,
/// sfz-synth/opcode/resonance2_curveccN, sfz-synth/opcode/resonance2_stepccN,
/// sfz-synth/opcode/fil_gain_onccN, sfz-synth/opcode/fil2_gain_onccN
#[test]
fn controllers_move_the_resonance_and_the_gain() {
    for (cutoff, resonance, gain, kind) in [
        ("cutoff", "resonance", "fil_gain", "fil_type"),
        ("cutoff2", "resonance2", "fil2_gain", "fil2_type"),
    ] {
        let base = format!("{cutoff}=1000");
        let loud = format!("{base} {resonance}=12");
        for name in ["_cc1", "_oncc1"] {
            equals(
                &format!("{base} {resonance}{name}=12"),
                100,
                &[(1, 127)],
                &loud,
            );
        }
        equals(
            &format!("{base} {resonance}=24 {resonance}_cc1=12 {resonance}_curvecc1=1"),
            100,
            &[],
            &loud,
        );
        equals(
            &format!("{base} {resonance}_cc1=18 {resonance}_stepcc1=12"),
            100,
            &[(1, 127)],
            &loud,
        );
        // A resonance under 0 dB is 0 dB.
        equals(
            &format!("{base} {resonance}_cc1=-12"),
            100,
            &[(1, 127)],
            &base,
        );
        equals(
            &format!("{base} {kind}=peq {gain}_oncc1=9"),
            100,
            &[(1, 127)],
            &format!("{base} {kind}=peq {gain}=9"),
        );
    }
}

/// A `*_random` adds its own times the voice's draw.
///
/// Spec: sfz-synth/opcode/fil_random, sfz-synth/opcode/cutoff_random,
/// sfz-synth/opcode/cutoff2_random, sfz-synth/opcode/resonance_random,
/// sfz-synth/opcode/resonance2_random
#[test]
fn a_random_moves_each_filter_by_the_voices_draw() {
    type Draw = fn(&Strike) -> f64;
    let cutoff: Draw = |s| s.draws.cutoff;
    let resonance: Draw = |s| s.draws.resonance;
    let octaves = |d: f64| format!("cutoff={}", 500.0 * (2.0 * d).exp2());
    let second = |d: f64| format!("cutoff2={}", 500.0 * (2.0 * d).exp2());
    let loud = |d: f64| format!("cutoff=1000 resonance={}", 12.0 * d);
    let loud2 = |d: f64| format!("cutoff2=1000 resonance2={}", 12.0 * d);
    let cases: [(&str, Draw, &dyn Fn(f64) -> String); 5] = [
        ("cutoff=500 fil_random=2400", cutoff, &octaves),
        ("cutoff=500 cutoff_random=2400", cutoff, &octaves),
        ("cutoff2=500 cutoff2_random=2400", cutoff, &second),
        ("cutoff=1000 resonance_random=12", resonance, &loud),
        ("cutoff2=1000 resonance2_random=12", resonance, &loud2),
    ];
    for (opcodes, draw, same) in cases {
        let mut rig = Rig::flat(&format!("<region> sample=i.wav {opcodes}"), disk());
        let on = rig.on(60);
        let drawn = draw(&strikes(&on)[0]);
        assert!(
            drawn > 0.05,
            "the seed's draw is too small to tell: {drawn}"
        );
        let mut voice = rig.voice(&on);
        let got = rig.render(&mut voice, FRAMES);
        for (g, w) in got.iter().zip(impulse(&same(drawn))) {
            assert!((g - w).abs() < 1e-5, "{opcodes}: {g}, expected {w}");
        }
    }
}

/// Each side of a stereo sample keeps its own state, and a cutoff past either end of the range
/// reads as that end.
#[test]
fn sides_are_filtered_apart_and_a_cutoff_is_kept_in_range() {
    let mut rig = Rig::flat("<region> sample=s.wav cutoff=1000", disk());
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    let mut planes = rig.render_all(&mut voice, 256, Tuning::default()).0;
    assert_eq!(planes.swap_remove(1), vec![0.0; 256]);
    assert_eq!(planes.swap_remove(0), impulse("cutoff=1000")[..256]);
    let top = impulse(&format!("cutoff={}", 0.499 * f64::from(RATE)));
    assert_eq!(impulse("cutoff=100000"), top);
    assert_eq!(impulse("cutoff=0"), impulse("cutoff=1"));
}

/// A frame that is no number passes through, and the filter's state starts again after its
/// period.
#[test]
fn a_filter_recovers_from_a_frame_that_is_no_number() {
    let mut frames = vec![0.5_f32; 512];
    frames[10] = f32::NAN;
    let file = Disk(vec![("b.wav".into(), wav(&[&frames], None, None))]);
    let text = "<region> sample=b.wav cutoff=1000 eq1_gain=6 eq1_freq=1000";
    let mut rig = Rig::flat(text, file);
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    let got = rig.render(&mut voice, 512);
    assert!(got[20].is_nan());
    assert!(got[PERIOD..].iter().all(|x| x.is_finite()));
    assert!((got[511] - 0.5).abs() < 1e-3, "{}", got[511]);
}

/// The `Q` of an equalizer band `octaves` wide at `centre`, as sfizz takes it.
fn band_q(octaves: f64, centre: f64) -> f64 {
    let w = 2.0 * PI * centre / f64::from(RATE);
    0.5 / (core::f64::consts::LN_2 / 2.0 * octaves * w / w.sin()).sinh()
}

fn bell(gain: f64, q: f64) -> impl Fn(f64) -> f64 {
    let a = 10_f64.powf(gain / 40.0);
    move |x| (1.0 - x * x).hypot(x * a / q) / (1.0 - x * x).hypot(x / (a * q))
}

/// Spec: sfz-synth/opcode/eqN_freq, sfz-synth/opcode/eqN_gain, sfz-synth/opcode/eqN_bw,
/// sfz-synth/opcode/eqN_type, sfz-synth/value/eqN_type/peak,
/// sfz-synth/value/eqN_type/lshelf, sfz-synth/value/eqN_type/hshelf
#[test]
fn an_equalizer_band_has_its_response() {
    // The bands' own centres, and a width of an octave.
    for (n, centre) in [(1, 50.0), (2, 500.0), (3, 5000.0)] {
        responds(
            &format!("eq{n}_gain=9"),
            centre,
            bell(9.0, band_q(1.0, centre)),
        );
    }
    let set = |kind: &str| format!("eq1_freq=1000 eq1_bw=2 eq1_gain=-12 eq1_type={kind}");
    let q = band_q(2.0, 1000.0);
    responds(&set("peak"), 1000.0, bell(-12.0, q));
    let a = 10_f64.powf(-12.0 / 40.0);
    let shelf = move |x: f64, low: bool| {
        let across = a.sqrt() / q * x;
        let (one, other) = ((a - x * x).hypot(across), (1.0 - a * x * x).hypot(across));
        a * if low { one / other } else { other / one }
    };
    responds(&set("lshelf"), 1000.0, |x| shelf(x, true));
    responds(&set("hshelf"), 1000.0, |x| shelf(x, false));
}

/// Bands run one after the other, and a voice runs the first [`MAX_BANDS`] of a region that has
/// more, which the bank names.
///
/// Spec: sfz-synth/opcode/eqN_gain
#[test]
fn a_voice_runs_as_many_bands_as_it_has_room_for() {
    let band = |n: usize| format!("eq{n}_freq=1000 eq{n}_gain=2 ");
    let eight: String = (1..=MAX_BANDS).map(band).collect();
    let h = impulse(&eight);
    let want = bell(2.0, band_q(1.0, 1000.0))(1.0).powi(8);
    assert!((magnitude(&h, 1000.0) - want).abs() < 1e-3 * want);
    let nine = format!("{eight}{}", band(9));
    assert_eq!(impulse(&nine), h);
    let text = format!("<region> sample=*silence {eight}\n<region> sample=*silence {nine}");
    let rig = Rig::flat(&text, Disk::default());
    let left: Vec<usize> = rig.bank.bands_left_out().map(usize::from).collect();
    assert_eq!(left, [1]);
}

/// Spec: sfz-synth/opcode/eqN_vel2freq, sfz-synth/opcode/eqN_vel2gain,
/// sfz-synth/opcode/eqN_freqccX, sfz-synth/opcode/eqN_freq_onccX,
/// sfz-synth/opcode/eqN_gainccX, sfz-synth/opcode/eqN_gain_onccX,
/// sfz-synth/opcode/eqN_bwccX, sfz-synth/opcode/eqN_bw_onccX, sfz-synth/opcode/eqN_mode
#[test]
fn the_velocity_and_the_controllers_move_a_band() {
    let same = "eq1_freq=1000 eq1_gain=12 eq1_bw=2";
    equals(
        "eq1_freq=500 eq1_vel2freq=500 eq1_gain=12 eq1_bw=2",
        127,
        &[],
        same,
    );
    equals(
        "eq1_freq=1000 eq1_gain=3 eq1_vel2gain=9 eq1_bw=2",
        127,
        &[],
        same,
    );
    for name in ["cc1", "_oncc1"] {
        let on = [(1, 127)];
        // A depth of frequency is in hertz, `eqN_mode`'s default.
        equals(
            &format!("eq1_freq=500 eq1_freq{name}=500 eq1_gain=12 eq1_bw=2"),
            100,
            &on,
            same,
        );
        equals(
            &format!("eq1_freq=1000 eq1_gain{name}=12 eq1_bw=2"),
            100,
            &on,
            same,
        );
        equals(
            &format!("eq1_freq=1000 eq1_gain=12 eq1_bw{name}=1"),
            100,
            &on,
            same,
        );
    }
    equals(
        "eq1_freq=500 eq1_mode=cents eq1_freq_oncc1=1200 eq1_gain=12 eq1_bw=2",
        100,
        &[(1, 127)],
        same,
    );
    assert_ne!(impulse("eq1_freq=500 eq1_gain=12 eq1_bw=2"), impulse(same));
}

/// Seconds that are `frames` frames.
fn seconds(frames: usize) -> f64 {
    frames as f64 / f64::from(RATE)
}

/// The noise through a 1-pole low-pass at 200 Hz that `level` of `fileg`, at each period's first
/// frame, moves up by as much as three octaves: the note released after `pressed` frames of
/// `frames`.
fn follows(opcodes: &str, pressed: usize, frames: usize, level: impl Fn(usize) -> f64) {
    let text = format!(
        "<region> sample=n.wav ampeg_release=1 cutoff=200 fil_type=lpf_1p fileg_depth=3600 \
         {opcodes}"
    );
    let mut rig = Rig::flat(&text, disk());
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    let mut got = rig.render(&mut voice, pressed);
    voice.release(&rig.bank);
    got.extend(rig.render(&mut voice, frames - pressed));
    let want = composed(&noise(frames), |p| {
        one_pole(200.0 * (3.0 * level(p * PERIOD)).exp2())
    });
    // The release fades the voice too: a straight line in decibels over its 1 s.
    let faded = |i: usize| {
        let past = i.saturating_sub(pressed) as f64 / f64::from(RATE);
        db(-90.0 * past)
    };
    for (i, (&g, &w)) in got.iter().zip(&want).enumerate() {
        let w = f64::from(w) * faded(i);
        assert!(
            (f64::from(g) - w).abs() < 2e-4,
            "{opcodes}: frame {i}: {g}, expected {w}"
        );
    }
}

/// Spec: sfz-synth/opcode/fileg_depth, sfz-synth/opcode/fileg_delay,
/// sfz-synth/opcode/fileg_attack, sfz-synth/opcode/fileg_hold, sfz-synth/opcode/fileg_decay,
/// sfz-synth/opcode/fileg_sustain, sfz-synth/opcode/fileg_release,
/// sfz-synth/opcode/fileg_decay_zero, sfz-synth/opcode/fileg_release_zero
#[test]
fn the_filter_envelope_moves_the_cutoff() {
    let times = format!(
        "fileg_delay={} fileg_attack={} fileg_hold={} fileg_decay={} fileg_sustain=50 \
         fileg_release={}",
        seconds(100),
        seconds(300),
        seconds(100),
        seconds(400),
        seconds(480),
    );
    let released = 1280;
    // Frame `i`: delay 100, attack 300, hold 100, then a fall over 400 frames to half, at the
    // slope of a fall to nothing with `decay_zero`, the default.
    let level = |pace: f64, release_zero: bool| {
        move |i: usize| {
            if i >= released {
                let way = (i - released) as f64 / 480.0;
                return if release_zero {
                    (0.5 - way).max(0.0)
                } else {
                    0.5 * (1.0 - way).max(0.0)
                };
            }
            match i {
                0..100 => 0.0,
                100..400 => (i - 99) as f64 / 300.0,
                400..500 => 1.0,
                _ => (1.0 - pace * (i - 499) as f64 / 400.0).max(0.5),
            }
        }
    };
    follows(&times, released, 2048, level(1.0, false));
    follows(
        &format!("{times} fileg_decay_zero=0"),
        released,
        2048,
        level(0.5, false),
    );
    follows(
        &format!("{times} fileg_release_zero=1"),
        released,
        2048,
        level(1.0, true),
    );
}

/// Spec: sfz-synth/opcode/fileg_start, sfz-synth/opcode/fileg_attack_shape,
/// sfz-synth/opcode/fileg_decay_shape, sfz-synth/opcode/fileg_release_shape
#[test]
fn the_filter_envelope_starts_and_bends_as_told() {
    let way = |k: f64, x: f64| (k * x).exp_m1() / k.exp_m1();
    let frames = seconds(600);
    for k in [3.0, -3.0] {
        let attack = format!(
            "fileg_start=20 fileg_attack={frames} fileg_attack_shape={k} fileg_sustain=100"
        );
        follows(&attack, 1024, 1024, |i| {
            0.2 + 0.8 * way(k, ((i + 1) as f64 / 600.0).min(1.0))
        });
        let decay = format!("fileg_decay={frames} fileg_sustain=0 fileg_decay_shape={k}");
        follows(&decay, 1024, 1024, |i| {
            1.0 - way(k, ((i + 1) as f64 / 600.0).min(1.0))
        });
        let release = format!("fileg_sustain=100 fileg_release={frames} fileg_release_shape={k}");
        follows(&release, 640, 1600, |i| {
            1.0 - way(k, (i.saturating_sub(640) as f64 / 600.0).min(1.0))
        });
    }
}

/// An envelope whose settings differ from each other, so that moving one is heard.
const SHAPED: &str = "cutoff=300 fileg_depth=3600 fileg_delay=0.002 fileg_attack=0.004 \
                      fileg_hold=0.002 fileg_decay=0.008 fileg_sustain=60 fileg_release=0.01 \
                      ampeg_release=1";

/// The noise through `opcodes`, the note released half way.
fn enveloped(opcodes: &str, velocity: u8, controllers: &[(u16, u8)]) -> Vec<f32> {
    let mut rig = Rig::flat(&format!("<region> sample=n.wav {opcodes}"), disk());
    for &(number, value) in controllers {
        rig.cc(number, value);
    }
    let on = rig.on_at(60, velocity);
    let mut voice = rig.voice(&on);
    let mut got = rig.render(&mut voice, 1280);
    voice.release(&rig.bank);
    got.extend(rig.render(&mut voice, 768));
    got
}

/// `moved` over [`SHAPED`], under `velocity` and `controllers`, sounds as `same` does, and not as
/// [`SHAPED`] alone.
fn moves(moved: &str, velocity: u8, controllers: &[(u16, u8)], same: &str) {
    let got = enveloped(&format!("{SHAPED} {moved}"), velocity, controllers);
    let want = enveloped(&format!("{SHAPED} {same}"), 127, &[]);
    for (i, (&g, &w)) in got.iter().zip(&want).enumerate() {
        assert!(
            (g - w).abs() < 1e-5,
            "{moved} {controllers:?} against {same}: frame {i}: {g}, expected {w}"
        );
    }
    assert_ne!(want, enveloped(SHAPED, 127, &[]), "{same} is not heard");
}

/// Spec: sfz-synth/opcode/fileg_delayccN, sfz-synth/opcode/fileg_delay_onccN,
/// sfz-synth/opcode/fileg_delay_curveccN, sfz-synth/opcode/fileg_vel2delay,
/// sfz-synth/opcode/fileg_attackccN, sfz-synth/opcode/fileg_attack_onccN,
/// sfz-synth/opcode/fileg_attack_curveccN, sfz-synth/opcode/fileg_vel2attack,
/// sfz-synth/opcode/fileg_holdccN, sfz-synth/opcode/fileg_hold_onccN,
/// sfz-synth/opcode/fileg_hold_curveccN, sfz-synth/opcode/fileg_vel2hold,
/// sfz-synth/opcode/fileg_decayccN, sfz-synth/opcode/fileg_decay_onccN,
/// sfz-synth/opcode/fileg_decay_curveccN, sfz-synth/opcode/fileg_vel2decay,
/// sfz-synth/opcode/fileg_sustainccN, sfz-synth/opcode/fileg_sustain_onccN,
/// sfz-synth/opcode/fileg_sustain_curveccN, sfz-synth/opcode/fileg_vel2sustain,
/// sfz-synth/opcode/fileg_releaseccN, sfz-synth/opcode/fileg_release_onccN,
/// sfz-synth/opcode/fileg_release_curveccN,
/// sfz-synth/opcode/fileg_startccN, sfz-synth/opcode/fileg_start_onccN,
/// sfz-synth/opcode/fileg_start_curveccN, sfz-synth/opcode/fil_delay,
/// sfz-synth/opcode/fil_attack, sfz-synth/opcode/fil_hold, sfz-synth/opcode/fil_decay,
/// sfz-synth/opcode/fil_sustain, sfz-synth/opcode/fil_release, sfz-synth/opcode/fil_vel2delay,
/// sfz-synth/opcode/fil_vel2attack, sfz-synth/opcode/fil_vel2hold,
/// sfz-synth/opcode/fil_vel2decay, sfz-synth/opcode/fil_vel2sustain,
/// sfz-synth/opcode/fil_vel2release, sfz-synth/opcode/fileg_vel2release
#[test]
fn velocity_and_controllers_move_each_setting_of_the_filter_envelope() {
    for (stage, base, depth) in [
        ("delay", 0.002, 0.006),
        ("attack", 0.004, 0.006),
        ("hold", 0.002, 0.006),
        ("decay", 0.008, 0.006),
        ("sustain", 60.0, 30.0),
        ("release", 0.01, 0.006),
        ("start", 0.0, 50.0),
    ] {
        let same = format!("fileg_{stage}={}", base + depth);
        let on = [(1, 127)];
        for name in ["cc1", "_oncc1"] {
            moves(&format!("fileg_{stage}{name}={depth}"), 127, &on, &same);
        }
        // Curve 2 falls from 1 to 0: the whole depth with the controller at rest.
        let curved = format!("fileg_{stage}_oncc1={depth} fileg_{stage}_curvecc1=2");
        moves(&curved, 127, &[], &same);
        if stage == "start" {
            continue;
        }
        moves(&format!("fileg_vel2{stage}={depth}"), 127, &[], &same);
        moves(&format!("fil_vel2{stage}={depth}"), 127, &[], &same);
        moves(&format!("fil_{stage}={}", base + depth), 127, &[], &same);
    }
}

/// Spec: sfz-synth/opcode/fileg_depthccN, sfz-synth/opcode/fileg_depth_onccN,
/// sfz-synth/opcode/fileg_depth_curveccN, sfz-synth/opcode/fileg_vel2depth,
/// sfz-synth/opcode/fil_depth, sfz-synth/opcode/fil_vel2depth
#[test]
fn velocity_and_controllers_move_the_depth_of_the_filter_envelope() {
    let base = "cutoff=500 fileg_sustain=100";
    let same = "cutoff=1000";
    for name in ["cc1", "_oncc1"] {
        let moved = format!("{base} fileg_depth{name}=1200");
        equals(&moved, 100, &[(1, 127)], same);
    }
    let curved = format!("{base} fileg_depth_oncc1=1200 fileg_depth_curvecc1=2");
    equals(&curved, 100, &[], same);
    equals(&format!("{base} fileg_vel2depth=1200"), 127, &[], same);
    equals(&format!("{base} fil_vel2depth=1200"), 127, &[], same);
    equals(&format!("{base} fil_depth=1200"), 100, &[], same);
    let both = format!("{base} fileg_depth=600 fileg_depth_oncc1=600");
    equals(&both, 100, &[(1, 127)], same);
}

/// Under `fileg_dynamic=1` a controller moved while the note sounds moves the envelope's
/// settings; without it they stay as the note found them.
///
/// Spec: sfz-synth/opcode/fileg_dynamic
#[test]
fn a_dynamic_filter_envelope_follows_its_controllers() {
    for (dynamic, octaves) in [(0, 0.0), (1, 3.0)] {
        let text = format!(
            "<region> sample=n.wav cutoff=200 fil_type=lpf_1p fileg_depth=3600 fileg_sustain=0 \
             fileg_sustain_oncc1=100 fileg_dynamic={dynamic}"
        );
        let mut rig = Rig::flat(&text, disk());
        let on = rig.on(60);
        let mut voice = rig.voice(&on);
        let mut got = rig.render(&mut voice, 2 * PERIOD);
        rig.cc(1, 127);
        got.extend(rig.render(&mut voice, 30 * PERIOD));
        // Well past the change, the cutoff is `octaves` up.
        let want = composed(&noise(32 * PERIOD), |p| {
            one_pole(200.0 * f64::exp2(if p < 2 { 0.0 } else { octaves }))
        });
        for (g, w) in got[20 * PERIOD..].iter().zip(&want[20 * PERIOD..]) {
            assert!((g - w).abs() < 1e-4, "dynamic {dynamic}: {g}, expected {w}");
        }
    }
}
