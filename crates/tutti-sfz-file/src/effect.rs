//! `<effect>` sections and the routing of the buses, declared for whoever builds the graph.
//! A setting is `None` where the text does not state it: the specification gives no defaults.

use alloc::boxed::Box;
use alloc::vec::Vec;

use tutti_units::{Db, Hz, Normalized, Seconds};

use crate::{EqualizerBand, FilterSettings, Modulation, SourceNumber, Text};

/// Where an effect sits (the values of `bus`).
///
/// A *bus* is a path that sound is sent along. Effects on it change what passes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Bus {
    /// `main`, the default: the instrument's main output.
    #[default]
    Main,
    /// `aux1` to `aux8`, by number.
    Aux(u8),
    /// `fx1` to `fx4`, the buses that regions send to with `effect1` to `effect4`.
    Fx(u8),
    /// `midi`.
    Midi,
}

/// A setting of an effect that a controller can move.
///
/// # Examples
///
/// A controller moves the reverb's level. The text states the level in percent, and the model keeps
/// it as a part of 1:
///
/// ```
/// use tutti_sfz_file::{Amount, EffectParameter, Limits, NoIncludes};
///
/// let text = b"<effect> type=fverb reverb_wet=25 reverb_wet_oncc91=50";
/// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
///
/// let reverb = &sfz.effects()[0];
/// assert_eq!(EffectParameter::ReverbWet.setting(&reverb.kind), Some(0.25));
/// assert_eq!(
///     reverb.modulations[0].amount,
///     Amount::Effect(EffectParameter::ReverbWet, 50.0),
/// );
/// # Ok::<(), tutti_sfz_file::ParseError<tutti_sfz_file::IncludeRefused>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum EffectParameter {
    /// How far the auto-panner moves the sound (`apan_depth`).
    AutoPanDepth,
    /// The level of the unchanged sound beside the auto-panner (`apan_dry`).
    AutoPanDry,
    /// How fast the auto-panner moves (`apan_freq`).
    AutoPanRate,
    /// The phase of the auto-panner (`apan_phase`).
    AutoPanPhase,
    /// The level of the auto-panned sound (`apan_wet`).
    AutoPanWet,
    /// Coarser samples for a lo-fi sound (`bitred`).
    BitReduction,
    /// A lower sample rate for a lo-fi sound (`decim`).
    Decimation,
    /// The cutoff of the echo's filter (`delay_cutoff`).
    DelayCutoff,
    /// How much the echoes lose of their high frequencies (`delay_damphi`).
    DelayDampHigh,
    /// How much the echoes lose of their low frequencies (`delay_damplo`).
    DelayDampLow,
    /// The level of the unchanged sound beside the echoes (`delay_dry`).
    DelayDry,
    /// How much of each echo goes round again (`delay_feedback`).
    DelayFeedback,
    /// The level going into the echo (`delay_input`).
    DelayInput,
    /// How fast the echo time wavers (`delay_lfofreq`).
    DelayLfoRate,
    /// How far the echo time wavers (`delay_moddepth`).
    DelayModDepth,
    /// The level of the center echo (`delay_levelc`).
    DelayLevelCenter,
    /// The level of the left echo (`delay_levell`).
    DelayLevelLeft,
    /// The level of the right echo (`delay_levelr`).
    DelayLevelRight,
    /// The position of the center echo (`delay_panc`).
    DelayPanCenter,
    /// The position of the left echo (`delay_panl`).
    DelayPanLeft,
    /// The position of the right echo (`delay_panr`).
    DelayPanRight,
    /// The resonance of the echo's filter (`delay_resonance`).
    DelayResonance,
    /// The stereo spread of the echoes (`delay_spread`).
    DelaySpread,
    /// The time of the center echo (`delay_timec`).
    DelayTimeCenter,
    /// The time of the left echo (`delay_timel`).
    DelayTimeLeft,
    /// The time of the right echo (`delay_timer`).
    DelayTimeRight,
    /// The level of the echoes (`delay_wet`).
    DelayWet,
    /// The center echo's time in musical terms (`delay_syncc`).
    DelaySyncCenter,
    /// The left echo's time in musical terms (`delay_syncl`).
    DelaySyncLeft,
    /// The right echo's time in musical terms (`delay_syncr`).
    DelaySyncRight,
    /// How strong the distortion is (`disto_depth`).
    DistortionDepth,
    /// The level of the unchanged sound beside the distortion (`disto_dry`).
    DistortionDry,
    /// The tone of the distortion (`disto_tone`).
    DistortionTone,
    /// The level of the distorted sound (`disto_wet`).
    DistortionWet,
    /// The width of the equalizer's band (`eq_bw`).
    BandWidth,
    /// The frequency of the equalizer's band (`eq_freq`).
    BandFrequency,
    /// The gain of the equalizer's band (`eq_gain`).
    BandGain,
    /// The cutoff of the filter (`filter_cutoff`).
    FilterCutoff,
    /// The resonance of the filter (`filter_resonance`).
    FilterResonance,
    /// How deep the phaser sweeps (`phaser_depth`).
    PhaserDepth,
    /// The feedback of the phaser (`phaser_feedback`).
    PhaserFeedback,
    /// How fast the phaser sweeps (`phaser_freq`).
    PhaserRate,
    /// The level of the phased sound (`phaser_wet`).
    PhaserWet,
    /// The phase of the phaser (`phaser_phase`).
    PhaserPhase,
    /// How fast the reverb loses its high frequencies (`reverb_damp`).
    ReverbDamp,
    /// The level of the unchanged sound beside the reverb (`reverb_dry`).
    ReverbDry,
    /// The level going into the reverb (`reverb_input`).
    ReverbInput,
    /// The wait before the reverb starts (`reverb_predelay`).
    ReverbPredelay,
    /// The size of the room (`reverb_size`).
    ReverbSize,
    /// The tone of the reverb (`reverb_tone`).
    ReverbTone,
    /// The level of the reverb (`reverb_wet`).
    ReverbWet,
    /// The level of the added static (`static_level`).
    StaticLevel,
    /// The level of the unchanged sound beside the convolution (`tdfir_dry`).
    ConvolutionDry,
    /// The level of the convolved sound (`tdfir_wet`).
    ConvolutionWet,
    /// The level of the string resonance (`strings_wet`).
    StringsWet,
    /// Whether the gate is open (`gate`).
    GateOpen,
    /// Whether the effect is passed by (`bypass`).
    Bypass,
}

