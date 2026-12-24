//! One region sounding one note.

use core::marker::PhantomData;

use tutti_buffers::{Float, I24, Planes, PlanesMut};
use tutti_dsp_interpolation::{Modulation, Offset};
use tutti_dsp_sample::{
    Crossfade, Direction, Interpolation, Loop, LoopMode as ReadLoop, LoopType as ReadType,
    ReadRate, SampleLayout, SamplePoint, SampleReader,
};
use tutti_dsp_synthesis::{Envelope, EnvelopeCurve, EnvelopeDesign, EnvelopePace, EnvelopeStages};
use tutti_sfz_file::{
    Amount, ControllerRange, End, LoopMode, LoopType, OffsetMode, PlayDirection, Region,
    RegionIndex, Source,
};
use tutti_units::{Cents, Db, Normalized, Real, SampleRate, Samples, Seconds};

use crate::bank::{Bank, Frames, Sample, Sound};
use crate::inputs::{ChannelInputs, InstrumentState, World};
use crate::select::Strike;
use crate::sinc::SincTables;

/// The frames between two looks at the controls, counted from the start of the sample.
const PERIOD: usize = 64;

/// What a voice is made for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceSettings {
    /// The rate of the frames it renders.
    pub rate: SampleRate,
}

/// What a voice reads that is not its strike.
#[derive(Debug)]
pub struct Inputs<'a, W, F> {
    /// The selector's sources ([`Selector::state`](crate::Selector::state)).
    pub instrument: &'a InstrumentState,
    /// The channels and the transport.
    pub world: &'a W,
    /// The sinc tables of the bank ([`SincTables::new`]). A region whose table is not among them
    /// reads cubic.
    pub sinc: &'a SincTables<F>,
}

