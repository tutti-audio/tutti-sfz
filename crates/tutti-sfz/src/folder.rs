//! [`Folder`]: an instrument's files on disk.

use alloc::vec::Vec;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Component, Path, PathBuf};

use tutti_sfz_file::{Resolver, Text};

use crate::SampleSource;

/// The folder an `.sfz` file is in: it gives the parser the text of each `#include` and a
/// [`Bank`](crate::Bank) its recordings.
///
/// Read the main `.sfz` file yourself, then pass the same `Folder` to
/// [`parse`](tutti_sfz_file::parse) and to the bank, as in the example.
///
/// # Which file a name stands for
///
/// Every name starts at this folder, that of the main file, also one written in an included file.
/// A name is joined to the folder as [`Path::join`] does it, so `..` leads out of the folder and an
/// absolute name is taken as it is. **An SFZ file from a stranger can therefore name any file the
/// program may read.** Only a regular file is opened, not a folder, a device or a named pipe. That
/// is checked first and the file opened after, so it does not guard against someone who changes the
/// files in between.
///
/// SFZ instruments are often made on systems that ignore case, so a name may differ from the
/// file's. This is the rule of this crate, which SFZ does not state:
///
/// - A file or folder spelled exactly as the name has it is taken, at every part of the path.
/// - Where there is none, the one that differs only in case is taken: by Unicode's lowercase for a
///   name that is UTF-8, and by ASCII's otherwise. Unicode's normalization forms are not matched.
/// - Where two or more differ only in case and none is exact, it is
///   [`FolderError::Ambiguous`].
///
/// SFZ states no text encoding. On Unix the bytes of a name are the bytes of the path. Elsewhere a
/// name that is not UTF-8 is [`FolderError::NotUnicode`].
///
/// # Examples
///
/// Open `piano.sfz`, with the `decode-*` feature of its recordings' format on:
///
/// ```no_run
/// use tutti_sfz::tutti_sfz_file::{self, Limits};
/// use tutti_sfz::{Bank, Folder};
///
/// let mut folder = Folder::new("instruments/piano");
/// let text = std::fs::read(folder.path().join("piano.sfz"))?;
/// let sfz = tutti_sfz_file::parse(&text, &mut folder, &Limits::default())?;
/// let bank = Bank::new(&sfz, &mut folder)?;
/// // A region whose recording could not be had or decoded is listed here.
/// assert!(bank.skipped().is_empty(), "{:?}", bank.skipped());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct Folder {
    path: PathBuf,
}

/// Why a [`Folder`] does not give a file.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum FolderError {
    /// The name is not UTF-8, and a path of this system cannot hold its bytes. Not on Unix.
    #[error("the name {name} is not text a path can hold")]
    NotUnicode {
        /// The name, as the instrument's text has it.
        name: Text,
    },
    /// No file or folder is spelled as the name has it, and two or more differ from it only in
    /// case.
    #[error("{} and {} differ only in case", first.display(), second.display())]
    Ambiguous {
        /// The first of them by name.
        first: PathBuf,
        /// The second of them by name.
        second: PathBuf,
    },
    /// The name is of something that is not a regular file, such as a folder or a device.
    #[error("{} is not a regular file", path.display())]
    NotAFile {
        /// What the name is of.
        path: PathBuf,
    },
    /// The file system refused: there is no such file, or it, or a folder on the way to it, may not
    /// be read.
    #[error("{} could not be read", path.display())]
    Io {
        /// The file, or the folder that could not be listed.
        path: PathBuf,
        /// What the file system said.
        #[source]
        source: io::Error,
    },
}

impl Folder {
    /// Returns the folder at `path`, the one the main `.sfz` file is in. Nothing is read, so a
    /// folder that is not there is an error of the first file asked for.
    ///
    /// See [`Folder`] for an example.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// Returns the folder's path.
    ///
    /// See [`Folder`] for an example.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Opens the regular file `name` stands for, and returns it with its path.
    fn file(&self, name: &[u8]) -> Result<(File, PathBuf), FolderError> {
        let name = Path::new(os_str(name)?);
        let mut path = self.path.join(name);
        // What is spelled exactly needs no folder listed.
        let found = match fs::metadata(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                path = self.matching_case(name, error)?;
                fs::metadata(&path)
            }
            found => found,
        };
        let failed = |path: PathBuf| |source| FolderError::Io { path, source };
        // Asked before the file is opened: opening a named pipe waits for a writer.
        if !found.map_err(failed(path.clone()))?.is_file() {
            return Err(FolderError::NotAFile { path });
        }
        let file = File::open(&path).map_err(failed(path.clone()))?;
        Ok((file, path))
    }

    /// The path of `name` read a part at a time, each part that is not there as spelled replaced by
    /// the one that differs only in case. `missing` is what to report where there is none.
    fn matching_case(&self, name: &Path, missing: io::Error) -> Result<PathBuf, FolderError> {
        let mut path = self.path.clone();
        for component in name.components() {
            let Component::Normal(part) = component else {
                // A root or a prefix replaces the folder, and `..` is the file system's to follow.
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
                            return Err(FolderError::Io {
                                path: self.path.join(name),
                                source: missing,
                            });
                        }
                    }
                }
                Err(source) => {
                    return Err(FolderError::Io {
                        path: exact,
                        source,
                    });
                }
            }
        }
        Ok(path)
    }
}

/// The name of the one entry of `folder` that differs from `name` only in case, `None` where there
/// is none.
fn only_entry(folder: &Path, name: &OsStr) -> Result<Option<OsString>, FolderError> {
    let listed = if folder.as_os_str().is_empty() {
        Path::new(".")
    } else {
        folder
    };
    let failed = |source| FolderError::Io {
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
        (Some(first), Some(second)) => Err(FolderError::Ambiguous {
            first: folder.join(first),
            second: folder.join(second),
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
fn os_str(name: &[u8]) -> Result<&OsStr, FolderError> {
    Ok(std::os::unix::ffi::OsStrExt::from_bytes(name))
}

#[cfg(not(unix))]
fn os_str(name: &[u8]) -> Result<&OsStr, FolderError> {
    match core::str::from_utf8(name) {
        Ok(name) => Ok(name.as_ref()),
        Err(_) => Err(FolderError::NotUnicode { name: name.into() }),
    }
}

impl SampleSource for Folder {
    type Reader<'a> = File;
    type Error = FolderError;

    fn open(&self, path: &Text) -> Result<File, FolderError> {
        self.file(path.as_bytes()).map(|(file, _)| file)
    }
}

impl Resolver for Folder {
    type Error = FolderError;

    fn include(&mut self, path: &[u8], limit: usize) -> Result<Vec<u8>, FolderError> {
        let (file, path) = self.file(path)?;
        let mut text = Vec::new();
        // One byte past the limit says that the text is too long.
        file.take((limit as u64).saturating_add(1))
            .read_to_end(&mut text)
            .map_err(|source| FolderError::Io { path, source })?;
        Ok(text)
    }
}