impl EffectParameter {
    /// The parameter `name` moves, `name` being an opcode without its controller suffix.
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "apan_depth" => Self::AutoPanDepth,
            "apan_dry" => Self::AutoPanDry,
            "apan_freq" => Self::AutoPanRate,
            "apan_phase" => Self::AutoPanPhase,
            "apan_wet" => Self::AutoPanWet,
            "bitred" => Self::BitReduction,
            "decim" => Self::Decimation,
            "delay_cutoff" => Self::DelayCutoff,
            "delay_damphi" => Self::DelayDampHigh,
            "delay_damplo" => Self::DelayDampLow,
            "delay_dry" => Self::DelayDry,
            "delay_feedback" => Self::DelayFeedback,
            "delay_input" => Self::DelayInput,
            "delay_lfofreq" => Self::DelayLfoRate,
            "delay_moddepth" => Self::DelayModDepth,
            "delay_levelc" => Self::DelayLevelCenter,
            "delay_levell" => Self::DelayLevelLeft,
            "delay_levelr" => Self::DelayLevelRight,
            "delay_panc" => Self::DelayPanCenter,
            "delay_panl" => Self::DelayPanLeft,
            "delay_panr" => Self::DelayPanRight,
            "delay_resonance" => Self::DelayResonance,
            "delay_spread" => Self::DelaySpread,
            "delay_timec" => Self::DelayTimeCenter,
            "delay_timel" => Self::DelayTimeLeft,
            "delay_timer" => Self::DelayTimeRight,
            "delay_wet" => Self::DelayWet,
            "delay_syncc" => Self::DelaySyncCenter,
            "delay_syncl" => Self::DelaySyncLeft,
            "delay_syncr" => Self::DelaySyncRight,
            "disto_depth" => Self::DistortionDepth,
            "disto_dry" => Self::DistortionDry,
            "disto_tone" => Self::DistortionTone,
            "disto_wet" => Self::DistortionWet,
            "eq_bw" => Self::BandWidth,
            "eq_freq" => Self::BandFrequency,
            "eq_gain" => Self::BandGain,
            "filter_cutoff" => Self::FilterCutoff,
            "filter_resonance" => Self::FilterResonance,
            "phaser_depth" => Self::PhaserDepth,
            "phaser_feedback" => Self::PhaserFeedback,
            "phaser_freq" => Self::PhaserRate,
            "phaser_wet" => Self::PhaserWet,
            "phaser_phase" => Self::PhaserPhase,
            "reverb_damp" => Self::ReverbDamp,
            "reverb_dry" => Self::ReverbDry,
            "reverb_input" => Self::ReverbInput,
            "reverb_predelay" => Self::ReverbPredelay,
            "reverb_size" => Self::ReverbSize,
            "reverb_tone" => Self::ReverbTone,
            "reverb_wet" => Self::ReverbWet,
            "static_level" => Self::StaticLevel,
            "tdfir_dry" => Self::ConvolutionDry,
            "tdfir_wet" => Self::ConvolutionWet,
            "strings_wet" => Self::StringsWet,
            "gate" => Self::GateOpen,
            "bypass" => Self::Bypass,
            _ => return None,
        })
    }

    /// Returns the value the text gives this parameter for an effect of `kind`.
    ///
    /// The value is in the unit of the matching field: a percentage as 0 to 1, a time in seconds, a
    /// frequency in hertz, and any other number as written.
    ///
    /// Returns `None` in three cases. The text states no value. The effect has no such parameter.
    /// Or no field keeps it: `delay_syncc`, `delay_syncl`, `delay_syncr`, `phaser_phase`,
    /// `strings_wet`, `gate` and `bypass`.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_sfz_file::{EffectParameter, Limits, NoIncludes};
    ///
    /// let text = b"<effect> type=delay delay_timel=0.25 delay_feedback=40";
    /// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
    /// let delay = &sfz.effects()[0].kind;
    ///
    /// assert_eq!(EffectParameter::DelayTimeLeft.setting(delay), Some(0.25)); // seconds
    /// assert_eq!(EffectParameter::DelayFeedback.setting(delay), Some(0.4)); // 40 %
    /// assert_eq!(EffectParameter::DelayWet.setting(delay), None); // not stated
    /// assert_eq!(EffectParameter::ReverbWet.setting(delay), None); // not a delay's
    /// # Ok::<(), tutti_sfz_file::ParseError<tutti_sfz_file::IncludeRefused>>(())
    /// ```
    #[must_use]
    pub fn setting(self, kind: &EffectKind) -> Option<f64> {
        use EffectKind as K;
        let part = |x: Option<Normalized>| x.map(Normalized::get);
        let hertz = |x: Option<Hz>| x.map(Hz::get);
        let seconds = |x: Option<Seconds>| x.map(Seconds::get);
        match (self, kind) {
            (Self::AutoPanDepth, K::AutoPan(p)) => part(p.depth),
            (Self::AutoPanDry, K::AutoPan(p)) => part(p.dry),
            (Self::AutoPanRate, K::AutoPan(p)) => hertz(p.rate),
            (Self::AutoPanPhase, K::AutoPan(p)) => p.phase,
            (Self::AutoPanWet, K::AutoPan(p)) => part(p.wet),
            (Self::BitReduction, K::LoFi(p)) => p.bit_reduction,
            (Self::Decimation, K::LoFi(p)) => p.decimation,
            (Self::DelayCutoff, K::Delay(p)) => hertz(p.cutoff),
            (Self::DelayDampHigh, K::Delay(p)) => part(p.damp_high),
            (Self::DelayDampLow, K::Delay(p)) => part(p.damp_low),
            (Self::DelayDry, K::Delay(p)) => part(p.dry),
            (Self::DelayFeedback, K::Delay(p)) => part(p.feedback),
            (Self::DelayInput, K::Delay(p)) => part(p.input),
            (Self::DelayLfoRate, K::Delay(p)) => hertz(p.lfo_rate),
            (Self::DelayModDepth, K::Delay(p)) => part(p.mod_depth),
            (Self::DelayLevelCenter, K::Delay(p)) => part(p.center.level),
            (Self::DelayLevelLeft, K::Delay(p)) => part(p.left.level),
            (Self::DelayLevelRight, K::Delay(p)) => part(p.right.level),
            (Self::DelayPanCenter, K::Delay(p)) => part(p.center.pan),
            (Self::DelayPanLeft, K::Delay(p)) => part(p.left.pan),
            (Self::DelayPanRight, K::Delay(p)) => part(p.right.pan),
            (Self::DelayResonance, K::Delay(p)) => p.resonance,
            (Self::DelaySpread, K::Delay(p)) => part(p.spread),
            (Self::DelayTimeCenter, K::Delay(p)) => seconds(p.center.time),
            (Self::DelayTimeLeft, K::Delay(p)) => seconds(p.left.time),
            (Self::DelayTimeRight, K::Delay(p)) => seconds(p.right.time),
            (Self::DelayWet, K::Delay(p)) => part(p.wet),
            (Self::DistortionDepth, K::Distortion(p)) => part(p.depth),
            (Self::DistortionDry, K::Distortion(p)) => part(p.dry),
            (Self::DistortionTone, K::Distortion(p)) => part(p.tone),
            (Self::DistortionWet, K::Distortion(p)) => part(p.wet),
            (Self::BandWidth, K::Equalizer(band)) => Some(band.bandwidth.get()),
            (Self::BandFrequency, K::Equalizer(band)) => Some(band.frequency.get()),
            (Self::BandGain, K::Equalizer(band)) => Some(band.gain.get()),
            (Self::FilterCutoff, K::Filter(f)) => hertz(f.cutoff),
            (Self::FilterResonance, K::Filter(f)) => Some(f.resonance.get()),
            (Self::PhaserDepth, K::Phaser(p)) => part(p.depth),
            (Self::PhaserFeedback, K::Phaser(p)) => part(p.feedback),
            (Self::PhaserRate, K::Phaser(p)) => hertz(p.rate),
            (Self::PhaserWet, K::Phaser(p)) => part(p.wet),
            (Self::ReverbDamp, K::Reverb(p)) => part(p.damp),
            (Self::ReverbDry, K::Reverb(p)) => part(p.dry),
            (Self::ReverbInput, K::Reverb(p)) => part(p.input),
            (Self::ReverbPredelay, K::Reverb(p)) => seconds(p.predelay),
            (Self::ReverbSize, K::Reverb(p)) => part(p.size),
            (Self::ReverbTone, K::Reverb(p)) => part(p.tone),
            (Self::ReverbWet, K::Reverb(p)) => part(p.wet),
            (Self::StaticLevel, K::Static(p)) => part(p.level),
            (Self::ConvolutionDry, K::Convolution(p)) => part(p.dry),
            (Self::ConvolutionWet, K::Convolution(p)) => part(p.wet),
            _ => None,
        }
    }

    /// Returns what one unit of the opcode is in the unit of [`setting`](Self::setting).
    ///
    /// Use it on the depth of a `*_onccN` and on its `*_stepccN`, which the model keeps as written.
    /// It is 0.01 for a percentage and 1 for everything else.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_sfz_file::EffectParameter;
    ///
    /// // `reverb_wet_oncc91=50` is half of full.
    /// assert_eq!(50.0 * EffectParameter::ReverbWet.unit(), 0.5);
    /// // A frequency is in hertz already.
    /// assert_eq!(EffectParameter::FilterCutoff.unit(), 1.0);
    /// ```
    #[must_use]
    pub fn unit(self) -> f64 {
        match self {
            Self::AutoPanDepth
            | Self::AutoPanDry
            | Self::AutoPanWet
            | Self::DelayDampHigh
            | Self::DelayDampLow
            | Self::DelayDry
            | Self::DelayFeedback
            | Self::DelayInput
            | Self::DelayModDepth
            | Self::DelayLevelCenter
            | Self::DelayLevelLeft
            | Self::DelayLevelRight
            | Self::DelayPanCenter
            | Self::DelayPanLeft
            | Self::DelayPanRight
            | Self::DelaySpread
            | Self::DelayWet
            | Self::DistortionDepth
            | Self::DistortionDry
            | Self::DistortionTone
            | Self::DistortionWet
            | Self::PhaserDepth
            | Self::PhaserFeedback
            | Self::PhaserWet
            | Self::ReverbDamp
            | Self::ReverbDry
            | Self::ReverbInput
            | Self::ReverbSize
            | Self::ReverbTone
            | Self::ReverbWet
            | Self::StaticLevel
            | Self::ConvolutionDry
            | Self::ConvolutionWet
            | Self::StringsWet => 0.01,
            _ => 1.0,
        }
    }
}