/// The stereo planes a voice adds to. As many frames are rendered as the shortest it writes has.
#[derive(Debug)]
pub struct VoiceOutputs<'a, 'b, F> {
    /// The dry signal of `output=n` goes to `outputs[n]`, or to the last where there are fewer.
    pub outputs: &'a mut [[&'b mut [F]; 2]],
    /// What goes to the effect buses `fx1` to `fx4`, at the region's `effect1` to `effect4`
    /// levels (`opcodes/effectN`).
    pub sends: [[&'b mut [F]; 2]; 4],
}

/// Where the loop is on the path the reader takes, for `loop_tune`.
#[derive(Debug, Clone, Copy)]
struct Tuned {
    start: f64,
    end: f64,
    forward: bool,
    ratio: f64,
}

#[derive(Debug, Clone)]
struct Playing {
    strike: Strike,
    sound: Sound,
    reader: Option<SampleReader>,
    /// Silent frames left before the sample starts.
    delay: u64,
    /// Frames since the sample started.
    age: u64,
    /// The frame after the last played, in playback positions.
    end: f64,
    /// Cents that stay for the voice's life.
    pitch: f64,
    /// File frames for one output frame at no transposition.
    step: f64,
    /// The bend in cents, smoothed.
    bend: f64,
    bent: bool,
    /// The read rate of this period.
    rate: f64,
    tuned: Option<Tuned>,
    envelope: Envelope,
    released: bool,
    gain: f64,
}

/// A region sounding, into frames of `F`. Its state is inline and it allocates nothing.
#[derive(Debug, Clone)]
pub struct Voice<F> {
    settings: VoiceSettings,
    playing: Option<Playing>,
    frames: PhantomData<fn() -> F>,
}

impl<F: Float + SamplePoint<F>> Voice<F> {
    /// An idle voice.
    pub fn new(settings: VoiceSettings) -> Self {
        Self {
            settings,
            playing: None,
            frames: PhantomData,
        }
    }

    /// Whether nothing more sounds.
    pub fn is_ended(&self) -> bool {
        self.playing.is_none()
    }

    /// The region that sounds, if one does.
    pub fn region(&self) -> Option<RegionIndex> {
        self.playing.as_ref().map(|p| p.strike.region)
    }

    /// Starts `strike`, a strike of a selector over `bank`, in place of what sounds. A region that
    /// cannot sound ([`Bank::skipped`]) or has `end=-1` leaves the voice idle, as does an offset
    /// at or past the end.
    pub fn start<W: World>(&mut self, bank: &Bank, strike: Strike, inputs: &Inputs<'_, W, F>) {
        self.playing = Playing::new(bank, strike, inputs, self.settings.rate);
    }

    /// The key came up, or a pedal let go: the region is released. A region that plays to its end
    /// (`loop_mode=one_shot`, `count`, a release trigger) goes on. One still in its delay ends
    /// (`opcodes/delay`).
    pub fn release(&mut self, bank: &Bank) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        if playing.released || bank.is_one_shot(playing.strike.region) {
            return;
        }
        if playing.delay > 0 {
            self.playing = None;
            return;
        }
        playing.released = true;
        if let Some(reader) = &mut playing.reader {
            reader.release();
        }
        playing.envelope.release();
    }

    /// Adds the voice's next frames to `out`. `tuning` is what the device adds to the pitch
    /// (MIDI Tuning, a per-note bend), never the pitch wheel, which the voice reads itself.
    ///
    /// The output does not depend on how the frames are cut into calls.
    pub fn render<W: World>(
        &mut self,
        bank: &Bank,
        inputs: &Inputs<'_, W, F>,
        tuning: Cents,
        out: VoiceOutputs<'_, '_, F>,
    ) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        let region = bank.region(playing.strike.region);
        let VoiceOutputs { outputs, sends } = out;
        let Some(last) = outputs.len().checked_sub(1) else {
            return;
        };
        let dry = &mut outputs[usize::from(region.lifecycle.output).min(last)];
        let [mut s1, mut s2, mut s3, mut s4] = sends;
        let mut sends = [&mut s1, &mut s2, &mut s3, &mut s4];
        let mut frames = dry[0].len().min(dry[1].len());
        for (send, level) in sends.iter().zip(region.sends) {
            if level.get() > 0.0 {
                frames = frames.min(send[0].len()).min(send[1].len());
            }
        }

        let mut at = 0;
        while at < frames {
            if playing.delay > 0 {
                let silent = playing.delay.min((frames - at) as u64);
                playing.delay -= silent;
                at += silent as usize;
                continue;
            }
            let into = (playing.age % PERIOD as u64) as usize;
            if into == 0 {
                playing.control(bank, region, inputs, tuning, self.settings.rate);
            }
            let n = (PERIOD - into).min(frames - at);
            let mut left = [F::ZERO; PERIOD];
            let mut right = [F::ZERO; PERIOD];
            let ended = playing.frames(
                bank,
                region,
                inputs.sinc,
                self.settings.rate,
                &mut left[..n],
                &mut right[..n],
            );
            for (plane, block) in dry.iter_mut().zip([&left, &right]) {
                for (out, &x) in plane[at..at + n].iter_mut().zip(block) {
                    *out += x;
                }
            }
            for (send, level) in sends.iter_mut().zip(region.sends) {
                if level.get() <= 0.0 {
                    continue;
                }
                let level = F::from_design(level.get());
                for (plane, block) in send.iter_mut().zip([&left, &right]) {
                    for (out, &x) in plane[at..at + n].iter_mut().zip(block) {
                        *out += level * x;
                    }
                }
            }
            playing.age += n as u64;
            at += n;
            if ended {
                self.playing = None;
                return;
            }
        }
    }
}

