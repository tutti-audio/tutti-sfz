//! The sources that move a target, the envelopes and the LFOs.

use alloc::vec::Vec;

use tutti_units::{Beat, Bipolar, Cents, Db, FrameOffset, Hz, Normalized, Octaves, Seconds};

use crate::EffectParameter;

/// The number of a source of modulation: a MIDI controller (0..127), one of the extensions above
/// them (`extensions/midi_ccs`), or a number the instrument defines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SourceNumber(u16);

impl SourceNumber {
    /// The source numbered `n`.
    pub const fn new(n: u16) -> Self {
        Self(n)
    }

    /// Its number.
    pub const fn get(self) -> u16 {
        self.0
    }
}

/// The number of a curve: 0..254 (`headers/curve`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CurveIndex(u8);

impl CurveIndex {
    /// The curve numbered `n`, or `None` above 254.
    pub const fn new(n: u8) -> Option<Self> {
        if n <= 254 { Some(Self(n)) } else { None }
    }

    /// Its number.
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// One of the two filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FilterSlot {
    /// `cutoff` and its kin.
    First,
    /// `cutoff2` and its kin.
    Second,
}

/// An envelope.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum EnvelopeId {
    /// `ampeg_*`.
    Amplitude,
    /// `pitcheg_*`.
    Pitch,
    /// `fileg_*`.
    Filter,
    /// `egN_*`.
    Flex(u32),
}

/// An LFO.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum LfoId {
    /// `amplfo_*`.
    Amplitude,
    /// `pitchlfo_*`.
    Pitch,
    /// `fillfo_*`.
    Filter,
    /// `lfoN_*`.
    Assigned(u32),
}

/// Where a modulation's value comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Source {
    /// A controller, by its number.
    Controller(SourceNumber),
    /// The note's velocity.
    Velocity,
    /// Channel pressure.
    ChannelPressure,
    /// Polyphonic key pressure.
    PolyPressure,
    /// A draw at the note-on, from 0 to the depth.
    Random,
    /// A `varNN` value, by NN.
    Variable(u32),
    /// An envelope.
    Envelope(EnvelopeId),
    /// An LFO.
    Lfo(LfoId),
}

/// What moves the depth of a modulation by an envelope, an LFO or a variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum DepthSource {
    /// A controller.
    Controller(SourceNumber),
    /// The note's velocity.
    Velocity,
    /// Channel pressure.
    ChannelPressure,
    /// Polyphonic key pressure.
    PolyPressure,
}

/// How a source's value joins its target.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Combine {
    /// Added to it.
    #[default]
    Add,
    /// Multiplied with it.
    Multiply,
}

/// The depth of a frequency target, in the unit its `mode` opcode gives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FrequencyDepth {
    /// Cents.
    Cents(Cents),
    /// Hertz.
    Hertz(Hz),
}

/// A setting of an envelope that something else moves.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum EnvelopeField {
    /// The delay.
    Delay(Seconds),
    /// The level the attack starts from.
    Start(Bipolar),
    /// The attack time.
    Attack(Seconds),
    /// The hold time.
    Hold(Seconds),
    /// The decay time.
    Decay(Seconds),
    /// The sustain level.
    Sustain(Bipolar),
    /// The release time.
    Release(Seconds),
    /// The time of point N (`egN_timeX`).
    Time(u32, Seconds),
    /// The level of point N (`egN_levelX`).
    Level(u32, Bipolar),
}

/// A setting of an LFO that something else moves.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum LfoField {
    /// The delay.
    Delay(Seconds),
    /// The fade-in time.
    Fade(Seconds),
    /// The frequency.
    Frequency(Hz),
    /// The start phase, in cycles.
    Phase(f64),
    /// The wave's number.
    Wave(f64),
    /// The level of step N.
    Step(u32, Bipolar),
    /// The smoothing time.
    Smooth(Seconds),
    /// Its depths, in percent (`lfoN_depth_lfoX`).
    Depth(f64),
    /// An amount added to its depths (`lfoN_depthadd_lfoX`).
    DepthAdd(f64),
}

