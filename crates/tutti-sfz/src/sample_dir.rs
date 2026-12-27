//! [`SampleDir`]: an instrument's files on disk.

use alloc::vec::Vec;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Component, Path, PathBuf};

use tutti_sfz_file::{Limits, ParseError, Resolver, Text};

use crate::{Bank, BankError, BankLoader, SampleSource};

/// The directory an `.sfz` file is in: it gives the parser the text of each `#include` and a
/// [`Bank`] its recordings.
///
/// [`Bank::open`] opens an instrument in one call and makes this for you. Use it yourself where you
/// read the text on your own, such as with other [`Limits`]: pass the same value to
/// [`parse`](tutti_sfz_file::parse) and to the bank, as in the example.
///
/// # Which file a name stands for
///
/// Every name starts at this directory, that of the main file, also one written in an included
/// file. A name is joined to the directory as [`Path::join`] does it, so `..` leads out of the
/// directory and an absolute name is taken as it is. **An SFZ file from a stranger can therefore
/// name any file the program may read.** Only a regular file is opened, not a directory, a device
/// or a named pipe. That is checked first and the file opened after, so it does not guard against
/// someone who changes the files in between.
///
/// SFZ instruments are often made on systems that ignore case, so a name may differ from the
/// file's. This is the rule of this crate, which SFZ does not state:
///
/// - A file or directory spelled exactly as the name has it is taken, at every part of the path.
/// - Where there is none, the one that differs only in case is taken: by Unicode's lowercase for a
///   name that is UTF-8, and by ASCII's otherwise. Unicode's normalization forms are not matched.
/// - Where two or more differ only in case and none is exact, it is
///   [`SampleDirError::Ambiguous`].
///
/// SFZ states no text encoding. On Unix the bytes of a name are the bytes of the path. Elsewhere a
/// name that is not UTF-8 is [`SampleDirError::NotUnicode`].
///
/// # Examples
///
/// Read `piano.sfz` with a lower limit on its regions, as for an instrument from a stranger:
///
/// ```no_run
/// use tutti_sfz::tutti_sfz_file::{self, Limits};
/// use tutti_sfz::{Bank, SampleDir};
///
/// let mut dir = SampleDir::new("instruments/piano");
/// let text = std::fs::read(dir.path().join("piano.sfz"))?;
/// let mut limits = Limits::default();
/// limits.regions = 10_000;
/// let sfz = tutti_sfz_file::parse(&text, &mut dir, &limits)?;
/// let bank = Bank::new(&sfz, &mut dir)?;
/// // A region whose recording could not be had or decoded is listed here.
/// assert!(bank.skipped().is_empty(), "{:?}", bank.skipped());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct SampleDir {
    path: PathBuf,
}

/// Why a [`SampleDir`] does not give a file.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SampleDirError {
    /// The name is not UTF-8, and a path of this system cannot hold its bytes. Not on Unix.
    #[error("the name {name} is not text a path can hold")]
    NotUnicode {
        /// The name, as the instrument's text has it.
        name: Text,
    },
    /// No file or directory is spelled as the name has it, and two or more differ from it only in
    /// case.
    #[error("{} and {} differ only in case", first.display(), second.display())]
    Ambiguous {
        /// The first of them by name.
        first: PathBuf,
        /// The second of them by name.
        second: PathBuf,
    },
    /// The name is of something that is not a regular file, such as a directory or a device.
    #[error("{} is not a regular file", path.display())]
    NotAFile {
        /// What the name is of.
        path: PathBuf,
    },
    /// The file system refused: there is no such file, or it, or a directory on the way to it, may
    /// not be read.
    #[error("{} could not be read", path.display())]
    Io {
        /// The file, or the directory that could not be listed.
        path: PathBuf,
        /// What the file system said.
        #[source]
        source: io::Error,
    },
}

