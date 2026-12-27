//! A region with what it inherits. Each field starts at the specification's default.

use alloc::vec::Vec;
use core::ops::RangeInclusive;

use tutti_midi1::U7;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_units::{
    Beat, Bipolar, Bpm, Cents, Db, Hz, Normalized, Octaves, Samples, Seconds, Semitones,
    StereoWidth,
};

use tutti_midi1::control_change::ControllerNumber;

use crate::{Envelopes, Lfos, Modulation, SourceNumber, Text, Variable};

/// The position of a region among all the regions of an instrument, counting from 0 in the order of
/// the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RegionIndex(pub(crate) u32);

impl From<RegionIndex> for usize {
    fn from(index: RegionIndex) -> Self {
        index.0 as usize
    }
}

/// Which `<global>`, `<master>` or `<group>` header of the text is meant, counting from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HeaderId(pub(crate) u32);

/// The headers a region takes settings from.
///
/// A *header* such as `<group>` starts a section of the text. The settings under it apply to every
/// region that follows, until the next header of its kind or of a wider one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct HeaderIds {
    /// The `<global>` header the region is under.
    pub global: Option<HeaderId>,
    /// The `<master>` header the region is under.
    pub master: Option<HeaderId>,
    /// The `<group>` header the region is under.
    pub group: Option<HeaderId>,
}

/// One recording, or tone, and the rules for when and how it plays.
///
/// A *region* is what a `<region>` header of the text describes. Each `name=value` setting is an
/// *opcode*. A region takes the opcodes of its `<global>`, `<master>`, `<group>` and its own, in
/// that order, so the nearest one wins. A field that no opcode sets has the format's default.
///
/// # Examples
///
/// The second region has its own `volume`, and both take the group's `lokey`:
///
/// ```
/// use tutti_sfz_file::{Limits, NoIncludes};
///
/// let text = b"<group> lokey=48 volume=-6
/// <region> sample=soft.wav
/// <region> sample=loud.wav volume=-3";
/// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
///
/// let [soft, loud] = sfz.regions() else { panic!() };
/// assert_eq!(soft.amplifier.volume.get(), -6.0);
/// assert_eq!(loud.amplifier.volume.get(), -3.0);
/// assert_eq!(loud.keys.as_ref().map(|keys| keys.start().get()), Some(48));
/// # Ok::<(), tutti_sfz_file::ParseError<tutti_sfz_file::IncludeRefused>>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Region {
    /// The recording or tone it plays (`sample`).
    pub source: SampleRef,
    /// The keys that start it, both ends included (`lokey`, `hikey`, `key`).
    ///
    /// Keys are MIDI note numbers, where 60 is middle C. `None` where no note starts it: `key=-1`,
    /// or a low key above the high one.
    pub keys: Option<RangeInclusive<NoteNumber>>,
    /// The *velocities* that start it: how hard the key is struck, from 1 to 127 (`lovel`,
    /// `hivel`).
    pub velocities: Velocities,
    /// The headers it took opcodes from.
    pub headers: HeaderIds,
    /// What else must be true for it to start, such as a controller's position or its turn in a
    /// round robin.
    pub conditions: Conditions,
    /// What starts it, such as a key going down or coming up.
    pub trigger: Trigger,
    /// How other notes turn it off, and which output it plays on.
    pub lifecycle: Lifecycle,
    /// How it follows the sustain and sostenuto pedals.
    pub pedals: Pedals,
    /// Where in the recording it starts and ends, how it loops, and which way it plays.
    pub playback: Playback,
    /// The settings for playing one cycle of a wave as a tone (`oscillator_*`).
    pub oscillator: OscillatorSettings,
    /// How high it sounds for a given key.
    pub pitch: Pitch,
    /// How loud it is and where it sits between left and right.
    pub amplifier: Amplifier,
    /// The two filters, which cut or boost a range of frequencies. `None` where no opcode names
    /// one.
    pub filters: [Option<FilterSettings>; 2],
    /// The bands of the equalizer (`eqN_*`), in order of their number N.
    pub equalizer: Vec<EqualizerBand>,
    /// The noise added to the recording (`noise_*`).
    pub noise: Noise,
    /// The *envelopes*: shapes in time that a note's level, pitch or filter follows.
    pub envelopes: Envelopes,
    /// The *LFOs*: slow repeating waves that move a setting, as in vibrato and tremolo.
    pub lfos: Lfos,
    /// Each pair of a *source* (a controller, an envelope, an LFO) and the setting it moves.
    pub modulations: Vec<Modulation>,
    /// The `varNN` values, which combine several controllers into one source.
    pub variables: Vec<Variable>,
    /// How much of it goes to each effect bus, `effect1` to `effect4`, where 1 is all of it.
    pub sends: [Normalized; 4],
}

