//! The sources that move a target, the envelopes and the LFOs.

use alloc::vec::Vec;

use tutti_midi1::control_change::ControllerNumber;
use tutti_units::{Beat, Bipolar, Cents, Db, FrameOffset, Hz, Normalized, Octaves, Seconds};

use crate::EffectParameter;

/// The number of a source of modulation.
///
/// A *modulation* is a setting that moves while you play. Its source is often a MIDI controller,
/// numbered 0 to 127. Higher numbers name further sources (`extensions/midi_ccs`), or knobs the
/// instrument makes up.
///
/// With the `serde` feature it is saved as its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct SourceNumber(u16);

impl SourceNumber {
    /// The pitch wheel, source 128 (`extensions/midi_ccs`).
    pub const PITCH_WHEEL: Self = Self(128);

    /// Channel pressure, source 129 (`extensions/midi_ccs`).
    pub const CHANNEL_PRESSURE: Self = Self(129);

    /// Creates the source numbered `n`.
    ///
    /// # Examples
    ///
    /// The sustain pedal is controller 64:
    ///
    /// ```
    /// use tutti_sfz_file::SourceNumber;
    ///
    /// assert_eq!(SourceNumber::new(64).get(), 64);
    /// ```
    pub const fn new(n: u16) -> Self {
        Self(n)
    }

    /// Returns the number.
    ///
    /// See [`SourceNumber::new`](Self::new) for an example.
    pub const fn get(self) -> u16 {
        self.0
    }
}

/// The source of a controller, which has its number.
///
/// # Examples
///
/// ```
/// use tutti_sfz_file::SourceNumber;
/// use tutti_sfz_file::tutti_midi1::control_change::ControllerNumber;
///
/// let pedal = SourceNumber::from(ControllerNumber::DAMPER_PEDAL);
/// assert_eq!(pedal.get(), 64);
/// ```
impl From<ControllerNumber> for SourceNumber {
    fn from(controller: ControllerNumber) -> Self {
        Self(u16::from(controller.get()))
    }
}

/// The number of a curve, from 0 to 254 (`headers/curve`).
///
/// A *curve* turns a controller's position into an amount. Curves 0 to 6 are built in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CurveIndex(u8);

impl CurveIndex {
    /// Creates the number `n`, or returns `None` above 254.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_sfz_file::CurveIndex;
    ///
    /// assert_eq!(CurveIndex::new(7).map(CurveIndex::get), Some(7));
    /// assert_eq!(CurveIndex::new(255), None);
    /// ```
    pub const fn new(n: u8) -> Option<Self> {
        if n <= 254 { Some(Self(n)) } else { None }
    }

    /// Returns the number.
    ///
    /// See [`CurveIndex::new`](Self::new) for an example.
    pub const fn get(self) -> u8 {
        self.0
    }
}

/// Which of the two filters is meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FilterSlot {
    /// The filter of `cutoff`, `resonance` and `fil_*`.
    First,
    /// The filter of `cutoff2`, `resonance2` and `fil2_*`.
    Second,
}

/// Which envelope is meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum EnvelopeId {
    /// `ampeg_*`: the envelope of the level.
    Amplitude,
    /// `pitcheg_*`: the envelope of the pitch.
    Pitch,
    /// `fileg_*`: the envelope of the filter's cutoff.
    Filter,
    /// `egN_*`: a free envelope of points, by its number N.
    Flex(u32),
}

/// Which LFO (slow repeating wave) is meant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum LfoId {
    /// `amplfo_*`: the LFO of the level.
    Amplitude,
    /// `pitchlfo_*`: the LFO of the pitch.
    Pitch,
    /// `fillfo_*`: the LFO of the filter's cutoff.
    Filter,
    /// `lfoN_*`: a free LFO, by its number N.
    Assigned(u32),
}

/// Where the value that moves a setting comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Source {
    /// A controller, by its number.
    Controller(SourceNumber),
    /// How hard the note was struck.
    Velocity,
    /// The channel pressure (aftertouch).
    ChannelPressure,
    /// The pressure on the note's own key.
    PolyPressure,
    /// A number drawn when the note starts, from 0 to the depth.
    Random,
    /// A `varNN` value, by NN.
    Variable(u32),
    /// An envelope.
    Envelope(EnvelopeId),
    /// An LFO.
    Lfo(LfoId),
}