/// The settings of an auto-panner (`type=apan`), which moves a sound from side to side.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct AutoPanParams {
    /// How fast it moves (`apan_freq`).
    pub rate: Option<Hz>,
    /// How far it moves (`apan_depth`).
    pub depth: Option<Normalized>,
    /// The level of the unchanged sound (`apan_dry`).
    pub dry: Option<Normalized>,
    /// The level of the panned sound (`apan_wet`).
    pub wet: Option<Normalized>,
    /// The phase in degrees (`apan_phase`).
    pub phase: Option<f64>,
    /// The shape of the movement (`apan_waveform`).
    pub waveform: Option<Text>,
}

/// The settings of a compressor (`type=comp`), which turns down loud sound.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct CompressorParams {
    /// The level above which it acts (`comp_threshold`).
    pub threshold: Option<Db>,
    /// How much it turns down (`comp_ratio`).
    pub ratio: Option<f64>,
    /// How fast it starts to act (`comp_attack`).
    pub attack: Option<Seconds>,
    /// How fast it lets go (`comp_release`).
    pub release: Option<Seconds>,
    /// The gain after it (`comp_gain`). The specification gives no unit.
    pub gain: Option<f64>,
    /// Whether both sides are turned down together (`comp_stlink`).
    pub stereo_link: Option<bool>,
}

