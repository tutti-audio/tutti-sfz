//! The sources no file holds: the oscillators of `*sine` and its kin, and noise.

use tutti_buffers::Float;
use tutti_dsp_noise::{Noise, NoiseColour};
use tutti_dsp_oscillator::{Oscillator, OscillatorStep, OscillatorWave};
use tutti_units::{Hz, Phase, PhaseIncrement, Real, SampleRate};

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

/// The oscillators of `*sine`, `*saw`, `*square` or `*triangle`.
#[derive(Debug, Clone)]
pub(crate) struct Waves {
    oscillators: [Oscillator; MAX_OSCILLATORS],
    voices: usize,
    blend: Blend,
    /// The frequency of each this period, before a modulator's.
    hertz: [f64; MAX_OSCILLATORS],
    /// The depth of the second on the first this period.
    depth: f64,
}

impl Waves {
    /// Oscillators of `wave` as `oscillator_mode` and `oscillator_multi` set them out, each at
    /// `phase`, a part of a cycle.
    pub(crate) fn new(wave: OscillatorWave, mode: u8, voices: u8, phase: f64) -> Self {
        let voices = usize::from(voices).clamp(1, MAX_OSCILLATORS);
        let (blend, voices) = match (mode, voices) {
            (0, 2) => (Blend::Ring, 2),
            (0, n) => (Blend::Unison, n),
            (1, _) => (Blend::Phase, 2),
            _ => (Blend::Frequency, 2),
        };
        let oscillator = Phase::wrapped(phase).map_or(Oscillator::new(wave), |phase| {
            Oscillator::with_phase(wave, phase)
        });
        Self {
            oscillators: [oscillator; MAX_OSCILLATORS],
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

    /// Writes the next frames. `left` and `right` are of one length.
    pub(crate) fn fill<F: Float + Real>(
        &mut self,
        left: &mut [F],
        right: &mut [F],
        rate: SampleRate,
    ) {
        let step = |hertz: f64| OscillatorStep::<F>::new(Hz::new(hertz), rate);
        match self.blend {
            Blend::Unison => {
                left.fill(F::ZERO);
                right.fill(F::ZERO);
                let voices = self.voices;
                for (i, (oscillator, &hertz)) in self
                    .oscillators
                    .iter_mut()
                    .zip(&self.hertz)
                    .take(voices)
                    .enumerate()
                {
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
                    let step = step(hertz);
                    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                        let x: F = oscillator.tick(step);
                        *l += to_left * x;
                        *r += to_right * x;
                    }
                }
            }
            Blend::Ring | Blend::Phase | Blend::Frequency => {
                let [first, second, ..] = &mut self.oscillators;
                let carrier = step(self.hertz[0]);
                let modulator = OscillatorStep::<f64>::new(Hz::new(self.hertz[1]), rate);
                for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                    // The modulator is read in `f64`, for the carrier's frequency.
                    let m: f64 = self.depth * second.tick(modulator);
                    let x: F = match self.blend {
                        Blend::Ring => F::from_design(m) * first.tick(carrier),
                        // `m` cycles on from the carrier's phase.
                        Blend::Phase => first.tick_modulated(carrier, PhaseIncrement::new(m)),
                        // The frequency is `f (1 + m)`, backwards below 0 Hz.
                        _ => first.tick(OscillatorStep::signed(
                            Hz::new(self.hertz[0] * (1.0 + m)),
                            rate,
                        )),
                    };
                    *l = x;
                    *r = x;
                }
            }
        }
    }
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