/// What can change how strongly an envelope, an LFO or a variable acts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum DepthSource {
    /// A controller.
    Controller(SourceNumber),
    /// The note's velocity.
    Velocity,
    /// The channel pressure.
    ChannelPressure,
    /// The pressure on the note's own key.
    PolyPressure,
}

/// How a source's value joins the setting it moves.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Combine {
    /// It is added.
    #[default]
    Add,
    /// It is multiplied with the setting.
    Multiply,
}

/// How far a source moves a frequency, in the unit the `mode` opcode gives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FrequencyDepth {
    /// In cents, hundredths of a semitone.
    Cents(Cents),
    /// In hertz.
    Hertz(Hz),
}

/// A setting of an envelope that a source moves, with how far.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum EnvelopeField {
    /// The wait before the envelope starts.
    Delay(Seconds),
    /// The level the attack starts from.
    Start(Bipolar),
    /// The time of the attack, the rise to full.
    Attack(Seconds),
    /// The time spent at full.
    Hold(Seconds),
    /// The time of the fall to the sustain level.
    Decay(Seconds),
    /// The level the envelope rests at until the key is released.
    Sustain(Bipolar),
    /// The time of the fall after the key comes up.
    Release(Seconds),
    /// The time of point N of a free envelope (`egN_timeX`).
    Time(u32, Seconds),
    /// The level of point N of a free envelope (`egN_levelX`).
    Level(u32, Bipolar),
}

/// A setting of an LFO that a source moves, with how far.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum LfoField {
    /// The wait before it starts.
    Delay(Seconds),
    /// The time it takes to reach full strength.
    Fade(Seconds),
    /// How many cycles it makes a second.
    Frequency(Hz),
    /// Where in the cycle it starts, in cycles.
    Phase(f64),
    /// The number of the wave's shape.
    Wave(f64),
    /// The level of step N.
    Step(u32, Bipolar),
    /// How long it takes to move between values.
    Smooth(Seconds),
    /// How strongly the LFO acts, in percent (`lfoN_depth_lfoX`).
    Depth(f64),
    /// An amount added to that strength (`lfoN_depthadd_lfoX`).
    DepthAdd(f64),
}

/// A setting that a source moves, and how far at the source's full value.
///
/// The unit is that of the setting. A percentage in the text is a part of 1 here.
///
/// # Examples
///
/// `volume_oncc11=-12` lowers the level by 12 dB as controller 11 goes up:
///
/// ```
/// use tutti_sfz_file::{Amount, Limits, NoIncludes, Source, SourceNumber};
/// use tutti_units::Db;
///
/// let text = b"<region> sample=a.wav volume_oncc11=-12";
/// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
///
/// let modulation = &sfz.regions()[0].modulations[0];
/// assert_eq!(modulation.source, Source::Controller(SourceNumber::new(11)));
/// assert_eq!(modulation.amount, Amount::Volume(Db::new(-12.0)));
/// # Ok::<(), tutti_sfz_file::ParseError<tutti_sfz_file::IncludeRefused>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Amount {
    /// The level in decibels (`volume`).
    Volume(Db),
    /// The level as a part (`amplitude`).
    Amplitude(Bipolar),
    /// The position between left and right (`pan`).
    Pan(Bipolar),
    /// The stereo width (`width`).
    Width(Bipolar),
    /// The stereo position (`position`).
    Position(Bipolar),
    /// How much velocity affects the level (`amp_veltrack`).
    VelocityTracking(Bipolar),
    /// The pitch (`tune`, `pitch`).
    Pitch(Cents),
    /// The wait before the start, in seconds (`delay`).
    Delay(Seconds),
    /// The wait in beats (`delay_beats`).
    DelayBeats(Beat),
    /// The wait in frames of the output (`delay_samples`).
    DelayFrames(FrameOffset),
    /// The frame the recording starts from (`offset`).
    Offset(FrameOffset),
    /// The start of the loop (`loop_startccN`).
    LoopStart(FrameOffset),
    /// The length of the loop (`loop_lengthccN`).
    LoopLength(FrameOffset),
    /// A filter's cutoff frequency (`cutoff`, `cutoff2`).
    Cutoff(FilterSlot, FrequencyDepth),
    /// A filter's resonance (`resonance`, `resonance2`).
    Resonance(FilterSlot, Db),
    /// A filter's gain (`fil_gain`, `fil2_gain`).
    FilterGain(FilterSlot, Db),
    /// The frequency of equalizer band N (`eqN_freq`).
    BandFrequency(u32, FrequencyDepth),
    /// The width of band N (`eqN_bw`).
    BandWidth(u32, Octaves),
    /// The gain of band N (`eqN_gain`).
    BandGain(u32, Db),
    /// The level of the noise (`noise_level`).
    NoiseLevel(Db),
    /// `noise_step`.
    NoiseStep(f64),
    /// `noise_tone`.
    NoiseTone(f64),
    /// Coarser samples for a lo-fi sound, in percent (`bitred`).
    BitReduction(f64),
    /// A lower sample rate for a lo-fi sound, in percent (`decim`).
    Decimation(f64),
    /// The part of the waveform folded upward, in percent (`rectify`).
    Rectify(f64),
    /// `ringmod`.
    RingModulation(f64),
    /// `drive`.
    Drive(f64),
    /// `driveshape`.
    DriveShape(f64),
    /// The detuning of the oscillators (`oscillator_detune`).
    OscillatorDetune(Cents),
    /// The strength of one oscillator on the other, in percent (`oscillator_mod_depth`).
    OscillatorModDepth(f64),
    /// `sample_dyn_paramN`, by its number N.
    SampleParameter(u32, f64),
    /// A setting of an envelope.
    Envelope(EnvelopeId, EnvelopeField),
    /// A setting of an LFO.
    Lfo(LfoId, LfoField),
    /// A parameter of an effect.
    Effect(EffectParameter, f64),
}

