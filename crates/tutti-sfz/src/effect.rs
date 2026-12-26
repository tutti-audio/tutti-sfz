//! What a file's controllers make of an effect's parameter. The effects are run by whoever
//! builds the graph; this is the file's arithmetic for them.

use tutti_sfz_file::{Amount, Effect, EffectParameter, SourceNumber};
use tutti_units::Bipolar;

use crate::amplitude;
use crate::bank::Bank;
use crate::moves::part;

impl Bank {
    /// Returns what `parameter` of `effect` is, with the controllers where `controller` says.
    ///
    /// The crate does not run effects. This is the file's arithmetic for whoever does. It takes the
    /// setting the text states
    /// ([`EffectParameter::setting`](tutti_sfz_file::EffectParameter::setting)). For each `*_onccN`
    /// it adds the depth times the controller's value through its `*_curveccN`, cut toward zero to
    /// whole steps of `*_stepccN`. It is the arithmetic of a region's modulations, with the bank's
    /// `<curve>`s.
    ///
    /// The result is in the unit of the setting's field, with a percentage as 0 to 1, and can pass
    /// 0 or
    /// 1. The specification gives no default for a setting the text leaves out, so `unstated` is
    ///    used then, in the same unit.
    ///
    /// A controller's value is 0 to 1, or -1 to 1 for the pitch wheel (128). Smoothing is up to
    /// you. Each of [`Effect::modulations`] states the time of its `*_smoothccN`. That is the time
    /// constant of a one-pole on the controller's value before you pass it here, as a region reads
    /// it.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_sfz::{SampleSource, SliceReader};
    /// # use tutti_sfz_file::Text;
    /// #
    /// # // The instruments here play tones the crate makes, so there is no file to open.
    /// # struct NoFiles;
    /// #
    /// # impl SampleSource for NoFiles {
    /// #     type Reader<'a> = SliceReader<'a>;
    /// #     type Error = std::fmt::Error;
    /// #     fn open(&self, _: &Text) -> Result<SliceReader<'_>, Self::Error> {
    /// #         Err(std::fmt::Error)
    /// #     }
    /// # }
    /// #
    /// # use tutti_sfz::Bank;
    /// # use tutti_sfz_file::{EffectParameter, Limits, NoIncludes};
    /// # use tutti_units::Bipolar;
    /// let text = b"<region> sample=*sine
    /// <effect> type=fverb reverb_wet=20 reverb_wet_oncc91=50";
    /// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
    /// let bank = Bank::new(&sfz, &mut NoFiles)?;
    /// let reverb = &sfz.effects()[0];
    /// let wet = |cc91: f64| {
    ///     let controller = |_| Bipolar::clamped(cc91);
    ///     bank.effect_value(reverb, EffectParameter::ReverbWet, 0.0, controller)
    /// };
    ///
    /// // 20 % as the text has it, and up to 50 % more from controller 91.
    /// assert!((wet(0.0) - 0.2).abs() < 1e-9);
    /// assert!((wet(1.0) - 0.7).abs() < 1e-9);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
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
