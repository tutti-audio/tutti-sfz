//! A region with what it inherits. Each field starts at the specification's default.

use alloc::vec::Vec;
use core::ops::RangeInclusive;

use tutti_midi1::U7;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_units::{
    Beat, Bipolar, Bpm, Cents, Db, Hz, Normalized, Octaves, Samples, Seconds, Semitones,
    StereoWidth,
};

use crate::{Envelopes, Lfos, Modulation, SourceNumber, Text, Variable};

/// A region's number among the instrument's regions, in the order of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RegionIndex(pub(crate) u32);

impl From<RegionIndex> for usize {
    fn from(index: RegionIndex) -> Self {
        index.0 as usize
    }
}

/// A `<global>`, `<master>` or `<group>` header, numbered in the order of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HeaderId(pub(crate) u32);

/// The headers a region inherits from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct HeaderIds {
    /// Its `<global>`.
    pub global: Option<HeaderId>,
    /// Its `<master>`.
    pub master: Option<HeaderId>,
    /// Its `<group>`.
    pub group: Option<HeaderId>,
}

/// One region, as it sounds: the opcodes of its `<global>`, `<master>`, `<group>` and
/// `<region>` applied in that order.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Region {
    /// What it plays.
    pub source: SampleRef,
    /// The keys that start it; `None` where no note does (`key=-1`, or an empty range).
    pub keys: Option<RangeInclusive<NoteNumber>>,
    /// The velocities that start it.
    pub velocities: Velocities,
    /// Where its inherited opcodes came from.
    pub headers: HeaderIds,
    /// What else must hold for it to start.
    pub conditions: Conditions,
    /// What starts it and stops it.
    pub trigger: Trigger,
    /// Its groups, how it is turned off, and its output.
    pub lifecycle: Lifecycle,
    /// The pedals it follows.
    pub pedals: Pedals,
    /// Delay, offset, end, loops and direction.
    pub playback: Playback,
    /// The wavetable oscillator's settings.
    pub oscillator: OscillatorSettings,
    /// Keycenter, keytracking, tuning and bend.
    pub pitch: Pitch,
    /// Levels, panning, velocity and crossfades.
    pub amplifier: Amplifier,
    /// The two filters; `None` where no opcode names one.
    pub filters: [Option<FilterSettings>; 2],
    /// The equalizer's bands, by number.
    pub equalizer: Vec<EqualizerBand>,
    /// The noise generator's settings.
    pub noise: Noise,
    /// The envelopes.
    pub envelopes: Envelopes,
    /// The LFOs.
    pub lfos: Lfos,
    /// Every source that moves a target.
    pub modulations: Vec<Modulation>,
    /// The `varNN` values.
    pub variables: Vec<Variable>,
    /// What it sends to each effect bus: `effect1`..`effect4`.
    pub sends: [Normalized; 4],
}

/// The velocity range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Velocities(pub RangeInclusive<U7>);

impl Default for Velocities {
    fn default() -> Self {
        Self(u7(1)..=U7::MAX)
    }
}

pub(crate) fn u7(n: u8) -> U7 {
    U7::new(n & 0x7f).unwrap_or(U7::MAX)
}

pub(crate) fn key(n: u8) -> NoteNumber {
    NoteNumber::new(n & 0x7f).unwrap_or(NoteNumber::MIN)
}

/// What a region plays.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum SampleRef {
    /// Nothing is named yet. No region of a parsed model has this.
    #[default]
    None,
    /// A file, by its path: `default_path` and `sample`, with `\` read as `/`.
    File(Text),
    /// A `<sample>` of the text, by its name ([`Sfz::embedded`](crate::Sfz::embedded)).
    Embedded(Text),
    /// A generator: `*sine`, `*saw`, `*square`, `*triangle`, `*tri`, `*noise`, `*silence`.
    Generator(Generator),
}

/// A sound no file holds (`opcodes/sample`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Generator {
    /// `*sine`.
    Sine,
    /// `*saw`.
    Saw,
    /// `*square`.
    Square,
    /// `*triangle` and `*tri`.
    Triangle,
    /// `*noise`.
    Noise,
    /// `*silence`.
    Silence,
}

/// The values of one controller, in 0..1.
#[derive(Debug, Clone, PartialEq)]
pub struct ControllerRange {
    /// The controller.
    pub number: SourceNumber,
    /// Both ends included.
    pub range: RangeInclusive<Normalized>,
}

