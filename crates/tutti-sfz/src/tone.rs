//! The oscillators, of `*sine` and its kin or of a file's table, and noise.

use tutti_buffers::Float;
use tutti_dsp_noise::{Noise, NoiseColour};
use tutti_dsp_oscillator::{Oscillator, OscillatorStep, OscillatorWave};
use tutti_dsp_synthesis::{Wavetable, WavetableInterpolation, WavetablePhase, WavetableStep};
use tutti_units::{Hz, Normalized, Phase, PhaseIncrement, Real, SampleRate};

/// The oscillators of one voice, at most (`opcodes/oscillator_multi`).
const MAX_OSCILLATORS: usize = 9;

/// The detune of each oscillator of a unison, as a part of `oscillator_detune`
/// (`opcodes/oscillator_multi`).
const SPREAD: [f64; MAX_OSCILLATORS] = [0.0, -1.0, 1.0, -0.25, 0.25, -0.5, 0.5, -0.75, 0.75];

/// How the oscillators of a voice go together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Blend {
    /// One, or three to nine detuned and spread across the two sides.
    Unison,
    /// The first times the second.
    Ring,
    /// The second moves the phase of the first.
    Phase,
    /// The second moves the frequency of the first.
    Frequency,
}

/// What the oscillators of a voice read.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Cycle {
    /// `*sine`, `*saw`, `*square` or `*triangle`.
    Computed(OscillatorWave),
    /// The table of a file, which the bank keeps and lends to [`Waves::fill`], read at
    /// `oscillator_quality`.
    Table(u8),
}

/// How `oscillator_quality` reads a table (as sfizz): the sample nearest, a line or a cubic in
/// one mip level, and at 3 the cubic in the blend of two.
#[derive(Debug, Clone, Copy)]
struct Reading {
    interpolation: WavetableInterpolation,
    blended: bool,
}

impl Reading {
    fn new(quality: u8) -> Self {
        Self {
            interpolation: match quality {
                0 => WavetableInterpolation::Nearest,
                1 => WavetableInterpolation::Linear,
                _ => WavetableInterpolation::Cubic,
            },
            blended: quality >= 3,
        }
    }

    /// The step of `table` at `hertz`, backwards below 0 Hz, in its first waveform.
    fn step(self, table: &Wavetable<f32>, hertz: f64, rate: SampleRate) -> WavetableStep<f32> {
        let step = WavetableStep::signed(table, Hz::new(hertz), rate, Normalized::MIN)
            .with_interpolation(self.interpolation);
        if self.blended {
            step
        } else {
            step.with_one_level()
        }
    }
}

#[derive(Debug, Clone)]
enum Oscillators {
    Computed([Oscillator; MAX_OSCILLATORS]),
    /// The phases alone: the voice owns no table, so nothing it drops frees one.
    Table([WavetablePhase; MAX_OSCILLATORS], Reading),
}

/// The oscillators of a voice.
#[derive(Debug, Clone)]
pub(crate) struct Waves {
    oscillators: Oscillators,
    voices: usize,
    blend: Blend,
    /// The frequency of each this period, before a modulator's.
    hertz: [f64; MAX_OSCILLATORS],
    /// The depth of the second on the first this period.
    depth: f64,
}

impl Waves {
    /// Oscillators of `cycle` as `oscillator_mode` and `oscillator_multi` set them out, each at
    /// `phase`, a part of a cycle.
    pub(crate) fn new(cycle: Cycle, mode: u8, voices: u8, phase: f64) -> Self {
        let voices = usize::from(voices).clamp(1, MAX_OSCILLATORS);
        let (blend, voices) = match (mode, voices) {
            (0, 2) => (Blend::Ring, 2),
            (0, n) => (Blend::Unison, n),
            (1, _) => (Blend::Phase, 2),
            _ => (Blend::Frequency, 2),
        };
        let oscillators = match cycle {
            Cycle::Computed(wave) => {
                let oscillator = Phase::wrapped(phase).map_or(Oscillator::new(wave), |phase| {
                    Oscillator::with_phase(wave, phase)
                });
                Oscillators::Computed([oscillator; MAX_OSCILLATORS])
            }
            Cycle::Table(quality) => {
                let placed =
                    Phase::wrapped(phase).map_or(WavetablePhase::new(), WavetablePhase::with_phase);
                Oscillators::Table([placed; MAX_OSCILLATORS], Reading::new(quality))
            }
        };
        Self {
            oscillators,
            voices,
            blend,
            hertz: [0.0; MAX_OSCILLATORS],
            depth: 0.0,
        }
    }

    /// Whether the two sides differ.
    pub(crate) fn is_stereo(&self) -> bool {
        self.blend == Blend::Unison && self.voices > 1
    }

    /// The pitch of the voice, the detune in cents and the depth of the modulator, for the
    /// frames that follow.
    pub(crate) fn set(&mut self, hertz: f64, detune: f64, depth: f64) {
        let cents = |c: f64| hertz * <f64 as Real>::exp2(c / 1200.0);
        match self.blend {
            Blend::Unison => {
                for (out, spread) in self.hertz.iter_mut().zip(SPREAD) {
                    *out = cents(spread * detune);
                }
            }
            Blend::Ring | Blend::Phase | Blend::Frequency => {
                self.hertz[0] = hertz;
                self.hertz[1] = cents(detune);
            }
        }
        self.depth = depth;
    }