/// The range of velocities that start a region, both ends included.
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
    /// Nothing is named. No region of a parsed instrument has this.
    #[default]
    None,
    /// A sound file, by its path: `default_path` followed by `sample`, with `\` read as `/`.
    File(Text),
    /// A recording written inside the text under `<sample>`, by its name. See
    /// [`Sfz::embedded`](crate::Sfz::embedded).
    Embedded(Text),
    /// A tone the player makes itself, such as `sample=*sine`.
    Generator(Generator),
}

/// A tone that no file has, named where a file would be (`sample=*sine`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Generator {
    /// `*sine`: a sine wave.
    Sine,
    /// `*saw`: a sawtooth wave.
    Saw,
    /// `*square`: a square wave.
    Square,
    /// `*triangle` or `*tri`: a triangle wave.
    Triangle,
    /// `*noise`: white noise.
    Noise,
    /// `*silence`: no sound.
    Silence,
}

/// The positions of one controller that a condition accepts.
///
/// A *controller* is a knob, slider or pedal of the keyboard, known by a number: MIDI's *CC*.
#[derive(Debug, Clone, PartialEq)]
pub struct ControllerRange {
    /// The controller.
    pub number: SourceNumber,
    /// The positions, from 0 to 1, both ends included.
    pub range: RangeInclusive<Normalized>,
}

/// Which velocity a region compares with `lovel` and `hivel` (`sw_vel`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum SwitchVelocity {
    /// `current`: the velocity of this note.
    #[default]
    Current,
    /// `previous`: the velocity of the note before it.
    Previous,
}

/// The *key switches* a region follows: keys that choose a way of playing and make no sound of
/// their own.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Switches {
    /// The lowest key of the switch range (`sw_lokey`).
    pub low: Option<NoteNumber>,
    /// The highest key of the switch range (`sw_hikey`).
    pub high: Option<NoteNumber>,
    /// The switch key, or range of keys, that must have been pressed last (`sw_last`, or
    /// `sw_lolast` and `sw_hilast`).
    pub last: Option<RangeInclusive<NoteNumber>>,
    /// A key that must be down (`sw_down`).
    pub down: Option<NoteNumber>,
    /// A key that must be up (`sw_up`).
    pub up: Option<NoteNumber>,
    /// The key that the note before this one must have had (`sw_previous`).
    pub previous: Option<NoteNumber>,
    /// The switch taken as pressed last before any has been (`sw_default`).
    pub default: Option<NoteNumber>,
    /// Which velocity is compared (`sw_vel`).
    pub velocity: SwitchVelocity,
}