/// One echo of a delay: left, center or right.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Tap {
    /// The time of the echo, in seconds (`delay_timel`, `delay_timec`, `delay_timer`).
    pub time: Option<Seconds>,
    /// Its level (`delay_levell`, `delay_levelc`, `delay_levelr`).
    pub level: Option<Normalized>,
    /// Its position (`delay_panl`, `delay_panc`, `delay_panr`).
    pub pan: Option<Normalized>,
}

/// The settings of a delay, or echo (`type=delay`).
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct DelayParams {
    /// `delay_mode`.
    pub mode: Option<Text>,
    /// The level going in (`delay_input`).
    pub input: Option<Normalized>,
    /// The level of the unchanged sound (`delay_dry`).
    pub dry: Option<Normalized>,
    /// The level of the echoes (`delay_wet`).
    pub wet: Option<Normalized>,
    /// How much of each echo goes round again (`delay_feedback`).
    pub feedback: Option<Normalized>,
    /// The left echo.
    pub left: Tap,
    /// The center echo.
    pub center: Tap,
    /// The right echo.
    pub right: Tap,
    /// `delay_time_tap`.
    pub time_tap: Option<Text>,
    /// The stereo spread (`delay_spread`).
    pub spread: Option<Normalized>,
    /// The loss of low frequencies (`delay_damplo`).
    pub damp_low: Option<Normalized>,
    /// The loss of high frequencies (`delay_damphi`).
    pub damp_high: Option<Normalized>,
    /// The kind of filter on the echoes (`delay_filter`).
    pub filter: Option<Text>,
    /// The cutoff of that filter (`delay_cutoff`).
    pub cutoff: Option<Hz>,
    /// The resonance of that filter (`delay_resonance`).
    pub resonance: Option<f64>,
    /// How fast the echo time wavers (`delay_lfofreq`).
    pub lfo_rate: Option<Hz>,
    /// How far the echo time wavers (`delay_moddepth`).
    pub mod_depth: Option<Normalized>,
}

