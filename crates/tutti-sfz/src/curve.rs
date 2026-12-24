//! The curves a controller's value is read through (`headers/curve`).

use tutti_sfz_file::Curve;
use tutti_units::Real;

/// The curve numbered `index`, at `x`: a stated curve, else the built-in one of that number, else
/// the first.
///
/// The page gives the built-in curves' ranges, 0 (0 to 1), 1 (-1 to 1), 2 (1 to 0) and 3 (1 to -1),
/// and names 4 and 5 as the curves of a squared and of a square-root volume, 6 as that of an
/// equal-power fade out; the shapes are those of sfizz.
pub(crate) fn value(index: u8, stated: Option<&Curve>, x: f64) -> f64 {
    if let Some(curve) = stated {
        let at = x.clamp(0.0, 1.0) * 127.0;
        let below = <f64 as Real>::floor(at);
        let low = curve.value(below as u8);
        let high = curve.value((below as u8).saturating_add(1));
        return low + (high - low) * (at - below);
    }
    match index {
        1 => 2.0 * x - 1.0,
        2 => 1.0 - x,
        3 => 1.0 - 2.0 * x,
        4 => x * x,
        5 => <f64 as Real>::sqrt(x.max(0.0)),
        6 => <f64 as Real>::sqrt((1.0 - x).max(0.0)),
        _ => x,
    }
}
