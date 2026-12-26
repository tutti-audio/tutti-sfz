//! With `std` and no `decode-*` feature the streaming API is there and every file is refused, as
//! a whole load refuses it.

#![cfg(all(
    feature = "std",
    not(any(
        feature = "decode-wav",
        feature = "decode-aiff",
        feature = "decode-flac",
        feature = "decode-vorbis",
        feature = "decode-mp3"
    ))
))]

use std::io::Cursor;

use tutti_sfz::{
    BankLoader, SampleFile, SampleFileError, SampleSource, SkipReason, StreamSettings,
};
use tutti_sfz_file::{Limits, NoIncludes, Text};

const WAV: &[u8] = b"RIFF\x04\0\0\0WAVE";

#[derive(Clone)]
struct OneFile;

impl SampleSource for OneFile {
    type Reader<'a> = Cursor<&'static [u8]>;
    type Error = std::io::Error;

    fn open(&self, _: &Text) -> Result<Self::Reader<'_>, Self::Error> {
        Ok(Cursor::new(WAV))
    }
}

fn refusal(file: &[u8]) -> SkipReason {
    match SampleFile::open(Cursor::new(file)) {
        Err(SampleFileError::Refused(reason)) => reason,
        other => panic!("{other:?}"),
    }
}

/// The reason is the one of the format: a known one is disabled, another is unknown.
#[test]
fn a_file_is_refused_for_what_it_is() {
    for file in [WAV, b"FORM\0\0\0\x04AIFF", b"fLaC", b"ID3\x04"] {
        assert_eq!(refusal(file), SkipReason::CodecDisabled, "{file:?}");
    }
    for file in [&b"what is this"[..], b"", b"OggS"] {
        assert_eq!(refusal(file), SkipReason::UnknownFormat, "{file:?}");
    }
}

/// A streamed load of a file leaves its region out as a whole load does.
#[test]
fn a_streamed_load_skips_as_a_whole_one_does() {
    let text = b"<region> sample=a.wav";
    let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default()).unwrap();
    for streamed in [false, true] {
        let mut loader = BankLoader::new(sfz.clone(), OneFile);
        if streamed {
            loader = loader.streamed(StreamSettings::default());
        }
        while loader.step().unwrap().is_continue() {}
        let bank = loader.into_parts().0.unwrap();
        let skipped: Vec<_> = bank.skipped().iter().map(|s| s.reason).collect();
        assert_eq!(skipped, [SkipReason::CodecDisabled], "streamed {streamed}");
    }
}
