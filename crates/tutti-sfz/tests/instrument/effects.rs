//! What controllers make of an effect's parameter, worked from the opcodes' values.

use assert_no_alloc::assert_no_alloc;
use tutti_sfz_file::EffectParameter;

use crate::*;

/// The value of `parameter` of the first effect of `text`, `unstated` where it states no
/// setting, with each controller of `set` at its value and the others at 0.
fn value(text: &str, parameter: EffectParameter, unstated: f64, set: &[(u16, f64)]) -> f64 {
    let sfz = parse(text);
    let bank = Bank::new(&sfz, &mut Disk::default()).unwrap();
    assert_no_alloc(|| {
        bank.effect_value(&sfz.effects()[0], parameter, unstated, |number| {
            let set = set.iter().find(|&&(n, _)| n == number.get());
            Bipolar::clamped(set.map_or(0.0, |&(_, value)| value))
        })
    })
}

fn near(value: f64, wanted: f64) {
    assert!((value - wanted).abs() < 1e-12, "{value} for {wanted}");
}

/// Spec: sfz-synth/header/effect#onccN
#[test]
fn each_controller_of_a_parameter_adds_its_depth() {
    use EffectParameter::{ReverbDry, ReverbSize, ReverbWet};
    let text = "<effect> type=fverb reverb_wet=40 reverb_wet_oncc1=50 reverb_wet_oncc2=-30
         reverb_dry_oncc1=80";
    let set = [(1, 0.5), (2, 1.0)];
    near(value(text, ReverbWet, 0.9, &set), 0.4 + 0.25 - 0.3);
    near(value(text, ReverbDry, 0.1, &set), 0.1 + 0.4);
    near(value(text, ReverbSize, 0.07, &set), 0.07);
}

/// The setting the text states is the base, in its field's unit, and each effect's own.
///
/// Spec: sfz-synth/header/effect#onccN
#[test]
fn the_texts_setting_is_the_base() {
    use EffectParameter as P;
    let cases: [(&str, P, f64); 14] = [
        ("fverb reverb_predelay=0.2", P::ReverbPredelay, 0.2),
        ("delay delay_wet=30 delay_dry=60", P::DelayWet, 0.3),
        (
            "delay delay_timel=0.25 delay_timer=0.5",
            P::DelayTimeRight,
            0.5,
        ),
        (
            "delay delay_levelc=20 delay_levell=30",
            P::DelayLevelLeft,
            0.3,
        ),
        ("delay delay_panr=70", P::DelayPanRight, 0.7),
        (
            "delay delay_cutoff=900 delay_lfofreq=2",
            P::DelayLfoRate,
            2.0,
        ),
        ("apan apan_phase=90", P::AutoPanPhase, 90.0),
        ("disto disto_tone=55", P::DistortionTone, 0.55),
        ("phaser phaser_freq=3", P::PhaserRate, 3.0),
        ("lofi bitred=40 decim=10", P::Decimation, 10.0),
        ("eq eq_freq=200 eq_gain=-6", P::BandGain, -6.0),
        ("filter filter_cutoff=750", P::FilterCutoff, 750.0),
        ("static static_level=80", P::StaticLevel, 0.8),
        ("tdfir tdfir_wet=15", P::ConvolutionWet, 0.15),
    ];
    for (effect, parameter, wanted) in cases {
        near(
            value(&format!("<effect> type={effect}"), parameter, -1.0, &[]),
            wanted,
        );
    }
    // Another type's parameter has no setting here.
    near(
        value("<effect> type=delay delay_wet=30", P::ReverbWet, 0.5, &[]),
        0.5,
    );
}

/// The curve shapes the controller's value, a built-in one or the file's, and the pitch wheel
/// runs both ways.
///
/// Spec: sfz-synth/header/effect#onccN
#[test]
fn the_curve_shapes_the_value() {
    let wet = |text: &str, set: (u16, f64)| value(text, EffectParameter::ReverbWet, 0.0, &[set]);
    // Curve 4 is the square.
    let squared = "<effect> type=fverb reverb_wet_oncc1=100 reverb_wet_curvecc1=4";
    near(wet(squared, (1, 0.5)), 0.25);
    // From 0 at point 0 to 0.2 at point 127.
    let own = "<curve> curve_index=7 v127=0.2
         <effect> type=fverb reverb_wet_oncc1=100 reverb_wet_curvecc1=7";
    near(wet(own, (1, 1.0)), 0.2);
    let wheel = "<effect> type=fverb reverb_wet_oncc128=100";
    near(wet(wheel, (128, -0.5)), -0.5);
}

/// The controller's part is cut toward zero to whole steps as written, not the sum.
///
/// Spec: sfz-synth/header/effect#onccN
#[test]
fn the_step_cuts_each_part_toward_zero() {
    let feedback = |depth: f64, step: f64, set: f64| {
        let text = format!(
            "<effect> type=delay delay_feedback=3 delay_feedback_oncc2={depth}
             delay_feedback_stepcc2={step}"
        );
        value(&text, EffectParameter::DelayFeedback, 0.0, &[(2, set)])
    };
    near(feedback(80.0, 25.0, 1.0), 0.78);
    near(feedback(80.0, 25.0, 0.5), 0.28);
    near(feedback(-80.0, 25.0, 0.5), -0.22);
    // Seven whole steps of 10 in 70.
    near(feedback(70.0, 10.0, 1.0), 0.73);
}