/// What a previous or pressed switch key asks of the region's velocity (`sw_vel`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum SwitchVelocity {
    /// The note's own.
    #[default]
    Current,
    /// The previous note-on's.
    Previous,
}

/// The key switches a region follows.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Switches {
    /// `sw_lokey`.
    pub low: Option<NoteNumber>,
    /// `sw_hikey`.
    pub high: Option<NoteNumber>,
    /// `sw_last`, or `sw_lolast` and `sw_hilast`.
    pub last: Option<RangeInclusive<NoteNumber>>,
    /// `sw_down`.
    pub down: Option<NoteNumber>,
    /// `sw_up`.
    pub up: Option<NoteNumber>,
    /// `sw_previous`.
    pub previous: Option<NoteNumber>,
    /// `sw_default`.
    pub default: Option<NoteNumber>,
    /// `sw_vel`.
    pub velocity: SwitchVelocity,
}

/// What must hold, besides key and velocity, for a region to start. Ranges include both ends.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Conditions {
    /// `lochan`, `hichan`: 1..16.
    pub channels: RangeInclusive<u8>,
    /// `loccN`, `hiccN`, `lohdccN`, `hihdccN`.
    pub controllers: Vec<ControllerRange>,
    /// `lobend`, `hibend`: -8192..8192.
    pub bend: RangeInclusive<i16>,
    /// `lochanaft`, `hichanaft`.
    pub channel_pressure: RangeInclusive<U7>,
    /// `lopolyaft`, `hipolyaft`.
    pub poly_pressure: RangeInclusive<U7>,
    /// `lobpm`: the tempo is at or above it (`opcodes/lobpm`).
    pub tempo_at_least: Option<Bpm>,
    /// `hibpm`: the tempo is below it.
    pub tempo_below: Option<Bpm>,
    /// `lorand`, `hirand`: the start included, the end not (`opcodes/lorand`).
    pub random: RangeInclusive<Normalized>,
    /// `seq_length`.
    pub sequence_length: u8,
    /// `seq_position`.
    pub sequence_position: u8,
    /// `loprog`, `hiprog`.
    pub programs: RangeInclusive<U7>,
    /// `lotimer`.
    pub since_at_least: Option<Seconds>,
    /// `hitimer`.
    pub since_at_most: Option<Seconds>,
    /// The key switches.
    pub switches: Switches,
}

impl Default for Conditions {
    fn default() -> Self {
        Self {
            channels: 1..=16,
            controllers: Vec::new(),
            bend: -8192..=8192,
            channel_pressure: u7(0)..=U7::MAX,
            poly_pressure: u7(0)..=U7::MAX,
            tempo_at_least: None,
            tempo_below: None,
            random: Normalized::MIN..=Normalized::MAX,
            sequence_length: 1,
            sequence_position: 1,
            programs: u7(0)..=U7::MAX,
            since_at_least: None,
            since_at_most: None,
            switches: Switches::default(),
        }
    }
}

/// What starts a region (`trigger`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum TriggerKind {
    /// A note-on.
    #[default]
    Attack,
    /// A note-off, or the pedal coming up after it.
    Release,
    /// A note-on with no other key down.
    First,
    /// A note-on with another key down.
    Legato,
    /// A note-off, pedals ignored.
    ReleaseKey,
}

/// What starts and stops a region.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Trigger {
    /// `trigger`.
    pub kind: TriggerKind,
    /// `on_loccN`, `on_hiccN` and their `hd` forms: a controller message starts the region.
    pub on: Vec<ControllerRange>,
    /// `stop_loccN`, `stop_hiccN` and their `hd` forms.
    pub stop: Vec<ControllerRange>,
}

/// How a region's voices are turned off (`off_mode`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum OffMode {
    /// Cut at once.
    #[default]
    Fast,
    /// Through the release of each envelope.
    Normal,
    /// Over `off_time`.
    Time,
}

/// A region's groups, how it is turned off, its limits and its output.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Lifecycle {
    /// `group`.
    pub group: i32,
    /// `off_by`: 0 turns off nothing.
    pub off_by: i32,
    /// `off_mode`.
    pub off_mode: OffMode,
    /// `off_curve`.
    pub off_curve: i8,
    /// `off_shape`.
    pub off_shape: f64,
    /// `off_time`.
    pub off_time: Seconds,
    /// `rt_dead`.
    pub rt_dead: bool,
    /// `output`: which stereo pair it plays on.
    pub output: u16,
}

