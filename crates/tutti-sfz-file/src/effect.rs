//! `<effect>` sections and the routing of the buses, declared for whoever builds the graph.
//! A setting is `None` where the text does not state it: the specification gives no defaults.

use alloc::boxed::Box;
use alloc::vec::Vec;

use tutti_units::{Db, Hz, Normalized, Seconds};

use crate::{EqualizerBand, FilterSettings, Modulation, SourceNumber, Text};

/// Where an effect sits (`bus`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Bus {
    /// `main`.
    #[default]
    Main,
    /// `aux1`..`aux8`.
    Aux(u8),
    /// `fx1`..`fx4`.
    Fx(u8),
    /// `midi`.
    Midi,
}

/// A parameter of an effect that a controller moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum EffectParameter {
    /// `apan_depth`.
    AutoPanDepth,
    /// `apan_dry`.
    AutoPanDry,
    /// `apan_freq`.
    AutoPanRate,
    /// `apan_phase`.
    AutoPanPhase,
    /// `apan_wet`.
    AutoPanWet,
    /// `bitred`.
    BitReduction,
    /// `decim`.
    Decimation,
    /// `delay_cutoff`.
    DelayCutoff,
    /// `delay_damphi`.
    DelayDampHigh,
    /// `delay_damplo`.
    DelayDampLow,
    /// `delay_dry`.
    DelayDry,
    /// `delay_feedback`.
    DelayFeedback,
    /// `delay_input`.
    DelayInput,
    /// `delay_lfofreq`.
    DelayLfoRate,
    /// `delay_moddepth`.
    DelayModDepth,
    /// `delay_levelc`.
    DelayLevelCenter,
    /// `delay_levell`.
    DelayLevelLeft,
    /// `delay_levelr`.
    DelayLevelRight,
    /// `delay_panc`.
    DelayPanCenter,
    /// `delay_panl`.
    DelayPanLeft,
    /// `delay_panr`.
    DelayPanRight,
    /// `delay_resonance`.
    DelayResonance,
    /// `delay_spread`.
    DelaySpread,
    /// `delay_timec`.
    DelayTimeCenter,
    /// `delay_timel`.
    DelayTimeLeft,
    /// `delay_timer`.
    DelayTimeRight,
    /// `delay_wet`.
    DelayWet,
    /// `delay_syncc`.
    DelaySyncCenter,
    /// `delay_syncl`.
    DelaySyncLeft,
    /// `delay_syncr`.
    DelaySyncRight,
    /// `disto_depth`.
    DistortionDepth,
    /// `disto_dry`.
    DistortionDry,
    /// `disto_tone`.
    DistortionTone,
    /// `disto_wet`.
    DistortionWet,
    /// `eq_bw`.
    BandWidth,
    /// `eq_freq`.
    BandFrequency,
    /// `eq_gain`.
    BandGain,
    /// `filter_cutoff`.
    FilterCutoff,
    /// `filter_resonance`.
    FilterResonance,
    /// `phaser_depth`.
    PhaserDepth,
    /// `phaser_feedback`.
    PhaserFeedback,
    /// `phaser_freq`.
    PhaserRate,
    /// `phaser_wet`.
    PhaserWet,
    /// `phaser_phase`.
    PhaserPhase,
    /// `reverb_damp`.
    ReverbDamp,
    /// `reverb_dry`.
    ReverbDry,
    /// `reverb_input`.
    ReverbInput,
    /// `reverb_predelay`.
    ReverbPredelay,
    /// `reverb_size`.
    ReverbSize,
    /// `reverb_tone`.
    ReverbTone,
    /// `reverb_wet`.
    ReverbWet,
    /// `static_level`.
    StaticLevel,
    /// `tdfir_dry`.
    ConvolutionDry,
    /// `tdfir_wet`.
    ConvolutionWet,
    /// `strings_wet`.
    StringsWet,
    /// `gate`.
    GateOpen,
    /// `bypass`.
    Bypass,
}