/// The settings of a distortion (`type=disto`).
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct DistortionParams {
    /// How strong it is (`disto_depth`).
    pub depth: Option<Normalized>,
    /// Its tone (`disto_tone`).
    pub tone: Option<Normalized>,
    /// How many times it is applied one after another (`disto_stages`).
    pub stages: Option<u32>,
    /// The level of the unchanged sound (`disto_dry`).
    pub dry: Option<Normalized>,
    /// The level of the distorted sound (`disto_wet`).
    pub wet: Option<Normalized>,
}

/// The settings of a reverb (`type=fverb`), the ringing of a room.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct ReverbParams {
    /// A named kind of reverb (`reverb_type`).
    pub preset: Option<Text>,
    /// The size of the room (`reverb_size`).
    pub size: Option<Normalized>,
    /// The loss of high frequencies (`reverb_damp`).
    pub damp: Option<Normalized>,
    /// Its tone (`reverb_tone`).
    pub tone: Option<Normalized>,
    /// The wait before it starts (`reverb_predelay`).
    pub predelay: Option<Seconds>,
    /// The level going in (`reverb_input`).
    pub input: Option<Normalized>,
    /// The level of the unchanged sound (`reverb_dry`).
    pub dry: Option<Normalized>,
    /// The level of the reverb (`reverb_wet`).
    pub wet: Option<Normalized>,
}