/// What must be true, besides key and velocity, for a region to start.
///
/// Every range includes both ends, except `random`.
///
/// # Round robin
///
/// A *round robin* plays a different recording each time a key is struck, so that a repeated note
/// does not sound mechanical. `seq_length` says how many turns there are and `seq_position` which
/// turn is this region's:
///
/// ```
/// use tutti_sfz_file::{Limits, NoIncludes};
///
/// let text = b"<group> key=c4 seq_length=2
/// <region> seq_position=1 sample=hit_a.wav
/// <region> seq_position=2 sample=hit_b.wav";
/// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
///
/// let turns: Vec<(u8, u8)> = sfz
///     .regions()
///     .iter()
///     .map(|r| (r.conditions.sequence_position, r.conditions.sequence_length))
///     .collect();
/// assert_eq!(turns, [(1, 2), (2, 2)]);
/// # Ok::<(), tutti_sfz_file::ParseError<tutti_sfz_file::IncludeRefused>>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Conditions {
    /// The MIDI channels it answers to, from 1 to 16 (`lochan`, `hichan`).
    pub channels: RangeInclusive<u8>,
    /// The positions controllers must be in (`loccN`, `hiccN`, `lohdccN`, `hihdccN`).
    pub controllers: Vec<ControllerRange>,
    /// The positions of the pitch wheel, from -8192 to 8192 (`lobend`, `hibend`).
    pub bend: RangeInclusive<i16>,
    /// The channel pressure, how hard the keys are pressed after striking them (`lochanaft`,
    /// `hichanaft`).
    pub channel_pressure: RangeInclusive<U7>,
    /// The pressure on the note's own key (`lopolyaft`, `hipolyaft`).
    pub poly_pressure: RangeInclusive<U7>,
    /// The tempo must be at or above this (`lobpm`).
    pub tempo_at_least: Option<Bpm>,
    /// The tempo must be below this (`hibpm`).
    pub tempo_below: Option<Bpm>,
    /// A random number drawn for the message must fall here (`lorand`, `hirand`).
    ///
    /// The start is included and the end is not, so ranges that adjoin never both match
    /// (`opcodes/lorand`).
    pub random: RangeInclusive<Normalized>,
    /// The number of turns in a round robin (`seq_length`).
    pub sequence_length: u8,
    /// The turn that is this region's, from 1 (`seq_position`).
    pub sequence_position: u8,
    /// The MIDI program numbers, which choose among a keyboard's sounds (`loprog`, `hiprog`).
    pub programs: RangeInclusive<U7>,
    /// The least time since the last start in the same `group` (`lotimer`).
    pub since_at_least: Option<Seconds>,
    /// The most time since the last start in the same `group` (`hitimer`).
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

/// What starts a region (the values of `trigger`).
///
/// # Examples
///
/// A recording of the damper coming down plays when the key comes up:
///
/// ```
/// use tutti_sfz_file::{Limits, NoIncludes, TriggerKind};
///
/// let text = b"<region> sample=note.wav
/// <region> sample=damper.wav trigger=release";
/// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
///
/// assert_eq!(sfz.regions()[0].trigger.kind, TriggerKind::Attack);
/// assert_eq!(sfz.regions()[1].trigger.kind, TriggerKind::Release);
/// # Ok::<(), tutti_sfz_file::ParseError<tutti_sfz_file::IncludeRefused>>(())
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum TriggerKind {
    /// `attack`, the default: a key goes down.
    #[default]
    Attack,
    /// `release`: a key comes up, or the pedal that kept it sounding comes up.
    Release,
    /// `first`: a key goes down while no other key is down.
    First,
    /// `legato`: a key goes down while another key is down.
    Legato,
    /// `release_key`: a key comes up, whatever the pedals do.
    ReleaseKey,
}

/// What starts and stops a region.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Trigger {
    /// Which key event starts it (`trigger`).
    pub kind: TriggerKind,
    /// Controller positions that start it when a controller moves into them (`on_loccN`,
    /// `on_hiccN`, and their `hd` forms).
    pub on: Vec<ControllerRange>,
    /// Controller positions that stop it (`stop_loccN`, `stop_hiccN`, and their `hd` forms).
    pub stop: Vec<ControllerRange>,
}

/// How a voice is turned off by another note (the values of `off_mode`).
///
/// A *voice* is one region sounding one note.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum OffMode {
    /// `fast`, the default: a very short fade.
    #[default]
    Fast,
    /// `normal`: the release stage of each envelope.
    Normal,
    /// `time`: a fade that lasts `off_time`.
    Time,
}