/// A target and the depth it is moved by, in the target's unit.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Amount {
    /// `volume`.
    Volume(Db),
    /// `amplitude`.
    Amplitude(Bipolar),
    /// `pan`.
    Pan(Bipolar),
    /// `width`.
    Width(Bipolar),
    /// `position`.
    Position(Bipolar),
    /// `amp_veltrack`.
    VelocityTracking(Bipolar),
    /// Pitch (`tune`, `pitch`).
    Pitch(Cents),
    /// `delay`.
    Delay(Seconds),
    /// `delay_beats`.
    DelayBeats(Beat),
    /// `delay_samples`.
    DelayFrames(FrameOffset),
    /// `offset`.
    Offset(FrameOffset),
    /// `loop_startccN`.
    LoopStart(FrameOffset),
    /// `loop_lengthccN`.
    LoopLength(FrameOffset),
    /// `cutoff`, `cutoff2`.
    Cutoff(FilterSlot, FrequencyDepth),
    /// `resonance`, `resonance2`.
    Resonance(FilterSlot, Db),
    /// `fil_gain`, `fil2_gain`.
    FilterGain(FilterSlot, Db),
    /// `eqN_freq`.
    BandFrequency(u32, FrequencyDepth),
    /// `eqN_bw`.
    BandWidth(u32, Octaves),
    /// `eqN_gain`.
    BandGain(u32, Db),
    /// `noise_level`.
    NoiseLevel(Db),
    /// `noise_step`.
    NoiseStep(f64),
    /// `noise_tone`.
    NoiseTone(f64),
    /// `bitred`, per voice, in percent.
    BitReduction(f64),
    /// `decim`, per voice, in percent.
    Decimation(f64),
    /// `rectify`, in percent.
    Rectify(f64),
    /// `ringmod`.
    RingModulation(f64),
    /// `drive`.
    Drive(f64),
    /// `driveshape`.
    DriveShape(f64),
    /// `oscillator_detune`.
    OscillatorDetune(Cents),
    /// `oscillator_mod_depth`, in percent.
    OscillatorModDepth(f64),
    /// `sample_dyn_paramN`.
    SampleParameter(u32, f64),
    /// A setting of an envelope.
    Envelope(EnvelopeId, EnvelopeField),
    /// A setting of an LFO.
    Lfo(LfoId, LfoField),
    /// A parameter of an effect.
    Effect(EffectParameter, f64),
}

/// What moves the depth of a [`Modulation`]: the depth in force is the modulation's own plus
/// each `add` times its source's curve.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct DepthModulation {
    /// The source.
    pub source: DepthSource,
    /// The amount at the source's full value, of the same target.
    pub add: Amount,
    /// Its curve; curve 0 where none is named.
    pub curve: Option<CurveIndex>,
    /// `smooth_ccN`.
    pub smooth: Seconds,
    /// `step_ccN`, in the target's unit.
    pub step: Option<f64>,
}

/// One source moving one target.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Modulation {
    /// The source.
    pub source: Source,
    /// The target and the depth.
    pub amount: Amount,
    /// Its curve; curve 0 where none is named.
    pub curve: Option<CurveIndex>,
    /// The smoothing of the source.
    pub smooth: Seconds,
    /// The step the source's contribution is quantised to, in the target's unit.
    pub step: Option<f64>,
    /// Added or multiplied.
    pub combine: Combine,
    /// What moves the depth of an envelope's, LFO's or variable's entry.
    pub depth: Vec<DepthModulation>,
}

/// One controller of a `varNN`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct VariableSource {
    /// The controller.
    pub number: SourceNumber,
    /// `varNN_onccX`.
    pub amount: Normalized,
    /// `varNN_curveccX`.
    pub curve: Option<CurveIndex>,
}

/// A `varNN`: a sum or product of controllers that moves further targets.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Variable {
    /// NN.
    pub number: u32,
    /// `varNN_mod`.
    pub combine: Combine,
    /// Its controllers.
    pub sources: Vec<VariableSource>,
}

/// The settings of `ampeg`, `pitcheg` and `fileg`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Envelope {
    /// `_delay`.
    pub delay: Seconds,
    /// `_start`.
    pub start: Normalized,
    /// `_attack`.
    pub attack: Seconds,
    /// `_hold`.
    pub hold: Seconds,
    /// `_decay`.
    pub decay: Seconds,
    /// `_sustain`.
    pub sustain: Normalized,
    /// `_release`.
    pub release: Seconds,
    /// `_attack_shape`.
    pub attack_shape: f64,
    /// `_decay_shape`.
    pub decay_shape: f64,
    /// `_release_shape`.
    pub release_shape: f64,
    /// `_decay_zero`.
    pub decay_zero: bool,
    /// `_release_zero`.
    pub release_zero: bool,
    /// `_dynamic`.
    pub dynamic: bool,
}

