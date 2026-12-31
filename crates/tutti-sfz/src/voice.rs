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
use tutti_midi1::control_change::ControllerNumber;
use tutti_sfz_file::{
    Amount, ControllerRange, End, Envelope as EnvelopeSettings, EnvelopeField, EnvelopeId,
    FilterSlot, FilterType, FrequencyDepth, Lfo as LfoSettings, LfoField, LfoId, LoopMode,
    LoopType, NoiseFilter, OffMode, OffsetMode, PlayDirection, Region, RegionIndex, Source,
    TriggerKind,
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
use crate::modulation::{self, Generators, MAX_LFOS, MAX_STEPS, Oscillator, Points, Shape};
use crate::moves::{
    Moved, Moves, SMOOTHED, Values, Which, depth_source, flex_moves, part, slots, source,
};
use crate::select::Strike;
use crate::sinc::SincTables;
use tutti_audio_paging::{LateFade, PageSample, SampleId, Window};

/// The frames between two looks at the controls, counted from the start of the sample.
const PERIOD: usize = 64;

/// The smoothing of the default mappings of CC 7 and CC 10: sfizz's 10, in the milliseconds of
/// `smoothccN` (`modulations/smoothccN`).
const DEFAULT_SMOOTH: f64 = 0.01;

/// The `off_mode=fast` fade: the site's `off_mode=time` at its defaults.
const FAST_OFF: (f64, i8, f64) = (0.006, 10, -10.3616);

/// What a voice is made for. See [`Voice`] for an example.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoiceSettings {
    /// The rate of the frames it renders.
    pub sample_rate: SampleRate,
}

/// How your setup tunes the voice, on top of what the file says.
///
/// The two parts are treated differently. A retuned key is still a key: [`key`](Self::key) goes
/// through `pitch_keytrack`, so a region at 0 does not move and one at 50 moves half as far. The
/// file's `tune` and `transpose` are added as ever. [`bend`](Self::bend) is added as it is. The
/// format says nothing of this; sfizz does the same.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Tuning {
    /// How far the pitch of the voice's key is from that key: MIDI Tuning, or a note's own
    /// pitch.
    pub key: Cents,
    /// What bends the note: a per-note or an MPE pitch bend, Channel and Master Tuning. The
    /// channel's pitch wheel is not in it, since the voice reads that
    /// ([`ChannelInputs::pitch_wheel`]), except on a Member
    /// Channel of an MPE zone, whose wheel is here.
    pub bend: Cents,
}

/// What a voice reads besides its [`Strike`].
///
/// See [`Voice`] for an example.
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
    /// fades back in over 64 once it is there, and [`Voice::missing`] counts the frames of the
    /// slide, of the silence and of the fade back. A bank that was loaded whole reads none of
    /// it: an empty [`Window::new`] does.
    pub window: &'a Window,
}

/// Where a voice is in its recording, for whoever loads the pages it reads next.
///
/// See [`SincTables::upcoming`](crate::SincTables::upcoming) for an example.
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

/// The buffers a voice adds its sound to, one slice for each side.
///
/// It renders as many frames as the shortest of those it writes has. See [`Voice`] for an example.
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
    late: LateFade<2>,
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

