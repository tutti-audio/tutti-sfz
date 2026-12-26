//! One region sounding one note.

use tutti_buffers::{ChannelCount, Float, PlanesMut};
use tutti_dsp_interpolation::{Curvature, Exponent, Law, Modulation, Offset};
use tutti_dsp_noise::{Noise, NoiseColour};
use tutti_dsp_nonlinear::rectify;
use tutti_dsp_quantization::BitCrusherControls;
use tutti_dsp_sample::{
    Crossfade, Direction, FrameAccess, Interpolation, Loop, LoopMode as ReadLoop,
    LoopType as ReadType, ReadRate, ReaderState, SampleLayout, SamplePoint, SampleReader,
};
use tutti_dsp_synthesis::{Envelope, EnvelopeDesign, EnvelopeStage};
use tutti_sfz_file::{
    Amount, ControllerRange, End, Envelope as EnvelopeSettings, EnvelopeField, EnvelopeId,
    FilterSlot, FilterType, FrequencyDepth, Lfo as LfoSettings, LfoField, LfoId, LoopMode,
    LoopType, NoiseFilter, OffMode, OffsetMode, PlayDirection, Region, RegionIndex, Source,
    SourceNumber, TriggerKind,
};
use tutti_units::{
    Amplitude, Bipolar, Cents, Db, Hz, Losses, Normalized, Real, SampleRate, Samples, Seconds,
};

use crate::amplitude::{self, Placement};
use crate::tone::{Cycle, Hiss, Waves};

use crate::bank::{Bank, FileLoop, Sample, Sound};
use crate::filter::{Chain, Controls, Design, MAX_BANDS};
use crate::frames::{Frames, Stored};
use crate::inputs::{ChannelInputs, InstrumentState, World};
use crate::late::Late;
use crate::modulation::{self, Generators, MAX_LFOS, MAX_STEPS, Oscillator, Points, Shape};
use crate::moves::{
    Moved, Moves, SMOOTHED, Values, Which, depth_source, flex_moves, part, slots, source,
};
use crate::select::Strike;
use crate::sinc::SincTables;
use tutti_dsp_paging::{PageSample, SampleId, Window};

/// The frames between two looks at the controls, counted from the start of the sample.
const PERIOD: usize = 64;

/// The smoothing of the default mappings of CC 7 and CC 10: sfizz's 10, in the milliseconds of
/// `smoothccN` (`modulations/smoothccN`).
const DEFAULT_SMOOTH: f64 = 0.01;

/// The `off_mode=fast` fade: the site's `off_mode=time` at its defaults.
const FAST_OFF: (f64, i8, f64) = (0.006, 10, -10.3616);

/// What a voice is made for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceSettings {
    /// The rate of the frames it renders.
    pub sample_rate: SampleRate,
}

/// What the device adds to the pitch of a voice, in the two parts a file treats unlike each
/// other.
///
/// The format says nothing of a device's tuning. As `sfizz`, which retunes a key's number
/// before it takes it from `pitch_keycenter`, a retuned key is still a key:
/// [`key`](Self::key) goes through `pitch_keytrack`, so a region at 0 does not move and one at
/// 50 moves half as far, while the file's `tune` and `transpose` are added to it as ever.
/// [`bend`](Self::bend) is added as it is.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Tuning {
    /// How far the pitch of the voice's key is from that key: MIDI Tuning, or a note's own
    /// pitch.
    pub key: Cents,
    /// What bends the note: a per-note or an MPE pitch bend, Channel and Master Tuning.
    pub bend: Cents,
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
    /// The pages of the voice's sample that are not in memory with the bank, where it is
    /// streamed. A frame in neither is late: the voice slides to silence over 64 frames and
    /// fades back in over 64 once it is there, and [`Voice::missing`] counts the frames in
    /// between. A bank that was loaded whole reads none of it: an empty [`Window::new`] does.
    pub window: &'a Window,
}

/// Where a voice reads its sample, for whoever loads the pages it reads next.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Playhead {
    /// The sample.
    pub sample: SampleId,
    /// The region that sounds.
    pub region: RegionIndex,
    /// The reader, as plain data.
    pub reader: ReaderState,
    /// The highest rate it reads at now, in frames of the file for one of the output.
    pub rate: ReadRate,
}

/// The stereo planes a voice adds to. As many frames are rendered as the shortest it writes has.
#[derive(Debug)]
pub struct VoiceOutputs<'a, 'b, F> {
    /// The dry signal of `output=n` goes to `outputs[n]`. Where there are no more than `n`, the
    /// numbers wrap round: with `k` outputs it goes to `outputs[n % k]`
    /// ([`Bank::outputs`](crate::Bank::outputs) is how many the instrument uses).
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

/// An envelope of the voice and the settings it runs.
#[derive(Debug, Clone)]
struct Generator {
    envelope: Envelope,
    settings: EnvelopeSettings,
    /// The release time as the controls now have it.
    release: Seconds,
}

impl Generator {
    /// Starts `settings`, at the level of the first frame.
    fn new(settings: EnvelopeSettings, rate: SampleRate) -> Self {
        let design = EnvelopeDesign::new(&amplitude::stages(&settings), rate);
        let mut envelope = Envelope::new(design);
        envelope.start(design);
        envelope.advance(Samples::new(1));
        Self {
            envelope,
            release: settings.release,
            settings,
        }
    }

    /// Takes the settings as the controls now have them: under `_dynamic` the envelope follows.
    fn follow(&mut self, now: EnvelopeSettings, rate: SampleRate) {
        self.release = now.release;
        if now.dynamic && now != self.settings {
            self.settings = now;
            self.retarget(rate);
        }
    }

    fn release(&mut self, rate: SampleRate) {
        // The release time is the one of this moment (`opcodes/ampeg_dynamic`).
        if !self.settings.dynamic && self.release != self.settings.release {
            self.settings.release = self.release;
            self.retarget(rate);
        }
        self.envelope.release();
    }