impl Default for Lifecycle {
    fn default() -> Self {
        Self {
            group: 0,
            off_by: 0,
            off_mode: OffMode::Fast,
            off_curve: 10,
            off_shape: -10.3616,
            off_time: Seconds::new(0.006),
            rt_dead: false,
            output: 0,
        }
    }
}

/// One pedal's controller and threshold.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Pedal {
    /// `sustain_cc` or `sostenuto_cc`.
    pub controller: SourceNumber,
    /// `sustain_lo` or `sostenuto_lo`, of 127.
    pub threshold: f64,
    /// `sustain_sw` or `sostenuto_sw`: whether the region follows the pedal at all
    /// (`opcodes/sustain_sw`, "turns the sustain switch on or off"; as sfizz).
    pub enabled: bool,
}

/// The two pedals.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Pedals {
    /// The damper.
    pub sustain: Pedal,
    /// The sostenuto.
    pub sostenuto: Pedal,
}

impl Default for Pedals {
    fn default() -> Self {
        Self {
            sustain: Pedal {
                controller: SourceNumber::new(64),
                threshold: 0.5,
                enabled: true,
            },
            sostenuto: Pedal {
                controller: SourceNumber::new(66),
                threshold: 0.5,
                enabled: true,
            },
        }
    }
}

/// How a sample loops (`loop_mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoopMode {
    /// `no_loop`.
    NoLoop,
    /// `one_shot`.
    OneShot,
    /// `loop_continuous`.
    Continuous,
    /// `loop_sustain`.
    Sustain,
}

/// Which way a loop goes (`loop_type`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoopType {
    /// `forward`.
    #[default]
    Forward,
    /// `backward`.
    Backward,
    /// `alternate`.
    Alternate,
}

/// The unit of `offset` (`offset_mode`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum OffsetMode {
    /// Frames of the file.
    #[default]
    Samples,
    /// Percent of its length.
    Percent,
}

/// Which way the sample is read (`direction`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum PlayDirection {
    /// `forward`.
    #[default]
    Forward,
    /// `reverse`.
    Reverse,
}

/// Where a sample ends (`end`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum End {
    /// The last frame played.
    Frame(Samples),
    /// `end=-1`: the sample is not played.
    Muted,
}

/// Timing and position in the sample.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Playback {
    /// `delay`.
    pub delay: Seconds,
    /// `delay_samples`, frames of the output.
    pub delay_samples: Samples,
    /// `delay_beats`.
    pub delay_beats: Beat,
    /// `sync_beats`.
    pub sync_beats: Option<Beat>,
    /// `sync_offset`.
    pub sync_offset: Beat,
    /// `stop_beats`.
    pub stop_beats: Option<Beat>,
    /// `offset`.
    pub offset: Samples,
    /// `offset_mode`.
    pub offset_mode: OffsetMode,
    /// `end`; `None` plays the whole sample.
    pub end: Option<End>,
    /// `count`.
    pub count: Option<u32>,
    /// `loop_mode`; `None` takes the sample's.
    pub loop_mode: Option<LoopMode>,
    /// `loop_start`; `None` takes the sample's.
    pub loop_start: Option<Samples>,
    /// `loop_end`; `None` takes the sample's.
    pub loop_end: Option<Samples>,
    /// `loop_end_offset`: -1 or 0.
    pub loop_end_offset: i8,
    /// `loop_type`.
    pub loop_type: LoopType,
    /// `loop_count`.
    pub loop_count: Option<u32>,
    /// `loop_crossfade`.
    pub loop_crossfade: Seconds,
    /// `loop_tune`.
    pub loop_tune: Cents,
    /// `direction`.
    pub direction: PlayDirection,
    /// `reverse_loccN`, `reverse_hiccN`.
    pub reverse_when: Vec<ControllerRange>,
    /// `sample_fadeout`.
    pub sample_fadeout: Seconds,
    /// `sample_dyn_paramN`: the number and its value.
    pub dynamic_parameters: Vec<(u32, f64)>,
    /// `waveguide`.
    pub waveguide: bool,
    /// `sample_quality`.
    pub quality: Option<u8>,
    /// `hint_ram_based`: the sample is to be in memory whole, however an instrument is played.
    pub ram_based: bool,
}

