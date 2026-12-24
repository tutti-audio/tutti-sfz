//! The filters and the equalizer of a voice: what each period designs and what each frame runs.

use tutti_dsp_section::{
    Cascade, FirstOrder, PINKING_SECTIONS, Section, SvfCoefficients, SvfControls, SvfShape,
    SvfState, TptFirstOrder, TptFirstOrderState, clamp_cutoff, clamp_gain, pinking,
    q_from_bandwidth, q_from_cutoff_gain,
};
use tutti_sfz_file::{BandType, FilterType};
use tutti_units::{Cents, Db, Hz, Q, Real, SampleRate};

/// The equalizer bands a voice runs. The specification has three (`opcodes/eqN_freq`);
/// [`Bank::bands_left_out`](crate::Bank::bands_left_out) names the regions with more than this.
pub const MAX_BANDS: usize = 8;

/// The sections of the steepest filter, `lpf_6p`.
const SECTIONS: usize = 3;

/// The corner under which `pink` is flat: the bottom of the audible band.
const PINK_CORNER: Hz = Hz::new(20.0);

type Pink<F> = Cascade<FirstOrder<F>, PINKING_SECTIONS>;

/// The coefficients of one filter.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Design<F: Real> {
    /// No filter.
    Off,
    /// `count` equal second-order sections in series.
    Second {
        section: SvfCoefficients<F>,
        count: usize,
    },
    /// A first-order low-pass, high-pass or all-pass.
    First(TptFirstOrder<F>),
    /// `bpf_1p`: a low-pass, then a high-pass.
    Band {
        low: TptFirstOrder<F>,
        high: TptFirstOrder<F>,
    },
    /// `brf_1p`: the input plus itself through an all-pass twice (as sfizz).
    Reject(TptFirstOrder<F>),
    /// `pink`.
    Pink(Pink<F>),
}

/// What a filter is designed from, its modulations applied.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Controls {
    pub cutoff: Hz,
    pub resonance: Db,
    /// `fil_gain`, of the shelves and the peak.
    pub gain: Db,
}

/// The `Q` of a resonance in decibels: the gain at the cutoff, so 0 dB is `Q = 1` (as sfizz).
fn resonance_q(resonance: Db) -> Q {
    q_from_cutoff_gain(clamp_gain(Db::new(resonance.get().max(0.0)))).unwrap_or(Q::BUTTERWORTH)
}

impl<F: Real> Design<F> {
    /// The design of a filter of `kind`. A cutoff outside the range a design takes reads as its
    /// nearest edge. `comb` is no filter: the specification gives it no parameters.
    pub(crate) fn new(kind: FilterType, controls: Controls, rate: SampleRate) -> Self {
        let cutoff = clamp_cutoff(controls.cutoff, rate);
        let gain = clamp_gain(controls.gain);
        let second = |shape, count| Self::Second {
            section: SvfControls {
                shape,
                cutoff,
                q: resonance_q(controls.resonance),
            }
            .design::<F>(rate)
            .into(),
            count,
        };
        // The cutoff is inside the range, so no first-order design is refused.
        let low = || TptFirstOrder::lowpass(cutoff, rate).unwrap_or(TptFirstOrder::IDENTITY);
        let high = || TptFirstOrder::highpass(cutoff, rate).unwrap_or(TptFirstOrder::IDENTITY);
        let all = || TptFirstOrder::allpass(cutoff, rate).unwrap_or(TptFirstOrder::IDENTITY);
        match kind {
            FilterType::Lpf1p => Self::First(low()),
            FilterType::Hpf1p => Self::First(high()),
            FilterType::Apf1p => Self::First(all()),
            FilterType::Bpf1p => Self::Band {
                low: low(),
                high: high(),
            },
            FilterType::Brf1p => Self::Reject(all()),
            FilterType::Lpf2p | FilterType::Lpf2pSv => second(SvfShape::LowPass, 1),
            FilterType::Hpf2p | FilterType::Hpf2pSv => second(SvfShape::HighPass, 1),
            FilterType::Bpf2p | FilterType::Bpf2pSv => second(SvfShape::BandPass, 1),
            FilterType::Brf2p | FilterType::Brf2pSv => second(SvfShape::Notch, 1),
            FilterType::Lpf4p => second(SvfShape::LowPass, 2),
            FilterType::Hpf4p => second(SvfShape::HighPass, 2),
            FilterType::Lpf6p => second(SvfShape::LowPass, 3),
            FilterType::Hpf6p => second(SvfShape::HighPass, 3),
            FilterType::Peak | FilterType::Pkf2p => second(SvfShape::Peaking { gain }, 1),
            FilterType::LowShelf => second(SvfShape::LowShelf { gain }, 1),
            FilterType::HighShelf => second(SvfShape::HighShelf { gain }, 1),
            // The corner is under the Nyquist frequency of any audio rate.
            FilterType::Pink => pinking(PINK_CORNER, rate).map_or(Self::Off, Self::Pink),
            _ => Self::Off,
        }
    }

