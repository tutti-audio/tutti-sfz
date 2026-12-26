//! The generators of a voice: its flex envelopes, its LFOs and the two lofi stages they move.

use alloc::vec::Vec;
use core::num::NonZeroU32;

use tutti_buffers::{Block, ChannelCount, Float, Planes, PlanesMut};
use tutti_dsp_interpolation::Law;
use tutti_dsp_oscillator::{Lfo, LfoWave, SubWave};
use tutti_dsp_quantization::{BitCrusher, BitCrusherControls};
use tutti_dsp_synthesis::{EnvelopePoint, EnvelopePoints, PointEnvelope, PointRepeat};
use tutti_sfz_file::{
    Amount, CurveIndex, EnvelopeField, EnvelopeId, FlexEnvelope, Lfo as LfoSettings, LfoId, Lfos,
    Region, Source,
};
use tutti_units::{Bipolar, BitDepth, HoldFactor, Hz, Real, SampleRate, Samples, Seconds};

use crate::amplitude;
use crate::bank::Bank;

/// How many flex envelopes of a region a voice runs: the first by number.
pub const MAX_FLEX_ENVELOPES: usize = 8;

/// How many points a flex envelope has, counting point 0: those past it are left out.
pub const MAX_FLEX_POINTS: usize = 32;

/// How many LFOs of a region a voice runs: the three of SFZ 1 and then the assigned by number.
pub const MAX_LFOS: usize = 16;

/// The steps of a step sequencer (`lfoN_steps`) that are read.
pub(crate) const MAX_STEPS: usize = 128;

/// The sub-waves an LFO mixes: eight is the most one LFO has (`opcodes/lfoN_wave`).
const MAX_WAVES: usize = 8;

/// The frames of a period, at most.
const PERIOD: usize = 64;

/// How a segment of a flex envelope moves: along the law of its `egN_shapeX`, or, where none is
/// stated, along a curve, that of `egN_curveX` or else curve 0, the straight line (as sfizz).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Bend {
    /// A shape's law.
    Law(Law),
    /// The curve of this number.
    Curve(u8),
}

impl Bend {
    /// The fraction of the way at `progress`, with the curves of `bank`.
    fn at(self, bank: &Bank, progress: f64) -> f64 {
        match self {
            Bend::Law(law) => law.eval_in(progress),
            Bend::Curve(index) => bank.curve(index, progress),
        }
    }
}

/// Point 0, where the instrument does not state one: at once, at no level. The envelope begins at
/// it (`opcodes/egN_points`).
const fn silent_point() -> EnvelopePoint<Bend> {
    EnvelopePoint {
        time: Seconds::new(0.0),
        level: Bipolar::clamped(0.0),
        shape: Bend::Curve(0),
    }
}

/// The points of a flex envelope as its controls now have them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Points {
    points: [EnvelopePoint<Bend>; MAX_FLEX_POINTS],
    len: usize,
    sustain: Option<usize>,
    repeat: Option<PointRepeat>,
}

impl Points {
    /// The points `numbers` of the flex envelope `settings` states, with `moved` adding to the
    /// time and level of the point of each number.
    pub(crate) fn new(
        settings: Option<&FlexEnvelope>,
        numbers: &Numbers,
        moved: impl Fn(u32) -> (f64, f64),
    ) -> Self {
        let mut points = [silent_point(); MAX_FLEX_POINTS];
        let len = numbers.len.min(MAX_FLEX_POINTS);
        let numbers = &numbers.of[..len];
        for (point, &number) in points.iter_mut().zip(numbers) {
            if let Some(stated) =
                settings.and_then(|s| s.points.iter().find(|p| p.number == number))
            {
                *point = EnvelopePoint {
                    time: stated.time,
                    level: stated.level,
                    shape: match stated.shape {
                        Some(shape) => Bend::Law(amplitude::law(shape)),
                        None => Bend::Curve(stated.curve.map_or(0, CurveIndex::get)),
                    },
                };
            }
        }
        for (point, &number) in points[..len].iter_mut().zip(numbers) {
            let (time, level) = moved(number);
            point.time = Seconds::new((point.time.get() + time).max(0.0));
            point.level = Bipolar::clamped(point.level.get() + level);
        }
        let find = |number: u32| numbers.iter().position(|&n| n == number);
        // `egN_sustain` is point 0 where it is not set, as in sfizz, whose source gives that as
        // ARIA's default.
        let sustain = find(settings.and_then(|s| s.sustain).unwrap_or(0));
        let loop_count = settings.and_then(|s| s.loop_count);
        let repeat = settings
            .and_then(|s| s.loop_to)
            .and_then(find)
            // The repeat starts with the segment that ends at the loop point, from the level
            // at the sustain point.
            .map(|at| at.saturating_sub(1))
            .filter(|&from| sustain.is_some_and(|s| from < s))
            .and_then(|from| match loop_count {
                None => Some(PointRepeat { from, times: None }),
                Some(times) => NonZeroU32::new(times).map(|times| PointRepeat {
                    from,
                    times: Some(times),
                }),
            });
        Self {
            points,
            len,
            sustain,
            repeat,
        }
    }

