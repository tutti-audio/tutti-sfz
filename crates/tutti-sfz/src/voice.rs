//! One region sounding one note.

use core::marker::PhantomData;

use tutti_buffers::{Float, I24, Planes, PlanesMut};
use tutti_dsp_interpolation::{Curvature, Exponent, Law, Modulation, Offset};
use tutti_dsp_sample::{
    Crossfade, Direction, Interpolation, Loop, LoopMode as ReadLoop, LoopType as ReadType,
    ReadRate, SampleLayout, SamplePoint, SampleReader,
};
use tutti_dsp_synthesis::{Envelope, EnvelopeDesign, EnvelopeStage};
use tutti_sfz_file::{
    Amount, ControllerRange, End, Envelope as EnvelopeSettings, LoopMode, LoopType,
    Modulation as Route, OffMode, OffsetMode, PlayDirection, Region, RegionIndex, Source,
    SourceNumber,
};
use tutti_units::{Cents, Real, SampleRate, Samples, Seconds};

use crate::amplitude::{self, Placement};

use crate::bank::{Bank, Frames, Sample, Sound};
use crate::inputs::{ChannelInputs, InstrumentState, World};
use crate::select::Strike;
use crate::sinc::SincTables;

/// The frames between two looks at the controls, counted from the start of the sample.
const PERIOD: usize = 64;

/// How many of a region's modulations can be smoothed; those past it follow their source at once.
const SMOOTHED: usize = 16;

/// The smoothing of the default mappings of CC 7 and CC 10: sfizz's 10, in the milliseconds of
/// `smoothccN` (`modulations/smoothccN`).
const DEFAULT_SMOOTH: f64 = 0.01;

/// The `off_mode=fast` fade: the site's `off_mode=time` at its defaults.
const FAST_OFF: (f64, i8, f64) = (0.006, 10, -10.3616);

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
    /// The settings the envelope runs.
    ampeg: EnvelopeSettings,
    /// The release time as the controls now have it.
    release: Seconds,
    released: bool,
    /// The gain that the note-on fixed: `rt_decay`, velocity, its crossfades and key tracking.
    gain: f64,
    /// The amplitude matrix at the end of the last period and of this one.
    from: [f64; 4],
    to: [f64; 4],
    /// The smoothed sources: of the region's modulations that ask, then of CC 7 and CC 10.
    smoothed: [f64; SMOOTHED],
    volume_cc: f64,
    pan_cc: f64,
    primed: bool,
    off: Option<Off>,
}

/// A fade that turns a voice off.
#[derive(Debug, Clone, Copy)]
struct Off {
    /// Frames of the fade, and those done.
    frames: f64,
    done: f64,
    curve: i8,
    shape: f64,
}

