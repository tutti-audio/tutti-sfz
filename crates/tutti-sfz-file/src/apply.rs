//! The opcodes of one region, in the order they are inherited, typed into a [`Region`].

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use tutti_units::{Beat, Bpm, Cents, Db, Hz, Normalized, Octaves, Samples, Seconds, Semitones};

use crate::name::{self, Modifier, Skeleton};
use crate::region::{key, u7};
use crate::target::{self, Modes, Target};
use crate::value::Value;
use crate::*;

/// The header an opcode is inherited from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Level {
    Global,
    Master,
    Group,
    Region,
}

#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub(crate) name: Vec<u8>,
    pub(crate) value: Vec<u8>,
    pub(crate) at: Location,
}

/// A key value as written, before the offsets: `None` is `-1`.
type Key = Option<i64>;

#[derive(Debug, Default)]
struct Keys {
    low: Option<Key>,
    high: Option<Key>,
    center: Option<Key>,
    center_from_sample: bool,
    switch_low: Option<Key>,
    switch_high: Option<Key>,
    last_low: Option<Key>,
    last_high: Option<Key>,
    down: Option<Key>,
    up: Option<Key>,
    previous: Option<Key>,
    default: Option<Key>,
    crossfades: [Option<Key>; 4],
    amp_center: Option<Key>,
    pan_center: Option<Key>,
    position_center: Option<Key>,
    filter_centers: [Option<Key>; 2],
}

#[derive(Debug)]
struct PendingDepth {
    source: DepthSource,
    add: Option<f64>,
    curve: Option<CurveIndex>,
    smooth: Seconds,
    step: Option<f64>,
    at: Location,
    name: Text,
}

#[derive(Debug)]
struct Pending {
    source: Source,
    target: Target,
    amount: Option<f64>,
    curve: Option<CurveIndex>,
    smooth: Seconds,
    step: Option<f64>,
    depth: Vec<PendingDepth>,
    at: Location,
    name: Text,
}

/// The `polyphony` family, with the level each was stated at.
#[derive(Debug, Default)]
pub(crate) struct Limit {
    pub(crate) voices: Option<(Level, u32)>,
    pub(crate) legato: Option<(Level, LegatoPriority)>,
    pub(crate) note_voices: Option<(Level, u32)>,
    pub(crate) self_mask: Option<(Level, bool)>,
    pub(crate) stealing: Option<(Level, u32)>,
}

/// What a region's opcodes state that is not the region's own.
#[derive(Debug, Default)]
pub(crate) struct Aside {
    pub(crate) limit: Limit,
    pub(crate) labels: Vec<(Level, Text)>,
    pub(crate) switch_label: Option<Text>,
    pub(crate) checksum: Option<Text>,
}

/// The offsets `<control>` has in force.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Offsets {
    pub(crate) note: i64,
    pub(crate) octave: i64,
    pub(crate) switch_note: i64,
    pub(crate) switch_octave: i64,
}

impl Offsets {
    fn keys(self) -> i64 {
        self.note.saturating_add(self.octave.saturating_mul(12))
    }

    fn switches(self) -> i64 {
        self.keys()
            .saturating_add(self.switch_note)
            .saturating_add(self.switch_octave.saturating_mul(12))
    }
}

pub(crate) struct Built {
    pub(crate) region: Region,
    /// `sample` as written, with `\` read as `/`.
    pub(crate) sample: Option<Text>,
    pub(crate) aside: Aside,
}

pub(crate) struct Builder<'a> {
    region: Region,
    sample: Option<Text>,
    keys: Keys,
    modes: Modes,
    pending: Vec<Pending>,
    combines: Vec<(Target, Combine)>,
    aside: Aside,
    outputs: u16,
    ignored: &'a mut BTreeSet<Ignored>,
}

pub(crate) fn set<T>(slot: &mut T, value: Option<T>) {
    if let Some(value) = value {
        *slot = value;
    }
}

pub(crate) fn some<T>(slot: &mut Option<T>, value: Option<T>) {
    if value.is_some() {
        *slot = value;
    }
}

pub(crate) fn curve_index(v: &mut Value<'_>) -> Option<CurveIndex> {
    CurveIndex::new(v.bounded(0, 254)? as u8)
}

fn source_number(n: u32) -> SourceNumber {
    SourceNumber::new(u16::try_from(n).unwrap_or(u16::MAX))
}

/// The range of controller `number` in `ranges`, all of it where none is yet stated.
fn controller_range(ranges: &mut Vec<ControllerRange>, number: u32) -> &mut ControllerRange {
    let number = source_number(number);
    let at = match ranges.iter().position(|r| r.number == number) {
        Some(at) => at,
        None => {
            ranges.push(ControllerRange {
                number,
                range: Normalized::MIN..=Normalized::MAX,
            });
            ranges.len() - 1
        }
    };
    &mut ranges[at]
}

/// Sets one end of a controller's range: of 127, or of 1 for an `hd` name.
fn controller_end(
    ranges: &mut Vec<ControllerRange>,
    number: u32,
    high: bool,
    full: f64,
    v: &mut Value<'_>,
) {
    let Some(x) = v.number() else {
        return;
    };
    // `-1` leaves an end unset (`syntax.yml`'s default of the trigger ranges).
    if x < 0.0 {
        return;
    }
    let x = Normalized::clamped(x / full);
    let entry = controller_range(ranges, number);
    let (low, top) = (*entry.range.start(), *entry.range.end());
    entry.range = if high { low..=x } else { x..=top };
}

fn number_of(numbers: &[u32]) -> u32 {
    numbers.first().copied().unwrap_or(1)
}

pub(crate) const FILTER_TYPES: [(&str, FilterType); 23] = [
    ("lpf_1p", FilterType::Lpf1p),
    ("hpf_1p", FilterType::Hpf1p),
    ("lpf_2p", FilterType::Lpf2p),
    ("hpf_2p", FilterType::Hpf2p),
    ("bpf_2p", FilterType::Bpf2p),
    ("brf_2p", FilterType::Brf2p),
    ("bpf_1p", FilterType::Bpf1p),
    ("brf_1p", FilterType::Brf1p),
    ("apf_1p", FilterType::Apf1p),
    ("lpf_2p_sv", FilterType::Lpf2pSv),
    ("hpf_2p_sv", FilterType::Hpf2pSv),
    ("bpf_2p_sv", FilterType::Bpf2pSv),
    ("brf_2p_sv", FilterType::Brf2pSv),
    ("pkf_2p", FilterType::Pkf2p),
    ("lpf_4p", FilterType::Lpf4p),
    ("hpf_4p", FilterType::Hpf4p),
    ("lpf_6p", FilterType::Lpf6p),
    ("hpf_6p", FilterType::Hpf6p),
    ("comb", FilterType::Comb),
    ("pink", FilterType::Pink),
    ("lsh", FilterType::LowShelf),
    ("hsh", FilterType::HighShelf),
    ("peq", FilterType::Peak),
];