/// Reads `left.len()` frames, at most [`PERIOD`], of planes of one or two channels.
fn read<F: Float, S: SamplePoint<F>>(
    reader: &mut SampleReader,
    planes: Planes<'_, S>,
    interpolation: Interpolation<'_, F>,
    rate: ReadRate,
    left: &mut [F],
    right: &mut [F],
) {
    let n = left.len();
    let still = [F::ZERO; PERIOD];
    let modulation = Modulation {
        law: Offset::Octaves,
        frames: &still[..n],
    };
    let mut block = [F::ZERO; 2 * PERIOD];
    let stereo = planes.channels().count() == 2;
    let out = if stereo {
        PlanesMut::new(&mut block[..2 * n], planes.channels()).ok()
    } else {
        Some(PlanesMut::mono(&mut block[..n]))
    };
    // The planes have the sample's length and width, so the read is not refused.
    if let Some(mut out) = out {
        let _ = reader.read(planes, interpolation, rate, modulation, &mut out);
    }
    left.copy_from_slice(&block[..n]);
    let second = if stereo { n } else { 0 };
    right.copy_from_slice(&block[second..second + n]);
}

impl Playing {
    fn new<W: World, F>(
        bank: &Bank,
        strike: Strike,
        inputs: &Inputs<'_, W, F>,
        rate: SampleRate,
    ) -> Option<Self> {
        let index = strike.region;
        let region = bank.region(index);
        let sound = bank.sound(index);
        let playback = &region.playback;
        if playback.end == Some(End::Muted) {
            return None;
        }
        let sample = match sound {
            Sound::Sample(n) => Some(bank.sample(n)),
            Sound::Silence => None,
            Sound::Nothing => return None,
        };
        let channel = inputs.world.channel(strike.note.channel);
        let sum = |pick: &dyn Fn(Amount) -> Option<f64>, draw: f64| {
            modulated(
                bank,
                region,
                inputs.instrument,
                channel,
                &strike,
                pick,
                draw,
            )
        };

        let tempo = inputs.world.transport().map(|t| t.tempo.get());
        let seconds = playback.delay.get()
            + sum(
                &|a| match a {
                    Amount::Delay(s) => Some(s.get()),
                    _ => None,
                },
                strike.draws.delay,
            );
        let beats = playback.delay_beats.get()
            + sum(
                &|a| match a {
                    Amount::DelayBeats(b) => Some(b.get()),
                    _ => None,
                },
                strike.draws.delay,
            );
        let frames = playback.delay_samples.get() as f64
            + sum(
                &|a| match a {
                    Amount::DelayFrames(f) => Some(f.get() as f64),
                    _ => None,
                },
                strike.draws.delay,
            );
        let mut waits = seconds.max(0.0) * rate.get() + frames.max(0.0);
        if let Some(tempo) = tempo.filter(|&t| t > 0.0) {
            waits += beats.max(0.0) * 60.0 / tempo * rate.get();
        }
        // `sync_beats`: on to the next multiple of it in the song, `sync_offset` later.
        if let (Some(step), Some(song)) = (playback.sync_beats, inputs.world.transport())
            && song.playing
            && step.get() > 0.0
            && song.tempo.get() > 0.0
        {
            let now = song.position.get();
            let next =
                <f64 as Real>::ceil(now / step.get()) * step.get() + playback.sync_offset.get();
            waits += (next - now).max(0.0) * 60.0 / song.tempo.get() * rate.get();
        }
        let delay = <f64 as Real>::floor(waits + 0.5) as u64;

        let mut reader = None;
        let mut end = 0.0;
        let mut tuned = None;
        if let Some(sample) = sample {
            let length = sample.frames.len();
            let units = playback.offset.get() as f64
                + sum(
                    &|a| match a {
                        Amount::Offset(f) => Some(f.get() as f64),
                        _ => None,
                    },
                    0.0,
                );
            // `offset_random` is in frames whatever `offset_mode` says, which names `offset` and
            // its controllers only.
            let random = drawn(region, strike.draws.offset, |a| match a {
                Amount::Offset(f) => Some(f.get() as f64),
                _ => None,
            });
            let units = match playback.offset_mode {
                OffsetMode::Percent => units.clamp(0.0, 100.0) / 100.0 * length as f64,
                _ => units,
            };
            let offset = <f64 as Real>::floor((units + random).max(0.0)) as usize;
            // `end` is the last frame played (`opcodes/end`).
            let stop = match playback.end {
                Some(End::Frame(last)) => last.get().saturating_add(1).min(length),
                _ => length,
            };
            if offset >= stop {
                return None;
            }
            let direction = if reversed(bank, region, inputs.instrument, channel, &strike) {
                Direction::Reverse
            } else {
                Direction::Forward
            };
            let layout = layout(bank, region, sample, &strike, direction, offset, stop, &sum)?;
            // Playback positions count in the direction of play, so the end is `stop` either way.
            end = stop as f64;
            tuned = layout.tuned;
            reader = Some(SampleReader::new(layout.layout));
        }

        let note = f64::from(strike.note.key.get());
        let pitch = &region.pitch;
        let mut cents = (note - f64::from(bank.keycenter(index))) * pitch.keytrack.get()
            + 100.0 * pitch.transpose.get()
            + pitch.tune.get()
            + pitch.global_tune.get()
            + pitch.master_tune.get()
            + pitch.group_tune.get()
            + pitch.veltrack.get() * f64::from(strike.note.velocity.get()) / 127.0;
        cents += drawn(region, strike.draws.pitch, |a| match a {
            Amount::Pitch(c) => Some(c.get()),
            _ => None,
        });

        let release = region.envelopes.amplitude.release;
        // The fall of the SFZ 1 release, e^-10.3616 (`data/sfz/syntax.yml`, the default shape),
        // over the whole time from whatever level (`opcodes/ampeg_release_zero`).
        let mut stages = EnvelopeStages::new(
            Seconds::new(0.0),
            Seconds::new(0.0),
            Normalized::MAX,
            release,
        )
        .with_release_pace(EnvelopePace::Stage);
        if let Some(fall) = EnvelopeCurve::db_linear(Db::new(90.0)) {
            stages = stages.with_release_curve(fall);
        }
        let design = EnvelopeDesign::new(&stages, rate);
        let mut envelope = Envelope::new(design);
        envelope.start(design);
        envelope.advance(Samples::new(1));

        Some(Self {
            strike,
            sound,
            reader,
            delay,
            age: 0,
            end,
            pitch: cents,
            step: sample.map_or(1.0, |s| s.rate.get() / rate.get()),
            bend: 0.0,
            bent: false,
            rate: 1.0,
            tuned,
            envelope,
            released: false,
            gain: <f64 as Real>::powf(10.0, -strike.attenuation.get() / 20.0),
        })
    }

