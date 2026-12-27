//! Which names are targets of modulation, and what a number means for each.

use alloc::string::String;
use alloc::vec::Vec;

use tutti_units::{Beat, Bipolar, Cents, Db, FrameOffset, Hz, Octaves, Seconds};

use crate::{
    Amount, EffectParameter, EnvelopeField, EnvelopeId, FilterSlot, FrequencyDepth, FrequencyMode,
    LfoField, LfoId, Source,
};

/// A target by its canonical name, with the numbers in that name.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Target {
    pub(crate) name: String,
    pub(crate) numbers: Vec<u32>,
}

/// The `mode` opcodes, which give a frequency's depth its unit.
#[derive(Debug, Default)]
pub(crate) struct Modes {
    pub(crate) filters: [Option<FrequencyMode>; 2],
    pub(crate) bands: Vec<(u32, FrequencyMode)>,
}

impl Target {
    pub(crate) fn new(name: &str, numbers: &[u32]) -> Self {
        Self {
            name: name.into(),
            numbers: numbers.into(),
        }
    }

    fn number(&self, at: usize) -> u32 {
        self.numbers.get(at).copied().unwrap_or(1)
    }

    /// The filter a name's number chooses: none or 1 is the first, 2 the second.
    fn slot(&self) -> Option<FilterSlot> {
        match self.numbers.as_slice() {
            [] | [1] => Some(FilterSlot::First),
            [2] => Some(FilterSlot::Second),
            _ => None,
        }
    }

    /// What a number of this target is multiplied by to be in the model's unit: a percentage is
    /// kept as a part of one.
    pub(crate) fn scale(&self) -> f64 {
        match self.amount(0.0, &Modes::default()) {
            Some(
                Amount::Amplitude(_)
                | Amount::Pan(_)
                | Amount::Width(_)
                | Amount::Position(_)
                | Amount::VelocityTracking(_)
                | Amount::Lfo(_, LfoField::Step(..))
                | Amount::Envelope(_, EnvelopeField::Start(_) | EnvelopeField::Sustain(_)),
            ) => 0.01,
            // Stated in milliseconds, kept in seconds.
            Some(Amount::Lfo(_, LfoField::Smooth(_))) => 0.001,
            _ => 1.0,
        }
    }

    fn frequency(mode: Option<FrequencyMode>, x: f64) -> FrequencyDepth {
        match mode {
            Some(FrequencyMode::Hertz) => FrequencyDepth::Hertz(Hz::new(x)),
            _ => FrequencyDepth::Cents(Cents::new(x)),
        }
    }

    /// The depth `x` of this target, or `None` where the name is no target.
    pub(crate) fn amount(&self, x: f64, modes: &Modes) -> Option<Amount> {
        let db = Db::new(x);
        let part = Bipolar::clamped(x / 100.0);
        let time = Seconds::new(x);
        // `as` saturates, and `x` is finite.
        let frames = FrameOffset::new(x as i64);
        let band_mode = |band| {
            modes
                .bands
                .iter()
                .find(|(n, _)| *n == band)
                .map(|&(_, mode)| mode)
        };
        Some(match self.name.as_str() {
            "volume" => Amount::Volume(db),
            "amplitude" => Amount::Amplitude(part),
            "pan" => Amount::Pan(part),
            "width" => Amount::Width(part),
            "position" => Amount::Position(part),
            "amp_veltrack" => Amount::VelocityTracking(part),
            "tune" => Amount::Pitch(Cents::new(x)),
            "delay" => Amount::Delay(time),
            "delay_beats" => Amount::DelayBeats(Beat::new(x)),
            "delay_samples" => Amount::DelayFrames(frames),
            "offset" => Amount::Offset(frames),
            "loop_start" => Amount::LoopStart(frames),
            "loop_length" => Amount::LoopLength(frames),
            "cutoff" | "cutoffN" => {
                let slot = self.slot()?;
                let mode = modes.filters[usize::from(slot == FilterSlot::Second)];
                // `cents` is the default of `fil_mode`; `cutoff_ccN` may still be in hertz.
                Amount::Cutoff(slot, Self::frequency(mode, x))
            }
            "resonance" | "resonanceN" => Amount::Resonance(self.slot()?, db),
            "fil_gain" | "filN_gain" => Amount::FilterGain(self.slot()?, db),
            "eqN_freq" => {
                let band = self.number(0);
                // The `eqN_freq` modulations are hertz unless `eqN_mode` says cents.
                let mode = band_mode(band).unwrap_or(FrequencyMode::Hertz);
                Amount::BandFrequency(band, Self::frequency(Some(mode), x))
            }
            "eqN_bw" => Amount::BandWidth(self.number(0), Octaves::new(x)),
            "eqN_gain" => Amount::BandGain(self.number(0), db),
            "noise_level" => Amount::NoiseLevel(db),
            "noise_step" => Amount::NoiseStep(x),
            "noise_tone" => Amount::NoiseTone(x),
            "bitred" => Amount::BitReduction(x),
            "decim" => Amount::Decimation(x),
            "rectify" => Amount::Rectify(x),
            "ringmod" => Amount::RingModulation(x),
            "drive" => Amount::Drive(x),
            "driveshape" => Amount::DriveShape(x),
            "oscillator_detune" => Amount::OscillatorDetune(Cents::new(x)),
            "oscillator_mod_depth" => Amount::OscillatorModDepth(x),
            "sample_dyn_paramN" => Amount::SampleParameter(self.number(0), x),
            "egN_timeN" => Amount::Envelope(
                EnvelopeId::Flex(self.number(0)),
                EnvelopeField::Time(self.number(1), time),
            ),
            "egN_levelN" => Amount::Envelope(
                EnvelopeId::Flex(self.number(0)),
                EnvelopeField::Level(self.number(1), Bipolar::clamped(x)),
            ),
            "lfoN_freq" | "amplfo_freq" | "pitchlfo_freq" | "fillfo_freq" => {
                Amount::Lfo(self.lfo(), LfoField::Frequency(Hz::new(x)))
            }
            "lfoN_delay" => Amount::Lfo(self.lfo(), LfoField::Delay(time)),
            "lfoN_fade" => Amount::Lfo(self.lfo(), LfoField::Fade(time)),
            "lfoN_phase" => Amount::Lfo(self.lfo(), LfoField::Phase(x)),
            "lfoN_wave" => Amount::Lfo(self.lfo(), LfoField::Wave(x)),
            "lfoN_stepN" => Amount::Lfo(self.lfo(), LfoField::Step(self.number(1), part)),
            "lfoN_smooth" => Amount::Lfo(self.lfo(), LfoField::Smooth(Seconds::new(x / 1000.0))),
            "lfoN_depth" => Amount::Lfo(self.lfo(), LfoField::Depth(x)),
            "lfoN_depthadd" => Amount::Lfo(self.lfo(), LfoField::DepthAdd(x)),
            name => {
                if let Some(parameter) = EffectParameter::from_name(name) {
                    return Some(Amount::Effect(parameter, x));
                }
                let (envelope, field) = name.split_once('_')?;
                let envelope = match envelope {
                    "ampeg" => EnvelopeId::Amplitude,
                    "pitcheg" => EnvelopeId::Pitch,
                    "fileg" => EnvelopeId::Filter,
                    _ => return None,
                };
                let level = Bipolar::clamped(x / 100.0);
                Amount::Envelope(
                    envelope,
                    match field {
                        "delay" => EnvelopeField::Delay(time),
                        "start" => EnvelopeField::Start(level),
                        "attack" => EnvelopeField::Attack(time),
                        "hold" => EnvelopeField::Hold(time),
                        "decay" => EnvelopeField::Decay(time),
                        "sustain" => EnvelopeField::Sustain(level),
                        "release" => EnvelopeField::Release(time),
                        _ => return None,
                    },
                )
            }
        })
    }