/// The groups a region belongs to, how its voices are turned off, and its output.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Lifecycle {
    /// The number of the group of voices it belongs to (`group`). 0 is no group.
    pub group: i32,
    /// Starting a region of the group with this number turns this one off (`off_by`). 0 turns off
    /// nothing.
    pub off_by: i32,
    /// How it is turned off (`off_mode`).
    pub off_mode: OffMode,
    /// The shape of the fade under `off_mode=time` (`off_curve`).
    pub off_curve: i8,
    /// How curved that fade is (`off_shape`).
    pub off_shape: f64,
    /// How long that fade lasts (`off_time`).
    pub off_time: Seconds,
    /// Whether a release region plays even when the note's own voice has ended (`rt_dead`).
    pub rt_dead: bool,
    /// Which stereo output it plays on, from 0 (`output`).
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

/// How a region follows one pedal.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Pedal {
    /// The controller that is the pedal (`sustain_cc` or `sostenuto_cc`).
    pub controller: SourceNumber,
    /// The position, of 127, at which the pedal counts as down (`sustain_lo` or `sostenuto_lo`).
    pub threshold: f64,
    /// Whether the region follows the pedal at all (`sustain_sw` or `sostenuto_sw`).
    ///
    /// By the page `opcodes/sustain_sw` it enables or disables the pedal for the region, and sfizz
    /// reads it so.
    pub enabled: bool,
}

/// The two pedals of a piano that keep notes sounding.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Pedals {
    /// The sustain (damper) pedal: notes go on while it is down.
    pub sustain: Pedal,
    /// The sostenuto pedal: only the notes whose keys are down when it is pressed go on.
    pub sostenuto: Pedal,
}

impl Default for Pedals {
    fn default() -> Self {
        Self {
            sustain: Pedal {
                controller: SourceNumber::new(ControllerNumber::DAMPER_PEDAL.get().into()),
                threshold: 0.5,
                enabled: true,
            },
            sostenuto: Pedal {
                controller: SourceNumber::new(ControllerNumber::SOSTENUTO.get().into()),
                threshold: 0.5,
                enabled: true,
            },
        }
    }
}

/// Whether and how a recording repeats a part of itself (the values of `loop_mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoopMode {
    /// `no_loop`: play to the end once.
    NoLoop,
    /// `one_shot`: play to the end even if the key comes up.
    OneShot,
    /// `loop_continuous`: repeat the loop for as long as the voice sounds.
    Continuous,
    /// `loop_sustain`: repeat the loop while the key is down, then play on.
    Sustain,
}

/// Which way a loop is played (the values of `loop_type`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoopType {
    /// `forward`: from the loop's start to its end.
    #[default]
    Forward,
    /// `backward`: from the loop's end to its start.
    Backward,
    /// `alternate`: forward and backward in turn.
    Alternate,
}

/// The unit of `offset` (the values of `offset_mode`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum OffsetMode {
    /// `samples`: frames of the file. A *frame* is one sample for each channel.
    #[default]
    Samples,
    /// `percent`: hundredths of the file's length.
    Percent,
}

/// Which way the recording is read (the values of `direction`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum PlayDirection {
    /// `forward`.
    #[default]
    Forward,
    /// `reverse`: from the end to the start.
    Reverse,
}

/// Where a recording stops (`end`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum End {
    /// The last frame played.
    Frame(Samples),
    /// `end=-1`: the recording is not played at all.
    Muted,
}