    /// The work of one control period: the direction, the bend and the read rate.
    fn control<W: World, F>(
        &mut self,
        bank: &Bank,
        region: &Region,
        inputs: &Inputs<'_, W, F>,
        tuning: Cents,
        rate: SampleRate,
    ) {
        let channel = inputs.world.channel(self.strike.note.channel);
        if !region.playback.reverse_when.is_empty()
            && let Some(reader) = &mut self.reader
        {
            let want = reversed(bank, region, inputs.instrument, channel, &self.strike);
            let is = reader.layout().direction() == Direction::Reverse;
            // Refused only where the loop's crossfade has no lead-in that way; it goes on.
            if want != is && reader.reverse().is_ok() {
                let length = reader.layout().frames().get();
                let span = reader.layout().region();
                self.end = if want {
                    (length - span.start.get()) as f64
                } else {
                    span.end.get() as f64
                };
                self.tuned = None;
            }
        }

        let pitch = &region.pitch;
        let wheel = channel.pitch_wheel().get();
        let (reach, step) = if wheel >= 0.0 {
            (wheel * pitch.bend_up.get(), pitch.bend_step_up.get())
        } else {
            (-wheel * pitch.bend_down.get(), pitch.bend_step_down.get())
        };
        // In steps of `bend_step`, toward zero (as sfizz).
        let target = if step > 1.0 {
            (reach / step) as i64 as f64 * step
        } else {
            reach
        };
        let smooth = pitch.bend_smooth.get();
        if self.bent && smooth > 0.0 {
            // A one-pole of time constant `bend_smooth`, moved once a period.
            let left = <f64 as Real>::exp(-(PERIOD as f64) / (smooth * rate.get()));
            self.bend = target + (self.bend - target) * left;
        } else {
            self.bend = target;
        }
        self.bent = true;

        let moved = modulated(
            bank,
            region,
            inputs.instrument,
            channel,
            &self.strike,
            &|a| match a {
                Amount::Pitch(c) => Some(c.get()),
                _ => None,
            },
            0.0,
        );
        let cents = self.pitch + self.bend + moved + tuning.get();
        self.rate = <f64 as Real>::exp2(cents / 1200.0) * self.step;
    }