pub(crate) const BAND_TYPES: [(&str, BandType); 3] = [
    ("peak", BandType::Peak),
    ("lshelf", BandType::LowShelf),
    ("hshelf", BandType::HighShelf),
];

const CROSSFADE_CURVES: [(&str, CrossfadeCurve); 2] = [
    ("gain", CrossfadeCurve::Gain),
    ("power", CrossfadeCurve::Power),
];

const COMBINES: [(&str, Combine); 2] = [("add", Combine::Add), ("mult", Combine::Multiply)];

impl<'a> Builder<'a> {
    pub(crate) fn new(outputs: u16, ignored: &'a mut BTreeSet<Ignored>) -> Self {
        Self {
            region: Region::default(),
            sample: None,
            keys: Keys::default(),
            modes: Modes::default(),
            pending: Vec::new(),
            combines: Vec::new(),
            aside: Aside::default(),
            outputs,
            ignored,
        }
    }

    pub(crate) fn apply(&mut self, level: Level, entry: &Entry) {
        let at = entry.at;
        let unknown = |ignored: &mut BTreeSet<Ignored>| {
            ignored.insert(Ignored::UnknownOpcode(
                at,
                Text::from(entry.name.as_slice()),
            ));
        };
        let Some(skeleton) = Skeleton::new(&entry.name) else {
            return unknown(self.ignored);
        };
        let mut ignored = core::mem::take(self.ignored);
        let mut v = Value {
            name: &entry.name,
            text: &entry.value,
            at,
            skeleton: &skeleton.text,
            ignored: &mut ignored,
        };
        let known = self.field(level, &skeleton, &mut v) || self.modulation(&skeleton, &mut v);
        *self.ignored = ignored;
        if !known {
            unknown(self.ignored);
        }
    }

    fn filter(&mut self, slot: usize) -> &mut FilterSettings {
        self.region.filters[slot].get_or_insert_with(FilterSettings::default)
    }

    fn band(&mut self, number: u32) -> &mut EqualizerBand {
        let bands = &mut self.region.equalizer;
        let at = match bands.binary_search_by_key(&number, |b| b.number) {
            Ok(at) => at,
            Err(at) => {
                bands.insert(at, EqualizerBand::new(number));
                at
            }
        };
        &mut bands[at]
    }

    fn flex(&mut self, number: u32) -> &mut FlexEnvelope {
        let flex = &mut self.region.envelopes.flex;
        let at = match flex.binary_search_by_key(&number, |e| e.number) {
            Ok(at) => at,
            Err(at) => {
                flex.insert(
                    at,
                    FlexEnvelope {
                        number,
                        points: Vec::new(),
                        count: None,
                        sustain: None,
                        loop_to: None,
                        loop_count: None,
                        dynamic: false,
                        amplitude: false,
                    },
                );
                at
            }
        };
        &mut flex[at]
    }

    fn point(&mut self, envelope: u32, number: u32) -> &mut EnvelopePoint {
        let points = &mut self.flex(envelope).points;
        let at = match points.binary_search_by_key(&number, |p| p.number) {
            Ok(at) => at,
            Err(at) => {
                points.insert(
                    at,
                    EnvelopePoint {
                        number,
                        time: Seconds::new(0.0),
                        level: tutti_units::Bipolar::clamped(0.0),
                        shape: None,
                        curve: None,
                    },
                );
                at
            }
        };
        &mut points[at]
    }

    fn lfo(&mut self, number: u32) -> &mut Lfo {
        let lfos = &mut self.region.lfos.assigned;
        let at = match lfos.binary_search_by_key(&number, |l| l.0) {
            Ok(at) => at,
            Err(at) => {
                lfos.insert(at, (number, Lfo::default()));
                at
            }
        };
        &mut lfos[at].1
    }

    fn sub_wave(&mut self, lfo: u32, number: u32) -> &mut SubWave {
        let waves = &mut self.lfo(lfo).waves;
        let at = match waves.binary_search_by_key(&number, |w| w.number) {
            Ok(at) => at,
            Err(at) => {
                waves.insert(
                    at,
                    SubWave {
                        number,
                        wave: 1,
                        offset: 0.0,
                        ratio: 1.0,
                        scale: 1.0,
                    },
                );
                at
            }
        };
        &mut waves[at]
    }

    fn controller_fade(&mut self, number: u32) -> &mut ControllerFade {
        let fades = &mut self.region.amplifier.crossfades.controllers;
        let number = source_number(number);
        let at = match fades.iter().position(|f| f.number == number) {
            Some(at) => at,
            None => {
                let ends = Fade {
                    start: u7(0),
                    end: u7(0),
                };
                fades.push(ControllerFade {
                    number,
                    fade_in: ends,
                    fade_out: Fade {
                        start: u7(127),
                        end: u7(127),
                    },
                });
                fades.len() - 1
            }
        };
        &mut fades[at]
    }

    fn release_stage(&mut self, number: u32) -> &mut ReleaseDecayStage {
        let stages = &mut self.region.amplifier.release_decay_stages;
        let at = match stages.binary_search_by_key(&number, |s| s.number) {
            Ok(at) => at,
            Err(at) => {
                stages.insert(
                    at,
                    ReleaseDecayStage {
                        number,
                        time: None,
                        rate: None,
                    },
                );
                at
            }
        };
        &mut stages[at]
    }

    /// An opcode that sets a value of the region. `false` where the name is none of these.
    fn field(&mut self, level: Level, name: &Skeleton, v: &mut Value<'_>) -> bool {
        let n = &name.numbers;
        let base = name::canonical(&name.text);
        self.sound(level, base, n, v)
            || self.selection(level, base, n, v)
            || self.amplifier(base, n, v)
            || self.shaping(base, n, v)
            || self.generators(base, n, v)
    }