/// The oscillator opcodes.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct OscillatorSettings {
    /// `oscillator`.
    pub enabled: Option<bool>,
    /// `oscillator_mode`.
    pub mode: u8,
    /// `oscillator_multi`; 1 where unset.
    pub voices: Option<u8>,
    /// `oscillator_phase`, in degrees; a negative one is a random phase.
    pub phase: Option<f64>,
    /// `oscillator_detune`.
    pub detune: Cents,
    /// `oscillator_mod_depth`, in percent.
    pub mod_depth: f64,
    /// `oscillator_quality`.
    pub quality: Option<u8>,
    /// `oscillator_table_size`.
    pub table_size: Option<u32>,
}

/// The root key (`pitch_keycenter`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Keycenter {
    /// A note.
    Note(NoteNumber),
    /// The sample file's root key.
    Sample,
}

/// Pitch.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Pitch {
    /// `pitch_keycenter`.
    pub keycenter: Keycenter,
    /// `pitch_keytrack`, per key.
    pub keytrack: Cents,
    /// `pitch_veltrack`, at full velocity.
    pub veltrack: Cents,
    /// `tune`.
    pub tune: Cents,
    /// `global_tune`.
    pub global_tune: Cents,
    /// `master_tune`.
    pub master_tune: Cents,
    /// `group_tune`.
    pub group_tune: Cents,
    /// `transpose`.
    pub transpose: Semitones,
    /// `bend_up`.
    pub bend_up: Cents,
    /// `bend_down`.
    pub bend_down: Cents,
    /// `bend_step`, or `bend_stepup`.
    pub bend_step_up: Cents,
    /// `bend_step`, or `bend_stepdown`.
    pub bend_step_down: Cents,
    /// `bend_smooth`.
    pub bend_smooth: Seconds,
}

impl Default for Pitch {
    fn default() -> Self {
        Self {
            keycenter: Keycenter::Note(key(60)),
            keytrack: Cents::new(100.0),
            veltrack: Cents::new(0.0),
            tune: Cents::new(0.0),
            global_tune: Cents::new(0.0),
            master_tune: Cents::new(0.0),
            group_tune: Cents::new(0.0),
            transpose: Semitones::new(0.0),
            bend_up: Cents::new(200.0),
            bend_down: Cents::new(-200.0),
            bend_step_up: Cents::new(1.0),
            bend_step_down: Cents::new(1.0),
            bend_smooth: Seconds::new(0.0),
        }
    }
}

/// The curve of a crossfade (`xf_keycurve` and its kin).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum CrossfadeCurve {
    /// Equal gain.
    Gain,
    /// Equal power.
    #[default]
    Power,
}

/// One fade, between two values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Fade<T> {
    /// Where the fade starts.
    pub start: T,
    /// Where it ends.
    pub end: T,
}

/// The crossfades of one controller.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ControllerFade {
    /// The controller.
    pub number: SourceNumber,
    /// `xfin_loccN`, `xfin_hiccN`.
    pub fade_in: Fade<U7>,
    /// `xfout_loccN`, `xfout_hiccN`.
    pub fade_out: Fade<U7>,
}

/// The key, velocity and controller crossfades.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Crossfades {
    /// `xfin_lokey`, `xfin_hikey`.
    pub key_in: Fade<NoteNumber>,
    /// `xfout_lokey`, `xfout_hikey`.
    pub key_out: Fade<NoteNumber>,
    /// `xfin_lovel`, `xfin_hivel`.
    pub velocity_in: Fade<U7>,
    /// `xfout_lovel`, `xfout_hivel`.
    pub velocity_out: Fade<U7>,
    /// The controller crossfades.
    pub controllers: Vec<ControllerFade>,
    /// `xf_keycurve`.
    pub key_curve: CrossfadeCurve,
    /// `xf_velcurve`.
    pub velocity_curve: CrossfadeCurve,
    /// `xf_cccurve`.
    pub controller_curve: CrossfadeCurve,
}

