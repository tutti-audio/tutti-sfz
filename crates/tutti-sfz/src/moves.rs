//! What moves a voice's targets in one period: the modulations of its region, read from the
//! controllers and from the generators' levels.

use tutti_sfz_file::{
    Amount, Combine, DepthSource, EnvelopeField, EnvelopeId, LfoField, LfoId, Modulation as Route,
    Region, Source,
};

use crate::amplitude;
use crate::bank::Bank;
use crate::inputs::{ChannelInputs, InstrumentState};
use crate::modulation::{MAX_FLEX_ENVELOPES, MAX_LFOS};
use crate::select::Strike;

/// How many of a region's controllers can be smoothed, those of the modulations and of their
/// depths; those past it follow their source at once.
pub(crate) const SMOOTHED: usize = 32;

/// The levels of the generators at the start of one period.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Values {
    pub(crate) filter: f64,
    pub(crate) pitch: f64,
    /// The flex envelopes by number, the first `flexes`.
    pub(crate) flex: [(u32, f64); MAX_FLEX_ENVELOPES],
    pub(crate) flexes: usize,
    /// The LFOs, the first `oscillators`.
    pub(crate) lfos: [(LfoId, f64); MAX_LFOS],
    pub(crate) oscillators: usize,
}

impl Default for Values {
    fn default() -> Self {
        Self {
            filter: 0.0,
            pitch: 0.0,
            flex: [(0, 0.0); MAX_FLEX_ENVELOPES],
            flexes: 0,
            lfos: [(LfoId::Amplitude, 0.0); MAX_LFOS],
            oscillators: 0,
        }
    }
}

impl Values {
    fn envelope(&self, id: EnvelopeId) -> Option<f64> {
        match id {
            EnvelopeId::Filter => Some(self.filter),
            EnvelopeId::Pitch => Some(self.pitch),
            EnvelopeId::Flex(n) => self.flex[..self.flexes]
                .iter()
                .find(|(number, _)| *number == n)
                .map(|&(_, level)| level),
            _ => None,
        }
    }

    fn lfo(&self, id: LfoId) -> Option<f64> {
        self.lfos[..self.oscillators]
            .iter()
            .find(|(of, _)| *of == id)
            .map(|&(_, value)| value)
    }
}

/// What a target is moved by, apart into what is added and what multiplies.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Moved {
    add: f64,
    multiply: f64,
}

impl Default for Moved {
    fn default() -> Self {
        Self {
            add: 0.0,
            multiply: 1.0,
        }
    }
}

impl Moved {
    pub(crate) fn of(parts: impl Iterator<Item = (Combine, f64)>) -> Self {
        let mut moved = Self::default();
        for (combine, x) in parts {
            match combine {
                Combine::Multiply => moved.multiply *= x,
                _ => moved.add += x,
            }
        }
        moved
    }

    pub(crate) fn parts(self) -> [(Combine, f64); 2] {
        [(Combine::Add, self.add), (Combine::Multiply, self.multiply)]
    }
}

/// Which modulations of a target are asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Which {
    All,
    /// Those of controllers, notes and random draws.
    Controllers,
    /// Those of envelopes and LFOs.
    Generators,
}

impl Which {
    fn takes(self, source: Source) -> bool {
        let generator = matches!(source, Source::Envelope(_) | Source::Lfo(_));
        match self {
            Self::All => true,
            Self::Controllers => !generator,
            Self::Generators => generator,
        }
    }
}

/// What a voice's modulations move its targets by in one period.
pub(crate) struct Moves<'a, C> {
    pub(crate) bank: &'a Bank,
    pub(crate) region: &'a Region,
    pub(crate) state: &'a InstrumentState,
    pub(crate) channel: &'a C,
    pub(crate) strike: Strike,
    pub(crate) smoothed: &'a [f64; SMOOTHED],
    pub(crate) values: &'a Values,
}