/// When a recording starts, and which part of it plays.
///
/// A *frame* is one sample for each channel.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Playback {
    /// The wait before it starts, in seconds (`delay`).
    pub delay: Seconds,
    /// A further wait, in frames of the output (`delay_samples`).
    pub delay_samples: Samples,
    /// A further wait, in beats at the song's tempo (`delay_beats`).
    pub delay_beats: Beat,
    /// Wait for the next multiple of this many beats in the song (`sync_beats`).
    pub sync_beats: Option<Beat>,
    /// How long after that multiple to start (`sync_offset`).
    pub sync_offset: Beat,
    /// Turn the voice off this many beats after the note (`stop_beats`).
    pub stop_beats: Option<Beat>,
    /// The frame it starts from (`offset`).
    pub offset: Samples,
    /// The unit of `offset` in the text (`offset_mode`).
    pub offset_mode: OffsetMode,
    /// Where it stops (`end`). `None` plays the whole recording.
    pub end: Option<End>,
    /// How many times to play it through (`count`).
    pub count: Option<u32>,
    /// How it loops (`loop_mode`). `None` leaves it to the sound file.
    pub loop_mode: Option<LoopMode>,
    /// The first frame of the loop (`loop_start`). `None` takes the sound file's.
    pub loop_start: Option<Samples>,
    /// The last frame of the loop (`loop_end`). `None` takes the sound file's.
    pub loop_end: Option<Samples>,
    /// A correction of -1 or 0 frames to a loop end (`loop_end_offset`).
    pub loop_end_offset: i8,
    /// Which way the loop is played (`loop_type`).
    pub loop_type: LoopType,
    /// How many times the loop repeats (`loop_count`).
    pub loop_count: Option<u32>,
    /// How long the end of the loop fades into its start, to hide the join (`loop_crossfade`).
    pub loop_crossfade: Seconds,
    /// A change of pitch while inside the loop (`loop_tune`).
    pub loop_tune: Cents,
    /// Which way the recording is read (`direction`).
    pub direction: PlayDirection,
    /// Controller positions that turn the direction around (`reverse_loccN`, `reverse_hiccN`).
    pub reverse_when: Vec<ControllerRange>,
    /// How long before the end of the recording to start fading it out (`sample_fadeout`).
    pub sample_fadeout: Seconds,
    /// `sample_dyn_paramN`: each number N with its value. The format leaves their meaning to the
    /// player.
    pub dynamic_parameters: Vec<(u32, f64)>,
    /// `waveguide`, which the format does not properly document.
    pub waveguide: bool,
    /// How carefully to read between samples when the pitch changes, from 1 to 10
    /// (`sample_quality`).
    pub quality: Option<u8>,
    /// The recording is to be kept whole in memory (`hint_ram_based`).
    pub ram_based: bool,
}

/// The settings for playing one cycle of a wave as a tone.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct OscillatorSettings {
    /// Whether the sound file is one cycle of a wave (`oscillator`). `None` leaves it to the file.
    pub enabled: Option<bool>,
    /// How two oscillators combine: 0, 1 or 2 (`oscillator_mode`).
    pub mode: u8,
    /// How many copies of the oscillator sound together (`oscillator_multi`). `None` is 1.
    pub voices: Option<u8>,
    /// Where in the cycle it starts, in degrees (`oscillator_phase`). A negative one is random.
    pub phase: Option<f64>,
    /// How far apart in pitch the copies are (`oscillator_detune`).
    pub detune: Cents,
    /// How strongly the second oscillator acts on the first, in percent (`oscillator_mod_depth`).
    pub mod_depth: f64,
    /// How carefully the wave is read, from 0 to 3 (`oscillator_quality`).
    pub quality: Option<u8>,
    /// The samples in one cycle of the wave table (`oscillator_table_size`).
    pub table_size: Option<u32>,
}

/// The *root key*: the key at which the recording plays at its own pitch (`pitch_keycenter`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Keycenter {
    /// This key.
    Note(NoteNumber),
    /// `sample`: the root key written in the sound file.
    Sample,
}

