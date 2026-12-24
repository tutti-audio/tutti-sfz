//! The level of a voice: its envelope, its gain, and where it sits between the two sides.

use tutti_buffers::{Block, ChannelCount, Planes, PlanesMut};
use tutti_dsp_interpolation::{Curvature, Law};
use tutti_dsp_spatial::{PanLaw as Panning, StereoWidening, balance_gains_in, pan_gains};
use tutti_dsp_synthesis::{EnvelopeCurve, EnvelopePace, EnvelopeStages};
use tutti_midi1::U7;
use tutti_sfz_file::{
    Amount, Combine, CrossfadeCurve, Envelope as EnvelopeSettings, EnvelopeField, EnvelopeId, Fade,
    PanLaw, Region,
};
use tutti_units::{Db, Normalized, Pan, Real, Samples, Seconds, StereoWidth};

/// The default shape of the `ampeg` decay and release (`data/sfz/syntax.yml`): a fall of
/// `e^-10.3616`, which is 90 dB.
const DEFAULT_SHAPE: f64 = -10.3616;

/// The settings of `ampeg` or `fileg`: each with what moves it, `moved` giving the sum of what
/// moves the setting `pick` names.
pub(crate) fn settings(
    region: &Region,
    id: EnvelopeId,
    moved: &dyn Fn(&dyn Fn(Amount) -> Option<f64>) -> f64,
) -> EnvelopeSettings {
    let mut envelope = match id {
        EnvelopeId::Filter => region.envelopes.filter.clone(),
        EnvelopeId::Pitch => region.envelopes.pitch.clone(),
        _ => region.envelopes.amplitude.clone(),
    };
    let field = |pick: fn(EnvelopeField) -> Option<f64>| {
        moved(&move |amount| match amount {
            Amount::Envelope(of, field) if of == id => pick(field),
            _ => None,
        })
    };
    let time = |base: &mut Seconds, pick: fn(EnvelopeField) -> Option<f64>| {
        *base = Seconds::new((base.get() + field(pick)).max(0.0));
    };
    let level = |base: &mut Normalized, pick: fn(EnvelopeField) -> Option<f64>| {
        *base = Normalized::clamped(base.get() + field(pick));
    };
    time(&mut envelope.delay, |f| match f {
        EnvelopeField::Delay(s) => Some(s.get()),
        _ => None,
    });
    time(&mut envelope.attack, |f| match f {
        EnvelopeField::Attack(s) => Some(s.get()),
        _ => None,
    });
    time(&mut envelope.hold, |f| match f {
        EnvelopeField::Hold(s) => Some(s.get()),
        _ => None,
    });
    time(&mut envelope.decay, |f| match f {
        EnvelopeField::Decay(s) => Some(s.get()),
        _ => None,
    });
    time(&mut envelope.release, |f| match f {
        EnvelopeField::Release(s) => Some(s.get()),
        _ => None,
    });
    level(&mut envelope.start, |f| match f {
        EnvelopeField::Start(x) => Some(x.get()),
        _ => None,
    });
    level(&mut envelope.sustain, |f| match f {
        EnvelopeField::Sustain(x) => Some(x.get()),
        _ => None,
    });
    envelope
}

/// The stages those settings make.
pub(crate) fn stages(envelope: &EnvelopeSettings) -> EnvelopeStages {
    // `decay_zero`: the slope is that of a fall over the whole scale; `release_zero` the same of
    // the release (`opcodes/ampeg_decay_zero`, `opcodes/ampeg_release_zero`).
    let pace = |zero: bool| {
        if zero {
            EnvelopePace::FullScale
        } else {
            EnvelopePace::Stage
        }
    };
    let mut stages = EnvelopeStages::new(
        envelope.attack,
        envelope.decay,
        envelope.sustain,
        envelope.release,
    )
    .with_delay(envelope.delay)
    .with_hold(envelope.hold)
    .with_start(envelope.start)
    .with_attack_curve(law(envelope.attack_shape))
    .with_decay_pace(pace(envelope.decay_zero))
    .with_release_pace(pace(envelope.release_zero));
    if let Some(curve) = fall(envelope.decay_shape) {
        stages = stages.with_decay_curve(curve);
    }
    if let Some(curve) = fall(envelope.release_shape) {
        stages = stages.with_release_curve(curve);
    }
    stages
}

/// The way of a `_shape`: `expm1(shape x) / expm1(shape)`, a straight line at 0 (as sfizz). Past
/// the largest curvature of [`Law::Exp`] the shape reads as that.
pub(crate) fn law(shape: f64) -> Law {
    if shape == 0.0 {
        return Law::Linear;
    }
    Curvature::new(shape.clamp(-64.0, 64.0)).map_or(Law::Linear, Law::Exp)
}

/// The curve of a decay or release of `shape`. The default shape is a straight line in decibels.
fn fall(shape: f64) -> Option<EnvelopeCurve> {
    if (shape - DEFAULT_SHAPE).abs() < 1e-9 {
        EnvelopeCurve::db_linear(Db::new(90.0))
    } else {
        Some(EnvelopeCurve::shaped(law(shape)))
    }
}