    fn given(&self) -> EnvelopePoints<'_, Bend> {
        EnvelopePoints {
            points: &self.points[..self.len],
            sustain: self.sustain,
            repeat: self.repeat,
        }
    }
}

/// A flex envelope of a voice.
#[derive(Debug)]
pub(crate) struct Flex {
    /// N.
    pub(crate) number: u32,
    /// Its place in the region's `flex` envelopes, where it has settings of its own.
    pub(crate) at: Option<usize>,
    /// The numbers of its points.
    pub(crate) numbers: Numbers,
    /// `egN_ampeg`: it shapes the amplitude, a frame at a time.
    pub(crate) amplitude: bool,
    /// `egN_dynamic`.
    pub(crate) dynamic: bool,
    /// Whether the times of the release have been read after the key came up.
    pub(crate) released: bool,
    envelope: PointEnvelope<Bend>,
    points: Points,
}

impl Flex {
    /// The level now, 0 once every segment has run (as sfizz).
    pub(crate) fn level(&self, bank: &Bank) -> f64 {
        if self.envelope.is_finished() {
            0.0
        } else {
            self.envelope.level_by(|bend, p| bend.at(bank, p)).get()
        }
    }

    pub(crate) fn advance(&mut self, frames: usize) {
        self.envelope.advance(Samples::new(frames));
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.envelope.is_finished()
    }

    /// Takes the points as the controls now have them.
    pub(crate) fn retarget(&mut self, points: Points, bank: &Bank) {
        if points != self.points {
            self.points = points;
            // Refused only for points that were not accepted at the start.
            let _ = self
                .envelope
                .retarget_by(self.points.given(), |bend, p| bend.at(bank, p));
        }
    }

    pub(crate) fn release(&mut self, bank: &Bank) {
        self.envelope.release_by(|bend, p| bend.at(bank, p));
    }
}

/// The waveform numbered `number` (`opcodes/lfoN_wave`): ARIA's list, whose -1 is random; 12 is
/// its sample and hold twice a cycle. A number it gives no shape is the sine.
fn wave(number: i64, seed: u64) -> LfoWave {
    use tutti_dsp_oscillator::PulseWidth;
    match number {
        -1 => LfoWave::SampleAndHold { seed },
        0 => LfoWave::Triangle,
        2 => LfoWave::Pulse {
            width: PulseWidth::THREE_QUARTERS,
        },
        3 => LfoWave::Square,
        4 => LfoWave::Pulse {
            width: PulseWidth::QUARTER,
        },
        5 => LfoWave::Pulse {
            width: PulseWidth::EIGHTH,
        },
        6 => LfoWave::Sawtooth,
        7 => LfoWave::SawtoothDown,
        12 => LfoWave::SampleAndHoldTwice { seed },
        _ => LfoWave::Sine,
    }
}

/// One sub-wave of `number`: the pulses run from 0 to 1, not -1 to 1, as in sfizz, which takes
/// that from ARIA.
fn sub_wave(number: i64, seed: u64, ratio: f64, offset: f64, scale: f64) -> SubWave {
    let shape = wave(number, seed);
    let ratio =
        tutti_units::FrequencyRatio::new(ratio).unwrap_or(tutti_units::FrequencyRatio::UNISON);
    let (offset, scale) = if (2..=5).contains(&number) {
        (offset + scale / 2.0, scale / 2.0)
    } else {
        (offset, scale)
    };
    SubWave {
        ratio,
        offset,
        scale,
        ..SubWave::new(shape)
    }
}