    fn retarget(&mut self, rate: SampleRate) {
        let stages = amplitude::stages(&self.settings);
        self.envelope.retarget(EnvelopeDesign::new(&stages, rate));
    }
}

#[derive(Debug, Clone)]
struct Playing<F: Real> {
    strike: Strike,
    sound: Sound,
    reader: Option<SampleReader>,
    late: Late<F>,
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
    ampeg: Generator,
    /// `fileg`, where the region gives it a depth.
    fileg: Option<Generator>,
    /// `pitcheg`, where the region gives it a depth.
    pitcheg: Option<Generator>,
    /// What the controllers moved each equalizer band by at the note-on, where
    /// `eqN_dynamic` is 0.
    bands: [[Moved; 4]; MAX_BANDS],
    /// `bitred` and `decim` for this period.
    lofi: Option<BitCrusherControls>,
    /// `egN_rectify` and `lfoN_rectify` for this period.
    rectify: Normalized,
    chain: Chain<F>,
    released: bool,
    /// The gain that the note-on fixed: `rt_decay`, velocity, its crossfades and key tracking.
    gain: f64,
    /// The amplitude matrix at the end of the last period and of this one.
    from: [f64; 4],
    to: [f64; 4],
    /// The gain of [`Voice::level`] without the envelopes and fades, at those two points.
    loudness: (f64, f64),
    /// [`Voice::level`].
    level: f64,
    /// The smoothed sources: of the region's modulations that ask, then of CC 7 and CC 10.
    smoothed: [f64; SMOOTHED],
    volume_cc: f64,
    pan_cc: f64,
    primed: bool,
    off: Option<Off>,
    /// The oscillators of `*sine` and its kin.
    waves: Option<Waves>,
    /// The source of `*noise`.
    noise: Option<Hiss<F>>,
    /// The noise added to the source (`noise_level`), and its gain this period.
    hiss: Option<Hiss<F>>,
    hiss_gain: f64,
    /// Whether the two sides of the source differ.
    stereo: bool,
    /// The frames left before `stop_beats` turns the voice off.
    stop: Option<u64>,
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

/// A region sounding, into frames of `F`. It makes its memory in [`new`](Self::new) and
/// allocates nothing after it.
///
/// It owns nothing of a [`Bank`]: samples and tables stay the bank's, which each call is lent, so
/// starting, replacing or dropping a voice frees none of them. A voice that sounds is one of the
/// bank it was started from. A call with another bank, or a [`start`](Self::start) of a strike
/// that is not of the bank given, ends the voice at once, with nothing more added to any output,
/// and is counted ([`losses`](Self::losses)). A caller that swaps banks keeps the old one for
/// its voices until they end, and drops it off the audio thread.
#[derive(Debug)]
pub struct Voice<F: Float> {
    settings: VoiceSettings,
    playing: Option<Playing<F>>,
    generators: Generators<F>,
    /// The calls that came with another bank.
    refused: u64,
    /// The frames that were late.
    missing: usize,
}

impl<F: Float + SamplePoint<F>> Voice<F> {
    /// An idle voice.
    pub fn new(settings: VoiceSettings) -> Self {
        Self {
            settings,
            playing: None,
            generators: Generators::new(settings.sample_rate),
            refused: 0,
            missing: 0,
        }
    }

    /// Returns the calls refused for coming with a bank that is not the voice's, since it was made: each
    /// ended what the voice was asked to sound.
    pub fn losses(&self) -> Losses {
        Losses::refused(self.refused)
    }

    /// Returns the frames it has given, since it was made, in place of frames of a sample that
    /// were not in memory: those of a slide to silence, and silence.
    pub fn missing(&self) -> Samples {
        Samples::new(self.missing)
    }

    /// Returns where the voice reads its sample, as it stands after the last frame it rendered,
    /// which is when to state it: the rate is that of that frame. `None` where no sample sounds,
    /// and before the first frame from the sample, which what is in memory with the bank covers.
    pub fn playhead(&self) -> Option<Playhead> {
        let playing = self.playing.as_ref().filter(|playing| playing.age > 0)?;
        let (Sound::Sample(number), Some(reader)) = (playing.sound, &playing.reader) else {
            return None;
        };
        let tuned = playing.tuned.map_or(1.0, |tuned| tuned.ratio.max(1.0));
        Some(Playhead {
            sample: playing.strike.bank.sample(number),
            region: playing.strike.region,
            reader: reader.state(),
            rate: ReadRate::clamped(playing.rate * tuned),
        })
    }

    /// Whether what sounds is of `bank`. Where it is not, the voice ends and the call is counted.
    fn is_of(&mut self, bank: &Bank) -> bool {
        match &self.playing {
            Some(playing) if playing.strike.bank != bank.id() => {
                self.refuse();
                false
            }
            _ => true,
        }
    }

    fn refuse(&mut self) {
        self.playing = None;
        self.refused = self.refused.saturating_add(1);
    }

    /// Whether nothing more sounds.
    pub fn is_ended(&self) -> bool {
        self.playing.is_none()
    }

    /// The gain of the last frame it rendered: that of its velocity, volume, amplitude and
    /// crossfades, times its amplitude envelope and any fade. Pan, width, position, the filters
    /// and the level of the sample itself are not in it. Zero before the first frame after a
    /// [`start`](Self::start), through a delay that begins the note, and once ended. What
    /// [`SoundingVoice::level`](crate::SoundingVoice::level) takes.
    pub fn level(&self) -> Amplitude {
        Amplitude::clamped(self.playing.as_ref().map_or(0.0, |p| p.level))
    }

    /// The region that sounds, if one does.
    pub fn region(&self) -> Option<RegionIndex> {
        self.playing.as_ref().map(|p| p.strike.region)
    }