/// A source that changes how strongly a [`Modulation`] acts.
///
/// The strength in force is the modulation's own, plus each `add` times the value of its source
/// through its curve.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct DepthModulation {
    /// The source.
    pub source: DepthSource,
    /// The amount added at the source's full value, to the same setting.
    pub add: Amount,
    /// The curve the source's value goes through. `None` where none is named, which is curve 0.
    pub curve: Option<CurveIndex>,
    /// How slowly it follows the source (`smooth_ccN`).
    pub smooth: Seconds,
    /// The size of the steps it moves in, in the setting's unit (`step_ccN`).
    pub step: Option<f64>,
}

/// One source moving one setting.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Modulation {
    /// The source.
    pub source: Source,
    /// The setting it moves, and how far.
    pub amount: Amount,
    /// The curve the source's value goes through. `None` where none is named, which is curve 0.
    pub curve: Option<CurveIndex>,
    /// How slowly it follows the source.
    pub smooth: Seconds,
    /// The size of the steps it moves in, in the setting's unit.
    pub step: Option<f64>,
    /// Whether it is added to the setting or multiplies it.
    pub combine: Combine,
    /// The sources that change its strength, for an envelope, an LFO or a variable.
    pub depth: Vec<DepthModulation>,
}

/// One controller of a `varNN` value.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct VariableSource {
    /// The controller.
    pub number: SourceNumber,
    /// Its share (`varNN_onccX`).
    pub amount: Normalized,
    /// The curve its position goes through (`varNN_curveccX`).
    pub curve: Option<CurveIndex>,
}

/// A `varNN`: several controllers added or multiplied into one source.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Variable {
    /// The number NN.
    pub number: u32,
    /// Whether the controllers are added or multiplied (`varNN_mod`).
    pub combine: Combine,
    /// The controllers.
    pub sources: Vec<VariableSource>,
}

/// The settings of `ampeg`, `pitcheg` or `fileg`.
///
/// An *envelope* is a shape in time that starts with a note: a wait, a rise (the *attack*), a time
/// at full (the *hold*), a fall (the *decay*) to the *sustain* level, and after the key comes up
/// the *release*.
///
/// # Examples
///
/// ```
/// use tutti_sfz_file::{Limits, NoIncludes};
///
/// let text = b"<region> sample=pad.wav ampeg_attack=2 ampeg_release=0.5";
/// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
///
/// let envelope = &sfz.regions()[0].envelopes.amplitude;
/// assert_eq!(envelope.attack.get(), 2.0);
/// assert_eq!(envelope.sustain.get(), 1.0); // the default: full level
/// assert_eq!(envelope.release.get(), 0.5);
/// # Ok::<(), tutti_sfz_file::ParseError<tutti_sfz_file::IncludeRefused>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Envelope {
    /// The wait before the attack (`_delay`).
    pub delay: Seconds,
    /// The level the attack starts from (`_start`).
    pub start: Normalized,
    /// The time of the attack (`_attack`).
    pub attack: Seconds,
    /// The time at full level (`_hold`).
    pub hold: Seconds,
    /// The time of the decay (`_decay`).
    pub decay: Seconds,
    /// The level the envelope rests at until the key is released (`_sustain`).
    pub sustain: Normalized,
    /// The time of the release (`_release`).
    pub release: Seconds,
    /// How curved the attack is (`_attack_shape`).
    pub attack_shape: f64,
    /// How curved the decay is (`_decay_shape`).
    pub decay_shape: f64,
    /// How curved the release is (`_release_shape`).
    pub release_shape: f64,
    /// `_decay_zero`: how the shape of the decay is measured between its two levels.
    pub decay_zero: bool,
    /// `_release_zero`: the same for the release.
    pub release_zero: bool,
    /// Whether controllers change the times and levels while the note sounds (`_dynamic`).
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