/// One region sounding one note.
///
/// A *voice* is what turns a [`Strike`] into audio, in `F` samples. A player keeps as many voices
/// as it wants notes to sound at once, and reuses them. [`new`](Self::new) allocates and nothing
/// after it does, so a voice can run in a real-time audio callback.
///
/// It owns nothing of the [`Bank`], whose samples each call is lent. So starting or dropping a
/// voice frees none of them.
///
/// A voice that sounds belongs to the bank it started from. A call with another bank, or a
/// [`start`](Self::start) of a strike that is not of the bank given, ends the voice at once, adding
/// nothing more to any output, and is counted ([`losses`](Self::losses)). If you swap banks, keep
/// the old one until its voices end, and drop it outside the audio thread.
///
/// # Examples
///
/// One note from start to end:
///
/// ```
/// # use tutti_midi1::control_change::ControllerNumber;
/// # use tutti_midi1::{MidiChannel, U7};
/// # use tutti_sfz::{ChannelInputs, NoteRecord, Transport, World};
/// # use tutti_units::{Bipolar, Normalized, Seconds};
/// #
/// # // What the caller keeps for each MIDI channel. Here every channel is the same.
/// # struct Channel {
/// #     controllers: [Normalized; 128],
/// # }
/// #
/// # impl ChannelInputs for Channel {
/// #     fn controller(&self, number: ControllerNumber) -> Normalized {
/// #         self.controllers[usize::from(number.get())]
/// #     }
/// #     fn pitch_wheel(&self) -> Bipolar {
/// #         Bipolar::clamped(0.0)
/// #     }
/// #     fn channel_pressure(&self) -> U7 {
/// #         U7::new(0).unwrap()
/// #     }
/// #     fn poly_pressure(&self, _: NoteNumber) -> U7 {
/// #         U7::new(0).unwrap()
/// #     }
/// #     fn program(&self) -> U7 {
/// #         U7::new(0).unwrap()
/// #     }
/// # }
/// #
/// # // What surrounds the instrument: the channels, the time and the song.
/// # struct Host(Channel);
/// #
/// # impl World for Host {
/// #     type Channel<'a> = &'a Channel;
/// #     fn channel(&self, _: MidiChannel) -> &Channel {
/// #         &self.0
/// #     }
/// #     fn now(&self) -> Seconds {
/// #         Seconds::new(0.0)
/// #     }
/// #     fn transport(&self) -> Option<Transport> {
/// #         None
/// #     }
/// #     fn is_sounding(&self, _: NoteRecord) -> bool {
/// #         true
/// #     }
/// # }
/// #
/// # use tutti_sfz::{SampleSource, SliceReader};
/// # use tutti_sfz_file::Text;
/// #
/// # // The instruments here play tones the crate makes, so there is no file to open.
/// # struct NoFiles;
/// #
/// # impl SampleSource for NoFiles {
/// #     type Reader<'a> = SliceReader<'a>;
/// #     type Error = std::fmt::Error;
/// #     fn open(&self, _: &Text) -> Result<SliceReader<'_>, Self::Error> {
/// #         Err(std::fmt::Error)
/// #     }
/// # }
/// #
/// # use tutti_sfz::{Orders, Strike};
/// # use tutti_sfz_file::RegionIndex;
/// #
/// # // What the selector asks for. This caller has one voice, so it keeps the last start.
/// # #[derive(Default)]
/// # struct Started(Option<Strike>);
/// #
/// # impl Orders for Started {
/// #     fn start(&mut self, strike: Strike) {
/// #         self.0 = Some(strike);
/// #     }
/// #     fn release(&mut self, _: NoteRecord, _: RegionIndex) {}
/// #     fn stop(&mut self, _: RegionIndex) {}
/// #     fn choke(&mut self, _: i32) {}
/// # }
/// #
/// # use tutti_midi1::channel_voice::NoteNumber;
/// # use tutti_sfz::{Bank, Inputs, Note, Selector, SincTables, Tuning, Voice, VoiceOutputs};
/// # use tutti_sfz::{VoiceSettings, Window};
/// # use tutti_sfz_file::{Limits, NoIncludes};
/// # use tutti_units::SampleRate;
/// # let text = b"<region> sample=*sine ampeg_release=0.01";
/// # let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
/// # let bank = Bank::new(&sfz, &mut NoFiles)?;
/// # // The bank says where each controller starts, volume (CC 7) among them.
/// # let mut channel = Channel { controllers: [Normalized::MIN; 128] };
/// # for initial in bank.initial_controllers() {
/// #     let number = usize::from(initial.number.get());
/// #     if let Some(value) = channel.controllers.get_mut(number) {
/// #         *value = initial.value;
/// #     }
/// # }
/// # let host = Host(channel);
/// # let mut selector = Selector::new(&bank, 1);
/// # let mut started = Started::default();
/// # let note = Note {
/// #     channel: MidiChannel::new(0).unwrap(),
/// #     key: NoteNumber::new(69).unwrap(),
/// #     velocity: U7::new(127).unwrap(),
/// # };
/// # selector.note_on(&bank, note, &host, &mut started);
/// #
/// # let sinc = SincTables::<f32>::new(&bank)?;
/// # let window = Window::new(); // for streamed samples; empty here
/// # let inputs = Inputs {
/// #     instrument: selector.state(),
/// #     world: &host,
/// #     sinc: &sinc,
/// #     window: &window,
/// # };
/// # let mut voice = Voice::<f32>::new(VoiceSettings {
/// #     sample_rate: SampleRate::HZ_48000,
/// # });
/// # voice.start(&bank, started.0.unwrap(), &inputs);
/// # // One second of stereo at 48 kHz. The voice adds to what is there.
/// # let mut left = vec![0.0; 48_000];
/// # let mut right = vec![0.0; 48_000];
/// # let render = |voice: &mut Voice<f32>, left: &mut [f32], right: &mut [f32]| {
/// #     let out = VoiceOutputs {
/// #         outputs: &mut [[left, right]],
/// #         sends: [
/// #             [&mut [], &mut []],
/// #             [&mut [], &mut []],
/// #             [&mut [], &mut []],
/// #             [&mut [], &mut []],
/// #         ],
/// #     };
/// #     voice.render(&bank, &inputs, Tuning::default(), out);
/// # };
/// // The voice reports how loud it is now.
/// render(&mut voice, &mut left[..480], &mut right[..480]);
/// assert!(voice.level().get() > 0.0);
/// assert!(!voice.is_ended());
///
/// // The key comes up. 10 ms of release are 480 frames, so it has ended after 1000.
/// voice.release(&bank);
/// render(&mut voice, &mut left[..1000], &mut right[..1000]);
/// assert!(voice.is_ended());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Playing the recording
///
/// - A region's `output` past the outputs you give wraps round, as in sfizz: with two outputs,
///   `output=2` is the first. The specification does not say.
/// - `offset`, `end` and the loop points count along the recording as it is played. So with
///   `direction=reverse` they count from the file's last frame.
/// - `end` and `loop_end` are the last frame played. `loop_end_offset` moves a loop end that the
///   file states, not one the text states.
/// - A loop written in the sound file plays unless `loop_mode` says otherwise. A loop mode with no
///   loop points loops the whole region.
/// - `offset_mode` is about `offset` and its controllers. `offset_random` stays in frames.
/// - Changes of pitch add up in cents: keytracking, `transpose`, the four tunings, `pitch_veltrack`
///   times velocity/127, the random draw, controllers, the wheel and your [`Tuning`].
/// - `sample_quality=1` reads in straight lines. 2, the default, reads with a cubic (Hermite). 3 to
///   10 use windowed sincs of growing width ([`SincTables`]).
/// - A loop crossfade is a raised cosine of equal gain, `(1 - cos(pi x)) / 2` on the way in. It is
///   shorter than the loop and what leads into it.
/// - Delays of every kind add up. Beats are counted at the tempo of the note-on.
/// - Controllers are read every 64 frames of the voice's own time, and the gains move in a straight
///   line over the next 64.
///
/// # The level envelope
///
/// - The default shape of decay and release, -10.3616, is a straight line in decibels that falls
///   90 dB.
/// - Any other `_shape` `k` follows `expm1(k x) / expm1(k)`, with `k` kept within -64 to 64. A `k`
///   of 0 is a straight line. `ampeg_delay` is silence.
/// - Under `ampeg_decay_zero` or `ampeg_release_zero`, a shaped fall follows the part of the whole
///   fall that lies between its two levels.
/// - Without `ampeg_dynamic`, the settings are those of the note-on. The release time is the one
///   last read at the note-off.
/// - A voice whose envelope has decayed to a sustain of 0 ends, unless `ampeg_dynamic` can raise
///   it.
///
/// # Level and position
///
/// - Decibels add: the `volume` of every header, its modulations, `amp_keytrack` and `rt_decay`.
///   Percentages multiply.
/// - `amp_veltrack` `t` turns a velocity curve `c` into the gain `1 - t (1 - c)`, and into
///   `|t| (1 - c)` for `t` below 0.
/// - Controller 7 (volume) multiplies the gain by its square, and controller 10 pans over -1 to 1.
///   Each does so only if no region that can sound reads that controller itself, in a
///   `varNN` included. Each is smoothed
///   by sfizz's figure of 10, read in the site's unit, milliseconds.
/// - `smoothccN` is in milliseconds (`modulations/smoothccN`): the time constant of a one-pole (a
///   value that eases toward its target), for level, position and filters. `stepccN` cuts a
///   contribution toward zero to whole steps.
/// - `pan_law` is `mma` if unstated: the two sides follow `cos` and `sin`, 3 dB down at the center.
/// - A stereo recording is panned, widened and then placed by `position`, and one of the two 3 dB
///   drops is made up. A mono one has no width or position.
/// - A crossfade is silent at or below the low end of a fade in, and full at or above its high end.
///   `power` follows the square root of the way.
///
/// # Filters and the equalizer
///
/// - The order is the recording, filter 1, filter 2, the equalizer bands, then the gains, as in
///   sfizz. A region with no `cutoff` has no filter.
/// - `resonance` is how far the response stands above the passband at the cutoff: `Q =
///   10^(resonance/20)`. Under 0 dB it reads as 0 dB, as in sfizz. One-pole filters have none.
/// - The steeper types are two or three equal sections. `_2p_sv` is the same state-variable filter
///   as `_2p`, and `pkf_2p` is `peq`, as in sfizz.
/// - `bpf_1p` is a low-pass then a high-pass. `brf_1p` is the input plus itself through the
///   all-pass twice, so it passes at 6 dB above the input, as in sfizz.
/// - `pink` falls 3 dB an octave from 20 Hz whatever its cutoff. sfizz's takes no cutoff either.
/// - `comb` passes the sound unfiltered, because nothing defines it. René Ceballos, who wrote SFZ
///   2, wrote that its opcodes had no official documentation because the specification was not
///   complete (Cakewalk forum, 2005-11-24). Their test suite (`sfz/tests`, "08 - filters", tests
///   60 and 98) uses `comb` and defines no response for it, and sfizz has none.
/// - The cutoff moves in cents by key, velocity, random draws, controllers, pressures and `fileg`.
///   A depth in hertz (`fil_mode=hz`) is added after. The result is kept between 1 Hz and just
///   under half the sample rate.
/// - `eqN_bw` gives `Q = 1 / (2 sinh(ln 2 / 2 bw w / sin w))`, with `w` the band's frequency in
///   radians a frame, for shelves too. A depth of `eqN_freq` is in hertz unless `eqN_mode=cents`,
///   as in sfizz.
/// - `eqN_dynamic` is read as the other `_dynamic` opcodes are. By the envelope pages, at 1 a
///   controller that modulates an envelope recomputes it as it moves, and at 0 the envelope is
///   computed as it starts and left so. At 0, the default, a band's controllers are read at the
///   note-on and kept. Its envelopes and LFOs move it either way.
/// - A voice runs [`MAX_BANDS`] bands, the lowest numbers first
///   ([`Bank::bands_left_out`](crate::Bank::bands_left_out)).
/// - `fileg` is read at the first frame of each 64, and the filter moves to its new setting in a
///   straight line. Its stages are those of `ampeg`, with its own defaults.
/// - A voice ends with its recording or its envelope, and a filter still ringing then is cut.
///
/// # Envelopes, LFOs and variables
///
/// - They are read every 64 frames, at the first of them.
/// - `pitcheg` and `fileg` have the stages of `ampeg`, with their own defaults. Without `_dynamic`,
///   their times and levels are read at the note-on, and those of the release when the key comes
///   up.
/// - A free envelope (`egN`) starts at point 0, at once and at no level where the text sets none
///   (`opcodes/egN_points`). `egN_points` is read, and every point set is used, as ARIA does.
/// - `egN_sustain` is point 0 if unset, as in sfizz. Once every point has run, the level is 0.
/// - `egN_loop` names the point a loop goes back to. From the sustain point the level moves to that
///   point's level in that point's time, and on to the sustain point, `egN_loop_count` times or
///   while the key is down.
/// - `egN_shapeX` bends the segment that ends at point X as the `_shape`s of `ampeg` do. Without it
///   the segment follows the curve of `egN_curveX`, and without that a straight line. A stated
///   shape takes the place of the curve, as in sfizz. The site does not say.
/// - `egN_ampeg` takes the place of `ampeg` and moves a frame at a time. A level under 0 is silent,
///   and the voice ends when the envelope has run.
/// - An LFO with no wave is a sine. The waves are those of `opcodes/lfoN_wave`: -1 is random, 12 is
///   random twice a cycle, and unlisted numbers are a sine.
/// - Pulse waves run from 0 to 1, as in sfizz, which says ARIA does so. `lfoN_steps` takes the
///   place of the waves. A wave's jumps are smoothed over a frame.
/// - `_delay` starts the cycle late and gives nothing before it. `_fade` is a straight rise from
///   nothing. After `lfoN_count` cycles the LFO is at 0. These and `_phase` are read at the
///   note-on.
/// - An LFO's frequency is kept within 0 and 100 Hz, as in sfizz.
/// - `lfoN_smooth` is a one-pole of that many milliseconds, moved once every 64 frames. The site
///   and sfizz are both silent on its unit (sfizz does not read it), so it follows the site's
///   `smoothccN`.
/// - No LFO runs on between notes.
/// - `lfoN_freq_lfoX` from a lower numbered LFO moves a higher one in the same 64 frames, and from
///   a higher one a lower one in the next.
/// - `_depth_lfoX` scales the effect of LFO X: 100 leaves it as it is, and several multiply.
///   `_depthadd_lfoX` adds its percentage to that scale.
/// - `egN_bitred`, `lfoN_bitred`, `_decim` and `_rectify` act on one voice: the first two before
///   the filters, `rectify` after the bands. They follow sfizz's `lofi` and `rectify` effects:
///   `(101 - bitred) 3/4` steps a unit, at least 1 bit, cut to -1 to 1, and a hold of
///   `c (a^(b decim) - 1)` seconds in whole frames.
/// - `ringmod`, `drive`, `driveshape`, `noise_step` and `noise_tone` do nothing, and neither do
///   their modulations. The site names them without saying what they do, and sfizz has none.
/// - A `varNN` adds each `varNN_onccX` times its controller through `varNN_curveccX`, or multiplies
///   them under `varNN_mod=mult`. A `*_mod=mult` modulation multiplies what the target and the
///   added modulations come to.
/// - `smoothccN` here is a one-pole of that many milliseconds moved once every 64 frames, and
///   `stepccN` cuts toward zero.
/// - A voice runs [`MAX_FLEX_ENVELOPES`](crate::MAX_FLEX_ENVELOPES) free envelopes of
///   [`MAX_FLEX_POINTS`](crate::MAX_FLEX_POINTS) points and [`MAX_LFOS`] LFOs
///   ([`Bank::generators_left_out`](crate::Bank::generators_left_out)).
///
/// # Tones and noise
///
/// - `*sine`, `*saw`, `*square` and `*triangle` sound at the key's pitch, between -1 and 1.
///   `oscillator_phase` is in degrees, and a negative one is drawn for each voice.
/// - `oscillator_multi` 3 to 9 is the site's unison. A controller's detune is added to
///   `oscillator_detune` before each oscillator takes its share, as the site describes the spread.
///   sfizz moves every oscillator by the same cents.
/// - With `oscillator_multi=2` and `oscillator_mode=0`, the second, detuned oscillator times
///   `oscillator_mod_depth` rings the first.
/// - Under `oscillator_mode=1` it moves the first's phase by `depth m` cycles. The site calls the
///   mode phase modulation and gives no unit, so 100 % is read as one whole cycle at the second's
///   full scale. sfizz does frequency modulation here instead.
/// - Under `oscillator_mode=2` it moves the first's frequency, `f (1 + depth m)`, backwards below
///   0 Hz. The depth's controllers multiply it, as in sfizz, so a depth left at 0 stays 0.
/// - A file with `oscillator=on` is one cycle of a wave, played at the key's pitch from the table
///   that [`SampleSource::wavetable`](crate::SampleSource::wavetable) gives for its first channel,
///   as sfizz reads it. Loop and offset opcodes do not move it. The phase, multi and modulation
///   rules above apply.
/// - The site states no default for `oscillator`, and an unset one follows the file, as in sfizz.
///   A WAV, AIFF or AIFF-C file with a wavetable editor's `clm `, `srge`, `srgo` or `uhWT` chunk is
///   `on`, as is a FLAC file made from such a WAV file.
/// - Any other file is `off`, a FLAC file made from an AIFF file included (as in sfizz). RF64 and
///   BW64 files are searched for these chunks too, which sfizz does not do. An incomplete chunk
///   marks nothing, and no chunk after it is found.
/// - `oscillator_quality` says how a table is read, as in sfizz: 0 takes the nearest sample, 1 a
///   straight line, 2 a cubic, and 3 a cubic blended across two levels of the table. The site
///   states no default, and unset is 1, as in sfizz. It does not change `*sine` and its kin, which
///   are computed.
/// - `*noise` is white noise, uniform between -1 and 1, each side its own, as in sfizz.
/// - `noise_level` adds white noise to whatever the region plays, before the lo-fi stages and the
///   filters. `noise_stereo` gives each side its own.
/// - Only a region that states `noise_level` has noise for controllers, envelopes and LFOs to move.
///   `noise_filter=pink` makes it pink. The other filters have no cutoff to use and leave it white.
/// - `stop_beats` counts from the note-on, as `delay_beats` does, and turns the voice off by its
///   `off_mode`.
///
/// # Fading a voice out
///
/// - `off_mode=fast` is `time` at its defaults, 6 ms. The fade keeps the envelope where it was.
/// - `off_curve` 0 is `1 - x^off_shape` and 1 follows `off_shape^x`. -2 keeps the level and then
///   cuts. 2, which the site says no player has, reads as 10, the default.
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
    /// Creates a voice that sounds nothing yet.
    ///
    /// See [`Voice`] for an example.
    pub fn new(settings: VoiceSettings) -> Self {
        Self {
            settings,
            playing: None,
            generators: Generators::new(settings.sample_rate),
            refused: 0,
            missing: 0,
        }
    }

    /// Returns how many calls came with a bank that was not the voice's.
    ///
    /// Each of them ended what the voice was asked to sound.
    pub fn losses(&self) -> Losses {
        Losses::refused(self.refused)
    }

    /// Returns how many frames of output were given in place of a recording not yet in memory.
    ///
    /// They are the frames of a slide to silence, of the silence after it, and of the fade back
    /// but for its last, which is at full level. Past a sample's end only those of a slide still
    /// under way count. A region's filter goes on from
    /// what it was given, so what comes after these frames can differ for as long as it rings,
    /// and is not counted. It stays at 0 for a bank loaded whole.
    pub fn missing(&self) -> Samples {
        Samples::new(self.missing)
    }

    /// Returns where the voice is in its recording, after the last frame it rendered.
    ///
    /// Returns `None` if no recording sounds, and before the first frame of the recording, which
    /// the part kept in memory covers. The rate it reports is that of the last frame. See
    /// [`SincTables::upcoming`](crate::SincTables::upcoming) for an example.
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

    /// Returns `true` if nothing more sounds. See [`Voice`] for an example.
    pub fn is_ended(&self) -> bool {
        self.playing.is_none()
    }

    /// Returns how loud the voice was at the last frame it rendered.
    ///
    /// It counts velocity, volume, amplitude, crossfades, the level envelope and any fade. It
    /// leaves out pan, width, position, filters and the recording's own level. It is zero before
    /// the first frame, during a delay that begins the note, and once ended.
    /// [`SoundingVoice::level`](crate::SoundingVoice::level) takes this value.
    pub fn level(&self) -> Amplitude {
        Amplitude::clamped(self.playing.as_ref().map_or(0.0, |p| p.level))
    }

    /// Returns the region that sounds, if one does.
    pub fn region(&self) -> Option<RegionIndex> {
        self.playing.as_ref().map(|p| p.strike.region)
    }

    /// Starts `strike` in place of whatever sounds.
    ///
    /// `strike` must come from a selector over `bank`. The voice stays idle for a region that
    /// cannot sound ([`Bank::skipped`]) or has `end=-1`, and for an `offset` at or past the end.
    /// See [`Voice`] for an example.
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

    /// Releases the voice, because its key came up or its pedal let go.
    ///
    /// The envelopes go into their release. A region that plays to its end (`loop_mode=one_shot`,
    /// `count`, a release trigger) carries on. A voice still in its delay ends at once
    /// (`opcodes/delay`). See [`Voice`] for an example.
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

    /// Turns the voice off, for a choke, a `stop_loccN` or too many voices.
    ///
    /// The region's `off_mode` says how. `fast`, the default, fades it over 6 ms. `time` fades it
    /// over `off_time`, shaped by `off_curve` and `off_shape`. `normal` releases it, whatever its
    /// loop mode. A voice still in its delay ends at once.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_midi1::control_change::ControllerNumber;
    /// # use tutti_midi1::{MidiChannel, U7};
    /// # use tutti_sfz::{ChannelInputs, NoteRecord, Transport, World};
    /// # use tutti_units::{Bipolar, Normalized, Seconds};
    /// #
    /// # // What the caller keeps for each MIDI channel. Here every channel is the same.
    /// # struct Channel {
    /// #     controllers: [Normalized; 128],
    /// # }
    /// #
    /// # impl ChannelInputs for Channel {
    /// #     fn controller(&self, number: ControllerNumber) -> Normalized {
    /// #         self.controllers[usize::from(number.get())]
    /// #     }
    /// #     fn pitch_wheel(&self) -> Bipolar {
    /// #         Bipolar::clamped(0.0)
    /// #     }
    /// #     fn channel_pressure(&self) -> U7 {
    /// #         U7::new(0).unwrap()
    /// #     }
    /// #     fn poly_pressure(&self, _: NoteNumber) -> U7 {
    /// #         U7::new(0).unwrap()
    /// #     }
    /// #     fn program(&self) -> U7 {
    /// #         U7::new(0).unwrap()
    /// #     }
    /// # }
    /// #
    /// # // What surrounds the instrument: the channels, the time and the song.
    /// # struct Host(Channel);
    /// #
    /// # impl World for Host {
    /// #     type Channel<'a> = &'a Channel;
    /// #     fn channel(&self, _: MidiChannel) -> &Channel {
    /// #         &self.0
    /// #     }
    /// #     fn now(&self) -> Seconds {
    /// #         Seconds::new(0.0)
    /// #     }
    /// #     fn transport(&self) -> Option<Transport> {
    /// #         None
    /// #     }
    /// #     fn is_sounding(&self, _: NoteRecord) -> bool {
    /// #         true
    /// #     }
    /// # }
    /// #
    /// # use tutti_sfz::{SampleSource, SliceReader};
    /// # use tutti_sfz_file::Text;
    /// #
    /// # // The instruments here play tones the crate makes, so there is no file to open.
    /// # struct NoFiles;
    /// #
    /// # impl SampleSource for NoFiles {
    /// #     type Reader<'a> = SliceReader<'a>;
    /// #     type Error = std::fmt::Error;
    /// #     fn open(&self, _: &Text) -> Result<SliceReader<'_>, Self::Error> {
    /// #         Err(std::fmt::Error)
    /// #     }
    /// # }
    /// #
    /// # use tutti_sfz::{Orders, Strike};
    /// # use tutti_sfz_file::RegionIndex;
    /// #
    /// # // What the selector asks for. This caller has one voice, so it keeps the last start.
    /// # #[derive(Default)]
    /// # struct Started(Option<Strike>);
    /// #
    /// # impl Orders for Started {
    /// #     fn start(&mut self, strike: Strike) {
    /// #         self.0 = Some(strike);
    /// #     }
    /// #     fn release(&mut self, _: NoteRecord, _: RegionIndex) {}
    /// #     fn stop(&mut self, _: RegionIndex) {}
    /// #     fn choke(&mut self, _: i32) {}
    /// # }
    /// #
    /// # use tutti_midi1::channel_voice::NoteNumber;
    /// # use tutti_sfz::{Bank, Inputs, Note, Selector, SincTables, Tuning, Voice, VoiceOutputs};
    /// # use tutti_sfz::{VoiceSettings, Window};
    /// # use tutti_sfz_file::{Limits, NoIncludes};
    /// # use tutti_units::SampleRate;
    /// # let text = b"<region> sample=*sine ampeg_release=5";
    /// # let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
    /// # let bank = Bank::new(&sfz, &mut NoFiles)?;
    /// # // The bank says where each controller starts, volume (CC 7) among them.
    /// # let mut channel = Channel { controllers: [Normalized::MIN; 128] };
    /// # for initial in bank.initial_controllers() {
    /// #     let number = usize::from(initial.number.get());
    /// #     if let Some(value) = channel.controllers.get_mut(number) {
    /// #         *value = initial.value;
    /// #     }
    /// # }
    /// # let host = Host(channel);
    /// # let mut selector = Selector::new(&bank, 1);
    /// # let mut started = Started::default();
    /// # let note = Note {
    /// #     channel: MidiChannel::new(0).unwrap(),
    /// #     key: NoteNumber::new(69).unwrap(),
    /// #     velocity: U7::new(127).unwrap(),
    /// # };
    /// # selector.note_on(&bank, note, &host, &mut started);
    /// #
    /// # let sinc = SincTables::<f32>::new(&bank)?;
    /// # let window = Window::new(); // for streamed samples; empty here
    /// # let inputs = Inputs {
    /// #     instrument: selector.state(),
    /// #     world: &host,
    /// #     sinc: &sinc,
    /// #     window: &window,
    /// # };
    /// # let mut voice = Voice::<f32>::new(VoiceSettings {
    /// #     sample_rate: SampleRate::HZ_48000,
    /// # });
    /// # voice.start(&bank, started.0.unwrap(), &inputs);
    /// # // One second of stereo at 48 kHz. The voice adds to what is there.
    /// # let mut left = vec![0.0; 48_000];
    /// # let mut right = vec![0.0; 48_000];
    /// # let render = |voice: &mut Voice<f32>, left: &mut [f32], right: &mut [f32]| {
    /// #     let out = VoiceOutputs {
    /// #         outputs: &mut [[left, right]],
    /// #         sends: [
    /// #             [&mut [], &mut []],
    /// #             [&mut [], &mut []],
    /// #             [&mut [], &mut []],
    /// #             [&mut [], &mut []],
    /// #         ],
    /// #     };
    /// #     voice.render(&bank, &inputs, Tuning::default(), out);
    /// # };
    /// // Turned off, it does not wait out its release of 5 seconds. The fade is 6 ms.
    /// render(&mut voice, &mut left[..480], &mut right[..480]);
    /// voice.turn_off(&bank);
    /// render(&mut voice, &mut left[..480], &mut right[..480]);
    /// assert!(voice.is_ended());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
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

    /// Adds the voice's next frames to `out`.
    ///
    /// `tuning` is your own tuning. The pitch wheel is not part of it: the voice reads the wheel
    /// itself. The sound is the same however the frames are split into calls. See [`Voice`] for an
    /// example.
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
/// that read one in neither. A frame the sample has not is silence. Returns how many frames, from
/// the first, the sample has.
fn read_kept<F: Float, S: PageSample + SamplePoint<F>>(
    reader: &mut SampleReader,
    kept: &Stored<S>,
    (window, id): (&Window, SampleId),
    interpolation: Interpolation<'_, F>,
    rate: ReadRate,
    left: &mut [F],
    right: &mut [F],
    missing: &mut [bool],
) -> Samples {
    let mut within = Samples::ZERO;
    // The sample has the length and width of the reader's, so neither read is refused. They give
    // the same output; `read` over planes is the faster.
    let channels = kept.channels();
    match kept.all() {
        Some(planes) => read(channels, left, right, |modulation, out| {
            if let Ok(read) = reader.read(planes, interpolation, rate, modulation, out) {
                within = read.frames;
            }
        }),
        None => {
            let view = window.view(id, kept);
            read(channels, left, right, |modulation, out| {
                let read = reader.read_from(&view, interpolation, rate, modulation, out, missing);
                if let Ok(read) = read {
                    within = read.frames;
                }
            });
        }
    }
    within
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
        let channel = &inputs.world.channel(strike.note.channel);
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
        let mut cents = (note - f64::from(bank.keycenter(index).get())) * pitch.keytrack.get()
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
            late: LateFade::default(),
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
        let channel = &inputs.world.channel(self.strike.note.channel);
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
        let channel = &inputs.world.channel(self.strike.note.channel);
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
        let controller = |number: ControllerNumber| {
            state.source(bank, channel, number.into(), strike.note.key.get())
        };
        if !bank.names_volume() {
            smooth(
                &mut self.volume_cc,
                controller(ControllerNumber::CHANNEL_VOLUME),
                DEFAULT_SMOOTH,
            );
        }
        if !bank.names_pan() {
            smooth(
                &mut self.pan_cc,
                controller(ControllerNumber::PAN),
                DEFAULT_SMOOTH,
            );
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
            let key = f64::from(bank.keycenter(strike.region).get());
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
            let value = 127.0 * state.source(bank, channel, fade.number, strike.note.key.get());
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
                    *fixed = Moved::from_parts(moves.parts(Which::Controllers, pick));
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
                // The frames of the chunk that the sample has.
                let within;
                match &sample.frames {
                    Frames::I16(p) => {
                        let m = &mut missing[..m];
                        let at = (window, id);
                        within = read_kept::<F, _>(reader, p, at, interpolation, speed, l, r, m);
                    }
                    Frames::I24(p) => {
                        let m = &mut missing[..m];
                        let at = (window, id);
                        within = read_kept::<F, _>(reader, p, at, interpolation, speed, l, r, m);
                    }
                    Frames::I32(p) => {
                        let m = &mut missing[..m];
                        let at = (window, id);
                        within = read_kept::<F, _>(reader, p, at, interpolation, speed, l, r, m);
                    }
                    Frames::F32(p) => {
                        // 32-bit data is read as 32-bit and widened, which is exact.
                        let mut a = [0.0_f32; PERIOD];
                        let mut b = [0.0_f32; PERIOD];
                        let (a_m, b_m) = (&mut a[..m], &mut b[..m]);
                        let m = &mut missing[..m];
                        let at = (window, id);
                        within = read_kept::<f32, _>(reader, p, at, single, speed, a_m, b_m, m);
                        for (out, x) in l.iter_mut().zip(a) {
                            *out = F::from_design(f64::from(x));
                        }
                        for (out, x) in r.iter_mut().zip(b) {
                            *out = F::from_design(f64::from(x));
                        }
                    }
                }
                let (l, r) = (&mut left[done..done + m], &mut right[done..done + m]);
                *lost += self.late.apply([l, r], &missing[..m], within);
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
    let value = state.source(bank, channel, range.number, note.key.get());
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
/// and a release trigger, which plays as a `one_shot` region does (`opcodes/trigger`).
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

#[cfg(feature = "std")]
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