    /// Starts `strike`, a strike of a selector over `bank`, in place of what sounds. A region that
    /// cannot sound ([`Bank::skipped`]) or has `end=-1` leaves the voice idle, as does an offset
    /// at or past the end.
    pub fn start<W: World>(&mut self, bank: &Bank, strike: Strike, inputs: &Inputs<'_, W, F>) {
        if strike.bank != bank.id() {
            self.refuse();
            return;
        }
        self.generators.clear();
        self.playing = Playing::new(
            bank,
            strike,
            inputs,
            &mut self.generators,
            self.settings.sample_rate,
        );
    }

    /// The key came up, or a pedal let go: the region is released. A region that plays to its end
    /// (`loop_mode=one_shot`, `count`, a release trigger) goes on. One still in its delay ends
    /// (`opcodes/delay`).
    pub fn release(&mut self, bank: &Bank) {
        let rate = self.settings.sample_rate;
        if !self.is_of(bank) {
            return;
        }
        let Some(playing) = &mut self.playing else {
            return;
        };
        if !bank.is_one_shot(playing.strike.region)
            && playing.let_go(bank, &mut self.generators, rate)
        {
            self.playing = None;
        }
    }

    /// Turns the voice off, as a choke, a `stop_loccN` or a full polyphony asks, by the region's
    /// `off_mode`: `normal` releases it, whatever its loop mode; `time` fades it over `off_time`
    /// by `off_curve` and `off_shape`; `fast`, the default, fades it as `time` does at the
    /// defaults, over 6 ms. A voice still in its delay ends.
    pub fn turn_off(&mut self, bank: &Bank) {
        let rate = self.settings.sample_rate;
        if !self.is_of(bank) {
            return;
        }
        let Some(playing) = &mut self.playing else {
            return;
        };
        if playing.turn_off(bank, &mut self.generators, rate) {
            self.playing = None;
        }
    }

    /// Adds the voice's next frames to `out`. `tuning` is what the device adds to the pitch,
    /// never the pitch wheel, which the voice reads itself.
    ///
    /// The output does not depend on how the frames are cut into calls.
    pub fn render<W: World>(
        &mut self,
        bank: &Bank,
        inputs: &Inputs<'_, W, F>,
        tuning: Tuning,
        out: VoiceOutputs<'_, '_, F>,
    ) {
        if !self.is_of(bank) {
            return;
        }
        let Some(playing) = &mut self.playing else {
            return;
        };
        let Some(region) = bank.region(playing.strike.region) else {
            self.playing = None;
            return;
        };
        let VoiceOutputs { outputs, sends } = out;
        if outputs.is_empty() {
            return;
        }
        // Past the last output the numbers wrap round (as sfizz).
        let output = usize::from(region.lifecycle.output) % outputs.len();
        let dry = &mut outputs[output];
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
            if playing.stop == Some(0) {
                playing.stop = None;
                if playing.turn_off(bank, &mut self.generators, self.settings.sample_rate) {
                    self.playing = None;
                    return;
                }
            }
            let until = playing.stop.unwrap_or(u64::MAX);
            if playing.delay > 0 {
                let silent = playing.delay.min((frames - at) as u64).min(until);
                playing.delay -= silent;
                playing.stop = playing.stop.map(|left| left - silent);
                at += silent as usize;
                continue;
            }
            let into = (playing.age % PERIOD as u64) as usize;
            if into == 0 {
                playing.control(
                    bank,
                    region,
                    inputs,
                    &mut self.generators,
                    tuning,
                    self.settings.sample_rate,
                );
            }
            let n = (PERIOD - into)
                .min(frames - at)
                .min(usize::try_from(until).unwrap_or(usize::MAX));
            let mut left = [F::ZERO; PERIOD];
            let mut right = [F::ZERO; PERIOD];
            let ended = playing.frames(
                bank,
                region,
                inputs,
                &mut self.generators,
                &mut self.missing,
                self.settings.sample_rate,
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
            playing.stop = playing.stop.map(|left| left - n as u64);
            at += n;
            if ended {
                self.playing = None;
                return;
            }
        }
    }
}

/// Reads `left.len()` frames, at most [`PERIOD`], of what the bank keeps of the sample `id`: of
/// its planes where it has all of it, and else through `window`, marking in `missing` the frames
/// that read one in neither. A frame the sample has not is silence.
fn read_kept<F: Float, S: PageSample + SamplePoint<F>>(
    reader: &mut SampleReader,
    kept: &Stored<S>,
    (window, id): (&Window, SampleId),
    interpolation: Interpolation<'_, F>,
    rate: ReadRate,
    left: &mut [F],
    right: &mut [F],
    missing: &mut [bool],
) {
    // The sample has the length and width of the reader's, so neither read is refused. They give
    // the same output; `read` over planes is the faster.
    let channels = kept.channels();
    match kept.all() {
        Some(planes) => read(channels, left, right, |modulation, out| {
            let _ = reader.read(planes, interpolation, rate, modulation, out);
        }),
        None => {
            let view = window.view(id, kept);
            read(channels, left, right, |modulation, out| {
                let _ = reader.read_from(&view, interpolation, rate, modulation, out, missing);
            });
        }
    }
}

/// Fills `left` and `right`, at most [`PERIOD`] frames, from the block of one or two channels
/// that `with` reads.
#[inline]
fn read<F: Float>(
    channels: ChannelCount,
    left: &mut [F],
    right: &mut [F],
    with: impl FnOnce(Modulation<'_, F>, &mut PlanesMut<'_, F>),
) {
    let n = left.len();
    let still = [F::ZERO; PERIOD];
    let modulation = Modulation {
        law: Offset::Octaves,
        frames: &still[..n],
    };
    let mut block = [F::ZERO; 2 * PERIOD];
    let stereo = channels.count() == 2;
    let out = if stereo {
        PlanesMut::new(&mut block[..2 * n], channels).ok()
    } else {
        Some(PlanesMut::mono(&mut block[..n]))
    };
    if let Some(mut out) = out {
        with(modulation, &mut out);
    }
    left.copy_from_slice(&block[..n]);
    let second = if stereo { n } else { 0 };
    right.copy_from_slice(&block[second..second + n]);
}

impl<F: Float> Playing<F> {
    /// Releases the key. Returns whether the voice ends at once, as one still in its delay does.
    fn let_go(&mut self, bank: &Bank, generators: &mut Generators<F>, rate: SampleRate) -> bool {
        if self.released {
            return false;
        }
        if self.delay > 0 {
            return true;
        }
        self.released = true;
        if let Some(reader) = &mut self.reader {
            reader.release();
        }
        self.ampeg.release(rate);
        for envelope in [&mut self.fileg, &mut self.pitcheg].into_iter().flatten() {
            envelope.release(rate);
        }
        for flex in generators.flex_mut() {
            flex.release(bank);
        }
        false
    }