/// How high a region sounds.
///
/// A *cent* is a hundredth of a semitone, the step between neighbouring keys.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Pitch {
    /// The root key (`pitch_keycenter`, or `key`).
    pub keycenter: Keycenter,
    /// How far the pitch moves for each key away from the root key (`pitch_keytrack`). 100 cents,
    /// the default, is the normal keyboard.
    pub keytrack: Cents,
    /// The change of pitch at full velocity (`pitch_veltrack`).
    pub veltrack: Cents,
    /// Fine tuning (`tune`).
    pub tune: Cents,
    /// Fine tuning set for `<global>` (`global_tune`).
    pub global_tune: Cents,
    /// Fine tuning set for `<master>` (`master_tune`).
    pub master_tune: Cents,
    /// Fine tuning set for `<group>` (`group_tune`).
    pub group_tune: Cents,
    /// Coarse tuning in semitones (`transpose`).
    pub transpose: Semitones,
    /// The change of pitch with the pitch wheel all the way up (`bend_up`).
    pub bend_up: Cents,
    /// The change of pitch with the pitch wheel all the way down (`bend_down`).
    pub bend_down: Cents,
    /// The steps the pitch moves in while bending up (`bend_step`, or `bend_stepup`).
    pub bend_step_up: Cents,
    /// The steps the pitch moves in while bending down (`bend_step`, or `bend_stepdown`).
    pub bend_step_down: Cents,
    /// How slowly the pitch follows the wheel (`bend_smooth`).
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

/// The shape of a crossfade (`xf_keycurve`, `xf_velcurve`, `xf_cccurve`).
///
/// A *crossfade* fades one region in as another fades out, across keys, velocities or a
/// controller's positions.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum CrossfadeCurve {
    /// `gain`: the two levels add up to the same.
    Gain,
    /// `power`, the default: the two loudnesses add up to the same.
    #[default]
    Power,
}

/// One fade of a crossfade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Fade<T> {
    /// Where the fade starts.
    pub start: T,
    /// Where it ends.
    pub end: T,
}

/// The crossfades that one controller drives.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ControllerFade {
    /// The controller.
    pub number: SourceNumber,
    /// The positions over which the region fades in (`xfin_loccN`, `xfin_hiccN`).
    pub fade_in: Fade<U7>,
    /// The positions over which the region fades out (`xfout_loccN`, `xfout_hiccN`).
    pub fade_out: Fade<U7>,
}

/// The crossfades of a region by key, velocity and controller.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Crossfades {
    /// The keys over which it fades in (`xfin_lokey`, `xfin_hikey`).
    pub key_in: Fade<NoteNumber>,
    /// The keys over which it fades out (`xfout_lokey`, `xfout_hikey`).
    pub key_out: Fade<NoteNumber>,
    /// The velocities over which it fades in (`xfin_lovel`, `xfin_hivel`).
    pub velocity_in: Fade<U7>,
    /// The velocities over which it fades out (`xfout_lovel`, `xfout_hivel`).
    pub velocity_out: Fade<U7>,
    /// The crossfades by controller.
    pub controllers: Vec<ControllerFade>,
    /// The shape of the fades by key (`xf_keycurve`).
    pub key_curve: CrossfadeCurve,
    /// The shape of the fades by velocity (`xf_velcurve`).
    pub velocity_curve: CrossfadeCurve,
    /// The shape of the fades by controller (`xf_cccurve`).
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

/// How loud each side is as a sound moves between left and right (the values of `pan_law`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PanLaw {
    /// `mma`: the law the MIDI Manufacturers Association recommends.
    Mma,
    /// `balance`: a balance control, which turns down one side and leaves the other.
    Balance,
}

/// How far apart the two sides of a stereo recording are (`width`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Width {
    /// 1 is as the file has it, 0 is mono.
    pub amount: StereoWidth,
    /// Whether left and right change places, which a negative `width` asks.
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

/// One stage of a release region's fading with the time the key was down (`rt_decayN`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ReleaseDecayStage {
    /// The number N of the stage.
    pub number: u32,
    /// How long after the note the stage starts (`rt_decayN_time`).
    pub time: Option<Seconds>,
    /// The decibels lost in each second (`rt_decayN`).
    pub rate: Option<Db>,
}

