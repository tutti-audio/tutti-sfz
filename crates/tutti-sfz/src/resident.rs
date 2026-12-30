//! Which frames of a streamed sample stay in memory: every frame a voice can need before its
//! first page arrives, over every region that plays the sample.

use alloc::vec::Vec;
use core::ops::Range;

use tutti_audio_paging::Lead;
use tutti_sfz_file::{Amount, Combine, End, LoopType, PlayDirection, Region, Source};
use tutti_units::{Real, SampleRate};

use crate::bank::FileLoop;
use crate::sinc;
use crate::voice;

/// The most the pitch of a region is taken to be raised: two octaves, up to which a sinc's
/// cutoff follows the rate.
const MAX_PITCH: f64 = 4.0;

/// What a sample is, as far as the regions of it need.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Shape {
    pub(crate) length: usize,
    pub(crate) rate: SampleRate,
    pub(crate) root: Option<u8>,
    pub(crate) looped: Option<FileLoop>,
    /// The frames of one page.
    pub(crate) page: usize,
}

/// The resident spans of a sample of `shape` that `regions` play: stored frames, in order, no two
/// of them touching.
pub(crate) fn spans<'a>(
    shape: Shape,
    regions: impl Iterator<Item = &'a Region>,
    lead: Lead,
) -> Vec<Range<usize>> {
    let mut spans = Vec::new();
    for region in regions {
        region_spans(shape, region, lead, &mut spans);
    }
    merged(spans)
}

/// `spans` in order, those that meet joined, the empty ones gone.
fn merged(mut spans: Vec<Range<usize>>) -> Vec<Range<usize>> {
    spans.retain(|span| !span.is_empty());
    spans.sort_unstable_by_key(|span| span.start);
    let mut out: Vec<Range<usize>> = Vec::new();
    for span in spans {
        match out.last_mut() {
            Some(last) if span.start <= last.end => last.end = last.end.max(span.end),
            _ => out.push(span),
        }
    }
    out
}

/// The most the modulations of the target `pick` names move it either way, the random draws
/// apart: the depths, with what moves them, times what multiplies.
fn swing(region: &Region, pick: impl Fn(Amount) -> Option<f64>) -> f64 {
    // `lfoN_depth_lfoX` scales what an LFO does.
    let lfo_scale = 1.0
        + region
            .modulations
            .iter()
            .filter_map(|route| match route.amount {
                Amount::Lfo(_, field) => voice::lfo_depth(field),
                _ => None,
            })
            .map(|percent| percent.abs() / 100.0)
            .sum::<f64>();
    let mut add = 0.0;
    let mut multiply = 1.0_f64;
    for route in &region.modulations {
        let Some(depth) = pick(route.amount) else {
            continue;
        };
        if route.source == Source::Random {
            continue;
        }
        let moved: f64 = route
            .depth
            .iter()
            .filter_map(|by| pick(by.add))
            .map(f64::abs)
            .sum();
        let mut depth = depth.abs() + moved;
        if matches!(route.source, Source::Lfo(_)) {
            depth *= lfo_scale;
        }
        match route.combine {
            Combine::Multiply => multiply *= depth.max(1.0),
            _ => add += depth,
        }
    }
    add * multiply
}

/// What the `*_random` opcodes of the target `pick` names add at the highest draw.
fn random(region: &Region, pick: impl Fn(Amount) -> Option<f64>) -> f64 {
    region
        .modulations
        .iter()
        .filter(|route| route.source == Source::Random)
        .filter_map(|route| pick(route.amount))
        .sum()
}

/// The highest ratio `region` reads its sample at, against the sample's own rate, as far as the
/// text says: a device's tuning, a per-note bend and a wider bend range set by MIDI are not in it.
fn pitch_ratio(shape: Shape, region: &Region) -> f64 {
    let pitch = &region.pitch;
    let keycenter = f64::from(voice::keycenter(region, shape.root));
    let (low, high) = region
        .keys
        .as_ref()
        .map_or((0, 127), |keys| (keys.start().get(), keys.end().get()));
    let tracked = |key: u8| (f64::from(key) - keycenter) * pitch.keytrack.get();
    let cents_of = |amount| match amount {
        Amount::Pitch(cents) => Some(cents.get()),
        _ => None,
    };
    let cents = tracked(low).max(tracked(high))
        + 100.0 * pitch.transpose.get()
        + pitch.tune.get()
        + pitch.global_tune.get()
        + pitch.master_tune.get()
        + pitch.group_tune.get()
        + pitch.veltrack.get().max(0.0)
        + random(region, cents_of).max(0.0)
        + pitch.bend_up.get().max(pitch.bend_down.get()).max(0.0)
        + swing(region, cents_of)
        + region.playback.loop_tune.get().max(0.0);
    <f64 as Real>::exp2(cents / 1200.0).min(MAX_PITCH)
}

