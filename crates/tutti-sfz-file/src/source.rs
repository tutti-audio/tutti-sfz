use alloc::vec::Vec;

/// Supplies the text of an `#include`. The caller owns every file and search path.
pub trait Resolver {
    /// What can go wrong supplying a text.
    type Error: core::error::Error + 'static;

    /// The text at `path`, which is as written, with `\` read as `/`, and relative to the main
    /// file whatever file includes it (`opcodes/include`).
    ///
    /// # Errors
    ///
    /// The text cannot be supplied. The parse is refused with this error.
    fn include(&mut self, path: &[u8]) -> Result<Vec<u8>, Self::Error>;
}

/// The resolver for a text that includes nothing: it refuses every `#include`.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoIncludes;

/// What [`NoIncludes`] answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this text may not include another")]
pub struct IncludeRefused;

impl Resolver for NoIncludes {
    type Error = IncludeRefused;

    fn include(&mut self, _path: &[u8]) -> Result<Vec<u8>, IncludeRefused> {
        Err(IncludeRefused)
    }
}

/// The bounds of one parse, which keep a hostile text from using unbounded memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// The most bytes of expanded text: every file read and every definition put in.
    pub bytes: usize,
    /// The deepest nesting of includes, and of definitions within definitions.
    pub depth: u8,
    /// The most regions.
    pub regions: usize,
    /// The most defined names.
    pub variables: usize,
    /// The most stereo outputs `output` can name; a higher number is clamped.
    pub outputs: u16,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            bytes: 64 << 20,
            depth: 32,
            regions: 1 << 20,
            variables: 1 << 16,
            outputs: 32,
        }
    }
}