/// The settings of a gate (`type=gate`), which silences quiet sound.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct GateParams {
    /// The level below which it closes (`gate_threshold`).
    pub threshold: Option<Db>,
    /// How fast it opens (`gate_attack`).
    pub attack: Option<Seconds>,
    /// How fast it closes (`gate_release`).
    pub release: Option<Seconds>,
    /// Whether both sides open and close together (`gate_stlink`).
    pub stereo_link: Option<bool>,
}

/// The settings of a lo-fi effect (`type=lofi`), which makes sound coarser.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct LoFiParams {
    /// Coarser samples, in percent (`bitred`).
    pub bit_reduction: Option<f64>,
    /// A lower sample rate, in percent (`decim`).
    pub decimation: Option<f64>,
}

/// The settings of a phaser (`type=phaser`), which sweeps notches through the sound.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct PhaserParams {
    /// How fast it sweeps (`phaser_freq`).
    pub rate: Option<Hz>,
    /// How deep it sweeps (`phaser_depth`).
    pub depth: Option<Normalized>,
    /// Its feedback (`phaser_feedback`).
    pub feedback: Option<Normalized>,
    /// The number of its stages (`phaser_stages`).
    pub stages: Option<u32>,
    /// The shape of the sweep (`phaser_waveform`).
    pub waveform: Option<Text>,
    /// The level of the phased sound (`phaser_wet`).
    pub wet: Option<Normalized>,
}

/// The settings of added static and crackle (`type=static`).
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct StaticParams {
    /// Its level (`static_level`).
    pub level: Option<Normalized>,
    /// Its tone (`static_tone`).
    pub tone: Option<Normalized>,
    /// Its filter (`static_filter`).
    pub filter: Option<Text>,
    /// `static_stereo`.
    pub stereo: Option<Text>,
    /// The level of the repeating crackle (`static_cyclic_level`).
    pub cyclic_level: Option<Normalized>,
    /// The time between its repeats (`static_cyclic_time`).
    pub cyclic_time: Option<Seconds>,
    /// The level of the crackle at random times (`static_random_level`).
    pub random_level: Option<Normalized>,
    /// The shortest time between those (`static_random_mintime`).
    pub random_min: Option<Seconds>,
    /// The longest time between those (`static_random_maxtime`).
    pub random_max: Option<Seconds>,
}