/// The gain of `velocity` at the tracking `tracking`, -1 to 1, over the curve of
/// `amp_velcurve_N`, else the square of velocity/127 (`opcodes/amp_veltrack`).
pub(crate) fn velocity_gain(region: &Region, velocity: U7, tracking: f64) -> f64 {
    let points = &region.amplifier.velocity_curve;
    let v = velocity.get();
    let curve = if points.is_empty() {
        let x = f64::from(v) / 127.0;
        x * x
    } else {
        // Linear between the points, 0 at velocity 0 and 1 at 127 where those are not stated.
        let mut below = (0, 0.0);
        let mut above = (127, 1.0);
        let (mut low, mut high) = (false, false);
        for &(at, gain) in points {
            let at = at.get();
            if at <= v && (!low || at >= below.0) {
                (below, low) = ((at, gain.get()), true);
            }
            if at >= v && (!high || at <= above.0) {
                (above, high) = ((at, gain.get()), true);
            }
        }
        if above.0 == below.0 {
            below.1
        } else {
            below.1 + (above.1 - below.1) * f64::from(v - below.0) / f64::from(above.0 - below.0)
        }
    };
    if tracking >= 0.0 {
        1.0 - tracking * (1.0 - curve)
    } else {
        -tracking * (1.0 - curve)
    }
}

/// The gain of a fade in over `range` at `value`, both of 0 to 127: silence at its start and
/// below, full at its end and above.
pub(crate) fn fade_in<T: Copy + Into<u8>>(
    range: Fade<T>,
    value: f64,
    curve: CrossfadeCurve,
) -> f64 {
    let (start, end) = (f64::from(range.start.into()), f64::from(range.end.into()));
    if value >= end {
        1.0
    } else if value <= start {
        0.0
    } else {
        shaped((value - start) / (end - start), curve)
    }
}

/// The gain of a fade out over `range`: full at its start and below, silence at its end and above.
pub(crate) fn fade_out<T: Copy + Into<u8>>(
    range: Fade<T>,
    value: f64,
    curve: CrossfadeCurve,
) -> f64 {
    let (start, end) = (f64::from(range.start.into()), f64::from(range.end.into()));
    if value <= start {
        1.0
    } else if value >= end {
        0.0
    } else {
        shaped((end - value) / (end - start), curve)
    }
}

/// `gain` is linear in amplitude, `power` in power (`opcodes/xf_keycurve`).
fn shaped(part: f64, curve: CrossfadeCurve) -> f64 {
    match curve {
        CrossfadeCurve::Gain => part,
        _ => <f64 as Real>::sqrt(part),
    }
}

/// What the targets of the amplitude stage are now.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Placement {
    pub(crate) pan: f64,
    /// Negative swaps the sides.
    pub(crate) width: f64,
    pub(crate) position: f64,
}

/// The `[[left from left, left from right], [right from left, right from right]]` of the pan,
/// width and position stages, which are all linear. A mono sample is the left input, and has no
/// width or position (as sfizz).
pub(crate) fn matrix(law: Option<PanLaw>, stereo: bool, at: Placement) -> [f64; 4] {
    let balance = law == Some(PanLaw::Balance);
    let sides = |pan: f64| -> (f64, f64) {
        let pan = pan.clamp(-1.0, 1.0);
        if balance {
            balance_gains_in(pan)
        } else {
            pan_gains(Pan::clamped(pan), Panning::Sine)
        }
    };
    let (pl, pr) = sides(at.pan);
    if !stereo {
        return [pl, 0.0, pr, 0.0];
    }
    let mut width = widened(StereoWidth::clamped(at.width.abs()));
    if at.width < 0.0 {
        width = [width[2], width[3], width[0], width[1]];
    }
    let (ql, qr) = sides(at.position);
    // The pan and position stages are each 3 dB down at their centre under `mma`, and one of
    // them is made up, so a centred stereo region is as loud as a mono one (as sfizz).
    let makeup = if balance {
        1.0
    } else {
        core::f64::consts::SQRT_2
    };
    let [a, b, c, d] = width;
    [
        makeup * ql * a * pl,
        makeup * ql * b * pr,
        makeup * qr * c * pl,
        makeup * qr * d * pr,
    ]
}

/// What a width makes of a left and of a right input.
fn widened(width: StereoWidth) -> [f64; 4] {
    let mut widening = StereoWidening::<f64>::new(Samples::new(0));
    widening.retarget(width);
    widening.jump_to_target();
    // Frame 0 is the left input alone and frame 1 the right, a plane a channel.
    let input = [1.0, 0.0, 0.0, 1.0];
    let mut output = [0.0; 4];
    // Two planes of two frames on both sides, so neither view nor the block is refused.
    if let (Ok(input), Ok(output)) = (
        Planes::new(&input, ChannelCount::STEREO),
        PlanesMut::new(&mut output, ChannelCount::STEREO),
    ) && let Ok(mut block) = Block::new(input, output)
    {
        let _ = widening.process(&mut block);
    }
    output
}

/// The sum of the modulations of `amount` over `base`, those that multiply taken after those
/// that add.
pub(crate) fn combined(base: f64, parts: impl Iterator<Item = (Combine, f64)>) -> f64 {
    let mut sum = base;
    let mut product = 1.0;
    for (combine, x) in parts {
        match combine {
            Combine::Multiply => product *= x,
            _ => sum += x,
        }
    }
    sum * product
}