impl EffectParameter {
    /// The parameter `name` moves, `name` being an opcode without its controller suffix.
    pub(crate) fn of(name: &str) -> Option<Self> {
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

    /// This parameter as the text states it in `kind`, in the unit of the setting's field: a
    /// percentage 0 to 1, a time in seconds, a frequency in hertz, any other number as it is.
    /// `None` where the text states none, where `kind` has no such parameter and where no
    /// field holds it (`delay_syncl` and its kin, `phaser_phase`, `strings_wet`, `gate`,
    /// `bypass`).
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

    /// What one of the opcode's units is in the unit of [`setting`](Self::setting), for the
    /// depth of a `*_onccN` and its `*_stepccN`: a hundredth for a percentage, else 1.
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

/// `apan`.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct AutoPanParams {
    /// `apan_freq`.
    pub rate: Option<Hz>,
    /// `apan_depth`.
    pub depth: Option<Normalized>,
    /// `apan_dry`.
    pub dry: Option<Normalized>,
    /// `apan_wet`.
    pub wet: Option<Normalized>,
    /// `apan_phase`, in degrees.
    pub phase: Option<f64>,
    /// `apan_waveform`.
    pub waveform: Option<Text>,
}

/// `comp`.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct CompressorParams {
    /// `comp_threshold`.
    pub threshold: Option<Db>,
    /// `comp_ratio`.
    pub ratio: Option<f64>,
    /// `comp_attack`.
    pub attack: Option<Seconds>,
    /// `comp_release`.
    pub release: Option<Seconds>,
    /// `comp_gain`; the specification gives no unit.
    pub gain: Option<f64>,
    /// `comp_stlink`.
    pub stereo_link: Option<bool>,
}

/// One tap of the delay.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Tap {
    /// `delay_timel` and its kin, in seconds.
    pub time: Option<Seconds>,
    /// `delay_levell` and its kin.
    pub level: Option<Normalized>,
    /// `delay_panl` and its kin.
    pub pan: Option<Normalized>,
}

/// `delay`.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct DelayParams {
    /// `delay_mode`.
    pub mode: Option<Text>,
    /// `delay_input`.
    pub input: Option<Normalized>,
    /// `delay_dry`.
    pub dry: Option<Normalized>,
    /// `delay_wet`.
    pub wet: Option<Normalized>,
    /// `delay_feedback`.
    pub feedback: Option<Normalized>,
    /// The left tap.
    pub left: Tap,
    /// The centre tap.
    pub center: Tap,
    /// The right tap.
    pub right: Tap,
    /// `delay_time_tap`.
    pub time_tap: Option<Text>,
    /// `delay_spread`.
    pub spread: Option<Normalized>,
    /// `delay_damplo`.
    pub damp_low: Option<Normalized>,
    /// `delay_damphi`.
    pub damp_high: Option<Normalized>,
    /// `delay_filter`.
    pub filter: Option<Text>,
    /// `delay_cutoff`.
    pub cutoff: Option<Hz>,
    /// `delay_resonance`.
    pub resonance: Option<f64>,
    /// `delay_lfofreq`.
    pub lfo_rate: Option<Hz>,
    /// `delay_moddepth`.
    pub mod_depth: Option<Normalized>,
}

/// `disto`.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct DistortionParams {
    /// `disto_depth`.
    pub depth: Option<Normalized>,
    /// `disto_tone`.
    pub tone: Option<Normalized>,
    /// `disto_stages`.
    pub stages: Option<u32>,
    /// `disto_dry`.
    pub dry: Option<Normalized>,
    /// `disto_wet`.
    pub wet: Option<Normalized>,
}

/// `fverb`.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct ReverbParams {
    /// `reverb_type`.
    pub preset: Option<Text>,
    /// `reverb_size`.
    pub size: Option<Normalized>,
    /// `reverb_damp`.
    pub damp: Option<Normalized>,
    /// `reverb_tone`.
    pub tone: Option<Normalized>,
    /// `reverb_predelay`.
    pub predelay: Option<Seconds>,
    /// `reverb_input`.
    pub input: Option<Normalized>,
    /// `reverb_dry`.
    pub dry: Option<Normalized>,
    /// `reverb_wet`.
    pub wet: Option<Normalized>,
}