    /// Sample playback, the oscillator, pitch and the voice's lifecycle.
    fn sound(&mut self, level: Level, base: &str, n: &[u32], v: &mut Value<'_>) -> bool {
        let seconds = |v: &mut Value<'_>| v.number().map(Seconds::new);
        let cents = |v: &mut Value<'_>| v.number().map(Cents::new);
        let beat = |v: &mut Value<'_>| v.number().map(Beat::new);
        let samples = |v: &mut Value<'_>| {
            let n = v.integer()?;
            Some(Samples::new(
                usize::try_from(n.max(0)).unwrap_or(usize::MAX),
            ))
        };
        let play = &mut self.region.playback;
        match base {
            "sample" => {
                if let Some(path) = v.text() {
                    let mut path = path.as_bytes().to_vec();
                    for b in &mut path {
                        if *b == b'\\' {
                            *b = b'/';
                        }
                    }
                    self.sample = Some(Text::from(path.as_slice()));
                }
            }
            "count" => some(&mut play.count, v.count()),
            "delay" => set(&mut play.delay, seconds(v)),
            "delay_samples" => set(&mut play.delay_samples, samples(v)),
            "delay_beats" => set(&mut play.delay_beats, beat(v)),
            "sync_beats" => some(&mut play.sync_beats, beat(v)),
            "sync_offset" => set(&mut play.sync_offset, beat(v)),
            "stop_beats" => some(&mut play.stop_beats, beat(v)),
            "offset" => set(&mut play.offset, samples(v)),
            "offset_mode" => set(
                &mut play.offset_mode,
                v.keyword(&[
                    ("samples", OffsetMode::Samples),
                    ("percent", OffsetMode::Percent),
                ]),
            ),
            "end" => {
                if v.text == b"-1" {
                    play.end = Some(End::Muted);
                } else {
                    some(&mut play.end, samples(v).map(End::Frame));
                }
            }
            "loop_mode" => some(
                &mut play.loop_mode,
                v.keyword(&[
                    ("no_loop", LoopMode::NoLoop),
                    ("one_shot", LoopMode::OneShot),
                    ("loop_continuous", LoopMode::Continuous),
                    ("loop_sustain", LoopMode::Sustain),
                ]),
            ),
            "loop_start" => some(&mut play.loop_start, samples(v)),
            "loop_end" => some(&mut play.loop_end, samples(v)),
            "loop_end_offset" => set(&mut play.loop_end_offset, v.bounded(-1, 0).map(|x| x as i8)),
            "loop_type" => set(
                &mut play.loop_type,
                v.keyword(&[
                    ("forward", LoopType::Forward),
                    ("backward", LoopType::Backward),
                    ("alternate", LoopType::Alternate),
                ]),
            ),
            "loop_count" => some(&mut play.loop_count, v.count()),
            "loop_crossfade" => set(&mut play.loop_crossfade, seconds(v)),
            "loop_tune" => set(&mut play.loop_tune, cents(v)),
            "direction" => set(
                &mut play.direction,
                v.keyword(&[
                    ("forward", PlayDirection::Forward),
                    ("reverse", PlayDirection::Reverse),
                ]),
            ),
            "reverse_loccN" => {
                controller_end(&mut play.reverse_when, number_of(n), false, 127.0, v)
            }
            "reverse_hiccN" => controller_end(&mut play.reverse_when, number_of(n), true, 127.0, v),
            "sample_fadeout" => set(&mut play.sample_fadeout, seconds(v)),
            "sample_dyn_paramN" => {
                if let Some(x) = v.number() {
                    let number = number_of(n);
                    play.dynamic_parameters.retain(|(i, _)| *i != number);
                    play.dynamic_parameters.push((number, x));
                }
            }
            "waveguide" => set(&mut play.waveguide, v.switch()),
            "hint_ram_based" => set(&mut play.ram_based, v.flag()),
            "sample_quality" => some(&mut play.quality, v.bounded(1, 10).map(|x| x as u8)),
            "mdN" if n == [5] => some(&mut self.aside.checksum, v.text()),
            "oscillator" => some(&mut self.region.oscillator.enabled, v.switch()),
            "oscillator_mode" => set(
                &mut self.region.oscillator.mode,
                v.bounded(0, 2).map(|x| x as u8),
            ),
            "oscillator_multi" => some(
                &mut self.region.oscillator.voices,
                v.bounded(1, 9).map(|x| x as u8),
            ),
            "oscillator_phase" => some(&mut self.region.oscillator.phase, v.number()),
            "oscillator_detune" => set(&mut self.region.oscillator.detune, cents(v)),
            "oscillator_mod_depth" => set(&mut self.region.oscillator.mod_depth, v.number()),
            "oscillator_quality" => some(
                &mut self.region.oscillator.quality,
                v.bounded(0, 3).map(|x| x as u8),
            ),
            "oscillator_table_size" => some(&mut self.region.oscillator.table_size, v.count()),
            "pitch_keycenter" => {
                if v.text == b"sample" {
                    self.keys.center_from_sample = true;
                } else if let Some(k) = v.key() {
                    self.keys.center = Some(k);
                    self.keys.center_from_sample = false;
                }
            }
            "pitch_keytrack" => set(&mut self.region.pitch.keytrack, cents(v)),
            "pitch_veltrack" => set(&mut self.region.pitch.veltrack, cents(v)),
            "tune" => set(&mut self.region.pitch.tune, cents(v)),
            "global_tune" => set(&mut self.region.pitch.global_tune, cents(v)),
            "master_tune" => set(&mut self.region.pitch.master_tune, cents(v)),
            "group_tune" => set(&mut self.region.pitch.group_tune, cents(v)),
            "transpose" => set(
                &mut self.region.pitch.transpose,
                v.number().map(Semitones::new),
            ),
            "bend_up" => set(&mut self.region.pitch.bend_up, cents(v)),
            "bend_down" => set(&mut self.region.pitch.bend_down, cents(v)),
            "bend_step" => {
                if let Some(x) = cents(v) {
                    self.region.pitch.bend_step_up = x;
                    self.region.pitch.bend_step_down = x;
                }
            }
            "bend_stepup" => set(&mut self.region.pitch.bend_step_up, cents(v)),
            "bend_stepdown" => set(&mut self.region.pitch.bend_step_down, cents(v)),
            "bend_smooth" => set(
                &mut self.region.pitch.bend_smooth,
                v.number().map(|ms| Seconds::new(ms / 1000.0)),
            ),
            "group" => set(&mut self.region.lifecycle.group, v.integer().map(saturate)),
            "off_by" => set(&mut self.region.lifecycle.off_by, v.integer().map(saturate)),
            "off_mode" => set(
                &mut self.region.lifecycle.off_mode,
                v.keyword(&[
                    ("fast", OffMode::Fast),
                    ("normal", OffMode::Normal),
                    ("time", OffMode::Time),
                ]),
            ),
            "off_curve" => set(
                &mut self.region.lifecycle.off_curve,
                v.bounded(-2, 10).map(|x| x as i8),
            ),
            "off_shape" => set(&mut self.region.lifecycle.off_shape, v.number()),
            "off_time" => set(&mut self.region.lifecycle.off_time, seconds(v)),
            "rt_dead" => set(&mut self.region.lifecycle.rt_dead, v.switch()),
            "output" => {
                let most = i64::from(self.outputs.saturating_sub(1));
                set(
                    &mut self.region.lifecycle.output,
                    v.bounded(0, most).map(|x| x as u16),
                );
            }
            "polyphony" => {
                let priority = match v.text {
                    b"legato_high" => Some(LegatoPriority::High),
                    b"legato_last" => Some(LegatoPriority::Last),
                    b"legato_low" => Some(LegatoPriority::Low),
                    _ => None,
                };
                match priority {
                    Some(priority) => self.aside.limit.legato = Some((level, priority)),
                    None => some(&mut self.aside.limit.voices, v.count().map(|x| (level, x))),
                }
            }
            "note_polyphony" => some(
                &mut self.aside.limit.note_voices,
                v.count().map(|x| (level, x)),
            ),
            "note_selfmask" => some(
                &mut self.aside.limit.self_mask,
                v.switch().map(|x| (level, x)),
            ),
            "polyphony_stealing" => some(
                &mut self.aside.limit.stealing,
                v.count().map(|x| (level, x)),
            ),
            "global_label" | "master_label" | "group_label" | "region_label" => {
                if let Some(text) = v.text() {
                    let level = match base {
                        "global_label" => Level::Global,
                        "master_label" => Level::Master,
                        "group_label" => Level::Group,
                        _ => Level::Region,
                    };
                    self.aside.labels.push((level, text));
                }
            }
            "sw_label" => some(&mut self.aside.switch_label, v.text()),
            "effectN" => match n.first() {
                Some(&bus @ 1..=4) => set(&mut self.region.sends[bus as usize - 1], v.percent()),
                _ => return false,
            },
            _ => return false,
        }
        true
    }

    /// Key and velocity ranges, controller conditions, switches and triggers.
    fn selection(&mut self, _level: Level, base: &str, n: &[u32], v: &mut Value<'_>) -> bool {
        let number = number_of(n);
        let note = |slot: &mut Option<Key>, v: &mut Value<'_>| some(slot, v.key());
        let u7_end = |range: &mut core::ops::RangeInclusive<_>, high: bool, v: &mut Value<'_>| {
            if let Some(x) = v.u7() {
                *range = if high {
                    *range.start()..=x
                } else {
                    x..=*range.end()
                };
            }
        };
        let conditions = &mut self.region.conditions;
        match base {
            "key" => {
                if let Some(k) = v.key() {
                    self.keys.low = Some(k);
                    self.keys.high = Some(k);
                    self.keys.center = Some(k);
                    self.keys.center_from_sample = false;
                }
            }
            "lokey" => note(&mut self.keys.low, v),
            "hikey" => note(&mut self.keys.high, v),
            "lovel" => u7_end(&mut self.region.velocities.0, false, v),
            "hivel" => u7_end(&mut self.region.velocities.0, true, v),
            "lochanaft" => u7_end(&mut conditions.channel_pressure, false, v),
            "hichanaft" => u7_end(&mut conditions.channel_pressure, true, v),
            "lopolyaft" => u7_end(&mut conditions.poly_pressure, false, v),
            "hipolyaft" => u7_end(&mut conditions.poly_pressure, true, v),
            "loprog" => u7_end(&mut conditions.programs, false, v),
            "hiprog" => u7_end(&mut conditions.programs, true, v),
            "lochan" | "hichan" => {
                if let Some(x) = v.bounded(1, 16) {
                    let (low, high) = (*conditions.channels.start(), *conditions.channels.end());
                    conditions.channels = if base == "lochan" {
                        x as u8..=high
                    } else {
                        low..=x as u8
                    };
                }
            }
            "lobend" | "hibend" => {
                if let Some(x) = v.bounded(-8192, 8192) {
                    let (low, high) = (*conditions.bend.start(), *conditions.bend.end());
                    conditions.bend = if base == "lobend" {
                        x as i16..=high
                    } else {
                        low..=x as i16
                    };
                }
            }
            "lobpm" => some(&mut conditions.tempo_at_least, v.number().map(Bpm::clamped)),
            "hibpm" => some(&mut conditions.tempo_below, v.number().map(Bpm::clamped)),
            "lorand" | "hirand" => {
                if let Some(x) = v.number().map(Normalized::clamped) {
                    let (low, high) = (*conditions.random.start(), *conditions.random.end());
                    conditions.random = if base == "lorand" { x..=high } else { low..=x };
                }
            }
            "loccN" => controller_end(&mut conditions.controllers, number, false, 127.0, v),
            "hiccN" => controller_end(&mut conditions.controllers, number, true, 127.0, v),
            "lohdccN" => controller_end(&mut conditions.controllers, number, false, 1.0, v),
            "hihdccN" => controller_end(&mut conditions.controllers, number, true, 1.0, v),
            "seq_length" => set(
                &mut conditions.sequence_length,
                v.bounded(1, 100).map(|x| x as u8),
            ),
            "seq_position" => set(
                &mut conditions.sequence_position,
                v.bounded(1, 100).map(|x| x as u8),
            ),
            "lotimer" => some(&mut conditions.since_at_least, v.number().map(Seconds::new)),
            "hitimer" => some(&mut conditions.since_at_most, v.number().map(Seconds::new)),
            "sustain_cc" | "sostenuto_cc" => {
                if let Some(x) = v.count() {
                    let pedals = &mut self.region.pedals;
                    let pedal = if base == "sustain_cc" {
                        &mut pedals.sustain
                    } else {
                        &mut pedals.sostenuto
                    };
                    pedal.controller = source_number(x);
                }
            }
            "sustain_lo" => set(&mut self.region.pedals.sustain.threshold, v.number()),
            "sustain_sw" => set(&mut self.region.pedals.sustain.enabled, v.switch()),
            "sostenuto_sw" => set(&mut self.region.pedals.sostenuto.enabled, v.switch()),
            "sostenuto_lo" => set(&mut self.region.pedals.sostenuto.threshold, v.number()),
            "sw_lokey" => note(&mut self.keys.switch_low, v),
            "sw_hikey" => note(&mut self.keys.switch_high, v),
            "sw_last" => {
                if let Some(k) = v.key() {
                    self.keys.last_low = Some(k);
                    self.keys.last_high = Some(k);
                }
            }
            "sw_lolast" => note(&mut self.keys.last_low, v),
            "sw_hilast" => note(&mut self.keys.last_high, v),
            "sw_down" => note(&mut self.keys.down, v),
            "sw_up" => note(&mut self.keys.up, v),
            "sw_previous" => note(&mut self.keys.previous, v),
            "sw_default" => note(&mut self.keys.default, v),
            "sw_vel" => set(
                &mut conditions.switches.velocity,
                v.keyword(&[
                    ("current", SwitchVelocity::Current),
                    ("previous", SwitchVelocity::Previous),
                ]),
            ),
            "trigger" => set(
                &mut self.region.trigger.kind,
                v.keyword(&[
                    ("attack", TriggerKind::Attack),
                    ("release", TriggerKind::Release),
                    ("first", TriggerKind::First),
                    ("legato", TriggerKind::Legato),
                    ("release_key", TriggerKind::ReleaseKey),
                ]),
            ),
            "on_loccN" => controller_end(&mut self.region.trigger.on, number, false, 127.0, v),
            "on_hiccN" => controller_end(&mut self.region.trigger.on, number, true, 127.0, v),
            "on_lohdccN" => controller_end(&mut self.region.trigger.on, number, false, 1.0, v),
            "on_hihdccN" => controller_end(&mut self.region.trigger.on, number, true, 1.0, v),
            "stop_loccN" => controller_end(&mut self.region.trigger.stop, number, false, 127.0, v),
            "stop_hiccN" => controller_end(&mut self.region.trigger.stop, number, true, 127.0, v),
            "stop_lohdccN" => controller_end(&mut self.region.trigger.stop, number, false, 1.0, v),
            "stop_hihdccN" => controller_end(&mut self.region.trigger.stop, number, true, 1.0, v),
            _ => return false,
        }
        true
    }

    /// Levels, panning, velocity and crossfades.
    fn amplifier(&mut self, base: &str, n: &[u32], v: &mut Value<'_>) -> bool {
        let db = |v: &mut Value<'_>| v.number().map(Db::new);
        let number = number_of(n);
        let amp = &mut self.region.amplifier;
        match base {
            "volume" => set(&mut amp.volume, db(v)),
            "global_volume" => set(&mut amp.global_volume, db(v)),
            "master_volume" => set(&mut amp.master_volume, db(v)),
            "group_volume" => set(&mut amp.group_volume, db(v)),
            "amplitude" => set(&mut amp.amplitude, v.percent()),
            "global_amplitude" => set(&mut amp.global_amplitude, v.percent()),
            "master_amplitude" => set(&mut amp.master_amplitude, v.percent()),
            "group_amplitude" => set(&mut amp.group_amplitude, v.percent()),
            "pan" => set(&mut amp.pan, v.signed_percent()),
            "pan_law" => some(
                &mut amp.pan_law,
                v.keyword(&[("mma", PanLaw::Mma), ("balance", PanLaw::Balance)]),
            ),
            "pan_keycenter" => some(&mut self.keys.pan_center, v.key()),
            "pan_keytrack" => set(&mut amp.pan_keytrack, v.signed_percent()),
            "pan_veltrack" => set(&mut amp.pan_veltrack, v.signed_percent()),
            "width" => {
                if let Some(x) = v.number() {
                    amp.width = Width {
                        amount: tutti_units::StereoWidth::clamped(x.abs() / 100.0),
                        swapped: x < 0.0,
                    };
                }
            }
            "position" => set(&mut amp.position, v.signed_percent()),
            "position_keycenter" => some(&mut self.keys.position_center, v.key()),
            "position_keytrack" => set(&mut amp.position_keytrack, v.number()),
            "position_veltrack" => set(&mut amp.position_veltrack, v.number()),
            "amp_keycenter" => some(&mut self.keys.amp_center, v.key()),
            "amp_keytrack" => set(&mut amp.keytrack, db(v)),
            "amp_veltrack" => set(&mut amp.veltrack, v.signed_percent()),
            "amp_veltrack_random" => set(&mut amp.veltrack_random, v.signed_percent()),
            "amp_velcurve_N" => match u8::try_from(number) {
                Ok(velocity @ 0..=127) => {
                    if let Some(x) = v.number() {
                        let velocity = u7(velocity);
                        amp.velocity_curve.retain(|(at, _)| *at != velocity);
                        amp.velocity_curve.push((velocity, Normalized::clamped(x)));
                        amp.velocity_curve.sort_by_key(|(at, _)| at.get());
                    }
                }
                _ => return false,
            },
            "phase" => set(
                &mut amp.inverted,
                v.keyword(&[("normal", false), ("invert", true)]),
            ),
            "rt_decay" => set(&mut amp.release_decay, db(v)),
            "rt_decayN" => some(&mut self.release_stage(number).rate, db(v)),
            "rt_decayN_time" => some(
                &mut self.release_stage(number).time,
                v.number().map(Seconds::new),
            ),
            "xf_keycurve" => set(&mut amp.crossfades.key_curve, v.keyword(&CROSSFADE_CURVES)),
            "xf_velcurve" => set(
                &mut amp.crossfades.velocity_curve,
                v.keyword(&CROSSFADE_CURVES),
            ),
            "xf_cccurve" => set(
                &mut amp.crossfades.controller_curve,
                v.keyword(&CROSSFADE_CURVES),
            ),
            "xfin_lokey" => some(&mut self.keys.crossfades[0], v.key()),
            "xfin_hikey" => some(&mut self.keys.crossfades[1], v.key()),
            "xfout_lokey" => some(&mut self.keys.crossfades[2], v.key()),
            "xfout_hikey" => some(&mut self.keys.crossfades[3], v.key()),
            "xfin_lovel" => set(&mut amp.crossfades.velocity_in.start, v.u7()),
            "xfin_hivel" => set(&mut amp.crossfades.velocity_in.end, v.u7()),
            "xfout_lovel" => set(&mut amp.crossfades.velocity_out.start, v.u7()),
            "xfout_hivel" => set(&mut amp.crossfades.velocity_out.end, v.u7()),
            "xfin_loccN" => set(&mut self.controller_fade(number).fade_in.start, v.u7()),
            "xfin_hiccN" => set(&mut self.controller_fade(number).fade_in.end, v.u7()),
            "xfout_loccN" => set(&mut self.controller_fade(number).fade_out.start, v.u7()),
            "xfout_hiccN" => set(&mut self.controller_fade(number).fade_out.end, v.u7()),
            _ => return false,
        }
        true
    }

    /// The filters, the equalizer and the noise generator.
    fn shaping(&mut self, base: &str, n: &[u32], v: &mut Value<'_>) -> bool {
        let db = |v: &mut Value<'_>| v.number().map(Db::new);
        let cents = |v: &mut Value<'_>| v.number().map(Cents::new);
        // `cutoff2`, `resonance2` and `fil2_*` name the second filter.
        let (base, slot) = match (base, n) {
            ("cutoffN", [2]) => ("cutoff", 1),
            ("resonanceN", [2]) => ("resonance", 1),
            ("filN_gain", [2]) => ("fil_gain", 1),
            ("filN_keycenter", [2]) => ("fil_keycenter", 1),
            ("filN_keytrack", [2]) => ("fil_keytrack", 1),
            ("filN_mode", [2]) => ("fil_mode", 1),
            ("filN_type", [2]) => ("fil_type", 1),
            ("filN_veltrack", [2]) => ("fil_veltrack", 1),
            _ => (base, 0),
        };
        match base {
            "cutoff" => some(&mut self.filter(slot).cutoff, v.number().map(Hz::new)),
            "resonance" => set(&mut self.filter(slot).resonance, db(v)),
            "fil_gain" => set(&mut self.filter(slot).gain, db(v)),
            "fil_keytrack" => set(&mut self.filter(slot).keytrack, cents(v)),
            "fil_keycenter" => some(&mut self.keys.filter_centers[slot], v.key()),
            "fil_veltrack" => set(&mut self.filter(slot).veltrack, cents(v)),
            "fil_type" => set(&mut self.filter(slot).kind, v.keyword(&FILTER_TYPES)),
            "fil_mode" => {
                let mode = frequency_mode(v);
                some(&mut self.modes.filters[slot], mode);
                some(&mut self.filter(slot).mode, mode);
            }
            "eqN_type" => set(&mut self.band(number_of(n)).kind, v.keyword(&BAND_TYPES)),
            "eqN_freq" => set(
                &mut self.band(number_of(n)).frequency,
                v.number().map(Hz::new),
            ),
            "eqN_bw" => set(
                &mut self.band(number_of(n)).bandwidth,
                v.number().map(Octaves::new),
            ),
            "eqN_gain" => set(&mut self.band(number_of(n)).gain, db(v)),
            "eqN_dynamic" => set(&mut self.band(number_of(n)).dynamic, v.flag()),
            "eqN_mode" => {
                if let Some(mode) = frequency_mode(v) {
                    let number = number_of(n);
                    self.modes.bands.retain(|(i, _)| *i != number);
                    self.modes.bands.push((number, mode));
                    self.band(number).mode = Some(mode);
                }
            }
            "noise_level" => some(&mut self.region.noise.level, db(v)),
            "noise_filter" => {
                if v.text == b"off" {
                    self.region.noise.filter = None;
                } else if v.text == b"on" {
                    self.region.noise.filter = Some(NoiseFilter::On);
                } else {
                    some(
                        &mut self.region.noise.filter,
                        v.keyword(&FILTER_TYPES).map(NoiseFilter::Type),
                    );
                }
            }
            "noise_stereo" => set(&mut self.region.noise.stereo, v.switch()),
            "noise_step" => some(
                &mut self.region.noise.step,
                v.bounded(0, 100).map(|x| x as u8),
            ),
            "noise_tone" => some(
                &mut self.region.noise.tone,
                v.bounded(0, 100).map(|x| x as u8),
            ),
            _ => return false,
        }
        true
    }

    /// The settings of the envelopes and LFOs themselves.
    fn generators(&mut self, base: &str, n: &[u32], v: &mut Value<'_>) -> bool {
        let seconds = |v: &mut Value<'_>| v.number().map(Seconds::new);
        let first = number_of(n);
        let second = n.get(1).copied().unwrap_or(1);
        if let Some((generator, field)) = base.split_once('_') {
            let envelopes = &mut self.region.envelopes;
            let envelope = match generator {
                "ampeg" => Some(&mut envelopes.amplitude),
                "pitcheg" => Some(&mut envelopes.pitch),
                "fileg" => Some(&mut envelopes.filter),
                _ => None,
            };
            if let Some(envelope) = envelope {
                match field {
                    "delay" => set(&mut envelope.delay, seconds(v)),
                    "start" => set(&mut envelope.start, v.percent()),
                    "attack" => set(&mut envelope.attack, seconds(v)),
                    "hold" => set(&mut envelope.hold, seconds(v)),
                    "decay" => set(&mut envelope.decay, seconds(v)),
                    "sustain" => set(&mut envelope.sustain, v.percent()),
                    "release" => set(&mut envelope.release, seconds(v)),
                    "attack_shape" => set(&mut envelope.attack_shape, v.number()),
                    "decay_shape" => set(&mut envelope.decay_shape, v.number()),
                    "release_shape" => set(&mut envelope.release_shape, v.number()),
                    "decay_zero" => set(&mut envelope.decay_zero, v.flag()),
                    "release_zero" => set(&mut envelope.release_zero, v.flag()),
                    "dynamic" => set(&mut envelope.dynamic, v.flag()),
                    _ => return false,
                }
                return true;
            }
            let lfos = &mut self.region.lfos;
            let lfo = match generator {
                "amplfo" => Some(&mut lfos.amplitude),
                "pitchlfo" => Some(&mut lfos.pitch),
                "fillfo" => Some(&mut lfos.filter),
                _ => None,
            };
            if let Some(lfo) = lfo {
                match field {
                    "delay" => set(&mut lfo.delay, seconds(v)),
                    "fade" => set(&mut lfo.fade, seconds(v)),
                    "freq" => set(&mut lfo.frequency, v.number().map(Hz::new)),
                    _ => return false,
                }
                return true;
            }
        }
        match base {
            "egN_points" => some(&mut self.flex(first).count, v.count()),
            "egN_sustain" => some(&mut self.flex(first).sustain, v.count()),
            "egN_loop" => some(&mut self.flex(first).loop_to, v.count()),
            "egN_loop_count" => some(&mut self.flex(first).loop_count, v.count()),
            "egN_dynamic" => set(&mut self.flex(first).dynamic, v.flag()),
            "egN_ampeg" => set(&mut self.flex(first).amplitude, v.flag()),
            "egN_timeN" => set(&mut self.point(first, second).time, seconds(v)),
            "egN_levelN" => set(
                &mut self.point(first, second).level,
                v.number().map(tutti_units::Bipolar::clamped),
            ),
            "egN_shapeN" => some(&mut self.point(first, second).shape, v.number()),
            "egN_curveN" => some(&mut self.point(first, second).curve, curve_index(v)),
            "lfoN_freq" => set(&mut self.lfo(first).frequency, v.number().map(Hz::new)),
            "lfoN_delay" => set(&mut self.lfo(first).delay, seconds(v)),
            "lfoN_fade" => set(&mut self.lfo(first).fade, seconds(v)),
            "lfoN_phase" => set(&mut self.lfo(first).phase, v.number()),
            "lfoN_count" => some(&mut self.lfo(first).count, v.count()),
            "lfoN_steps" => some(&mut self.lfo(first).step_count, v.count()),
            // Milliseconds, as the smoothing of a controller is (`modulations/smoothccN`).
            "lfoN_smooth" => set(&mut self.lfo(first).smooth, milliseconds(v)),
            "lfoN_stepN" => {
                if let Some(x) = v.signed_percent() {
                    let steps = &mut self.lfo(first).steps;
                    steps.retain(|(i, _)| *i != second);
                    steps.push((second, x));
                    steps.sort_by_key(|(i, _)| *i);
                }
            }
            "lfoN_wave" => set(&mut self.sub_wave(first, 1).wave, v.integer().map(saturate)),
            "lfoN_waveN" => set(
                &mut self.sub_wave(first, second).wave,
                v.integer().map(saturate),
            ),
            "lfoN_offset" => set(&mut self.sub_wave(first, 1).offset, v.number()),
            "lfoN_offsetN" => set(&mut self.sub_wave(first, second).offset, v.number()),
            "lfoN_ratio" => set(&mut self.sub_wave(first, 1).ratio, v.number()),
            "lfoN_ratioN" => set(&mut self.sub_wave(first, second).ratio, v.number()),
            "lfoN_scale" => set(&mut self.sub_wave(first, 1).scale, v.number()),
            "lfoN_scaleN" => set(&mut self.sub_wave(first, second).scale, v.number()),
            _ => return false,
        }
        true
    }

    fn variable(&mut self, number: u32) -> &mut Variable {
        let variables = &mut self.region.variables;
        let at = match variables.binary_search_by_key(&number, |x| x.number) {
            Ok(at) => at,
            Err(at) => {
                variables.insert(
                    at,
                    Variable {
                        number,
                        combine: Combine::Add,
                        sources: Vec::new(),
                    },
                );
                at
            }
        };
        &mut variables[at]
    }

    /// The controllers of a `varNN`.
    fn variable_source(&mut self, name: &Skeleton, v: &mut Value<'_>) -> bool {
        let &[variable, controller] = name.numbers.as_slice() else {
            return false;
        };
        let curve = name.text == "varN_curveccN";
        if !curve && name.text != "varN_onccN" {
            return false;
        }
        let number = source_number(controller);
        let sources = &mut self.variable(variable).sources;
        let at = match sources.iter().position(|s| s.number == number) {
            Some(at) => at,
            None => {
                sources.push(VariableSource {
                    number,
                    amount: Normalized::MIN,
                    curve: None,
                });
                sources.len() - 1
            }
        };
        if curve {
            some(&mut sources[at].curve, curve_index(v));
        } else if let Some(x) = v.number() {
            sources[at].amount = Normalized::clamped(x);
        }
        true
    }

    fn pending(&mut self, source: Source, target: Target, v: &Value<'_>) -> &mut Pending {
        let at = self
            .pending
            .iter()
            .position(|p| p.source == source && p.target == target);
        let at = match at {
            Some(at) => at,
            None => {
                self.pending.push(Pending {
                    source,
                    target,
                    amount: None,
                    curve: None,
                    smooth: Seconds::new(0.0),
                    step: None,
                    depth: Vec::new(),
                    at: v.at,
                    name: v.name(),
                });
                self.pending.len() - 1
            }
        };
        &mut self.pending[at]
    }

    /// An opcode that joins a source to a target. `false` where the name is none of these.
    fn modulation(&mut self, name: &Skeleton, v: &mut Value<'_>) -> bool {
        if name.text == "varN_mod" {
            let number = number_of(&name.numbers);
            set(&mut self.variable(number).combine, v.keyword(&COMBINES));
            return true;
        }
        if self.variable_source(name, v) {
            return true;
        }
        // `X_mod=add|mult`.
        if let Some(stem) = name.text.strip_suffix("_mod") {
            let target = Target::new(name::canonical(stem), &name.numbers);
            if target.amount(0.0, &self.modes).is_some() {
                if let Some(combine) = v.keyword(&COMBINES) {
                    self.combines.push((target, combine));
                }
                return true;
            }
        }
        if let Some(stem) = name.text.strip_suffix("_random") {
            let target = Target::new(target::drawn(stem), &name.numbers);
            if target.amount(0.0, &self.modes).is_some() {
                let x = v.number();
                let pending = self.pending(Source::Random, target, v);
                some(&mut pending.amount, x);
                return true;
            }
        }
        // `X_vel2Y`: velocity moving `X_Y`. The `2` reads as a number.
        if let Some((head, tail)) = name.text.split_once("_velN") {
            let at = head.matches('N').count();
            if name.numbers.get(at) != Some(&2) {
                return false;
            }
            let mut numbers = name.numbers.clone();
            numbers.remove(at);
            let mut stem = String::from(head);
            stem.push('_');
            stem.push_str(tail);
            return self.join(
                &stem,
                &numbers,
                Modifier::Controller,
                Some(DepthSource::Velocity),
                v,
            );
        }
        if let Some((stem, numbers, modifier, controller)) = name::modifier(name) {
            let source = match (modifier, controller) {
                (Modifier::ChannelPressure, _) => Some(DepthSource::ChannelPressure),
                (Modifier::PolyPressure, _) => Some(DepthSource::PolyPressure),
                (_, Some(n)) => Some(DepthSource::Controller(source_number(n))),
                (_, None) => None,
            };
            if self.join(stem, numbers, modifier, source, v) {
                return true;
            }
        }
        // The depth of an envelope or LFO, or a `varNN` moving a target.
        if let Some(rest) = name.text.strip_prefix("varN_") {
            let Some((&number, numbers)) = name.numbers.split_first() else {
                return false;
            };
            let target = Target::new(name::canonical(rest), numbers);
            if target.amount(0.0, &self.modes).is_none() {
                return false;
            }
            let x = v.number();
            let pending = self.pending(Source::Variable(number), target, v);
            some(&mut pending.amount, x);
            return true;
        }
        let Some((source, target)) = target::generated(name::canonical(&name.text), &name.numbers)
        else {
            return false;
        };
        let x = v.number();
        let pending = self.pending(source, target, v);
        some(&mut pending.amount, x);
        true
    }

    /// A modifier on `stem`: on its own entry, or on the depth of an envelope's or LFO's.
    fn join(
        &mut self,
        stem: &str,
        numbers: &[u32],
        modifier: Modifier,
        by: Option<DepthSource>,
        v: &mut Value<'_>,
    ) -> bool {
        let stem = name::canonical(stem);
        if let Some((source, target)) = target::generated(stem, numbers) {
            // `egN_pan_curve` names the curve of the entry itself.
            let Some(by) = by else {
                let curve = curve_index(v);
                let pending = self.pending(source, target, v);
                some(&mut pending.curve, curve);
                return true;
            };
            let (at, written) = (v.at, v.name());
            let value = Self::part(modifier, v);
            let pending = self.pending(source, target, v);
            let found = pending.depth.iter().position(|d| d.source == by);
            let index = found.unwrap_or_else(|| {
                pending.depth.push(PendingDepth {
                    source: by,
                    add: None,
                    curve: None,
                    smooth: Seconds::new(0.0),
                    step: None,
                    at,
                    name: written,
                });
                pending.depth.len() - 1
            });
            let depth = &mut pending.depth[index];
            match value {
                Part::Depth(x) => some(&mut depth.add, x),
                Part::Curve(x) => some(&mut depth.curve, x),
                Part::Smooth(x) => set(&mut depth.smooth, x),
                Part::Step(x) => some(&mut depth.step, x),
            }
            return true;
        }
        let target = Target::new(stem, numbers);
        if target.amount(0.0, &self.modes).is_none() {
            return false;
        }
        let source = match by {
            Some(DepthSource::Controller(n)) => Source::Controller(n),
            Some(DepthSource::Velocity) => Source::Velocity,
            Some(DepthSource::ChannelPressure) => Source::ChannelPressure,
            Some(DepthSource::PolyPressure) => Source::PolyPressure,
            None => return false,
        };
        let value = Self::part(modifier, v);
        let pending = self.pending(source, target, v);
        match value {
            Part::Depth(x) => some(&mut pending.amount, x),
            Part::Curve(x) => some(&mut pending.curve, x),
            Part::Smooth(x) => set(&mut pending.smooth, x),
            Part::Step(x) => some(&mut pending.step, x),
        }
        true
    }

    fn part(modifier: Modifier, v: &mut Value<'_>) -> Part {
        match modifier {
            Modifier::Curve => Part::Curve(curve_index(v)),
            // Milliseconds (`modulations/smoothccN`).
            Modifier::Smooth => Part::Smooth(milliseconds(v)),
            Modifier::Step => Part::Step(v.number()),
            _ => Part::Depth(v.number()),
        }
    }

    pub(crate) fn finish(mut self, offsets: Offsets, stated: Location) -> Built {
        self.finish_keys(offsets, stated);
        self.finish_modulations();
        Built {
            region: self.region,
            sample: self.sample,
            aside: self.aside,
        }
    }

    fn finish_keys(&mut self, offsets: Offsets, stated: Location) {
        let keys = &self.keys;
        let by = offsets.keys();
        let switched = offsets.switches();
        // A value the text states is moved; a default is not.
        let at = |stated: Option<Key>, default: u8, by: i64| match stated {
            Some(Some(k)) => Some(sfz::moved(k, by)),
            Some(None) => None,
            None => Some(key(default)),
        };
        let stated_key = |stated: Option<Key>, by: i64| stated.flatten().map(|k| sfz::moved(k, by));
        let region = &mut self.region;
        region.keys = match (at(keys.low, 0, by), at(keys.high, 127, by)) {
            (Some(low), Some(high)) if low.get() <= high.get() => Some(low..=high),
            (Some(_), Some(_)) => {
                self.ignored
                    .insert(Ignored::EmptyRange(stated, Text::from("lokey..hikey")));
                None
            }
            _ => None,
        };
        region.pitch.keycenter = if keys.center_from_sample {
            Keycenter::Sample
        } else {
            Keycenter::Note(at(keys.center, 60, by).unwrap_or(key(60)))
        };
        let amp = &mut region.amplifier;
        amp.keycenter = at(keys.amp_center, 60, by).unwrap_or(key(60));
        amp.pan_keycenter = at(keys.pan_center, 60, by).unwrap_or(key(60));
        amp.position_keycenter = at(keys.position_center, 60, by).unwrap_or(key(60));
        set(
            &mut amp.crossfades.key_in.start,
            stated_key(keys.crossfades[0], by),
        );
        set(
            &mut amp.crossfades.key_in.end,
            stated_key(keys.crossfades[1], by),
        );
        set(
            &mut amp.crossfades.key_out.start,
            stated_key(keys.crossfades[2], by),
        );
        set(
            &mut amp.crossfades.key_out.end,
            stated_key(keys.crossfades[3], by),
        );
        for (filter, center) in region.filters.iter_mut().zip(keys.filter_centers) {
            if let Some(center) = stated_key(center, by) {
                filter.get_or_insert_with(FilterSettings::default).keycenter = center;
            }
        }
        let switches = &mut region.conditions.switches;
        switches.low = stated_key(keys.switch_low, switched);
        switches.high = stated_key(keys.switch_high, switched);
        switches.down = stated_key(keys.down, switched);
        switches.up = stated_key(keys.up, switched);
        switches.previous = stated_key(keys.previous, switched);
        switches.default = stated_key(keys.default, switched);
        let (low, high) = (
            stated_key(keys.last_low, switched),
            stated_key(keys.last_high, switched),
        );
        switches.last = match (low, high) {
            (Some(low), Some(high)) => Some(low..=high),
            (Some(one), None) | (None, Some(one)) => Some(one..=one),
            (None, None) => None,
        };
    }

    fn finish_modulations(&mut self) {
        let modes = &self.modes;
        for pending in core::mem::take(&mut self.pending) {
            // A controller's entry with no depth moves nothing.
            let generator = matches!(
                pending.source,
                Source::Envelope(_) | Source::Lfo(_) | Source::Variable(_)
            );
            if pending.amount.is_none() && !(generator && !pending.depth.is_empty()) {
                self.ignored
                    .insert(Ignored::DanglingModifier(pending.at, pending.name.clone()));
            }
            let Some(amount) = pending.target.amount(pending.amount.unwrap_or(0.0), modes) else {
                continue;
            };
            let scale = pending.target.scale();
            let mut depth = Vec::new();
            for moved in pending.depth {
                if moved.add.is_none() {
                    self.ignored
                        .insert(Ignored::DanglingModifier(moved.at, moved.name));
                }
                if let Some(add) = pending.target.amount(moved.add.unwrap_or(0.0), modes) {
                    depth.push(DepthModulation {
                        source: moved.source,
                        add,
                        curve: moved.curve,
                        smooth: moved.smooth,
                        step: moved.step.map(|x| x * scale),
                    });
                }
            }
            let combine = self
                .combines
                .iter()
                .rev()
                .find(|(target, _)| *target == pending.target)
                .map_or(
                    if pending.target.name == "amplitude" {
                        Combine::Multiply
                    } else {
                        Combine::Add
                    },
                    |&(_, combine)| combine,
                );
            self.region.modulations.push(Modulation {
                source: pending.source,
                amount,
                curve: pending.curve,
                smooth: pending.smooth,
                step: pending.step.map(|x| x * scale),
                combine,
                depth,
            });
        }
    }
}

enum Part {
    Depth(Option<f64>),
    Curve(Option<CurveIndex>),
    Smooth(Option<Seconds>),
    Step(Option<f64>),
}

/// A time stated in milliseconds, at least 0.
fn milliseconds(v: &mut Value<'_>) -> Option<Seconds> {
    v.number().map(|ms| Seconds::new(ms.max(0.0) / 1000.0))
}

fn saturate(x: i64) -> i32 {
    i32::try_from(x).unwrap_or(if x < 0 { i32::MIN } else { i32::MAX })
}

pub(crate) fn frequency_mode(v: &mut Value<'_>) -> Option<FrequencyMode> {
    v.keyword(&[
        ("cents", FrequencyMode::Cents),
        ("hz", FrequencyMode::Hertz),
    ])
}