impl Default for Crossfades {
    fn default() -> Self {
        let keys = |n| Fade {
            start: key(n),
            end: key(n),
        };
        let velocities = |n| Fade {
            start: u7(n),
            end: u7(n),
        };
        Self {
            key_in: keys(0),
            key_out: keys(127),
            velocity_in: velocities(0),
            velocity_out: velocities(127),
            controllers: Vec::new(),
            key_curve: CrossfadeCurve::Power,
            velocity_curve: CrossfadeCurve::Power,
            controller_curve: CrossfadeCurve::Power,
        }
    }
}

/// The law of `pan` (`pan_law`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PanLaw {
    /// `mma`.
    Mma,
    /// `balance`.
    Balance,
}

/// `width`: how far apart, and whether the two sides are exchanged.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Width {
    /// The magnitude: 1 is the file's own.
    pub amount: StereoWidth,
    /// A negative `width`.
    pub swapped: bool,
}

impl Default for Width {
    fn default() -> Self {
        Self {
            amount: StereoWidth::clamped(1.0),
            swapped: false,
        }
    }
}

/// One stage of `rt_decayN`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ReleaseDecayStage {
    /// N.
    pub number: u32,
    /// `rt_decayN_time`.
    pub time: Option<Seconds>,
    /// `rt_decayN`, per second.
    pub rate: Option<Db>,
}

/// Levels, panning and what moves them.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Amplifier {
    /// `volume`.
    pub volume: Db,
    /// `global_volume`.
    pub global_volume: Db,
    /// `master_volume`.
    pub master_volume: Db,
    /// `group_volume`.
    pub group_volume: Db,
    /// `amplitude`.
    pub amplitude: Normalized,
    /// `global_amplitude`.
    pub global_amplitude: Normalized,
    /// `master_amplitude`.
    pub master_amplitude: Normalized,
    /// `group_amplitude`.
    pub group_amplitude: Normalized,
    /// `pan`.
    pub pan: Bipolar,
    /// `pan_law`.
    pub pan_law: Option<PanLaw>,
    /// `pan_keycenter`.
    pub pan_keycenter: NoteNumber,
    /// `pan_keytrack`, per key.
    pub pan_keytrack: Bipolar,
    /// `pan_veltrack`, at full velocity.
    pub pan_veltrack: Bipolar,
    /// `width`.
    pub width: Width,
    /// `position`.
    pub position: Bipolar,
    /// `position_keycenter`.
    pub position_keycenter: NoteNumber,
    /// `position_keytrack`, in percent per key.
    pub position_keytrack: f64,
    /// `position_veltrack`, in percent at full velocity.
    pub position_veltrack: f64,
    /// `amp_keycenter`.
    pub keycenter: NoteNumber,
    /// `amp_keytrack`, per key.
    pub keytrack: Db,
    /// `amp_veltrack`.
    pub veltrack: Bipolar,
    /// `amp_veltrack_random`.
    pub veltrack_random: Bipolar,
    /// `amp_velcurve_N`: the gain at velocity N.
    pub velocity_curve: Vec<(U7, Normalized)>,
    /// `phase=invert`.
    pub inverted: bool,
    /// `rt_decay`, per second.
    pub release_decay: Db,
    /// `rt_decayN` and `rt_decayN_time`.
    pub release_decay_stages: Vec<ReleaseDecayStage>,
    /// The crossfades.
    pub crossfades: Crossfades,
}

impl Default for Amplifier {
    fn default() -> Self {
        Self {
            volume: Db::new(0.0),
            global_volume: Db::new(0.0),
            master_volume: Db::new(0.0),
            group_volume: Db::new(0.0),
            amplitude: Normalized::MAX,
            global_amplitude: Normalized::MAX,
            master_amplitude: Normalized::MAX,
            group_amplitude: Normalized::MAX,
            pan: Bipolar::clamped(0.0),
            pan_law: None,
            pan_keycenter: key(60),
            pan_keytrack: Bipolar::clamped(0.0),
            pan_veltrack: Bipolar::clamped(0.0),
            width: Width::default(),
            position: Bipolar::clamped(0.0),
            position_keycenter: key(60),
            position_keytrack: 0.0,
            position_veltrack: 0.0,
            keycenter: key(60),
            keytrack: Db::new(0.0),
            veltrack: Bipolar::clamped(1.0),
            veltrack_random: Bipolar::clamped(0.0),
            velocity_curve: Vec::new(),
            inverted: false,
            release_decay: Db::new(0.0),
            release_decay_stages: Vec::new(),
            crossfades: Crossfades::default(),
        }
    }
}

