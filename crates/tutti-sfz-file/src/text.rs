use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::string::String;
use core::fmt;

/// A name, a path or a label from an SFZ file, as its bytes.
///
/// SFZ states no text encoding, so a name may not be UTF-8. Showing a `Text` with `{}` writes
/// printable ASCII and valid UTF-8 as they are and escapes everything else.
///
/// # Examples
///
/// ```
/// use tutti_sfz_file::Text;
///
/// let name = Text::from("Grand Piano");
/// assert_eq!(name.to_str(), Ok("Grand Piano"));
///
/// // A byte that is not UTF-8 is kept, and shown escaped.
/// let latin = Text::from(&b"caf\xe9"[..]);
/// assert_eq!(latin.to_string(), "caf\\xe9");
/// assert!(latin.to_str().is_err());
/// assert_eq!(latin.as_bytes().len(), 4);
/// ```
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Text(Box<[u8]>);

impl Text {
    /// Returns the bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Returns the text as a `str`.
    ///
    /// # Errors
    ///
    /// Returns an error if the bytes are not UTF-8. See [`Text`] for an example.
    pub fn to_str(&self) -> Result<&str, core::str::Utf8Error> {
        core::str::from_utf8(&self.0)
    }

    /// Returns the text, with each sequence that is not UTF-8 replaced by `U+FFFD`.
    pub fn to_string_lossy(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.0)
    }

    /// Returns `true` if there are no bytes.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<&[u8]> for Text {
    fn from(bytes: &[u8]) -> Self {
        Self(bytes.into())
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Self(text.as_bytes().into())
    }
}

impl AsRef<[u8]> for Text {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for chunk in self.0.utf8_chunks() {
            for c in chunk.valid().chars() {
                if c.is_control() {
                    write!(f, "{}", c.escape_default())?;
                } else {
                    write!(f, "{c}")?;
                }
            }
            for byte in chunk.invalid() {
                write!(f, "\\x{byte:02x}")?;
            }
        }
        Ok(())
    }
}

impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\"{self}\"")
    }
}