/// The playback frames of one region that stay in memory, onto `out` as stored frames.
fn region_spans(shape: Shape, region: &Region, lead: Lead, out: &mut Vec<Range<usize>>) {
    let playback = &region.playback;
    let length = shape.length;
    let stop = match playback.end {
        Some(End::Muted) => return,
        Some(End::Frame(last)) => last.get().saturating_add(1).min(length),
        _ => length,
    };
    let frames_of = |amount| match amount {
        Amount::Offset(frames) => Some(frames.get() as f64),
        _ => None,
    };

    // Every frame the note can start at.
    let base = playback.offset.get() as f64;
    let moved = swing(region, frames_of);
    let drawn = random(region, frames_of);
    let units = |units: f64| voice::offset_units(playback.offset_mode, units, length);
    let low = (units(base - moved) + drawn.min(0.0)).max(0.0) as usize;
    let high = (units(base + moved) + drawn.max(0.0)).max(0.0) as usize;
    if low >= stop {
        return;
    }
    let high = high.min(stop - 1);

    // How far a voice gets in `lead`, and how far its interpolation reaches past where it is.
    let reach = sinc::reach(playback.quality);
    let wanted = lead.get().get() * shape.rate.get() * pitch_ratio(shape, region);
    // A lead too long to count in frames keeps all of the sample.
    let head = (<f64 as Real>::ceil(wanted) as usize).saturating_add(reach);

    let mut playback_spans = Vec::new();
    // What interpolation reads past `end` it reads too.
    let past = stop.saturating_add(reach).min(length);
    let around =
        |from: usize, to: usize| from.saturating_sub(reach)..to.saturating_add(reach).min(past);
    playback_spans.push(around(low, high.saturating_add(head - reach)));

    let count = playback.count.filter(|&n| n > 0);
    let one_shot = voice::one_shot(region);
    let mode = voice::loop_mode(region, shape.looped.is_some(), one_shot);
    let looped = if count.is_some_and(|n| n > 1) {
        Some((low..=high, stop..=stop))
    } else if count.is_none() && voice::loops(mode) {
        let points = |offset| voice::loop_points(region, shape.looped, offset, stop);
        let (first, second) = (points(low), points(high));
        let moved = |pick: fn(Amount) -> Option<f64>| swing(region, pick) as i64;
        let by_start = moved(|amount| match amount {
            Amount::LoopStart(frames) => Some(frames.get() as f64),
            _ => None,
        });
        let by_end = moved(|amount| match amount {
            Amount::LoopLength(frames) => Some(frames.get() as f64),
            _ => None,
        });
        let at = |point: i64| point.clamp(0, stop as i64) as usize;
        let starts = at(first.0.min(second.0).saturating_sub(by_start))
            ..=at(first.0.max(second.0).saturating_add(by_start));
        let ends = at(first.1.min(second.1).saturating_sub(by_end))
            ..=at(first.1.max(second.1).saturating_add(by_end));
        (*starts.start() < *ends.end() && *ends.end() > low).then_some((starts, ends))
    } else {
        None
    };

    if let Some((starts, ends)) = looped {
        let fade =
            <f64 as Real>::floor(playback.loop_crossfade.get() * shape.rate.get() + 0.5) as usize;
        // The frames that lead into the loop, the way it is read.
        let (before, after) = if playback.loop_type == LoopType::Backward && count.is_none() {
            (0, fade)
        } else {
            (fade, 0)
        };
        let from = starts.start().saturating_sub(before);
        let to = ends.end().saturating_add(after).min(length);
        // A short loop is in memory whole, with what it fades from: it comes round sooner than a
        // page could.
        if to.saturating_sub(from) <= shape.page {
            playback_spans.push(around(from, to));
        }
        // A note that starts near the loop's end reaches it before its first page, and comes
        // round: to the loop's start, or, read back down, to the frames under its end.
        let ahead = head - reach;
        let rest = high
            .saturating_add(ahead)
            .saturating_sub(*ends.start())
            .min(ahead);
        let down = matches!(playback.loop_type, LoopType::Backward | LoopType::Alternate);
        if down && count.is_none() {
            if rest > 0 {
                let lowest = ends.start().saturating_sub(rest).max(*starts.start());
                playback_spans.push(around(lowest, to));
            }
        } else if high.saturating_add(ahead).saturating_add(before) > *ends.start() {
            // A note that starts inside the crossfade blends the lead-in from there.
            let upper = starts.end().saturating_add(rest).min(*ends.end());
            playback_spans.push(around(from, upper));
        }
        // A release can come one frame before the end, before anyone knows.
        if mode == tutti_sfz_file::LoopMode::Sustain && count.is_none() {
            playback_spans.push(around(
                *ends.start(),
                ends.end().saturating_add(head - reach),
            ));
        }
    }

    let turns = !playback.reverse_when.is_empty();
    let reverse = playback.direction == PlayDirection::Reverse;
    for span in playback_spans {
        // Positions count in the direction of play.
        if !reverse {
            out.push(span.clone());
        }
        if reverse || turns {
            out.push(length - span.end.min(length)..length - span.start.min(length));
        }
    }
}