/// An LFO of a voice.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Oscillator {
    pub(crate) id: LfoId,
    lfo: Lfo,
    /// Frames of `_delay` left.
    wait: u64,
    /// The output after `lfoN_smooth`.
    smoothed: f64,
    primed: bool,
}

/// What an LFO is made of in one period.
pub(crate) struct Shape {
    pub(crate) frequency: Hz,
    pub(crate) smooth: Seconds,
    /// What `lfoN_wave_onccX` adds to the wave's number.
    pub(crate) wave: f64,
    /// Added to the steps.
    pub(crate) seed: u64,
}

impl Oscillator {
    /// An LFO of `settings`, starting after `delay`, fading in over `fade`, `phase` cycles in.
    pub(crate) fn new(
        id: LfoId,
        count: Option<u32>,
        delay: Seconds,
        fade: Seconds,
        phase: f64,
        rate: SampleRate,
    ) -> Self {
        let mut lfo = Lfo::new(LfoWave::Sine, Hz::new(0.0), rate).with_fade_in(fade);
        if let Some(count) = count.and_then(NonZeroU32::new) {
            lfo = lfo.with_cycles(count);
        }
        lfo.locate(phase);
        let frames = delay.get().max(0.0) * rate.get();
        Self {
            id,
            lfo,
            wait: <f64 as Real>::ceil(frames) as u64,
            smoothed: 0.0,
            primed: false,
        }
    }

    /// The value it gave last, 0 before the first.
    pub(crate) fn last(&self) -> f64 {
        self.smoothed
    }

    /// The value at the start of this period; then moves on by one. `steps` is `lfoN_steps`'
    /// levels, which take the place of the waves.
    pub(crate) fn next(
        &mut self,
        settings: &LfoSettings,
        shape: &Shape,
        steps: &[Bipolar],
        rate: SampleRate,
    ) -> f64 {
        // A frequency below 0 does not run backwards (as sfizz).
        let frequency = Hz::new(shape.frequency.get().clamp(0.0, 100.0));
        self.lfo.retarget(frequency, rate);
        let raw = if self.wait >= PERIOD as u64 {
            self.wait -= PERIOD as u64;
            0.0
        } else if self.wait > 0 {
            self.lfo.advance(Samples::new(PERIOD - self.wait as usize));
            self.wait = 0;
            0.0
        } else {
            let value = self.read(settings, shape, steps);
            self.lfo.advance(Samples::new(PERIOD));
            value
        };
        let time = shape.smooth.get();
        self.smoothed = if self.primed && time > 0.0 {
            let left = <f64 as Real>::exp(-(PERIOD as f64) / (time * rate.get()));
            raw + (self.smoothed - raw) * left
        } else {
            raw
        };
        self.primed = true;
        self.smoothed
    }

    fn read(&self, settings: &LfoSettings, shape: &Shape, steps: &[Bipolar]) -> f64 {
        if !steps.is_empty() {
            return self.lfo.stepped(steps).get();
        }
        let moved = <f64 as Real>::round_ties_even(shape.wave) as i64;
        let mut waves = [SubWave::new(LfoWave::Sine); MAX_WAVES];
        let mut len = 0;
        // The LFO's own wave is there though only others are set.
        if settings.waves.first().is_none_or(|w| w.number != 1) {
            waves[0] = sub_wave(1 + moved, shape.seed, 1.0, 0.0, 1.0);
            len = 1;
        }
        for given in &settings.waves {
            if len == MAX_WAVES {
                break;
            }
            let number = i64::from(given.wave) + if given.number == 1 { moved } else { 0 };
            waves[len] = sub_wave(
                number,
                shape.seed.wrapping_add(u64::from(given.number)),
                given.ratio,
                given.offset,
                given.scale,
            );
            len += 1;
        }
        self.lfo.mix(&waves[..len])
    }
}

/// Numbers in order, as many as `MAX_FLEX_POINTS` or less.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Numbers {
    of: [u32; MAX_FLEX_POINTS],
    len: usize,
    /// Whether there were more than are kept.
    over: bool,
}

