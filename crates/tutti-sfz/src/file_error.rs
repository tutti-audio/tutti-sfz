//! [`SampleFileError`]: why a sample file could not be opened or read.

use alloc::boxed::Box;

use crate::SkipReason;

/// Why a [`SampleFile`](crate::SampleFile) could not be opened or read.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SampleFileError {
    /// The file is one no bank plays.
    #[error("the file cannot be played: {0:?}")]
    Refused(SkipReason),
    /// The file is read whole or not at all: it has several parts, or states no length that its
    /// bytes bear out.
    #[error("the file cannot be read a span at a time")]
    Whole,
    /// The file ends before the last frame it states.
    #[error("the file ends before its last frame")]
    Ended,
    /// Reading or decoding the file failed.
    #[error("reading or decoding the file failed")]
    Read(#[source] Box<dyn core::error::Error + Send + Sync>),
}

pub(crate) fn failed(error: impl core::error::Error + Send + Sync + 'static) -> SampleFileError {
    SampleFileError::Read(Box::new(error))
}
