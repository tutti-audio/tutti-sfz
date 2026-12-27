//! Helpers for tests: include trees and embedded sample data are built in code.

use tutti_sfz_file::Resolver;

/// A resolver over the files a test gives it, by path.
#[derive(Debug, Default)]
pub struct Files<'a>(pub &'a [(&'a str, &'a str)]);

/// A path the test gave no file.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("no file {0:?}")]
pub struct NoFile(pub String);

impl Resolver for Files<'_> {
    type Error = NoFile;

    fn include(&mut self, path: &[u8], _limit: usize) -> Result<Vec<u8>, NoFile> {
        self.0
            .iter()
            .find(|(name, _)| name.as_bytes() == path)
            .map(|(_, text)| text.as_bytes().to_vec())
            .ok_or_else(|| NoFile(String::from_utf8_lossy(path).into_owned()))
    }
}

/// `bytes` in the encoding of a `<sample>`'s data, with its end marker (`headers/sample`, the
/// encoding), and a line break after every `width` bytes.
pub fn encode_data(bytes: &[u8], width: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && i % width == 0 {
            out.extend_from_slice(b"\r\n");
        }
        let coded = b.wrapping_add(0x2A);
        if matches!(coded, b'=' | 0 | b'\t' | b'\n' | b'\r' | b'$') {
            out.extend_from_slice(&[b'=', b.wrapping_add(0x40)]);
        } else {
            out.push(coded);
        }
    }
    out.push(b'$');
    out
}
