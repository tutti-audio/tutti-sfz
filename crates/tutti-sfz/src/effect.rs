//! What a file's controllers make of an effect's parameter. The effects are run by whoever
//! builds the graph; this is the file's arithmetic for them.

use tutti_sfz_file::{Amount, Effect, EffectParameter, SourceNumber};
use tutti_units::Bipolar;

use crate::amplitude;
use crate::bank::Bank;
use crate::moves::part;

impl Bank {
    /// The value of `parameter` of `effect` where `controller` reads each controller that
    /// moves it: the setting the text states
    /// ([`EffectParameter::setting`](tutti_sfz_file::EffectParameter::setting)), plus for each
    /// `*_onccN` of the parameter its depth times the controller's value through its
    /// `*_curveccN`, cut toward zero to whole steps of `*_stepccN`. It is the arithmetic of a
    /// region's modulations, with the bank's `<curve>`s.
    ///
    /// The answer is in the unit of the setting's field, a percentage being 0 to 1, and can
    /// pass it either way. The specification gives no default for a setting the text does not
    /// state: `unstated` is it then, in the same unit, and is not read otherwise.
    ///
    /// A controller's value is 0 to 1, or -1 to 1 for the pitch wheel (128). Smoothing is the
    /// caller's: each modulation of [`Effect::modulations`] states the time of its
    /// `*_smoothccN`, the time constant of a one-pole on that controller's value before it is
    /// given here (as a region reads it).
    pub fn effect_value(
        &self,
        effect: &Effect,
        parameter: EffectParameter,
        unstated: f64,
        controller: impl Fn(SourceNumber) -> Bipolar,
    ) -> f64 {
        let base = parameter.setting(&effect.kind).unwrap_or(unstated);
        let parts = effect.modulations.iter().filter_map(|route| {
            let Amount::Effect(of, depth) = route.amount else {
                return None;
            };
            let tutti_sfz_file::Source::Controller(number) = route.source else {
                return None;
            };
            (of == parameter).then(|| {
                let value = controller(number).get();
                // The depth and the step are cut in the opcode's unit, where they are written.
                let moved = part(self, route, depth, value);
                (route.combine, moved * parameter.unit())
            })
        });
        amplitude::combined(base, parts)
    }
}