impl Numbers {
    pub(crate) const fn new() -> Self {
        Self {
            of: [0; MAX_FLEX_POINTS],
            len: 0,
            over: false,
        }
    }

    pub(crate) fn as_slice(&self) -> &[u32] {
        &self.of[..self.len]
    }

    /// Keeps the lowest [`MAX_FLEX_POINTS`] of what it is given.
    fn add(&mut self, number: u32) {
        let Err(at) = self.as_slice().binary_search(&number) else {
            return;
        };
        if self.len < MAX_FLEX_POINTS {
            self.of.copy_within(at..self.len, at + 1);
            self.of[at] = number;
            self.len += 1;
        } else {
            self.over = true;
            if at < self.len {
                self.of.copy_within(at..self.len - 1, at + 1);
                self.of[at] = number;
            }
        }
    }
}

/// The flex envelopes of `region`: those it states a setting of and those that move something.
pub(crate) fn flex_numbers(region: &Region) -> Numbers {
    let mut numbers = Numbers::new();
    for flex in &region.envelopes.flex {
        numbers.add(flex.number);
    }
    for route in &region.modulations {
        if let Source::Envelope(EnvelopeId::Flex(n)) = route.source {
            numbers.add(n);
        }
        if let Amount::Envelope(EnvelopeId::Flex(n), _) = route.amount {
            numbers.add(n);
        }
    }
    numbers
}

/// The points of the flex envelope `number`: point 0, those stated and those something moves.
pub(crate) fn point_numbers(region: &Region, number: u32) -> Numbers {
    let mut numbers = Numbers::new();
    numbers.add(0);
    for flex in &region.envelopes.flex {
        if flex.number == number {
            for point in &flex.points {
                numbers.add(point.number);
            }
        }
    }
    for route in &region.modulations {
        if let Amount::Envelope(
            EnvelopeId::Flex(n),
            EnvelopeField::Time(point, _) | EnvelopeField::Level(point, _),
        ) = route.amount
            && n == number
        {
            numbers.add(point);
        }
    }
    numbers
}

/// The `lfoN` of `region`: those it states a setting of, those that move something and those
/// something moves.
pub(crate) fn lfo_numbers(region: &Region) -> Numbers {
    let mut numbers = Numbers::new();
    for (n, _) in &region.lfos.assigned {
        numbers.add(*n);
    }
    for route in &region.modulations {
        if let Source::Lfo(LfoId::Assigned(n)) = route.source {
            numbers.add(n);
        }
        if let Amount::Lfo(LfoId::Assigned(n), _) = route.amount {
            numbers.add(n);
        }
    }
    numbers
}

/// The LFOs of `region`, the named ones first, then the assigned by number.
pub(crate) fn lfo_settings(lfos: &Lfos, id: LfoId) -> Option<&LfoSettings> {
    match id {
        LfoId::Amplitude => Some(&lfos.amplitude),
        LfoId::Pitch => Some(&lfos.pitch),
        LfoId::Filter => Some(&lfos.filter),
        LfoId::Assigned(n) => lfos
            .assigned
            .binary_search_by_key(&n, |(number, _)| *number)
            .ok()
            .map(|at| &lfos.assigned[at].1),
        _ => None,
    }
}

/// Whether `region` has more generators than a voice runs.
pub(crate) fn left_out(region: &Region) -> bool {
    let flex = flex_numbers(region);
    let lfos = lfo_numbers(region);
    flex.over
        || flex.len > MAX_FLEX_ENVELOPES
        || flex
            .as_slice()
            .iter()
            .any(|&n| point_numbers(region, n).over)
        || lfos.over
        || lfos.len + 3 > MAX_LFOS
}

/// The generators a voice keeps across notes, with their memory made ahead.
#[derive(Debug)]
pub(crate) struct Generators<F: Float> {
    flex: Vec<Flex>,
    /// How many of `flex` the note that sounds uses.
    running: usize,
    pub(crate) lfos: Vec<Oscillator>,
    crusher: BitCrusher<F>,
}