/// One point of a free envelope (`egN`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct EnvelopePoint {
    /// The number X of the point.
    pub number: u32,
    /// The time from the point before (`egN_timeX`).
    pub time: Seconds,
    /// The level at the point (`egN_levelX`).
    pub level: Bipolar,
    /// How curved the way to this point is (`egN_shapeX`), where stated. It takes the place of
    /// `curve`.
    pub shape: Option<f64>,
    /// The curve the way to this point follows, where no shape is stated (`egN_curveX`).
    pub curve: Option<CurveIndex>,
}

/// A free envelope, `egN`: any number of points, and what it does at them.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FlexEnvelope {
    /// The number N.
    pub number: u32,
    /// Its points, in order of their number.
    pub points: Vec<EnvelopePoint>,
    /// The number of points the text states (`egN_points`).
    pub count: Option<u32>,
    /// The point it stays at while the key is down (`egN_sustain`).
    pub sustain: Option<u32>,
    /// The point it goes back to in a loop (`egN_loop`).
    pub loop_to: Option<u32>,
    /// How many times it loops (`egN_loop_count`).
    pub loop_count: Option<u32>,
    /// Whether controllers change it while the note sounds (`egN_dynamic`).
    pub dynamic: bool,
    /// Whether it takes the place of `ampeg` (`egN_ampeg`).
    pub amplitude: bool,
}

/// The envelopes of a region.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Envelopes {
    /// The envelope of the level (`ampeg`).
    pub amplitude: Envelope,
    /// The envelope of the pitch (`pitcheg`).
    pub pitch: Envelope,
    /// The envelope of the filter (`fileg`).
    pub filter: Envelope,
    /// The free envelopes (`egN`), in order of their number.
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

/// One wave of an LFO, which may add several together (`lfoN_waveX`, `_offsetX`, `_ratioX`,
/// `_scaleX`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SubWave {
    /// The number X. 1 is the LFO's own wave.
    pub number: u32,
    /// The number of its shape (`opcodes/lfoN_wave`).
    pub wave: i32,
    /// Added to the wave's value.
    pub offset: f64,
    /// Multiplies the LFO's frequency.
    pub ratio: f64,
    /// Multiplies the wave's value.
    pub scale: f64,
}

/// The settings of one LFO, a slow repeating wave.
///
/// What it moves is in [`Region::modulations`](crate::Region).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Lfo {
    /// The wait before it starts.
    pub delay: Seconds,
    /// The time it takes to reach full strength.
    pub fade: Seconds,
    /// The cycles it makes a second.
    pub frequency: Hz,
    /// Where in the cycle it starts, in cycles (`lfoN_phase`).
    pub phase: f64,
    /// How many cycles it makes before it stops (`lfoN_count`).
    pub count: Option<u32>,
    /// Its waves. Empty is wave 1.
    pub waves: Vec<SubWave>,
    /// The number of steps (`lfoN_steps`).
    pub step_count: Option<u32>,
    /// The level of each step the text states, with its number (`lfoN_stepX`).
    pub steps: Vec<(u32, Bipolar)>,
    /// How long it takes to move between values (`lfoN_smooth`).
    ///
    /// The text states it in milliseconds. The specification's site and sfizz give no unit (sfizz
    /// does not read the opcode), so the reading follows the site's `smoothccN`, which is in
    /// milliseconds.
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
    /// The LFO of the level (`amplfo`).
    pub amplitude: Lfo,
    /// The LFO of the pitch (`pitchlfo`), as in vibrato.
    pub pitch: Lfo,
    /// The LFO of the filter (`fillfo`).
    pub filter: Lfo,
    /// The free LFOs (`lfoN`), each with its number N.
    pub assigned: Vec<(u32, Lfo)>,
}