/// A filter's response (`fil_type`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum FilterType {
    /// `lpf_1p`.
    Lpf1p,
    /// `hpf_1p`.
    Hpf1p,
    /// `lpf_2p`.
    #[default]
    Lpf2p,
    /// `hpf_2p`.
    Hpf2p,
    /// `bpf_2p`.
    Bpf2p,
    /// `brf_2p`.
    Brf2p,
    /// `bpf_1p`.
    Bpf1p,
    /// `brf_1p`.
    Brf1p,
    /// `apf_1p`.
    Apf1p,
    /// `lpf_2p_sv`.
    Lpf2pSv,
    /// `hpf_2p_sv`.
    Hpf2pSv,
    /// `bpf_2p_sv`.
    Bpf2pSv,
    /// `brf_2p_sv`.
    Brf2pSv,
    /// `pkf_2p`.
    Pkf2p,
    /// `lpf_4p`.
    Lpf4p,
    /// `hpf_4p`.
    Hpf4p,
    /// `lpf_6p`.
    Lpf6p,
    /// `hpf_6p`.
    Hpf6p,
    /// `comb`.
    Comb,
    /// `pink`.
    Pink,
    /// `lsh`.
    LowShelf,
    /// `hsh`.
    HighShelf,
    /// `peq`.
    Peak,
}

/// The unit of a frequency's modulations (`fil_mode`, `eqN_mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FrequencyMode {
    /// Cents.
    Cents,
    /// Hertz.
    Hertz,
}

/// One of the two filters.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FilterSettings {
    /// `fil_type`.
    pub kind: FilterType,
    /// `cutoff`; `None` leaves the filter out.
    pub cutoff: Option<Hz>,
    /// `resonance`.
    pub resonance: Db,
    /// `fil_gain`.
    pub gain: Db,
    /// `fil_keytrack`, per key.
    pub keytrack: Cents,
    /// `fil_keycenter`.
    pub keycenter: NoteNumber,
    /// `fil_veltrack`, at full velocity.
    pub veltrack: Cents,
    /// `fil_mode`; `None` is cents.
    pub mode: Option<FrequencyMode>,
}

impl Default for FilterSettings {
    fn default() -> Self {
        Self {
            kind: FilterType::Lpf2p,
            cutoff: None,
            resonance: Db::new(0.0),
            gain: Db::new(0.0),
            keytrack: Cents::new(0.0),
            keycenter: key(60),
            veltrack: Cents::new(0.0),
            mode: None,
        }
    }
}

/// An equalizer band's shape (`eqN_type`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum BandType {
    /// `peak`.
    #[default]
    Peak,
    /// `lshelf`.
    LowShelf,
    /// `hshelf`.
    HighShelf,
}

/// One equalizer band.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct EqualizerBand {
    /// N.
    pub number: u32,
    /// `eqN_type`.
    pub kind: BandType,
    /// `eqN_freq`.
    pub frequency: Hz,
    /// `eqN_bw`.
    pub bandwidth: Octaves,
    /// `eqN_gain`.
    pub gain: Db,
    /// `eqN_dynamic`.
    pub dynamic: bool,
    /// `eqN_mode`.
    pub mode: Option<FrequencyMode>,
}

impl EqualizerBand {
    pub(crate) fn new(number: u32) -> Self {
        Self {
            number,
            kind: BandType::Peak,
            frequency: Hz::new(match number {
                1 => 50.0,
                2 => 500.0,
                3 => 5000.0,
                _ => 0.0,
            }),
            bandwidth: Octaves::new(1.0),
            gain: Db::new(0.0),
            dynamic: false,
            mode: None,
        }
    }
}

/// The noise generator.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Noise {
    /// `noise_level`; `None` is no noise.
    pub level: Option<Db>,
    /// `noise_filter`; `None` is off or unset.
    pub filter: Option<NoiseFilter>,
    /// `noise_stereo`.
    pub stereo: bool,
    /// `noise_step`, 0..100. The specification does not say what it does.
    pub step: Option<u8>,
    /// `noise_tone`, 0..100. The specification does not say what it does.
    pub tone: Option<u8>,
}

/// `noise_filter`: a filter by name, or `on`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NoiseFilter {
    /// `on`, with no response named.
    On,
    /// A response.
    Type(FilterType),
}