impl<'a, C: ChannelInputs> Moves<'a, C> {
    /// What each modulation `from` of the target `pick` names adds or multiplies by.
    pub(crate) fn parts<P: Fn(Amount) -> Option<f64>>(
        &self,
        from: Which,
        pick: P,
    ) -> impl Iterator<Item = (Combine, f64)> {
        slots(self.region).filter_map(move |(route, first)| {
            let smoothing = route.smooth.get() > 0.0 && first < SMOOTHED;
            let at = first;
            // The slots of the depth's controllers follow the source's.
            let deeper = first + usize::from(smoothing);
            let depth = pick(route.amount)?;
            if !from.takes(route.source) {
                return None;
            }
            let value = match route.source {
                Source::Random => {
                    return Some((route.combine, depth * self.strike.draws.of(route.amount)));
                }
                // An envelope's level or an LFO's value times its depth, which other sources
                // move.
                Source::Envelope(id) => {
                    let level = self.values.envelope(id)?;
                    let level = route
                        .curve
                        .map_or(level, |c| self.bank.curve(c.get(), level));
                    let depth = self.depth(route, deeper, depth, &pick);
                    return Some((route.combine, depth * level));
                }
                Source::Lfo(id) => {
                    let value = self.values.lfo(id)? * self.scale(id);
                    let depth = self.depth(route, deeper, depth, &pick);
                    return Some((route.combine, depth * value));
                }
                _ if smoothing => self.smoothed[at],
                source_ => self.value(source_)?,
            };
            let depth = self.depth(route, deeper, depth, &pick);
            Some((route.combine, part(self.bank, route, depth, value)))
        })
    }

    /// `base` with what every modulation of the target `pick` names does to it.
    pub(crate) fn added<P: Fn(Amount) -> Option<f64>>(&self, base: f64, pick: P) -> f64 {
        amplitude::combined(base, self.parts(Which::All, pick))
    }

    fn value(&self, of: Source) -> Option<f64> {
        source(
            self.bank,
            self.region,
            self.state,
            self.channel,
            &self.strike,
            of,
        )
    }

    /// What `lfoN_depth_lfoX` and `_depthadd_lfoX` make of LFO `of`'s effect: `egN_depth_lfoX`
    /// scales it, 100 being as it is, and `depthadd` adds to that scale.
    fn scale(&self, of: LfoId) -> f64 {
        let mut scale: Option<f64> = None;
        let mut add = 0.0;
        for (route, first) in slots(self.region) {
            let (depth, added) = match route.amount {
                Amount::Lfo(id, LfoField::Depth(x)) if id == of => (x, false),
                Amount::Lfo(id, LfoField::DepthAdd(x)) if id == of => (x, true),
                _ => continue,
            };
            let value = match route.source {
                Source::Envelope(id) => self.values.envelope(id),
                Source::Lfo(id) => self.values.lfo(id),
                source_ => self.value(source_),
            };
            let Some(value) = value else {
                continue;
            };
            let pick = |a| match a {
                Amount::Lfo(id, LfoField::Depth(x)) if id == of && !added => Some(x),
                Amount::Lfo(id, LfoField::DepthAdd(x)) if id == of && added => Some(x),
                _ => None,
            };
            let deeper = first + usize::from(route.smooth.get() > 0.0 && first < SMOOTHED);
            let x = self.depth(route, deeper, depth, pick) * value / 100.0;
            if added {
                add += x;
            } else {
                *scale.get_or_insert(1.0) *= x;
            }
        }
        scale.unwrap_or(1.0) + add
    }