/// How loud a region is, where it sits between left and right, and what changes both.
///
/// A *decibel* (dB) measures level: -6 dB is about half.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Amplifier {
    /// The level in decibels (`volume`).
    pub volume: Db,
    /// The level set for `<global>` (`global_volume`).
    pub global_volume: Db,
    /// The level set for `<master>` (`master_volume`).
    pub master_volume: Db,
    /// The level set for `<group>` (`group_volume`).
    pub group_volume: Db,
    /// The level as a part of 1 (`amplitude`, which the text gives in percent).
    pub amplitude: Normalized,
    /// The part set for `<global>` (`global_amplitude`).
    pub global_amplitude: Normalized,
    /// The part set for `<master>` (`master_amplitude`).
    pub master_amplitude: Normalized,
    /// The part set for `<group>` (`group_amplitude`).
    pub group_amplitude: Normalized,
    /// The position from -1, left, to 1, right (`pan`).
    pub pan: Bipolar,
    /// How the sides are weighted (`pan_law`). `None` where unstated.
    pub pan_law: Option<PanLaw>,
    /// The key at which `pan_keytrack` moves nothing (`pan_keycenter`).
    pub pan_keycenter: NoteNumber,
    /// The move to the right for each key above that one (`pan_keytrack`).
    pub pan_keytrack: Bipolar,
    /// The move at full velocity (`pan_veltrack`).
    pub pan_veltrack: Bipolar,
    /// The stereo width (`width`).
    pub width: Width,
    /// Where a stereo recording sits after its width is set, from -1 to 1 (`position`).
    pub position: Bipolar,
    /// The key at which `position_keytrack` moves nothing (`position_keycenter`).
    pub position_keycenter: NoteNumber,
    /// The move of the position for each key, in percent (`position_keytrack`).
    pub position_keytrack: f64,
    /// The move of the position at full velocity, in percent (`position_veltrack`).
    pub position_veltrack: f64,
    /// The key at which `amp_keytrack` changes nothing (`amp_keycenter`).
    pub keycenter: NoteNumber,
    /// The decibels added for each key above that one (`amp_keytrack`).
    pub keytrack: Db,
    /// How much velocity affects the level (`amp_veltrack`): 1, the default, fully, 0 not at all.
    pub veltrack: Bipolar,
    /// A random change of `veltrack` for each note (`amp_veltrack_random`).
    pub veltrack_random: Bipolar,
    /// The level, from 0 to 1, at each velocity N the text names (`amp_velcurve_N`).
    pub velocity_curve: Vec<(U7, Normalized)>,
    /// Whether the waveform is turned upside down (`phase=invert`).
    pub inverted: bool,
    /// The decibels a release region loses for each second the key was down (`rt_decay`).
    pub release_decay: Db,
    /// Further stages of that fading (`rt_decayN`, `rt_decayN_time`).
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

/// The kind of a filter (the values of `fil_type`).
///
/// A *low-pass* keeps what is below the *cutoff* frequency, a *high-pass* what is above it, a
/// *band-pass* what is near it, and a *band-reject* all but that. The `p` in a name counts *poles*:
/// more of them cut more steeply.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum FilterType {
    /// `lpf_1p`: a one-pole low-pass.
    Lpf1p,
    /// `hpf_1p`: a one-pole high-pass.
    Hpf1p,
    /// `lpf_2p`, the default: a two-pole low-pass.
    #[default]
    Lpf2p,
    /// `hpf_2p`: a two-pole high-pass.
    Hpf2p,
    /// `bpf_2p`: a two-pole band-pass.
    Bpf2p,
    /// `brf_2p`: a two-pole band-reject.
    Brf2p,
    /// `bpf_1p`: a one-pole band-pass.
    Bpf1p,
    /// `brf_1p`: a one-pole band-reject.
    Brf1p,
    /// `apf_1p`: a one-pole all-pass, which changes timing and no level.
    Apf1p,
    /// `lpf_2p_sv`: a two-pole state-variable low-pass.
    Lpf2pSv,
    /// `hpf_2p_sv`: a two-pole state-variable high-pass.
    Hpf2pSv,
    /// `bpf_2p_sv`: a two-pole state-variable band-pass.
    Bpf2pSv,
    /// `brf_2p_sv`: a two-pole state-variable band-reject.
    Brf2pSv,
    /// `pkf_2p`: a two-pole peak, which boosts or cuts around the cutoff.
    Pkf2p,
    /// `lpf_4p`: a four-pole low-pass.
    Lpf4p,
    /// `hpf_4p`: a four-pole high-pass.
    Hpf4p,
    /// `lpf_6p`: a six-pole low-pass.
    Lpf6p,
    /// `hpf_6p`: a six-pole high-pass.
    Hpf6p,
    /// `comb`: a comb filter, which the format does not define.
    Comb,
    /// `pink`: a filter that turns white noise pink, cutting more the higher the frequency.
    Pink,
    /// `lsh`: a low shelf, which boosts or cuts below the cutoff.
    LowShelf,
    /// `hsh`: a high shelf, which boosts or cuts above the cutoff.
    HighShelf,
    /// `peq`: a peaking equalizer.
    Peak,
}