    /// Writes the next frames. `left` and `right` are of one length. `table` is the one the
    /// oscillators of a file read; without it they are silent.
    pub(crate) fn fill<F: Float + Real>(
        &mut self,
        table: Option<&Wavetable<f32>>,
        left: &mut [F],
        right: &mut [F],
        rate: SampleRate,
    ) {
        match self.blend {
            Blend::Unison => {
                left.fill(F::ZERO);
                right.fill(F::ZERO);
                let voices = self.voices;
                for (i, &hertz) in self.hertz.iter().take(voices).enumerate() {
                    // The sides' gains are lines across the oscillators, opposed.
                    let way = if voices > 1 {
                        i as f64 / (voices - 1) as f64
                    } else {
                        1.0
                    };
                    let (to_left, to_right) = if voices > 1 {
                        (F::from_design(way), F::from_design(1.0 - way))
                    } else {
                        (F::from_design(1.0), F::from_design(1.0))
                    };
                    let add = |out: &mut F, other: &mut F, x: F| {
                        *out += to_left * x;
                        *other += to_right * x;
                    };
                    let frames = left.iter_mut().zip(right.iter_mut());
                    match &mut self.oscillators {
                        Oscillators::Computed(oscillators) => {
                            let step = OscillatorStep::<F>::new(Hz::new(hertz), rate);
                            for (l, r) in frames {
                                add(l, r, oscillators[i].tick(step));
                            }
                        }
                        Oscillators::Table(phases, reading) => {
                            if let Some(table) = table {
                                let step = reading.step(table, hertz, rate);
                                for (l, r) in frames {
                                    add(l, r, widen(phases[i].tick(table, step)));
                                }
                            }
                        }
                    }
                }
            }
            Blend::Ring | Blend::Phase | Blend::Frequency => {
                match &mut self.oscillators {
                    Oscillators::Computed([first, second, ..]) => {
                        let carrier = OscillatorStep::<F>::new(Hz::new(self.hertz[0]), rate);
                        let modulator = OscillatorStep::<f64>::new(Hz::new(self.hertz[1]), rate);
                        for l in left.iter_mut() {
                            // The modulator is read in `f64`, for the carrier's phase and
                            // frequency.
                            let m: f64 = self.depth * second.tick(modulator);
                            *l = match self.blend {
                                Blend::Ring => F::from_design(m) * first.tick(carrier),
                                // `m` cycles on from the carrier's phase.
                                Blend::Phase => {
                                    first.tick_modulated(carrier, PhaseIncrement::new(m))
                                }
                                // The frequency is `f (1 + m)`, backwards below 0 Hz.
                                _ => first.tick(OscillatorStep::signed(
                                    Hz::new(self.hertz[0] * (1.0 + m)),
                                    rate,
                                )),
                            };
                        }
                    }
                    Oscillators::Table([first, second, ..], reading) => {
                        let Some(table) = table else {
                            left.fill(F::ZERO);
                            right.fill(F::ZERO);
                            return;
                        };
                        let carrier = reading.step(table, self.hertz[0], rate);
                        let modulator = reading.step(table, self.hertz[1], rate);
                        for l in left.iter_mut() {
                            let m = self.depth * f64::from(second.tick(table, modulator));
                            *l = match self.blend {
                                Blend::Ring => {
                                    F::from_design(m) * widen(first.tick(table, carrier))
                                }
                                // `m` cycles on from the carrier's phase.
                                Blend::Phase => widen(first.tick_modulated(
                                    table,
                                    carrier,
                                    PhaseIncrement::new(m),
                                )),
                                // The frequency is `f (1 + m)`, backwards below 0 Hz.
                                _ => {
                                    let hertz = self.hertz[0] * (1.0 + m);
                                    widen(first.tick(table, reading.step(table, hertz, rate)))
                                }
                            };
                        }
                    }
                }
                right.copy_from_slice(left);
            }
        }
    }
}

/// A table's sample in the voice's width.
fn widen<F: Real>(x: f32) -> F {
    F::from_design(f64::from(x))
}

/// Two streams of noise, one for each side.
#[derive(Debug, Clone)]
pub(crate) struct Hiss<F: Real> {
    streams: [Noise<F>; 2],
    stereo: bool,
}

impl<F: Float + Real> Hiss<F> {
    /// Noise of `colour` from the streams `seed` names, one for both sides unless `stereo`.
    pub(crate) fn new(colour: NoiseColour, seed: u64, stereo: bool) -> Self {
        Self {
            streams: [Noise::new(colour, seed), Noise::new(colour, !seed)],
            stereo,
        }
    }

    /// Writes the next frames at full scale.
    pub(crate) fn fill(&mut self, left: &mut [F], right: &mut [F]) {
        left.fill(F::ZERO);
        right.fill(F::ZERO);
        self.add(1.0, left, right);
    }

    /// Adds the next frames at `gain`.
    pub(crate) fn add(&mut self, gain: f64, left: &mut [F], right: &mut [F]) {
        let gain = F::from_design(gain);
        let [first, second] = &mut self.streams;
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let a = first.tick();
            let b = if self.stereo { second.tick() } else { a };
            *l += gain * a;
            *r += gain * b;
        }
    }
}
