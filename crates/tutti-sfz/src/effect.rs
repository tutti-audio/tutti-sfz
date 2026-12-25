//! What a file's controllers make of an effect's parameter. The effects are run by whoever
//! builds the graph; this is the file's arithmetic for them.

use tutti_sfz_file::{Amount, Effect, EffectParameter, SourceNumber};
use tutti_units::Bipolar;

use crate::amplitude;
use crate::bank::Bank;
use crate::moves::part;

impl Bank {
    /// The value of `parameter` of `effect` where the text's own setting is `base` and
    /// `controller` reads each controller that moves it: `base`, plus for each
    /// `*_onccN` of the parameter its depth times the controller's value through its
    /// `*_curveccN`, cut toward zero to whole steps of `*_stepccN`. It is the arithmetic of a
    /// region's modulations, with the bank's `<curve>`s.
    ///
    /// `base`, the depths and the answer are in the unit the opcode is written in, a percentage
    /// being 0 to 100 (`delay_wet`), where
    /// [`EffectKind`](tutti_sfz_file::EffectKind)'s settings have it as 0 to 1. The specification
    /// gives no default for a setting the text does not state, so the base is then the caller's.
    ///
    /// A controller's value is 0 to 1, or -1 to 1 for the pitch wheel (128). Smoothing is the
    /// caller's: each modulation of [`Effect::modulations`] states the time of its
    /// `*_smoothccN`, the time constant of a one-pole on that controller's value before it is
    /// given here (as a region reads it).
    pub fn effect_value(
        &self,
        effect: &Effect,
        parameter: EffectParameter,
        base: f64,
        controller: impl Fn(SourceNumber) -> Bipolar,
    ) -> f64 {
        let parts = effect.modulations.iter().filter_map(|route| {
            let Amount::Effect(of, depth) = route.amount else {
                return None;
            };
            let tutti_sfz_file::Source::Controller(number) = route.source else {
                return None;
            };
            (of == parameter).then(|| {
                let value = controller(number).get();
                (route.combine, part(self, route, depth, value))
            })
        });
        amplitude::combined(base, parts)
    }
}