impl Envelope {
    fn new(sustain: Normalized, release: f64, decay_shape: f64, release_shape: f64) -> Self {
        let zero = Seconds::new(0.0);
        Self {
            delay: zero,
            start: Normalized::MIN,
            attack: zero,
            hold: zero,
            decay: zero,
            sustain,
            release: Seconds::new(release),
            attack_shape: 0.0,
            decay_shape,
            release_shape,
            decay_zero: true,
            release_zero: false,
            dynamic: false,
        }
    }
}

/// One point of an `egN`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct EnvelopePoint {
    /// X.
    pub number: u32,
    /// `egN_timeX`: the time from the point before.
    pub time: Seconds,
    /// `egN_levelX`.
    pub level: Bipolar,
    /// `egN_shapeX`, where it is stated: it takes the place of the segment's curve.
    pub shape: Option<f64>,
    /// `egN_curveX`: the curve the segment moves along where no shape is stated.
    pub curve: Option<CurveIndex>,
}

/// An `egN`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FlexEnvelope {
    /// N.
    pub number: u32,
    /// Its points, by number.
    pub points: Vec<EnvelopePoint>,
    /// `egN_points`.
    pub count: Option<u32>,
    /// `egN_sustain`: the point it stays at while the key is down.
    pub sustain: Option<u32>,
    /// `egN_loop`.
    pub loop_to: Option<u32>,
    /// `egN_loop_count`.
    pub loop_count: Option<u32>,
    /// `egN_dynamic`.
    pub dynamic: bool,
    /// `egN_ampeg`: it takes the place of `ampeg`.
    pub amplitude: bool,
}

/// The envelopes of a region.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Envelopes {
    /// `ampeg`.
    pub amplitude: Envelope,
    /// `pitcheg`.
    pub pitch: Envelope,
    /// `fileg`.
    pub filter: Envelope,
    /// `egN`, by number.
    pub flex: Vec<FlexEnvelope>,
}

impl Default for Envelopes {
    fn default() -> Self {
        Self {
            amplitude: Envelope::new(Normalized::MAX, 0.001, -10.3616, -10.3616),
            pitch: Envelope::new(Normalized::MIN, 0.0, 0.0, 0.0),
            filter: Envelope::new(Normalized::MIN, 0.0, 0.0, 0.0),
            flex: Vec::new(),
        }
    }
}

/// One sub-wave of an LFO: `lfoN_waveX`, `_offsetX`, `_ratioX`, `_scaleX`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SubWave {
    /// X; 1 is the LFO's own.
    pub number: u32,
    /// The wave's number (`opcodes/lfoN_wave`).
    pub wave: i32,
    /// Added to the output.
    pub offset: f64,
    /// Times the LFO's frequency.
    pub ratio: f64,
    /// Times the output.
    pub scale: f64,
}

/// An LFO's own settings. What it moves is in [`Region::modulations`](crate::Region).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Lfo {
    /// Its delay.
    pub delay: Seconds,
    /// Its fade-in.
    pub fade: Seconds,
    /// Its frequency.
    pub frequency: Hz,
    /// `lfoN_phase`, in cycles.
    pub phase: f64,
    /// `lfoN_count`.
    pub count: Option<u32>,
    /// The waves; empty is wave 1.
    pub waves: Vec<SubWave>,
    /// `lfoN_steps`.
    pub step_count: Option<u32>,
    /// `lfoN_stepX`.
    pub steps: Vec<(u32, Bipolar)>,
    /// `lfoN_smooth`, stated in milliseconds. The site and sfizz are both silent on its unit
    /// (sfizz does not read the opcode): the reading follows the site's `smoothccN`, which is
    /// in milliseconds.
    pub smooth: Seconds,
}

impl Default for Lfo {
    fn default() -> Self {
        Self {
            delay: Seconds::new(0.0),
            fade: Seconds::new(0.0),
            frequency: Hz::new(0.0),
            phase: 0.0,
            count: None,
            waves: Vec::new(),
            step_count: None,
            steps: Vec::new(),
            smooth: Seconds::new(0.0),
        }
    }
}

/// The LFOs of a region.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Lfos {
    /// `amplfo`.
    pub amplitude: Lfo,
    /// `pitchlfo`.
    pub pitch: Lfo,
    /// `fillfo`.
    pub filter: Lfo,
    /// `lfoN`, by number.
    pub assigned: Vec<(u32, Lfo)>,
}
