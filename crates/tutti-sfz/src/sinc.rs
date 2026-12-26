//! The windowed sincs of `sample_quality` 3 to 10 (`opcodes/sample_quality`).

use tutti_buffers::Float;
use tutti_dsp_interpolation::WindowedSinc;
use tutti_dsp_sample::{BandLimit, BandLimitError, Interpolation, ReadRate};
use tutti_dsp_window::CosineWindow;

use crate::bank::{Bank, Sound};
use crate::frames::Frames;

/// The zero crossings each side of the kernel of qualities 3 to 10: the page asks for windows
/// that grow, and these are half of sfizz's 8 to 72 points.
const CROSSINGS: [f64; 8] = [4.0, 6.0, 8.0, 12.0, 18.0, 24.0, 30.0, 36.0];

/// The read rate up to which a sinc's cutoff follows the rate: two octaves up.
const MAX_RATE: f64 = 4.0;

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
/// The frames a read of `quality` reaches past the one it is at, either way, at any rate.
pub(crate) fn reach(quality: Option<u8>) -> usize {
    match quality {
        Some(1) => 2,
        Some(q @ 3..=10) => (CROSSINGS[usize::from(q - 3)] * MAX_RATE) as usize + 1,
        _ => 2,
    }
}

/// The kernel tables the voices of a bank read, built once and shared by them.
///
/// Each kernel is a sinc of cutoff 1 under a Blackman-Harris window. Above four frames of the
/// file for one of the output the cutoff stops following the rate, and what is above it folds.
#[derive(Debug, Clone)]
pub struct SincTables<F> {
    /// For the integer formats, read straight into `F`.
    wide: [Option<BandLimit<F>>; 8],
    /// For 32-bit float data, which is read as 32-bit.
    single: [Option<BandLimit<f32>>; 8],
}

fn table<G: Float>(crossings: f64) -> Result<Option<BandLimit<G>>, BandLimitError> {
    let kernel = WindowedSinc::new(1.0, crossings, CosineWindow::BLACKMAN_HARRIS);
    let (Some(kernel), Some(rate)) = (kernel, ReadRate::new(MAX_RATE)) else {
        return Ok(None);
    };
    BandLimit::new(&kernel, rate).map(Some)
}

fn pick<G>(quality: Option<u8>, tables: &[Option<BandLimit<G>>; 8]) -> Interpolation<'_, G> {
    match quality {
        Some(1) => Interpolation::Linear,
        Some(q @ 3..=10) => tables[usize::from(q - 3)]
            .as_ref()
            .map_or(Interpolation::CubicHermite, Interpolation::Sinc),
        _ => Interpolation::CubicHermite,
    }
}

impl<F: Float> SincTables<F> {
    /// The tables the regions of `bank` ask for, and no other. This allocates.
    ///
    /// # Errors
    ///
    /// A kernel's table is refused.
    pub fn new(bank: &Bank) -> Result<Self, BandLimitError> {
        let mut tables = Self {
            wide: [const { None }; 8],
            single: [const { None }; 8],
        };
        for (index, region) in bank.numbered() {
            let (Some(q @ 3..=10), Sound::Sample(n)) = (region.playback.quality, bank.sound(index))
            else {
                continue;
            };
            let at = usize::from(q - 3);
            if bank
                .sample(n)
                .is_some_and(|s| matches!(s.frames, Frames::F32(_)))
            {
                if tables.single[at].is_none() {
                    tables.single[at] = table(CROSSINGS[at])?;
                }
            } else if tables.wide[at].is_none() {
                tables.wide[at] = table(CROSSINGS[at])?;
            }
        }
        Ok(tables)
    }

    pub(crate) fn wide(&self, quality: Option<u8>) -> Interpolation<'_, F> {
        pick(quality, &self.wide)
    }

    pub(crate) fn single(&self, quality: Option<u8>) -> Interpolation<'_, f32> {
        pick(quality, &self.single)
    }
}
