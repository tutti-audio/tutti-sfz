use alloc::vec::Vec;

/// Gives the parser the text of each `#include`.
///
/// An SFZ text can pull in other files with `#include "name.sfz"`. The parser opens nothing itself,
/// so you say where each one comes from: a folder, an archive, or memory. For a text with no
/// includes use [`NoIncludes`].
///
/// # Examples
///
/// A resolver over one file in memory:
///
/// ```
/// use tutti_sfz_file::{FileId, Limits, Resolver};
///
/// struct Keys;
///
/// impl Resolver for Keys {
///     type Error = std::fmt::Error;
///
///     fn include(&mut self, path: &[u8], _limit: usize) -> Result<Vec<u8>, Self::Error> {
///         match path {
///             b"keys/c.sfz" => Ok(b"<region> sample=C4.wav key=c4 volme=1".to_vec()),
///             _ => Err(std::fmt::Error),
///         }
///     }
/// }
///
/// // `\` in a path reads as `/`.
/// let text = br#"#include "keys\c.sfz""#;
/// let sfz = tutti_sfz_file::parse(text, &mut Keys, &Limits::default())?;
/// assert_eq!(sfz.regions().len(), 1);
///
/// // A fault says which file it is in.
/// let file: FileId = sfz.ignored()[0].location().file;
/// assert_eq!(sfz.file(file).unwrap().as_bytes(), b"keys/c.sfz");
/// # Ok::<(), tutti_sfz_file::ParseError<std::fmt::Error>>(())
/// ```
pub trait Resolver {
    /// What can go wrong supplying a text.
    type Error: core::error::Error + 'static;

    /// Returns the whole text of the file at `path`.
    ///
    /// `path` is as the `#include` wrote it, with `\` read as `/`. It is relative to the main file,
    /// whichever file includes it (`opcodes/include`).
    ///
    /// `limit` is how many bytes of text [`Limits::bytes`] still allows. A text longer than that
    /// stops the reading with [`ParseError::TooLarge`](crate::ParseError::TooLarge), so you need
    /// not read all of it: any part of it longer than `limit` does, such as its first
    /// `limit + 1` bytes. A resolver over a file or a stream reads no more than that, so that a
    /// text without an end cannot take all the memory.
    ///
    /// # Errors
    ///
    /// Returns your own error if the file cannot be supplied. [`parse`](crate::parse) then stops
    /// with [`ParseError::Include`](crate::ParseError::Include).
    ///
    /// See [`Resolver`] for an example.
    fn include(&mut self, path: &[u8], limit: usize) -> Result<Vec<u8>, Self::Error>;
}

/// The [`Resolver`] for a text that includes nothing. It refuses every `#include`.
///
/// See [`parse`](crate::parse) for an example.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoIncludes;

/// The error of [`NoIncludes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("this text may not include another")]
pub struct IncludeRefused;

impl Resolver for NoIncludes {
    type Error = IncludeRefused;

    fn include(&mut self, _path: &[u8], _limit: usize) -> Result<Vec<u8>, IncludeRefused> {
        Err(IncludeRefused)
    }
}

/// The most that reading one text may use, so that a hostile file cannot exhaust memory.
///
/// Start from [`Limits::default`] and change what you need.
///
/// # Examples
///
/// ```
/// use tutti_sfz_file::{Limits, NoIncludes, ParseError};
///
/// let mut limits = Limits::default();
/// limits.regions = 1;
///
/// let text = b"<region> sample=a.wav <region> sample=b.wav";
/// let error = tutti_sfz_file::parse(text, &mut NoIncludes, &limits).unwrap_err();
/// assert!(matches!(error, ParseError::TooManyRegions { .. }));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// The most bytes of text, counting every file read and every definition put in. 64 MiB by
    /// default.
    pub bytes: usize,
    /// The deepest nesting of includes, and of definitions within definitions. 32 by default.
    pub depth: u8,
    /// The most regions. 1,048,576 by default.
    pub regions: usize,
    /// The most names defined with `#define`. 65,536 by default.
    pub variables: usize,
    /// The number of stereo outputs `output` can name. A higher number is brought down to the last
    /// one. 32 by default.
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