    /// Turns the voice off by the region's `off_mode`. Returns whether it ends at once.
    fn turn_off(&mut self, bank: &Bank, generators: &mut Generators<F>, rate: SampleRate) -> bool {
        let Some(region) = bank.region(self.strike.region) else {
            return true;
        };
        let lifecycle = &region.lifecycle;
        let (time, curve, shape) = match lifecycle.off_mode {
            OffMode::Normal => return self.let_go(bank, generators, rate),
            OffMode::Time => (
                lifecycle.off_time.get(),
                lifecycle.off_curve,
                lifecycle.off_shape,
            ),
            _ => FAST_OFF,
        };
        if self.delay > 0 {
            return true;
        }
        self.off.get_or_insert(Off {
            frames: time.max(0.0) * rate.get(),
            done: 0.0,
            curve,
            shape,
        });
        false
    }
}

impl<F: Float + SamplePoint<F>> Playing<F> {
    fn new<W: World>(
        bank: &Bank,
        strike: Strike,
        inputs: &Inputs<'_, W, F>,
        generators: &mut Generators<F>,
        rate: SampleRate,
    ) -> Option<Self> {
        let index = strike.region;
        let region = bank.region(index)?;
        let sound = bank.sound(index);
        let playback = &region.playback;
        if playback.end == Some(End::Muted) {
            return None;
        }
        let sample = match sound {
            Sound::Sample(n) => Some(bank.sample(n)?),
            Sound::Silence | Sound::Wave(_) | Sound::Noise | Sound::Table { .. } => None,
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
        // `stop_beats` counts from the note-on, as `delay_beats` does.
        let stop = playback
            .stop_beats
            .zip(tempo.filter(|&t| t > 0.0))
            .map(|(beats, tempo)| {
                <f64 as Real>::floor(beats.get().max(0.0) * 60.0 / tempo * rate.get() + 0.5) as u64
            });
        // The draws that seed this voice's noise and its random phase.
        let seed = strike.draws.offset.to_bits() ^ strike.draws.pan.to_bits().rotate_left(32);
        let cycle = match sound {
            Sound::Wave(wave) => Some(Cycle::Computed(wave)),
            Sound::Table { .. } => {
                // Unset is 1, as sfizz has it: the site states no default.
                Some(Cycle::Table(region.oscillator.quality.unwrap_or(1)))
            }
            _ => None,
        };
        let waves = cycle.map(|cycle| {
            let oscillator = &region.oscillator;
            let degrees = oscillator.phase.unwrap_or(0.0);
            let phase = if degrees < 0.0 {
                (Noise::<f64>::new(NoiseColour::White, seed).tick() + 1.0) / 2.0
            } else {
                degrees / 360.0
            };
            let voices = oscillator.voices.unwrap_or(1);
            Waves::new(cycle, oscillator.mode, voices, phase)
        });
        let noise = (sound == Sound::Noise).then(|| Hiss::new(NoiseColour::White, seed, true));
        // Added noise, from streams other than `*noise`'s own. `noise_filter=pink` colours it;
        // no opcode states a cutoff for the other filters, so they leave it white.
        let hiss = region.noise.level.is_some().then(|| {
            let colour = match region.noise.filter {
                Some(NoiseFilter::Type(FilterType::Pink)) => NoiseColour::Pink,
                _ => NoiseColour::White,
            };
            Hiss::new(colour, seed.rotate_left(17), region.noise.stereo)
        });
        let stereo = match sound {
            Sound::Sample(_) => sample.is_some_and(|s| s.frames.channels() == 2),
            Sound::Noise => true,
            _ => waves.as_ref().is_some_and(Waves::is_stereo),
        } || (hiss.is_some() && region.noise.stereo);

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
            let units = offset_units(playback.offset_mode, units, length);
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

        let envelope = |id| {
            Generator::new(
                amplitude::settings(region, id, &|pick| sum(pick, 0.0)),
                rate,
            )
        };
        let ampeg = envelope(EnvelopeId::Amplitude);
        let fileg = region
            .modulations
            .iter()
            .any(|m| m.source == Source::Envelope(EnvelopeId::Filter))
            .then(|| envelope(EnvelopeId::Filter));
        let pitcheg = region
            .modulations
            .iter()
            .any(|m| m.source == Source::Envelope(EnvelopeId::Pitch))
            .then(|| envelope(EnvelopeId::Pitch));
        for &number in modulation::flex_numbers(region).as_slice() {
            let id = EnvelopeId::Flex(number);
            let at = region
                .envelopes
                .flex
                .iter()
                .enumerate()
                .find(|(_, f)| f.number == number);
            let numbers = modulation::point_numbers(region, number);
            let points = Points::new(at.map(|(_, f)| f), &numbers, |point| {
                let time = sum(
                    &|a| match a {
                        Amount::Envelope(of, EnvelopeField::Time(n, t))
                            if of == id && n == point =>
                        {
                            Some(t.get())
                        }
                        _ => None,
                    },
                    0.0,
                );
                let level = sum(
                    &|a| match a {
                        Amount::Envelope(of, EnvelopeField::Level(n, x))
                            if of == id && n == point =>
                        {
                            Some(x.get())
                        }
                        _ => None,
                    },
                    0.0,
                );
                (time, level)
            });
            generators.start_flex(number, at, numbers, points);
        }
        // The LFOs: the named ones that move something, and every `lfoN`.
        let named = [LfoId::Amplitude, LfoId::Pitch, LfoId::Filter]
            .into_iter()
            .filter(|&id| {
                region
                    .modulations
                    .iter()
                    .any(|m| m.source == Source::Lfo(id))
            });
        let numbers = modulation::lfo_numbers(region);
        let assigned = numbers.as_slice().iter().map(|&n| LfoId::Assigned(n));
        for id in named.chain(assigned).take(MAX_LFOS) {
            let unset = LfoSettings::default();
            let settings = modulation::lfo_settings(&region.lfos, id).unwrap_or(&unset);
            // The delay, the fade and the phase are read at the note-on.
            let moved = |pick: fn(LfoField) -> Option<f64>| {
                sum(
                    &|a| match a {
                        Amount::Lfo(of, field) if of == id => pick(field),
                        _ => None,
                    },
                    0.0,
                )
            };
            let delay = settings.delay.get()
                + moved(|f| match f {
                    LfoField::Delay(s) => Some(s.get()),
                    _ => None,
                });
            let fade = settings.fade.get()
                + moved(|f| match f {
                    LfoField::Fade(s) => Some(s.get()),
                    _ => None,
                });
            let phase = settings.phase
                + moved(|f| match f {
                    LfoField::Phase(x) => Some(x),
                    _ => None,
                });
            generators.lfos.push(Oscillator::new(
                id,
                settings.count,
                Seconds::new(delay.max(0.0)),
                Seconds::new(fade.max(0.0)),
                phase,
                rate,
            ));
        }

        Some(Self {
            strike,
            sound,
            reader,
            late: Late::default(),
            delay,
            age: 0,
            end,
            pitch: cents,
            step: sample.map_or(1.0, |s| s.sample_rate.get() / rate.get()),
            bend: 0.0,
            bent: false,
            rate: 1.0,
            tuned,
            ampeg,
            fileg,
            pitcheg,
            bands: [[Moved::default(); 4]; MAX_BANDS],
            lofi: None,
            rectify: Normalized::MIN,
            chain: Chain::new(),
            released: false,
            gain: struck_gain(bank, region, inputs.instrument, channel, &strike),
            from: [0.0; 4],
            to: [0.0; 4],
            loudness: (0.0, 0.0),
            level: 0.0,
            smoothed: [0.0; SMOOTHED],
            volume_cc: 0.0,
            pan_cc: 0.0,
            primed: false,
            off: None,
            waves,
            noise,
            hiss,
            hiss_gain: 0.0,
            stereo,
            stop,
        })
    }

    /// The work of one control period: the direction, the bend and the read rate.
    fn control<W: World>(
        &mut self,
        bank: &Bank,
        region: &Region,
        inputs: &Inputs<'_, W, F>,
        generators: &mut Generators<F>,
        tuning: Tuning,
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

        self.level(bank, region, inputs, generators, tuning, rate);
    }

    /// The generators, then every target they and the controllers move, for one control period.
    fn level<W: World>(
        &mut self,
        bank: &Bank,
        region: &Region,
        inputs: &Inputs<'_, W, F>,
        generators: &mut Generators<F>,
        tuning: Tuning,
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
        for (route, first) in slots(region) {
            let mut slot = first;
            let mut take = |source_: Source, time: Seconds, last: &mut [f64; SMOOTHED]| {
                if time.get() > 0.0 && slot < SMOOTHED {
                    if let Some(value) = source(bank, region, state, channel, &strike, source_) {
                        smooth(&mut last[slot], value, time.get());
                    }
                    slot += 1;
                }
            };
            take(route.source, route.smooth, &mut self.smoothed);
            for by in &route.depth {
                if let Some(source_) = depth_source(by.source) {
                    take(source_, by.smooth, &mut self.smoothed);
                }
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

        let mut values = Values::default();
        let released = self.released;
        {
            // The envelopes' settings, which only controllers move.
            let moves = Moves {
                bank,
                region,
                state,
                channel,
                strike,
                smoothed: &self.smoothed,
                values: &values,
            };
            let settings = |id| amplitude::settings(region, id, &|pick| moves.added(0.0, pick));
            for (envelope, id) in [
                (&mut self.fileg, EnvelopeId::Filter),
                (&mut self.pitcheg, EnvelopeId::Pitch),
            ] {
                if let Some(envelope) = envelope
                    && (envelope.settings.dynamic || !released)
                {
                    envelope.follow(settings(id), rate);
                }
            }
            if self.ampeg.settings.dynamic || !released {
                self.ampeg.follow(settings(EnvelopeId::Amplitude), rate);
            }
            for flex in generators.flex_mut() {
                // Without `_dynamic` the points are read at the note-on, those of the release
                // when the key comes up (`opcodes/egN_dynamic`).
                if flex.dynamic || (released && !flex.released) {
                    let id = EnvelopeId::Flex(flex.number);
                    let stated = flex.at.map(|at| &region.envelopes.flex[at]);
                    let numbers = flex.numbers;
                    let points =
                        Points::new(stated, &numbers, |point| flex_moves(&moves, id, point));
                    flex.retarget(points, bank);
                }
                flex.released = released;
            }
        }
        // The envelopes' levels at the start of this period.
        for (envelope, level) in [
            (&mut self.fileg, &mut values.filter),
            (&mut self.pitcheg, &mut values.pitch),
        ] {
            if let Some(envelope) = envelope {
                *level = envelope.envelope.level().get();
                envelope.envelope.advance(Samples::new(PERIOD));
            }
        }
        for flex in generators.flex_mut() {
            values.flex[values.flexes] = (flex.number, flex.level(bank));
            values.flexes += 1;
            // The one that shapes the amplitude moves on a frame at a time.
            if !flex.amplitude {
                flex.advance(PERIOD);
            }
        }
        // The LFOs, the lower numbered first: one that moves a higher one applies this period,
        // one that moves a lower one the next.
        for oscillator in &generators.lfos {
            values.lfos[values.oscillators] = (oscillator.id, oscillator.last());
            values.oscillators += 1;
        }
        for (i, oscillator) in generators.lfos.iter_mut().enumerate() {
            let id = oscillator.id;
            let unset = LfoSettings::default();
            let settings = modulation::lfo_settings(&region.lfos, id).unwrap_or(&unset);
            let moves = Moves {
                bank,
                region,
                state,
                channel,
                strike,
                smoothed: &self.smoothed,
                values: &values,
            };
            let shape = Shape {
                frequency: Hz::new(moves.added(settings.frequency.get(), |a| match a {
                    Amount::Lfo(of, LfoField::Frequency(f)) if of == id => Some(f.get()),
                    _ => None,
                })),
                smooth: Seconds::new(moves.added(settings.smooth.get(), |a| match a {
                    Amount::Lfo(of, LfoField::Smooth(s)) if of == id => Some(s.get()),
                    _ => None,
                })),
                wave: moves.added(0.0, |a| match a {
                    Amount::Lfo(of, LfoField::Wave(x)) if of == id => Some(x),
                    _ => None,
                }),
                seed: strike.draws.pitch.to_bits() ^ ((i as u64) << 32),
            };
            let mut steps = [Bipolar::clamped(0.0); MAX_STEPS];
            let count = settings
                .step_count
                .map_or(0, |n| (n as usize).min(MAX_STEPS));
            for (k, step) in steps[..count].iter_mut().enumerate() {
                let number = k as u32 + 1;
                let given = settings
                    .steps
                    .iter()
                    .find(|(n, _)| *n == number)
                    .map_or(0.0, |(_, x)| x.get());
                *step = Bipolar::clamped(moves.added(given, |a| match a {
                    Amount::Lfo(of, LfoField::Step(n, x)) if of == id && n == number => {
                        Some(x.get())
                    }
                    _ => None,
                }));
            }
            let value = oscillator.next(settings, &shape, &steps[..count], rate);
            values.lfos[i].1 = value;
        }
        let moves = Moves {
            bank,
            region,
            state,
            channel,
            strike,
            smoothed: &self.smoothed,
            values: &values,
        };

        let pitch = moves.added(0.0, |a| match a {
            Amount::Pitch(c) => Some(c.get()),
            _ => None,
        });
        // `pitch_keytrack` is the cents of a semitone of key, the retuned key's too.
        let retuned = tuning.key.get() / 100.0 * region.pitch.keytrack.get();
        let cents = self.pitch + self.bend + pitch + retuned + tuning.bend.get();
        self.rate = <f64 as Real>::exp2(cents / 1200.0) * self.step;
        if let Some(waves) = &mut self.waves {
            let oscillator = &region.oscillator;
            let key = f64::from(bank.keycenter(strike.region));
            let hertz = 440.0 * <f64 as Real>::exp2((key - 69.0) / 12.0) * self.rate;
            let detune = moves.added(oscillator.detune.get(), |a| match a {
                Amount::OscillatorDetune(c) => Some(c.get()),
                _ => None,
            });
            // The controllers of the depth multiply it (as sfizz).
            let depth = moves
                .parts(Which::All, |a| match a {
                    Amount::OscillatorModDepth(percent) => Some(percent),
                    _ => None,
                })
                .fold(oscillator.mod_depth / 100.0, |depth, (_, x)| {
                    depth * (x / 100.0)
                });
            waves.set(hertz, detune, depth);
        }
        if let Some(level) = region.noise.level {
            let level = moves.added(level.get(), |a| match a {
                Amount::NoiseLevel(x) => Some(x.get()),
                _ => None,
            });
            self.hiss_gain = <f64 as Real>::powf(10.0, level / 20.0);
        }
        self.lofi = modulation::lofi(
            moves.added(0.0, |a| match a {
                Amount::BitReduction(x) => Some(x),
                _ => None,
            }),
            moves.added(0.0, |a| match a {
                Amount::Decimation(x) => Some(x),
                _ => None,
            }),
            rate,
        );
        self.rectify = Normalized::clamped(
            moves.added(0.0, |a| match a {
                Amount::Rectify(x) => Some(x),
                _ => None,
            }) / 100.0,
        );

        let amplifier = &region.amplifier;
        let volume = moves.added(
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
            moves.parts(Which::All, |a| match a {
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
        let mut pan = moves.added(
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
        let width = moves.added(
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
        let position = moves.added(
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

        for (index, settings) in region.filters.iter().enumerate() {
            let Some((settings, cutoff)) = settings
                .as_ref()
                .and_then(|s| s.cutoff.map(|cutoff| (s, cutoff)))
            else {
                continue;
            };
            let slot = if index == 0 {
                FilterSlot::First
            } else {
                FilterSlot::Second
            };
            let cents = moves.added(
                settings.keytrack.get() * (note - f64::from(settings.keycenter.get()))
                    + settings.veltrack.get() * velocity,
                |a| match a {
                    Amount::Cutoff(of, FrequencyDepth::Cents(c)) if of == slot => Some(c.get()),
                    _ => None,
                },
            );
            let hertz = moves.added(0.0, |a| match a {
                Amount::Cutoff(of, FrequencyDepth::Hertz(f)) if of == slot => Some(f.get()),
                _ => None,
            });
            let resonance = moves.added(settings.resonance.get(), |a| match a {
                Amount::Resonance(of, x) if of == slot => Some(x.get()),
                _ => None,
            });
            let gain = moves.added(settings.gain.get(), |a| match a {
                Amount::FilterGain(of, x) if of == slot => Some(x.get()),
                _ => None,
            });
            let controls = Controls {
                cutoff: Hz::new(cutoff.get() * <f64 as Real>::exp2(cents / 1200.0) + hertz),
                resonance: Db::new(resonance),
                gain: Db::new(gain),
            };
            let design = Design::new(settings.kind, controls, rate);
            self.chain.filter(index, design, self.primed);
        }
        for (index, band) in region.equalizer.iter().take(MAX_BANDS).enumerate() {
            let number = band.number;
            let picks: [&dyn Fn(Amount) -> Option<f64>; 4] = [
                &|a| match a {
                    Amount::BandFrequency(n, FrequencyDepth::Cents(c)) if n == number => {
                        Some(c.get())
                    }
                    _ => None,
                },
                &|a| match a {
                    Amount::BandFrequency(n, FrequencyDepth::Hertz(f)) if n == number => {
                        Some(f.get())
                    }
                    _ => None,
                },
                &|a| match a {
                    Amount::BandWidth(n, x) if n == number => Some(x.get()),
                    _ => None,
                },
                &|a| match a {
                    Amount::BandGain(n, x) if n == number => Some(x.get()),
                    _ => None,
                },
            ];
            let bases = [
                0.0,
                band.frequency.get(),
                band.bandwidth.get(),
                band.gain.get(),
            ];
            // `eqN_dynamic`: at 0 the controllers are read at the note-on and kept, as the other
            // `_dynamic` opcodes have it; envelopes and LFOs move the band either way.
            if !band.dynamic && !self.primed {
                for (fixed, pick) in self.bands[index].iter_mut().zip(picks) {
                    *fixed = Moved::of(moves.parts(Which::Controllers, pick));
                }
            }
            let mut made = [0.0; 4];
            for ((made, pick), (base, fixed)) in made
                .iter_mut()
                .zip(picks)
                .zip(bases.into_iter().zip(self.bands[index]))
            {
                *made = if band.dynamic {
                    moves.added(base, pick)
                } else {
                    let generated = moves.parts(Which::Generators, pick);
                    amplitude::combined(base, fixed.parts().into_iter().chain(generated))
                };
            }
            let [cents, centre, width, gain] = made;
            self.chain.band(
                index,
                band.kind,
                Hz::new(centre * <f64 as Real>::exp2(cents / 1200.0)),
                width,
                Db::new(gain),
                rate,
                self.primed,
            );
        }

        let mut gain = self.gain * level * <f64 as Real>::powf(10.0, volume / 20.0);
        if amplifier.inverted {
            gain = -gain;
        }
        let matrix = amplitude::matrix(
            amplifier.pan_law,
            self.stereo,
            Placement {
                pan,
                width,
                position,
            },
        )
        .map(|x| x * gain);
        let loudness = if self.primed {
            self.loudness.1
        } else {
            gain.abs()
        };
        self.loudness = (loudness, gain.abs());
        self.from = if self.primed { self.to } else { matrix };
        self.to = matrix;
        self.primed = true;
    }

    /// Fills the next frames, gain and envelope applied, and says whether the voice has ended.
    fn frames<W>(
        &mut self,
        bank: &Bank,
        region: &Region,
        inputs: &Inputs<'_, W, F>,
        generators: &mut Generators<F>,
        lost: &mut usize,
        rate: SampleRate,
        into: usize,
        left: &mut [F],
        right: &mut [F],
    ) -> bool {
        let n = left.len();
        let mut fade = [1.0_f64; PERIOD];
        let mut ended = false;
        let sample = match self.sound {
            Sound::Sample(number) => bank.sample(number),
            _ => None,
        };
        if let (Some(reader), Some(sample), Sound::Sample(number)) =
            (&mut self.reader, sample, self.sound)
        {
            let (sinc, window) = (inputs.sinc, inputs.window);
            let id = self.strike.bank.sample(number);
            let mut missing = [false; PERIOD];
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
                match &sample.frames {
                    Frames::I16(p) => {
                        let m = &mut missing[..m];
                        read_kept::<F, _>(reader, p, (window, id), interpolation, speed, l, r, m);
                    }
                    Frames::I24(p) => {
                        let m = &mut missing[..m];
                        read_kept::<F, _>(reader, p, (window, id), interpolation, speed, l, r, m);
                    }
                    Frames::I32(p) => {
                        let m = &mut missing[..m];
                        read_kept::<F, _>(reader, p, (window, id), interpolation, speed, l, r, m);
                    }
                    Frames::F32(p) => {
                        // 32-bit data is read as 32-bit and widened, which is exact.
                        let mut a = [0.0_f32; PERIOD];
                        let mut b = [0.0_f32; PERIOD];
                        let (a_m, b_m) = (&mut a[..m], &mut b[..m]);
                        let m = &mut missing[..m];
                        read_kept::<f32, _>(reader, p, (window, id), single, speed, a_m, b_m, m);
                        for (out, x) in l.iter_mut().zip(a) {
                            *out = F::from_design(f64::from(x));
                        }
                        for (out, x) in r.iter_mut().zip(b) {
                            *out = F::from_design(f64::from(x));
                        }
                    }
                }
                let (l, r) = (&mut left[done..done + m], &mut right[done..done + m]);
                *lost += self.late.apply(l, r, &missing[..m]);
                done += m;
            }
            // A sample that ends during a slide ends after it.
            ended = reader.is_ended() && !self.late.is_sliding();
        } else if let Some(waves) = &mut self.waves {
            let table = match self.sound {
                Sound::Table { table, .. } => bank.table(table),
                _ => None,
            };
            waves.fill(table, left, right, rate);
        } else if let Some(noise) = &mut self.noise {
            noise.fill(left, right);
        } else {
            // `*silence` sounds until it is released.
            left.fill(F::ZERO);
            right.fill(F::ZERO);
        }
        if let Some(hiss) = &mut self.hiss {
            hiss.add(self.hiss_gain, left, right);
        }
        if let Some(lofi) = self.lofi {
            generators.crush(&lofi, left, right);
        }
        // A mono source is filtered once and copied to the other side.
        if self.stereo {
            self.chain.process(into, PERIOD, left, Some(right));
        } else {
            self.chain.process(into, PERIOD, left, None);
            right.copy_from_slice(left);
        }
        if self.rectify.get() > 0.0 {
            for x in left.iter_mut().chain(right.iter_mut()) {
                *x = rectify(*x, self.rectify);
            }
        }
        let mut flex = generators.amplitude();
        for (i, ((l, r), fade)) in left
            .iter_mut()
            .zip(right.iter_mut())
            .zip(fade)
            .take(n)
            .enumerate()
        {
            // A fade that turns the voice off holds the envelope where it was.
            // `egN_ampeg` takes the place of `ampeg`; a level below 0 sounds nothing.
            let envelope = match &flex {
                Some(flex) => flex.level(bank).max(0.0),
                None => self.ampeg.envelope.level().get(),
            };
            let off = match &mut self.off {
                Some(off) => off.next(),
                None => {
                    match &mut flex {
                        Some(flex) => flex.advance(1),
                        None => self.ampeg.envelope.advance(Samples::new(1)),
                    }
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
            self.level = level * (self.loudness.0 + (self.loudness.1 - self.loudness.0) * way);
        }
        let turned_off = self.off.is_some_and(|off| off.done >= off.frames);
        if let Some(flex) = flex {
            return ended || turned_off || flex.is_finished();
        }
        // A decay to no level sounds no more, unless a controller can raise it.
        let ampeg = &self.ampeg;
        let silent = !ampeg.settings.dynamic
            && ampeg.envelope.stage() == EnvelopeStage::Sustain
            && ampeg.settings.sustain.get() == 0.0;
        ended || silent || turned_off || self.ampeg.envelope.is_idle()
    }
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
            && let Some(value) = source(bank, region, state, channel, strike, route.source)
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

/// The loop mode of a region over a file that states a loop or not: the file's loop plays
/// unless `loop_mode` says otherwise (`opcodes/loop_mode`), a release trigger plays once unless
/// told (`opcodes/trigger`), and `count` plays the region that many times.
pub(crate) fn loop_mode(region: &Region, file_looped: bool, one_shot: bool) -> LoopMode {
    let playback = &region.playback;
    if playback.count.is_some_and(|n| n > 0) {
        return LoopMode::OneShot;
    }
    playback.loop_mode.unwrap_or(if one_shot {
        LoopMode::OneShot
    } else if file_looped {
        LoopMode::Continuous
    } else {
        LoopMode::NoLoop
    })
}

/// Whether a region of `mode` goes round a loop.
pub(crate) fn loops(mode: LoopMode) -> bool {
    matches!(mode, LoopMode::Continuous | LoopMode::Sustain)
}

/// Whether the region plays to its end whatever the key does: `loop_mode=one_shot`, `count`,
/// and a release trigger (`opcodes/trigger`: "as if loop_mode was set to one_shot").
pub(crate) fn one_shot(region: &Region) -> bool {
    region.playback.loop_mode == Some(LoopMode::OneShot)
        || region.playback.count.is_some_and(|n| n > 0)
        || matches!(
            region.trigger.kind,
            TriggerKind::Release | TriggerKind::ReleaseKey
        )
}

/// The loop of a region before its controllers move it: its first frame and the one after its
/// last, in playback frames, for a voice that starts at `offset` and ends before `stop`.
pub(crate) fn loop_points(
    region: &Region,
    file: Option<FileLoop>,
    offset: usize,
    stop: usize,
) -> (i64, i64) {
    let playback = &region.playback;
    // `loop_end_offset` moves the file's points, not the text's (`opcodes/loop_end_offset`).
    let file = file.map(|l| {
        let end = l.end as i64 + i64::from(playback.loop_end_offset);
        (l.start as i64, end)
    });
    // `loop_end` is the last frame of the loop (`opcodes/loop_end`). With no point anywhere the
    // whole region loops (as sfizz).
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
    (start, end)
}

/// The offset in frames of a sample of `length` that `units` of `offset` and its controllers
/// make: frames, or a percentage of the sample with `offset_mode=percent`.
pub(crate) fn offset_units(mode: OffsetMode, units: f64, length: usize) -> f64 {
    match mode {
        OffsetMode::Percent => units.clamp(0.0, 100.0) / 100.0 * length as f64,
        _ => units,
    }
}

/// The root key of a region over a file that states `root` or none: `pitch_keycenter`, or the
/// file's for `pitch_keycenter=sample`, which is note 0 where it states none
/// (`opcodes/pitch_keycenter`).
pub(crate) fn keycenter(region: &Region, root: Option<u8>) -> u8 {
    match region.pitch.keycenter {
        tutti_sfz_file::Keycenter::Note(note) => note.get(),
        _ => root.unwrap_or(0),
    }
}

#[cfg(all(
    feature = "std",
    any(
        feature = "decode-wav",
        feature = "decode-aiff",
        feature = "decode-flac",
        feature = "decode-vorbis",
        feature = "decode-mp3"
    )
))]
/// The percentage `field` scales an LFO's depth by, or adds to that scale.
pub(crate) fn lfo_depth(field: LfoField) -> Option<f64> {
    match field {
        LfoField::Depth(x) | LfoField::DepthAdd(x) => Some(x),
        _ => None,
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
    let file = sample.stated.looped;
    let mode = loop_mode(region, file.is_some(), bank.is_one_shot(strike.region));
    let mut looped = None;
    if let Some(n) = count {
        // `count=N` plays the whole region N times (`opcodes/count`).
        if let Some(n) = core::num::NonZeroU32::new(n - 1) {
            looped = Some((offset, stop, Some(n)));
        }
    } else if loops(mode) {
        let (start, end) = loop_points(region, file, offset, stop);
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
        let rate = sample.sample_rate.get();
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