    /// Fills the next frames, gain and envelope applied, and says whether the voice has ended.
    fn frames<F: Float + SamplePoint<F>>(
        &mut self,
        bank: &Bank,
        region: &Region,
        sinc: &SincTables<F>,
        rate: SampleRate,
        left: &mut [F],
        right: &mut [F],
    ) -> bool {
        let n = left.len();
        let mut fade = [1.0_f64; PERIOD];
        let mut ended = false;
        if let (Some(reader), Sound::Sample(number)) = (&mut self.reader, self.sound) {
            let interpolation = sinc.wide(region.playback.quality);
            let single = sinc.single(region.playback.quality);
            let fadeout = region.playback.sample_fadeout.get() * rate.get();
            let looping = !matches!(reader.layout().loop_mode(), ReadLoop::NoLoop);
            // A frame at a time where the rate or the gain turns on the position.
            let chunk = if self.tuned.is_some() { 1 } else { n };
            let mut done = 0;
            while done < n {
                let m = chunk.min(n - done);
                let position = reader.position().get() as f64 / 4_294_967_296.0;
                let mut speed = self.rate;
                if let Some(tuned) = self.tuned
                    && position >= tuned.start
                    && (position < tuned.end || !(tuned.forward || self.released))
                {
                    speed *= tuned.ratio;
                }
                let speed = ReadRate::clamped(speed);
                if fadeout > 0.0 && !looping {
                    for (i, gain) in fade[done..done + m].iter_mut().enumerate() {
                        let left = (self.end - position) / speed.get() - i as f64;
                        *gain = (left / fadeout).clamp(0.0, 1.0);
                    }
                }
                let (l, r) = (&mut left[done..done + m], &mut right[done..done + m]);
                match &bank.sample(number).frames {
                    Frames::I16(p) => {
                        read::<F, i16>(reader, p.as_planes(), interpolation, speed, l, r)
                    }
                    Frames::I24(p) => {
                        read::<F, I24>(reader, p.as_planes(), interpolation, speed, l, r)
                    }
                    Frames::I32(p) => {
                        read::<F, i32>(reader, p.as_planes(), interpolation, speed, l, r)
                    }
                    Frames::F32(p) => {
                        // 32-bit data is read as 32-bit and widened, which is exact.
                        let mut a = [0.0_f32; PERIOD];
                        let mut b = [0.0_f32; PERIOD];
                        read::<f32, f32>(
                            reader,
                            p.as_planes(),
                            single,
                            speed,
                            &mut a[..m],
                            &mut b[..m],
                        );
                        for (out, x) in l.iter_mut().zip(a) {
                            *out = F::from_design(f64::from(x));
                        }
                        for (out, x) in r.iter_mut().zip(b) {
                            *out = F::from_design(f64::from(x));
                        }
                    }
                }
                done += m;
            }
            ended = reader.is_ended();
        } else {
            // `*silence` sounds until it is released.
            left.fill(F::ZERO);
            right.fill(F::ZERO);
        }
        for ((l, r), fade) in left.iter_mut().zip(right.iter_mut()).zip(fade).take(n) {
            let gain = F::from_design(self.gain * fade * self.envelope.level().get());
            *l *= gain;
            *r *= gain;
            self.envelope.advance(Samples::new(1));
        }
        ended || self.envelope.is_idle()
    }
}