/// Why [`Bank::open`] or [`BankLoader::open`] gives no instrument.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OpenError {
    /// The `.sfz` file could not be read.
    #[error("{} could not be read", path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// What the file system said.
        #[source]
        source: io::Error,
    },
    /// Its text, or that of a file it includes, is not an instrument.
    #[error("the instrument's text could not be parsed")]
    Parse(#[from] ParseError<SampleDirError>),
    /// The bank could not be made. [`BankLoader::open`] does not return it, since it makes none.
    #[error("the instrument's bank could not be made")]
    Bank(#[from] BankError),
}

impl Bank {
    /// Opens the instrument whose `.sfz` file is at `path`, with its recordings.
    ///
    /// The names in the file start at its directory, as [`SampleDir`] says. **An instrument from a
    /// stranger can name any file the program may read.** Turn on the `decode-*` feature of the
    /// recordings' format.
    ///
    /// It reads the whole instrument before it returns. To show progress or to stream, use
    /// [`BankLoader::open`]. To read the text with other [`Limits`] than the default ones, use
    /// [`SampleDir`].
    ///
    /// # Errors
    ///
    /// Returns an [`OpenError`] if the file cannot be read, its text cannot be parsed, or no bank
    /// can be made of it. A recording that cannot be read or decoded is no error: its regions are
    /// [skipped](Self::skipped).
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_sfz::Bank;
    ///
    /// let bank = Bank::open("instruments/piano/piano.sfz")?;
    /// // A region whose recording could not be read or decoded is listed here.
    /// assert!(bank.skipped().is_empty(), "{:?}", bank.skipped());
    /// # Ok::<(), tutti_sfz::OpenError>(())
    /// ```
    pub fn open(path: impl AsRef<Path>) -> Result<Self, OpenError> {
        Ok(BankLoader::open(path)?.run()?)
    }
}

impl BankLoader<SampleDir> {
    /// Reads the `.sfz` file at `path`, and creates a loader of its bank with the recordings of the
    /// file's directory.
    ///
    /// The text is read now, with the default [`Limits`], and no recording yet. See [`Bank::open`]
    /// for which files an instrument can name.
    ///
    /// # Errors
    ///
    /// Returns an [`OpenError`] if the file cannot be read or its text cannot be parsed.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_sfz::BankLoader;
    ///
    /// let mut loader = BankLoader::open("instruments/piano/piano.sfz")?;
    /// while loader.step()?.is_continue() {
    ///     println!("{} of {}", loader.files_read(), loader.files());
    /// }
    /// let bank = loader.run()?;
    /// # Ok::<(), tutti_sfz::OpenError>(())
    /// ```
    pub fn open(path: impl AsRef<Path>) -> Result<Self, OpenError> {
        let path = path.as_ref();
        let text = fs::read(path).map_err(|source| OpenError::Read {
            path: path.into(),
            source,
        })?;
        let mut dir = SampleDir::new(path.parent().unwrap_or(path));
        let sfz = tutti_sfz_file::parse(&text, &mut dir, &Limits::default())?;
        Ok(Self::new(sfz, dir))
    }
}

impl SampleDir {
    /// Returns the directory at `path`, the one the main `.sfz` file is in. Nothing is read, so a
    /// directory that is not there is an error of the first file asked for.
    ///
    /// See [`SampleDir`] for an example.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Returns the directory's path.
    ///
    /// See [`SampleDir`] for an example.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Opens the regular file `name` stands for, and returns it with its path.
    fn file(&self, name: &[u8]) -> Result<(File, PathBuf), SampleDirError> {
        let name = Path::new(os_str(name)?);
        let mut path = self.path.join(name);
        // What is spelled exactly needs no directory listed.
        let found = match fs::metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                path = self.matching_case(name, error)?;
                fs::metadata(&path)
            }
            found => found,
        };
        let failed = |path: PathBuf| |source| SampleDirError::Io { path, source };
        // Asked before the file is opened: opening a named pipe waits for a writer.
        if !found.map_err(failed(path.clone()))?.is_file() {
            return Err(SampleDirError::NotAFile { path });
        }
        let file = File::open(&path).map_err(failed(path.clone()))?;
        Ok((file, path))
    }

    /// The path of `name` read a part at a time, each part that is not there as spelled replaced by
    /// the one that differs only in case. `missing` is what to report where there is none.
    fn matching_case(&self, name: &Path, missing: io::Error) -> Result<PathBuf, SampleDirError> {
        let mut path = self.path.clone();
        for component in name.components() {
            let Component::Normal(part) = component else {
                // A root or a prefix replaces the directory, and the file system follows `..`.
                if component != Component::CurDir {
                    path.push(component);
                }
                continue;
            };
            let exact = path.join(part);
            match fs::symlink_metadata(&exact) {
                Ok(_) => path = exact,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    match only_entry(&path, part)? {
                        Some(entry) => path.push(entry),
                        None => {
                            return Err(SampleDirError::Io {
                                path: self.path.join(name),
                                source: missing,
                            });
                        }
                    }
                }
                Err(source) => {
                    return Err(SampleDirError::Io {
                        path: exact,
                        source,
                    });
                }
            }
        }
        Ok(path)
    }
}

/// The name of the one entry of `dir` that differs from `name` only in case, `None` where there
/// is none.
fn only_entry(dir: &Path, name: &OsStr) -> Result<Option<OsString>, SampleDirError> {
    let listed = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let failed = |source| SampleDirError::Io {
        path: listed.into(),
        source,
    };
    let mut matching = Vec::new();
    for entry in fs::read_dir(listed).map_err(failed)? {
        let entry = entry.map_err(failed)?.file_name();
        if is_same_but_for_case(&entry, name) {
            matching.push(entry);
        }
    }
    // A listing has no order of its own.
    matching.sort_unstable();
    let mut matching = matching.into_iter();
    match (matching.next(), matching.next()) {
        (Some(first), Some(second)) => Err(SampleDirError::Ambiguous {
            first: dir.join(first),
            second: dir.join(second),
        }),
        (first, _) => Ok(first),
    }
}

fn is_same_but_for_case(one: &OsStr, other: &OsStr) -> bool {
    match (one.to_str(), other.to_str()) {
        (Some(one), Some(other)) => one
            .chars()
            .flat_map(char::to_lowercase)
            .eq(other.chars().flat_map(char::to_lowercase)),
        _ => one.eq_ignore_ascii_case(other),
    }
}

#[cfg(unix)]
fn os_str(name: &[u8]) -> Result<&OsStr, SampleDirError> {
    Ok(std::os::unix::ffi::OsStrExt::from_bytes(name))
}

#[cfg(not(unix))]
fn os_str(name: &[u8]) -> Result<&OsStr, SampleDirError> {
    match core::str::from_utf8(name) {
        Ok(name) => Ok(name.as_ref()),
        Err(_) => Err(SampleDirError::NotUnicode { name: name.into() }),
    }
}

impl SampleSource for SampleDir {
    type Reader<'a> = File;
    type Error = SampleDirError;

    fn open(&self, path: &Text) -> Result<File, SampleDirError> {
        self.file(path.as_bytes()).map(|(file, _)| file)
    }
}

impl Resolver for SampleDir {
    type Error = SampleDirError;

    fn include(&mut self, path: &[u8], limit: usize) -> Result<Vec<u8>, SampleDirError> {
        let (file, path) = self.file(path)?;
        let mut text = Vec::new();
        // One byte past the limit says that the text is too long.
        file.take((limit as u64).saturating_add(1))
            .read_to_end(&mut text)
            .map_err(|source| SampleDirError::Io { path, source })?;
        Ok(text)
    }
}