/// `gate`.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct GateParams {
    /// `gate_threshold`.
    pub threshold: Option<Db>,
    /// `gate_attack`.
    pub attack: Option<Seconds>,
    /// `gate_release`.
    pub release: Option<Seconds>,
    /// `gate_stlink`.
    pub stereo_link: Option<bool>,
}

/// `lofi`.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct LoFiParams {
    /// `bitred`, in percent.
    pub bit_reduction: Option<f64>,
    /// `decim`, in percent.
    pub decimation: Option<f64>,
}

/// `phaser`.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct PhaserParams {
    /// `phaser_freq`.
    pub rate: Option<Hz>,
    /// `phaser_depth`.
    pub depth: Option<Normalized>,
    /// `phaser_feedback`.
    pub feedback: Option<Normalized>,
    /// `phaser_stages`.
    pub stages: Option<u32>,
    /// `phaser_waveform`.
    pub waveform: Option<Text>,
    /// `phaser_wet`.
    pub wet: Option<Normalized>,
}

/// `static`.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct StaticParams {
    /// `static_level`.
    pub level: Option<Normalized>,
    /// `static_tone`.
    pub tone: Option<Normalized>,
    /// `static_filter`.
    pub filter: Option<Text>,
    /// `static_stereo`.
    pub stereo: Option<Text>,
    /// `static_cyclic_level`.
    pub cyclic_level: Option<Normalized>,
    /// `static_cyclic_time`.
    pub cyclic_time: Option<Seconds>,
    /// `static_random_level`.
    pub random_level: Option<Normalized>,
    /// `static_random_mintime`.
    pub random_min: Option<Seconds>,
    /// `static_random_maxtime`.
    pub random_max: Option<Seconds>,
}

/// `strings`.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct StringsParams {
    /// `strings_number`.
    pub number: Option<u32>,
}

/// `tdfir`.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct ConvolutionParams {
    /// `tdfir_impulse`.
    pub impulse: Option<Text>,
    /// `tdfir_gain`; the specification gives no unit.
    pub gain: Option<f64>,
    /// `tdfir_dry`.
    pub dry: Option<Normalized>,
    /// `tdfir_wet`.
    pub wet: Option<Normalized>,
}

/// What an effect is (`type`).
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub enum EffectKind {
    /// No `type` is stated.
    #[default]
    Unstated,
    /// `apan`.
    AutoPan(AutoPanParams),
    /// `comp`.
    Compressor(CompressorParams),
    /// `delay`.
    Delay(Box<DelayParams>),
    /// `disto`.
    Distortion(DistortionParams),
    /// `eq`.
    Equalizer(EqualizerBand),
    /// `filter`.
    Filter(FilterSettings),
    /// `fverb`.
    Reverb(ReverbParams),
    /// `gate`.
    Gate(GateParams),
    /// `limiter`.
    Limiter,
    /// `lofi`.
    LoFi(LoFiParams),
    /// `mverb`, which the specification leaves undocumented.
    ModernReverb,
    /// `phaser`.
    Phaser(PhaserParams),
    /// `static`.
    Static(StaticParams),
    /// `strings`.
    Strings(StringsParams),
    /// `tdfir`.
    Convolution(ConvolutionParams),
    /// Another name, such as `com.mda.Leslie`.
    Vendor(Text),
}

/// One `<effect>`.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Effect {
    /// `bus`.
    pub bus: Bus,
    /// `type` and its settings.
    pub kind: EffectKind,
    /// `dsp_order`.
    pub dsp_order: Option<u16>,
    /// `param_offset`: the controller of the effect's first parameter.
    pub param_offset: Option<SourceNumber>,
    /// `internal`.
    pub internal: Option<bool>,
    /// `vendor_specific`.
    pub vendor_specific: Option<Text>,
    /// The `*_onccN` of its parameters, and `bypass_onccN`.
    pub modulations: Vec<Modulation>,
}

/// The levels of the buses into the output (`assets/img/effect/routing.svg`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Routing {
    /// `directtomain`.
    pub direct_to_main: Normalized,
    /// `fx1tomain`..`fx4tomain`.
    pub to_main: [Normalized; 4],
    /// `fx1tomix`..`fx4tomix`.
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