    /// `depth` with what moves it, the smoothed ones from the slot `slot` on.
    fn depth(
        &self,
        route: &Route,
        mut slot: usize,
        depth: f64,
        pick: impl Fn(Amount) -> Option<f64>,
    ) -> f64 {
        let moved = route.depth.iter().filter_map(|by| {
            let source_ = depth_source(by.source)?;
            let value = if by.smooth.get() > 0.0 && slot < SMOOTHED {
                slot += 1;
                self.smoothed[slot - 1]
            } else {
                self.value(source_)?
            };
            let curve = by.curve.map_or(0, |c| c.get());
            Some(stepped(
                pick(by.add)? * self.bank.curve(curve, value),
                by.step,
            ))
        });
        depth + moved.sum::<f64>()
    }
}

/// The controller or note that moves a depth.
pub(crate) fn depth_source(by: DepthSource) -> Option<Source> {
    Some(match by {
        DepthSource::Controller(n) => Source::Controller(n),
        DepthSource::Velocity => Source::Velocity,
        DepthSource::ChannelPressure => Source::ChannelPressure,
        DepthSource::PolyPressure => Source::PolyPressure,
        _ => return None,
    })
}

/// Each modulation of `region` with the first smoothing slot of its source and its depth.
pub(crate) fn slots(region: &Region) -> impl Iterator<Item = (&Route, usize)> {
    region.modulations.iter().scan(0, |next, route| {
        let first = *next;
        *next += usize::from(route.smooth.get() > 0.0)
            + route
                .depth
                .iter()
                .filter(|by| by.smooth.get() > 0.0 && depth_source(by.source).is_some())
                .count();
        Some((route, first))
    })
}

/// What moves the time and the level of point `point` of the flex envelope `id`.
pub(crate) fn flex_moves<C: ChannelInputs>(
    moves: &Moves<'_, C>,
    id: EnvelopeId,
    point: u32,
) -> (f64, f64) {
    let time = moves.added(0.0, |a| match a {
        Amount::Envelope(of, EnvelopeField::Time(n, t)) if of == id && n == point => Some(t.get()),
        _ => None,
    });
    let level = moves.added(0.0, |a| match a {
        Amount::Envelope(of, EnvelopeField::Level(n, x)) if of == id && n == point => Some(x.get()),
        _ => None,
    });
    (time, level)
}

/// The value of a controller, a note or a `varNN` as a modulation's source.
pub(crate) fn source<C: ChannelInputs>(
    bank: &Bank,
    region: &Region,
    state: &InstrumentState,
    channel: &C,
    strike: &Strike,
    source: Source,
) -> Option<f64> {
    let note = strike.note;
    let controller = |n| state.source(bank, channel, n, note.channel, note.key.get());
    Some(match source {
        Source::Controller(n) => controller(n),
        Source::Velocity => f64::from(note.velocity.get()) / 127.0,
        Source::ChannelPressure => f64::from(channel.channel_pressure().get()) / 127.0,
        Source::PolyPressure => f64::from(state.pressure(note.channel, note.key.get())) / 127.0,
        // Each controller of the variable, through its curve, times `varNN_onccX`; added, or
        // multiplied under `varNN_mod=mult` (`opcodes/varNN_mod`).
        Source::Variable(n) => {
            let variable = region.variables.iter().find(|v| v.number == n)?;
            let each = variable.sources.iter().map(|s| {
                let curve = s.curve.map_or(0, |c| c.get());
                s.amount.get() * bank.curve(curve, controller(s.number))
            });
            match variable.combine {
                Combine::Multiply => each.product(),
                _ => each.sum(),
            }
        }
        _ => return None,
    })
}

/// What `route` moves its target by at `value` of its source: the depth over its curve, toward
/// zero in steps of `step`.
pub(crate) fn part(bank: &Bank, route: &Route, depth: f64, value: f64) -> f64 {
    let moved = depth * bank.curve(route.curve.map_or(0, |c| c.get()), value);
    stepped(moved, route.step)
}

/// `moved` toward zero in steps of `step`.
pub(crate) fn stepped(moved: f64, step: Option<f64>) -> f64 {
    match step {
        Some(step) if step != 0.0 => (moved / step) as i64 as f64 * step,
        _ => moved,
    }
}