impl Off {
    /// The gain of the next frame, 0 when the fade is over.
    fn next(&mut self) -> f64 {
        self.done += 1.0;
        let x = self.done / self.frames;
        if x >= 1.0 {
            return 0.0;
        }
        // The page's values: -2 holds, -1 is a line, 0 is `x^shape`, 1 is `shape^x`; 10, the
        // default, and 2, which it says no player has, are the curve of the `_shape`s.
        let law = match self.curve {
            -2 => return 1.0,
            -1 => Law::Linear,
            0 => Exponent::new(self.shape).map_or(Law::Linear, Law::PowerIn),
            1 if self.shape > 0.0 => {
                Curvature::new(<f64 as Real>::ln(self.shape).clamp(-64.0, 64.0))
                    .map_or(Law::Linear, Law::Exp)
            }
            _ => Curvature::new(self.shape.clamp(-64.0, 64.0)).map_or(Law::Linear, Law::Exp),
        };
        1.0 - law.eval_in(x)
    }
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
        let Some(playing) = &self.playing else {
            return;
        };
        if !bank.is_one_shot(playing.strike.region) {
            self.let_go();
        }
    }

    /// Turns the voice off, as a choke, a `stop_loccN` or a full polyphony asks, by the region's
    /// `off_mode`: `normal` releases it, whatever its loop mode; `time` fades it over `off_time`
    /// by `off_curve` and `off_shape`; `fast`, the default, fades it as `time` does at the
    /// defaults, over 6 ms. A voice still in its delay ends.
    pub fn turn_off(&mut self, bank: &Bank) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        let lifecycle = &bank.region(playing.strike.region).lifecycle;
        let (time, curve, shape) = match lifecycle.off_mode {
            OffMode::Normal => return self.let_go(),
            OffMode::Time => (
                lifecycle.off_time.get(),
                lifecycle.off_curve,
                lifecycle.off_shape,
            ),
            _ => FAST_OFF,
        };
        if playing.delay > 0 {
            self.playing = None;
            return;
        }
        playing.off.get_or_insert(Off {
            frames: time.max(0.0) * self.settings.rate.get(),
            done: 0.0,
            curve,
            shape,
        });
    }

    fn let_go(&mut self) {
        let Some(playing) = &mut self.playing else {
            return;
        };
        if playing.released {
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
        // The release time is the one of this moment (`opcodes/ampeg_dynamic`).
        if !playing.ampeg.dynamic && playing.release != playing.ampeg.release {
            playing.ampeg.release = playing.release;
            let stages = amplitude::stages(&playing.ampeg);
            playing
                .envelope
                .retarget(EnvelopeDesign::new(&stages, self.settings.rate));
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
                into,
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

        let ampeg = amplitude::ampeg(region, &|pick| sum(pick, 0.0));
        let design = EnvelopeDesign::new(&amplitude::stages(&ampeg), rate);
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
            release: ampeg.release,
            ampeg,
            released: false,
            gain: struck_gain(bank, region, inputs.instrument, channel, &strike),
            from: [0.0; 4],
            to: [0.0; 4],
            smoothed: [0.0; SMOOTHED],
            volume_cc: 0.0,
            pan_cc: 0.0,
            primed: false,
            off: None,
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
        self.level(bank, region, inputs, rate);
    }

    /// The envelope's settings and the amplitude matrix of one control period.
    fn level<W: World, F>(
        &mut self,
        bank: &Bank,
        region: &Region,
        inputs: &Inputs<'_, W, F>,
        rate: SampleRate,
    ) {
        let channel = inputs.world.channel(self.strike.note.channel);
        let state = inputs.instrument;
        let strike = self.strike;
        // A one-pole of the smoothing's time constant, moved once a period; the first period
        // takes the source as it is.
        let primed = self.primed;
        let smooth = |last: &mut f64, value: f64, time: f64| {
            *last = if primed && time > 0.0 {
                let left = <f64 as Real>::exp(-(PERIOD as f64) / (time * rate.get()));
                value + (*last - value) * left
            } else {
                value
            };
        };
        let mut slot = 0;
        for route in &region.modulations {
            if route.smooth.get() > 0.0 && slot < SMOOTHED {
                if let Some(value) = source(bank, state, channel, &strike, route.source) {
                    smooth(&mut self.smoothed[slot], value, route.smooth.get());
                }
                slot += 1;
            }
        }
        let controller = |number: u16| {
            state.source(
                bank,
                channel,
                SourceNumber::new(number),
                strike.note.channel,
                strike.note.key.get(),
            )
        };
        if !bank.names_volume() {
            smooth(&mut self.volume_cc, controller(7), DEFAULT_SMOOTH);
        }
        if !bank.names_pan() {
            smooth(&mut self.pan_cc, controller(10), DEFAULT_SMOOTH);
        }

        // What each modulation of a target adds or multiplies by.
        let smoothed = &self.smoothed;
        let parts = |pick: fn(Amount) -> Option<f64>| {
            let mut slot = 0;
            region.modulations.iter().filter_map(move |route| {
                let smoothing = route.smooth.get() > 0.0 && slot < SMOOTHED;
                let at = slot;
                slot += usize::from(smoothing);
                let depth = pick(route.amount)?;
                let value = if route.source == Source::Random {
                    return Some((route.combine, depth * strike.draws.of(route.amount)));
                } else if smoothing {
                    smoothed[at]
                } else {
                    source(bank, state, channel, &strike, route.source)?
                };
                Some((route.combine, part(bank, route, depth, value)))
            })
        };
        let added = |base: f64, pick: fn(Amount) -> Option<f64>| {
            base + parts(pick).map(|(_, x)| x).sum::<f64>()
        };

        let amplifier = &region.amplifier;
        let volume = added(
            amplifier.volume.get()
                + amplifier.global_volume.get()
                + amplifier.master_volume.get()
                + amplifier.group_volume.get(),
            |a| match a {
                Amount::Volume(x) => Some(x.get()),
                _ => None,
            },
        );
        let mut level = amplitude::combined(
            amplifier.amplitude.get()
                * amplifier.global_amplitude.get()
                * amplifier.master_amplitude.get()
                * amplifier.group_amplitude.get(),
            parts(|a| match a {
                Amount::Amplitude(x) => Some(x.get()),
                _ => None,
            }),
        );
        // CC 7 through curve 4 and CC 10 through curve 1, where the instrument names neither
        // (`headers/curve`).
        if !bank.names_volume() {
            level *= bank.curve(4, self.volume_cc);
        }
        let note = f64::from(strike.note.key.get());
        let velocity = f64::from(strike.note.velocity.get()) / 127.0;
        let mut pan = added(
            amplifier.pan.get()
                + amplifier.pan_keytrack.get() * (note - f64::from(amplifier.pan_keycenter.get()))
                + amplifier.pan_veltrack.get() * velocity,
            |a| match a {
                Amount::Pan(x) => Some(x.get()),
                _ => None,
            },
        );
        if !bank.names_pan() {
            pan += bank.curve(1, self.pan_cc);
        }
        let width = amplifier.width;
        let width = added(
            if width.swapped {
                -width.amount.get()
            } else {
                width.amount.get()
            },
            |a| match a {
                Amount::Width(x) => Some(x.get()),
                _ => None,
            },
        );
        let position = added(
            amplifier.position.get()
                + amplifier.position_keytrack / 100.0
                    * (note - f64::from(amplifier.position_keycenter.get()))
                + amplifier.position_veltrack / 100.0 * velocity,
            |a| match a {
                Amount::Position(x) => Some(x.get()),
                _ => None,
            },
        );

        let crossfades = &amplifier.crossfades;
        for fade in &crossfades.controllers {
            let value = 127.0
                * state.source(
                    bank,
                    channel,
                    fade.number,
                    strike.note.channel,
                    strike.note.key.get(),
                );
            level *= amplitude::fade_in(fade.fade_in, value, crossfades.controller_curve)
                * amplitude::fade_out(fade.fade_out, value, crossfades.controller_curve);
        }

        if region.envelopes.amplitude.dynamic || !self.released {
            let ampeg = amplitude::ampeg(region, &|pick| {
                modulated(bank, region, state, channel, &strike, pick, 0.0)
            });
            self.release = ampeg.release;
            if ampeg.dynamic && ampeg != self.ampeg {
                self.envelope
                    .retarget(EnvelopeDesign::new(&amplitude::stages(&ampeg), rate));
                self.ampeg = ampeg;
            }
        }

        let mut gain = self.gain * level * <f64 as Real>::powf(10.0, volume / 20.0);
        if amplifier.inverted {
            gain = -gain;
        }
        let stereo =
            matches!(self.sound, Sound::Sample(n) if bank.sample(n).frames.channels() == 2);
        let matrix = amplitude::matrix(
            amplifier.pan_law,
            stereo,
            Placement {
                pan,
                width,
                position,
            },
        )
        .map(|x| x * gain);
        self.from = if self.primed { self.to } else { matrix };
        self.to = matrix;
        self.primed = true;
    }

    /// Fills the next frames, gain and envelope applied, and says whether the voice has ended.
    fn frames<F: Float + SamplePoint<F>>(
        &mut self,
        bank: &Bank,
        region: &Region,
        sinc: &SincTables<F>,
        rate: SampleRate,
        into: usize,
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
        for (i, ((l, r), fade)) in left
            .iter_mut()
            .zip(right.iter_mut())
            .zip(fade)
            .take(n)
            .enumerate()
        {
            // A fade that turns the voice off holds the envelope where it was.
            let envelope = self.envelope.level().get();
            let off = match &mut self.off {
                Some(off) => off.next(),
                None => {
                    self.envelope.advance(Samples::new(1));
                    1.0
                }
            };
            let level = fade * envelope * off;
            // The matrix moves in a line across the period.
            let way = (into + i + 1) as f64 / PERIOD as f64;
            let at = |k: usize| {
                F::from_design(level * (self.from[k] + (self.to[k] - self.from[k]) * way))
            };
            let (a, b) = (*l, *r);
            *l = at(0) * a + at(1) * b;
            *r = at(2) * a + at(3) * b;
        }
        // A decay to no level sounds no more, unless a controller can raise it.
        let silent = !self.ampeg.dynamic
            && self.envelope.stage() == EnvelopeStage::Sustain
            && self.ampeg.sustain.get() == 0.0;
        let turned_off = self.off.is_some_and(|off| off.done >= off.frames);
        ended || silent || turned_off || self.envelope.is_idle()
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

/// What the note-on fixes of a voice's gain: `rt_decay`, velocity tracking, the crossfades over
/// the key and the velocity, and `amp_keytrack`.
fn struck_gain<C: ChannelInputs>(
    bank: &Bank,
    region: &Region,
    state: &InstrumentState,
    channel: &C,
    strike: &Strike,
) -> f64 {
    let amplifier = &region.amplifier;
    let key = strike.note.key.get();
    let velocity = strike.note.velocity;
    let tracking = amplifier.veltrack.get()
        + amplifier.veltrack_random.get() * strike.draws.velocity_tracking
        + modulated(
            bank,
            region,
            state,
            channel,
            strike,
            &|a| match a {
                Amount::VelocityTracking(x) => Some(x.get()),
                _ => None,
            },
            0.0,
        );
    let keytrack =
        amplifier.keytrack.get() * (f64::from(key) - f64::from(amplifier.keycenter.get()));
    let crossfades = &amplifier.crossfades;
    let (k, v) = (f64::from(key), f64::from(velocity.get()));
    <f64 as Real>::powf(10.0, (keytrack - strike.attenuation.get()) / 20.0)
        * amplitude::velocity_gain(region, velocity, tracking.clamp(-1.0, 1.0))
        * amplitude::fade_in(crossfades.key_in, k, crossfades.key_curve)
        * amplitude::fade_out(crossfades.key_out, k, crossfades.key_curve)
        * amplitude::fade_in(crossfades.velocity_in, v, crossfades.velocity_curve)
        * amplitude::fade_out(crossfades.velocity_out, v, crossfades.velocity_curve)
}

/// What `route` moves its target by at `value` of its source: the depth over its curve, toward
/// zero in steps of `step`.
fn part(bank: &Bank, route: &Route, depth: f64, value: f64) -> f64 {
    let moved = depth * bank.curve(route.curve.map_or(0, |c| c.get()), value);
    match route.step {
        Some(step) if step != 0.0 => (moved / step) as i64 as f64 * step,
        _ => moved,
    }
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
    for route in &region.modulations {
        if let Some(depth) = pick(route.amount)
            && let Some(value) = source(bank, state, channel, strike, route.source)
        {
            total += part(bank, route, depth, value);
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