/// The unit in which a source moves a frequency (`fil_mode`, `eqN_mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FrequencyMode {
    /// Cents: hundredths of a semitone, so the same move is a ratio of frequencies.
    Cents,
    /// Hertz, added to the frequency.
    Hertz,
}

/// One of a region's two filters.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct FilterSettings {
    /// The kind of filter (`fil_type`).
    pub kind: FilterType,
    /// The frequency it works around (`cutoff`). `None` leaves the filter out.
    pub cutoff: Option<Hz>,
    /// How much it boosts at the cutoff, in decibels (`resonance`).
    pub resonance: Db,
    /// The boost or cut of a shelf or peak (`fil_gain`).
    pub gain: Db,
    /// The move of the cutoff for each key above the center key (`fil_keytrack`).
    pub keytrack: Cents,
    /// The key at which `keytrack` moves nothing (`fil_keycenter`).
    pub keycenter: NoteNumber,
    /// The move of the cutoff at full velocity (`fil_veltrack`).
    pub veltrack: Cents,
    /// The unit in which sources move the cutoff (`fil_mode`). `None` is cents.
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

/// The shape of an equalizer band (the values of `eqN_type`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum BandType {
    /// `peak`, the default: boosts or cuts around a frequency.
    #[default]
    Peak,
    /// `lshelf`: boosts or cuts everything below it.
    LowShelf,
    /// `hshelf`: boosts or cuts everything above it.
    HighShelf,
}

/// One band of an equalizer, which boosts or cuts a range of frequencies.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct EqualizerBand {
    /// The number N in the band's opcodes.
    pub number: u32,
    /// Its shape (`eqN_type`).
    pub kind: BandType,
    /// Its frequency (`eqN_freq`).
    pub frequency: Hz,
    /// How wide a range it covers, in octaves (`eqN_bw`).
    pub bandwidth: Octaves,
    /// Its boost or cut (`eqN_gain`).
    pub gain: Db,
    /// Whether controllers move it while the note sounds (`eqN_dynamic`).
    pub dynamic: bool,
    /// The unit in which sources move its frequency (`eqN_mode`).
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

/// Noise added to a region's sound.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Noise {
    /// How loud the noise is (`noise_level`). `None` is no noise.
    pub level: Option<Db>,
    /// The filter on the noise (`noise_filter`). `None` is off or unset.
    pub filter: Option<NoiseFilter>,
    /// Whether left and right have their own noise (`noise_stereo`).
    pub stereo: bool,
    /// `noise_step`, from 0 to 100. The specification does not say what it does.
    pub step: Option<u8>,
    /// `noise_tone`, from 0 to 100. The specification does not say what it does.
    pub tone: Option<u8>,
}

/// The values of `noise_filter`: a filter by name, or `on`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NoiseFilter {
    /// `on`, with no kind of filter named.
    On,
    /// A filter of this kind.
    Type(FilterType),
}
