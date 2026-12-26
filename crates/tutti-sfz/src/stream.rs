//! [`StreamSettings`]: how a bank that keeps only the starts of its samples in memory is played.

use core::num::NonZeroUsize;

use tutti_units::Seconds;

/// How long the first page of a note may take to arrive: what decides how much of each sample
/// stays in memory. At least 10 ms; 100 ms unless said.
///
/// With the `serde` feature it reads and writes as its seconds, and a number it refuses is
/// refused.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "Seconds", into = "Seconds"))]
pub struct Lead(Seconds);

impl Lead {
    /// The shortest lead: a graph block and a device buffer of 512 frames at 48 kHz are about
    /// 10 ms each.
    pub const MIN: Self = Self(Seconds::new(0.010));

    /// The lead of `seconds`, or `None` under [`MIN`](Self::MIN), and for a number that is not
    /// finite.
    #[must_use]
    pub const fn new(seconds: Seconds) -> Option<Self> {
        let value = seconds.get();
        if value >= Self::MIN.0.get() && value < f64::INFINITY {
            Some(Self(seconds))
        } else {
            None
        }
    }

    /// The seconds.
    #[must_use]
    pub const fn get(self) -> Seconds {
        self.0
    }
}

impl Default for Lead {
    fn default() -> Self {
        Self(Seconds::new(0.100))
    }
}

impl From<Lead> for Seconds {
    fn from(lead: Lead) -> Self {
        lead.0
    }
}

/// A number of seconds no [`Lead`] has.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[error("a lead of {} seconds is not at least 10 ms", .0.get())]
pub struct LeadError(pub Seconds);

impl TryFrom<Seconds> for Lead {
    type Error = LeadError;

    fn try_from(seconds: Seconds) -> Result<Self, LeadError> {
        Self::new(seconds).ok_or(LeadError(seconds))
    }
}

/// The readers a feeder keeps open unless said.
const OPEN_FILES: NonZeroUsize = NonZeroUsize::new(128).unwrap();

/// How an instrument is played from disk. A setting an app saves: with the `serde` feature, a
/// field that is absent reads as its default.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct StreamSettings {
    /// How long a note's first page may take.
    pub lead: Lead,
    /// The readers one feeder keeps open.
    pub open_files: NonZeroUsize,
}

impl Default for StreamSettings {
    fn default() -> Self {
        Self {
            lead: Lead::default(),
            open_files: OPEN_FILES,
        }
    }
}