/// The settings of string resonance (`type=strings`).
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct StringsParams {
    /// The number of strings (`strings_number`).
    pub number: Option<u32>,
}

/// The settings of a convolution (`type=tdfir`), which gives a sound the response of a recorded
/// room or cabinet.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct ConvolutionParams {
    /// The file of the recorded response (`tdfir_impulse`).
    pub impulse: Option<Text>,
    /// Its gain (`tdfir_gain`). The specification gives no unit.
    pub gain: Option<f64>,
    /// The level of the unchanged sound (`tdfir_dry`).
    pub dry: Option<Normalized>,
    /// The level of the convolved sound (`tdfir_wet`).
    pub wet: Option<Normalized>,
}

/// What an effect is (the values of `type`), with its settings.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub enum EffectKind {
    /// No `type` is stated.
    #[default]
    Unstated,
    /// `apan`: an auto-panner.
    AutoPan(AutoPanParams),
    /// `comp`: a compressor.
    Compressor(CompressorParams),
    /// `delay`: an echo.
    Delay(Box<DelayParams>),
    /// `disto`: a distortion.
    Distortion(DistortionParams),
    /// `eq`: one equalizer band.
    Equalizer(EqualizerBand),
    /// `filter`: a filter.
    Filter(FilterSettings),
    /// `fverb`: a reverb.
    Reverb(ReverbParams),
    /// `gate`: a gate.
    Gate(GateParams),
    /// `limiter`: a limiter, which keeps the level under a ceiling.
    Limiter,
    /// `lofi`: a lo-fi effect.
    LoFi(LoFiParams),
    /// `mverb`, which the specification leaves undocumented.
    ModernReverb,
    /// `phaser`: a phaser.
    Phaser(PhaserParams),
    /// `static`: static and crackle.
    Static(StaticParams),
    /// `strings`: string resonance.
    Strings(StringsParams),
    /// `tdfir`: a convolution.
    Convolution(ConvolutionParams),
    /// Any other name, such as `com.mda.Leslie`: an effect of one player or maker.
    Vendor(Text),
}

/// One `<effect>` section: an effect on one of the buses.
///
/// The crate only reads these. Running the effect is the job of whoever plays the instrument. A
/// setting is `None` where the text does not state it, because the specification gives no defaults.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Effect {
    /// Where it sits (`bus`).
    pub bus: Bus,
    /// What it is, with its settings (`type`).
    pub kind: EffectKind,
    /// Its place in the order of effects (`dsp_order`).
    pub dsp_order: Option<u16>,
    /// The controller of the effect's first parameter (`param_offset`).
    pub param_offset: Option<SourceNumber>,
    /// `internal`.
    pub internal: Option<bool>,
    /// `vendor_specific`.
    pub vendor_specific: Option<Text>,
    /// The controllers that move its settings (`*_onccN`, and `bypass_onccN`).
    pub modulations: Vec<Modulation>,
}

/// How much of each bus reaches the output (`assets/img/effect/routing.svg`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Routing {
    /// How much of the unsent sound reaches the main output (`directtomain`).
    pub direct_to_main: Normalized,
    /// The same for buses `fx1` to `fx4` (`fx1tomain` to `fx4tomain`).
    pub to_main: [Normalized; 4],
    /// How much of each of those buses goes to the mix (`fx1tomix` to `fx4tomix`).
    pub to_mix: [Normalized; 4],
}

impl Default for Routing {
    fn default() -> Self {
        Self {
            direct_to_main: Normalized::MAX,
            to_main: [Normalized::MIN; 4],
            to_mix: [Normalized::MIN; 4],
        }
    }
}