    fn lfo(&self) -> LfoId {
        match self.name.as_str() {
            "amplfo_freq" => LfoId::Amplitude,
            "pitchlfo_freq" => LfoId::Pitch,
            "fillfo_freq" => LfoId::Filter,
            _ => LfoId::Assigned(self.number(0)),
        }
    }
}

/// The names an `egN_` or `lfoN_` opcode moves, as written after the prefix.
fn driven(name: &str) -> Option<&'static str> {
    Some(match name {
        "volume" => "volume",
        "amplitude" => "amplitude",
        "pan" => "pan",
        "width" => "width",
        "pitch" => "tune",
        "cutoff" => "cutoff",
        "cutoffN" => "cutoffN",
        "resonance" => "resonance",
        "resonanceN" => "resonanceN",
        "eqNfreq" => "eqN_freq",
        "eqNbw" => "eqN_bw",
        "eqNgain" => "eqN_gain",
        "decim" => "decim",
        "bitred" => "bitred",
        "rectify" => "rectify",
        "ringmod" => "ringmod",
        "noiselevel" => "noise_level",
        "noisestep" => "noise_step",
        "noisetone" => "noise_tone",
        "drive" => "drive",
        "driveshape" => "driveshape",
        "sample_dyn_paramN" => "sample_dyn_paramN",
        "freq_lfoN" => "lfoN_freq",
        "depth_lfoN" => "lfoN_depth",
        "depthadd_lfoN" => "lfoN_depthadd",
        _ => return None,
    })
}

/// An opcode whose value is the depth an envelope or LFO moves a target by: the generator and the
/// target.
pub(crate) fn generated(name: &str, numbers: &[u32]) -> Option<(Source, Target)> {
    let fixed = |source, target| Some((source, Target::new(target, &[])));
    match name {
        "amplfo_depth" => return fixed(Source::Lfo(LfoId::Amplitude), "volume"),
        "pitchlfo_depth" => return fixed(Source::Lfo(LfoId::Pitch), "tune"),
        "fillfo_depth" => return fixed(Source::Lfo(LfoId::Filter), "cutoff"),
        "pitcheg_depth" => return fixed(Source::Envelope(EnvelopeId::Pitch), "tune"),
        "fileg_depth" => return fixed(Source::Envelope(EnvelopeId::Filter), "cutoff"),
        _ => {}
    }
    let (&number, rest) = numbers.split_first()?;
    let (source, after) = if let Some(after) = name.strip_prefix("egN_") {
        (Source::Envelope(EnvelopeId::Flex(number)), after)
    } else {
        let after = name.strip_prefix("lfoN_")?;
        (Source::Lfo(LfoId::Assigned(number)), after)
    };
    Some((source, Target::new(driven(after)?, rest)))
}

/// A name that stands for another before a `_random`: the target a draw moves.
pub(crate) fn drawn(name: &str) -> &str {
    match name {
        "amp" | "gain" => "volume",
        "pitch" => "tune",
        "fil" => "cutoff",
        other => other,
    }
}