/// The value of a modulation's source, and the curve applied to it.
fn source<C: ChannelInputs>(
    bank: &Bank,
    state: &InstrumentState,
    channel: &C,
    strike: &Strike,
    source: Source,
) -> Option<f64> {
    let note = strike.note;
    Some(match source {
        Source::Controller(n) => state.source(bank, channel, n, note.channel, note.key.get()),
        Source::Velocity => f64::from(note.velocity.get()) / 127.0,
        Source::ChannelPressure => f64::from(channel.channel_pressure().get()) / 127.0,
        Source::PolyPressure => f64::from(state.pressure(note.channel, note.key.get())) / 127.0,
        _ => return None,
    })
}

/// What the region's controllers, velocity and pressures add to the target `pick` names, and
/// its `*_random` at `draw`.
fn modulated<C: ChannelInputs>(
    bank: &Bank,
    region: &Region,
    state: &InstrumentState,
    channel: &C,
    strike: &Strike,
    pick: &dyn Fn(Amount) -> Option<f64>,
    draw: f64,
) -> f64 {
    let mut total = drawn(region, draw, pick);
    for modulation in &region.modulations {
        if let Some(depth) = pick(modulation.amount)
            && let Some(value) = source(bank, state, channel, strike, modulation.source)
        {
            let index = modulation.curve.map_or(0, |c| c.get());
            total += depth * bank.curve(index, value);
        }
    }
    total
}

/// What the `*_random` opcodes of the target `pick` names add at `draw`, 0 to 1.
fn drawn(region: &Region, draw: f64, pick: impl Fn(Amount) -> Option<f64>) -> f64 {
    region
        .modulations
        .iter()
        .filter(|m| m.source == Source::Random)
        .filter_map(|m| pick(m.amount))
        .sum::<f64>()
        * draw
}

fn within<C: ChannelInputs>(
    bank: &Bank,
    state: &InstrumentState,
    channel: &C,
    strike: &Strike,
    range: &ControllerRange,
) -> bool {
    let note = strike.note;
    let value = state.source(bank, channel, range.number, note.channel, note.key.get());
    value >= range.range.start().get() && value <= range.range.end().get()
}

/// Whether the sample reads backwards: `direction=reverse`, or a `reverse_loccN` controller in
/// its range, which turns a sounding voice too (the page gives no time; a note on Cakewalk's
/// players says they look at the start only).
fn reversed<C: ChannelInputs>(
    bank: &Bank,
    region: &Region,
    state: &InstrumentState,
    channel: &C,
    strike: &Strike,
) -> bool {
    region.playback.direction == PlayDirection::Reverse
        || region
            .playback
            .reverse_when
            .iter()
            .any(|r| within(bank, state, channel, strike, r))
}

/// The stored frames of the playback frames `start..end` of a sample of `length`: offsets and
/// loop points count along the sample as it is played (as sfizz).
fn stored(direction: Direction, length: usize, start: usize, end: usize) -> (usize, usize) {
    match direction {
        Direction::Reverse => (length - end, length - start),
        _ => (start, end),
    }
}

struct Layout {
    layout: SampleLayout,
    tuned: Option<Tuned>,
}