    /// Whether going from `self` to `to` changes a coefficient.
    fn moves_to(&self, to: &Self) -> bool {
        match (self, to) {
            (Self::Second { section: a, .. }, Self::Second { section: b, .. }) => a != b,
            (Self::First(a), Self::First(b)) | (Self::Reject(a), Self::Reject(b)) => a != b,
            (Self::Band { low: a, high: b }, Self::Band { low: c, high: d }) => a != c || b != d,
            _ => false,
        }
    }

    /// Step `k` of `n` from `self` to `to`.
    fn toward(&self, to: &Self, k: u32, n: u32) -> Self {
        use tutti_dsp_interpolation::Lerp as _;
        match (self, to) {
            (Self::Second { section: a, .. }, Self::Second { section: b, count }) => Self::Second {
                section: a.lerp(b, k, n),
                count: *count,
            },
            (Self::First(a), Self::First(b)) => Self::First(a.lerp(b, k, n)),
            (Self::Reject(a), Self::Reject(b)) => Self::Reject(a.lerp(b, k, n)),
            (Self::Band { low: a, high: b }, Self::Band { low: c, high: d }) => Self::Band {
                low: a.lerp(c, k, n),
                high: b.lerp(d, k, n),
            },
            _ => *to,
        }
    }

    #[inline]
    fn tick(&self, state: &mut State<F>, x: F) -> F {
        match self {
            Self::Off => x,
            Self::Second { section, count } => state
                .second
                .iter_mut()
                .take(*count)
                .fold(x, |x, s| section.tick(s, x)),
            Self::First(section) => section.tick(&mut state.first[0], x),
            Self::Band { low, high } => {
                let x = low.tick(&mut state.first[0], x);
                high.tick(&mut state.first[1], x)
            }
            Self::Reject(section) => {
                let once = section.tick(&mut state.first[0], x);
                x + section.tick(&mut state.first[1], once)
            }
            Self::Pink(sections) => sections.tick(&mut state.pink, x),
        }
    }
}

/// The memory of one side of a filter.
#[derive(Debug, Clone, Copy)]
struct State<F: Real> {
    second: [SvfState<F>; SECTIONS],
    first: [TptFirstOrderState<F>; 2],
    pink: <Pink<F> as Section>::State,
}

impl<F: Real> Default for State<F> {
    fn default() -> Self {
        Self {
            second: [SvfState::default(); SECTIONS],
            first: [TptFirstOrderState::default(); 2],
            pink: Default::default(),
        }
    }
}

impl<F: Real> State<F> {
    fn is_finite(&self) -> bool {
        self.second.iter().all(SvfCoefficients::<F>::is_finite)
            && self.first.iter().all(TptFirstOrder::<F>::is_finite)
            && Pink::<F>::is_finite(&self.pink)
    }
}

/// One filter and the designs it moves between over a period.
#[derive(Debug, Clone, Copy)]
struct Filter<F: Real> {
    from: Design<F>,
    to: Design<F>,
    moving: bool,
    state: [State<F>; 2],
}

/// An equalizer band: one second-order section.
#[derive(Debug, Clone, Copy)]
struct Band<F: Real> {
    designs: Option<(SvfCoefficients<F>, SvfCoefficients<F>)>,
    state: [SvfState<F>; 2],
}

