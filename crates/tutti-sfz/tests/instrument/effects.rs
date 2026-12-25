//! What controllers make of an effect's parameter, worked from the opcodes' values.

use assert_no_alloc::assert_no_alloc;
use tutti_sfz_file::EffectParameter;

use crate::*;

/// The value of `parameter` of the first effect of `text`, its setting `base`, with each
/// controller of `set` at its value and the others at 0.
fn value(text: &str, parameter: EffectParameter, base: f64, set: &[(u16, f64)]) -> f64 {
    let sfz = parse(text);
    let bank = Bank::new(&sfz, &mut Disk::default()).unwrap();
    assert_no_alloc(|| {
        bank.effect_value(&sfz.effects()[0], parameter, base, |number| {
            let set = set.iter().find(|&&(n, _)| n == number.get());
            Bipolar::clamped(set.map_or(0.0, |&(_, value)| value))
        })
    })
}

/// Spec: sfz-synth/header/effect#onccN
#[test]
fn each_controller_of_a_parameter_adds_its_depth() {
    use EffectParameter::{ReverbDry, ReverbSize, ReverbWet};
    let text = "<effect> type=fverb reverb_wet_oncc1=50 reverb_wet_oncc2=-30 reverb_dry_oncc1=80";
    let set = [(1, 0.5), (2, 1.0)];
    assert_eq!(value(text, ReverbWet, 40.0, &set), 40.0 + 25.0 - 30.0);
    assert_eq!(value(text, ReverbDry, 10.0, &set), 10.0 + 40.0);
    assert_eq!(value(text, ReverbSize, 7.0, &set), 7.0, "nothing moves it");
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
    assert_eq!(wet(squared, (1, 0.5)), 25.0);
    // From 0 at point 0 to 0.2 at point 127.
    let own = "<curve> curve_index=7 v127=0.2
         <effect> type=fverb reverb_wet_oncc1=100 reverb_wet_curvecc1=7";
    assert!((wet(own, (1, 1.0)) - 20.0).abs() < 1e-12);
    let wheel = "<effect> type=fverb reverb_wet_oncc128=100";
    assert_eq!(wet(wheel, (128, -0.5)), -50.0);
}

/// The controller's part is cut toward zero to whole steps, not the sum.
///
/// Spec: sfz-synth/header/effect#onccN
#[test]
fn the_step_cuts_each_part_toward_zero() {
    let feedback = |depth: f64, set: f64| {
        let text =
            format!("<effect> type=delay delay_feedback_oncc2={depth} delay_feedback_stepcc2=25");
        value(&text, EffectParameter::DelayFeedback, 3.0, &[(2, set)])
    };
    assert_eq!(feedback(80.0, 1.0), 3.0 + 75.0);
    assert_eq!(feedback(80.0, 0.5), 3.0 + 25.0);
    assert_eq!(feedback(-80.0, 0.5), 3.0 - 25.0);
}