/// The region, loop and direction of a voice.
fn layout(
    bank: &Bank,
    region: &Region,
    sample: &Sample,
    strike: &Strike,
    direction: Direction,
    offset: usize,
    stop: usize,
    sum: &dyn Fn(&dyn Fn(Amount) -> Option<f64>, f64) -> f64,
) -> Option<Layout> {
    let playback = &region.playback;
    let length = sample.frames.len();
    let span = |start: usize, end: usize| {
        let (start, end) = stored(direction, length, start, end);
        Samples::new(start)..Samples::new(end)
    };
    let mut layout = SampleLayout::new(Samples::new(length))
        .ok()?
        .with_direction(direction)
        .ok()?
        .with_region(span(offset, stop))
        .ok()?;

    let count = playback.count.filter(|&n| n > 0);
    // The file's loop plays unless `loop_mode` says otherwise (`opcodes/loop_mode`); a release
    // trigger plays once unless told (`opcodes/trigger`).
    let mode = if count.is_some() {
        LoopMode::OneShot
    } else {
        playback
            .loop_mode
            .unwrap_or(if bank.is_one_shot(strike.region) {
                LoopMode::OneShot
            } else if sample.looped.is_some() {
                LoopMode::Continuous
            } else {
                LoopMode::NoLoop
            })
    };
    let mut looped = None;
    if let Some(n) = count {
        // `count=N` plays the whole region N times (`opcodes/count`).
        if let Some(n) = core::num::NonZeroU32::new(n - 1) {
            looped = Some((offset, stop, Some(n)));
        }
    } else if matches!(mode, LoopMode::Continuous | LoopMode::Sustain) {
        // `loop_end_offset` moves the file's points, not the text's (`opcodes/loop_end_offset`).
        let file = sample.looped.map(|l| {
            let end = l.end as i64 + i64::from(playback.loop_end_offset);
            (l.start as i64, end)
        });
        // `loop_end` is the last frame of the loop (`opcodes/loop_end`). With no point anywhere
        // the whole region loops (as sfizz).
        let start = playback
            .loop_start
            .map(|s| s.get() as i64)
            .or(file.map(|f| f.0))
            .unwrap_or(offset as i64);
        let end = playback
            .loop_end
            .map(|s| s.get() as i64 + 1)
            .or(file.map(|f| f.1))
            .unwrap_or(stop as i64);
        let moved = |pick: &dyn Fn(Amount) -> Option<f64>| sum(pick, 0.0) as i64;
        let start = start
            + moved(&|a| match a {
                Amount::LoopStart(f) => Some(f.get() as f64),
                _ => None,
            });
        let end = end
            + moved(&|a| match a {
                Amount::LoopLength(f) => Some(f.get() as f64),
                _ => None,
            });
        let start = start.clamp(0, stop as i64) as usize;
        let end = end.clamp(0, stop as i64) as usize;
        if start < end && end > offset {
            let repeats = playback.loop_count.and_then(core::num::NonZeroU32::new);
            looped = Some((start, end, repeats));
        }
    }

    let mut tuned = None;
    if let Some((start, end, repeats)) = looped {
        let kind = match playback.loop_type {
            _ if count.is_some() => ReadType::Forward,
            LoopType::Backward => ReadType::Backward,
            LoopType::Alternate => ReadType::Alternating,
            _ => ReadType::Forward,
        };
        let mut read = Loop::new(span(start, end)).ok()?.with_type(kind).ok()?;
        if let Some(n) = repeats {
            read = read.with_repeats(n);
        }
        let sustains = mode == LoopMode::Sustain;
        let as_mode = |l: Loop| {
            if sustains {
                ReadLoop::UntilRelease(l)
            } else {
                ReadLoop::Continuous(l)
            }
        };
        // `loop_crossfade`, no longer than the loop or than the frames that lead into it.
        let rate = sample.rate.get();
        let fade = <f64 as Real>::floor(playback.loop_crossfade.get() * rate + 0.5) as usize;
        let lead = if kind == ReadType::Backward {
            length - end
        } else {
            start
        };
        let fade = fade.min(end - start).min(lead);
        let faded = core::num::NonZeroUsize::new(fade).and_then(|frames| {
            read.with_crossfade(Crossfade {
                frames,
                // The page names no curve: a raised cosine of equal gain, as sfizz's.
                law: tutti_dsp_interpolation::FadeLaw::RaisedCosine,
            })
            .ok()
        });
        layout = layout.with_loop(as_mode(faded.unwrap_or(read))).ok()?;
        if count.is_none() && playback.loop_tune.get() != 0.0 {
            tuned = Some(Tuned {
                start: start as f64,
                end: end as f64,
                forward: kind == ReadType::Forward,
                ratio: <f64 as Real>::exp2(playback.loop_tune.get() / 1200.0),
            });
        }
    }
    Some(Layout { layout, tuned })
}