/// The filters and bands of a voice, inline.
#[derive(Debug, Clone)]
pub(crate) struct Chain<F: Real> {
    filters: [Filter<F>; 2],
    bands: [Band<F>; MAX_BANDS],
}

impl<F: Real> Chain<F> {
    pub(crate) fn new() -> Self {
        Self {
            filters: [Filter {
                from: Design::Off,
                to: Design::Off,
                moving: false,
                state: [State::default(); 2],
            }; 2],
            bands: [Band {
                designs: None,
                state: [SvfState::default(); 2],
            }; MAX_BANDS],
        }
    }

    /// Takes filter `slot`'s design for the next period. The first period starts at it, a later
    /// one moves to it in a line.
    pub(crate) fn filter(&mut self, slot: usize, design: Design<F>, primed: bool) {
        let filter = &mut self.filters[slot];
        filter.from = if primed { filter.to } else { design };
        filter.to = design;
        filter.moving = filter.from.moves_to(&filter.to);
    }

    /// Takes band `index`'s design for the next period, as [`filter`](Self::filter) does.
    ///
    /// The band is `kind` at `centre`, `octaves` wide (`opcodes/eqN_bw`), with the `Q` sfizz
    /// takes from a width. A centre of 0 Hz or less is no band.
    pub(crate) fn band(
        &mut self,
        index: usize,
        kind: BandType,
        centre: Hz,
        octaves: f64,
        gain: Db,
        rate: SampleRate,
        primed: bool,
    ) {
        let design = (centre.get() > 0.0).then(|| {
            let centre = clamp_cutoff(centre, rate);
            // `syntax.yml`'s narrowest width.
            let width = Cents::new(octaves.max(0.001) * 1200.0);
            let q = q_from_bandwidth(width, centre, rate).unwrap_or(Q::BUTTERWORTH);
            let gain = clamp_gain(gain);
            let shape = match kind {
                BandType::LowShelf => SvfShape::LowShelf { gain },
                BandType::HighShelf => SvfShape::HighShelf { gain },
                _ => SvfShape::Peaking { gain },
            };
            SvfCoefficients::from(
                SvfControls {
                    shape,
                    cutoff: centre,
                    q,
                }
                .design::<F>(rate),
            )
        });
        let band = &mut self.bands[index];
        band.designs = design.map(|to| {
            let from = match band.designs {
                Some((_, last)) if primed => last,
                _ => to,
            };
            (from, to)
        });
    }

    /// Filters the frames from `into` of a period of `period`, in place: `left`, then `right`
    /// where the source has two channels. State that a NaN or an infinity reached is reset.
    pub(crate) fn process(
        &mut self,
        into: usize,
        period: usize,
        left: &mut [F],
        right: Option<&mut [F]>,
    ) {
        let mut sides = [Some(left), right];
        for filter in &mut self.filters {
            if matches!(filter.to, Design::Off) {
                continue;
            }
            for (side, state) in sides.iter_mut().zip(&mut filter.state) {
                let Some(side) = side else {
                    continue;
                };
                for (i, x) in side.iter_mut().enumerate() {
                    *x = if filter.moving {
                        let k = (into + i + 1) as u32;
                        filter
                            .from
                            .toward(&filter.to, k, period as u32)
                            .tick(state, *x)
                    } else {
                        filter.to.tick(state, *x)
                    };
                }
                if !state.is_finite() {
                    *state = State::default();
                }
            }
        }
        for band in &mut self.bands {
            let Some((from, to)) = band.designs else {
                continue;
            };
            for (side, state) in sides.iter_mut().zip(&mut band.state) {
                let Some(side) = side else {
                    continue;
                };
                for (i, x) in side.iter_mut().enumerate() {
                    let section = if from == to {
                        to
                    } else {
                        use tutti_dsp_interpolation::Lerp as _;
                        from.lerp(&to, (into + i + 1) as u32, period as u32)
                    };
                    *x = section.tick(state, *x);
                }
                if !SvfCoefficients::<F>::is_finite(state) {
                    *state = SvfState::default();
                }
            }
        }
    }
}