impl<F: Float> Generators<F> {
    pub(crate) fn new(rate: SampleRate) -> Self {
        Self {
            flex: (0..MAX_FLEX_ENVELOPES)
                .map(|_| Flex {
                    number: 0,
                    at: None,
                    numbers: Numbers::new(),
                    amplitude: false,
                    dynamic: false,
                    released: false,
                    envelope: PointEnvelope::new(MAX_FLEX_POINTS, rate),
                    points: Points {
                        points: [silent_point(); MAX_FLEX_POINTS],
                        len: 0,
                        sustain: None,
                        repeat: None,
                    },
                })
                .collect(),
            running: 0,
            lfos: Vec::with_capacity(MAX_LFOS),
            crusher: BitCrusher::new(ChannelCount::clamped(2), BitCrusherControls::DEFAULT),
        }
    }

    /// Forgets the generators of the last note.
    pub(crate) fn clear(&mut self) {
        self.running = 0;
        self.lfos.clear();
        self.crusher.reset();
    }

    /// Starts the flex envelope `number`, whose settings are the `at`th of the region, with
    /// `points`.
    pub(crate) fn start_flex(
        &mut self,
        number: u32,
        at: Option<(usize, &FlexEnvelope)>,
        numbers: Numbers,
        points: Points,
    ) {
        let Some(flex) = self.flex.get_mut(self.running) else {
            return;
        };
        flex.number = number;
        flex.at = at.map(|(at, _)| at);
        flex.numbers = numbers;
        flex.amplitude = at.is_some_and(|(_, s)| s.amplitude);
        flex.dynamic = at.is_some_and(|(_, s)| s.dynamic);
        flex.released = false;
        flex.points = points;
        // Refused only for points with no sustain before their loop, which `Points` rules out.
        if flex.envelope.start(flex.points.given()).is_ok() {
            flex.envelope.advance(Samples::new(1));
            self.running += 1;
        }
    }

    pub(crate) fn flex_mut(&mut self) -> &mut [Flex] {
        &mut self.flex[..self.running]
    }

    /// The flex envelope that takes the place of `ampeg`.
    pub(crate) fn amplitude(&mut self) -> Option<&mut Flex> {
        self.flex[..self.running].iter_mut().find(|f| f.amplitude)
    }

    /// Quantizes and holds the two sides, before the filters.
    pub(crate) fn crush(&mut self, controls: &BitCrusherControls, left: &mut [F], right: &mut [F]) {
        let n = left.len();
        let mut given = [F::ZERO; 2 * PERIOD];
        given[..n].copy_from_slice(left);
        given[n..2 * n].copy_from_slice(right);
        let mut made = [F::ZERO; 2 * PERIOD];
        let two = ChannelCount::clamped(2);
        let (Ok(input), Ok(output)) = (
            Planes::new(&given[..2 * n], two),
            PlanesMut::new(&mut made[..2 * n], two),
        ) else {
            return;
        };
        let Ok(mut block) = Block::new(input, output) else {
            return;
        };
        self.crusher.retarget(controls);
        // The block is as wide as the crusher.
        if self.crusher.process(&mut block).is_ok() {
            left.copy_from_slice(&made[..n]);
            right.copy_from_slice(&made[n..2 * n]);
        }
    }
}

/// The crusher of `bitred` and `decim`, in percent, or `None` where neither does a thing: the
/// steps and the hold of sfizz's `lofi` effect, the steps as a word length of at least 1 bit and
/// the hold in whole frames.
pub(crate) fn lofi(bitred: f64, decim: f64, rate: SampleRate) -> Option<BitCrusherControls> {
    let bitred = bitred.clamp(0.0, 100.0);
    let decim = decim.clamp(0.0, 100.0);
    if bitred == 0.0 && decim == 0.0 {
        return None;
    }
    // With no reduction the word is the longest there is, which is past `f32`'s own.
    let mut bits = 32.0;
    if bitred > 0.0 {
        let steps = (1.0 + (100.0 - bitred)) * 0.75;
        bits = (1.0 + <f64 as Real>::log2(steps)).clamp(1.0, 32.0);
    }
    let mut hold = 1.0;
    if decim > 0.0 {
        let (a, b, c) = (1.289_079, 1.384_141e-1, 1.313_298e-4);
        let time = <f64 as Real>::powf(a, b * decim) * c - c;
        hold = (rate.get() * time).max(1.0);
    }
    Some(BitCrusherControls {
        bits: BitDepth::clamped(bits),
        hold: HoldFactor::clamped(hold),
    })
}
