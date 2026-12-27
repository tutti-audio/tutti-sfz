//! [`SampleDir`]: which file of a directory on disk a name stands for.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use tutti_sfz::{Bank, BankLoader, OpenError, SampleDir, SampleDirError, SampleSource};
use tutti_sfz_file::{ParseError, Resolver, Text};

use crate::wav;

/// A new directory of a test's own, removed with what is in it.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "tutti-sfz-directory-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        // Left by an earlier process of the same number.
        let _ = fs::remove_dir_all(&path);
        fs::create_dir(&path).expect("a new directory");
        Self(path)
    }

    fn write(&self, name: impl AsRef<Path>, bytes: &[u8]) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().expect("a parent")).expect("directories");
        fs::write(path, bytes).expect("a file");
    }

    fn dir(&self) -> SampleDir {
        SampleDir::new(&self.0)
    }

    /// Whether the two names are two files here, which a system that ignores case makes one.
    fn holds_both(&self, one: &str, other: &str) -> bool {
        self.write(one, b"one");
        self.write(other, b"other");
        fs::read(self.0.join(one)).expect("a file") == b"one"
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn read(dir: &SampleDir, name: &str) -> Result<Vec<u8>, SampleDirError> {
    let mut bytes = Vec::new();
    let mut file = dir.open(&Text::from(name))?;
    file.read_to_end(&mut bytes).expect("a read");
    Ok(bytes)
}

/// An instrument in its directory: recordings beside it through `default_path` and `..`, includes
/// that start at the main file's directory also from an included file, and names spelled in another
/// case.
#[test]
fn an_instrument_is_read_from_its_directory() {
    let disk = Scratch::new();
    let tone = wav(&[&[0.5, -0.5]], None, None);
    disk.write("Samples/Low.wav", &tone);
    disk.write("Samples/High.WAV", &tone);
    disk.write(
        "sfz/piano.sfz",
        b"<control> default_path=..\\samples\\ #include \"Parts\\keys.sfz\"",
    );
    disk.write(
        "sfz/parts/keys.sfz",
        b"#include \"parts/high.sfz\"\n<region> sample=low.wav",
    );
    disk.write("sfz/parts/high.sfz", b"<region> sample=high.wav");

    let path = disk.0.join("sfz/piano.sfz");
    let bank = Bank::open(&path).expect("a bank");
    assert_eq!((bank.len(), bank.skipped()), (2, &[][..]));

    // A step at a time, with the count of recordings known before the first is read.
    let mut loader = BankLoader::open(&path).expect("a loader");
    assert_eq!((loader.files(), loader.files_read()), (2, 0));
    while loader.step().expect("a step").is_continue() {}
    assert_eq!(loader.files_read(), 2);
}

#[test]
fn an_instrument_that_cannot_be_opened_says_which_file_and_why() {
    let disk = Scratch::new();
    let missing = disk.0.join("piano.sfz");
    let error = Bank::open(&missing).expect_err("no such file");
    assert!(
        matches!(&error, OpenError::Read { path, source }
            if *path == missing && source.kind() == io::ErrorKind::NotFound),
        "{error:?}"
    );

    disk.write("piano.sfz", b"#include \"keys.sfz\"");
    let error = Bank::open(&missing).expect_err("no such include");
    let OpenError::Parse(ParseError::Include { error, .. }) = error else {
        panic!("{error:?}");
    };
    assert!(
        matches!(&error, SampleDirError::Io { path, source }
            if *path == disk.0.join("keys.sfz") && source.kind() == io::ErrorKind::NotFound),
        "{error:?}"
    );
}

#[test]
fn a_name_in_another_case_finds_the_one_file() {
    let disk = Scratch::new();
    disk.write("Kit/Snare.wav", b"snare");
    disk.write("Kit/Ärger.wav", b"umlaut");
    let dir = disk.dir();
    assert_eq!(read(&dir, "kit/SNARE.WAV").expect("found"), b"snare");
    assert_eq!(read(&dir, "Kit/ärger.wav").expect("found"), b"umlaut");
    let missing = read(&dir, "kit/tom.wav").expect_err("no such file");
    let SampleDirError::Io { path, source } = missing else {
        panic!("{missing:?}");
    };
    assert_eq!(source.kind(), io::ErrorKind::NotFound);
    assert_eq!(path, disk.0.join("kit/tom.wav"));
}

/// The exact name wins at every part of the path, and without one two names that differ only in
/// case are an error that gives both.
#[test]
fn an_exact_name_wins_and_two_others_are_ambiguous() {
    let disk = Scratch::new();
    if !disk.holds_both("Kit/a.wav", "Kit/A.wav") {
        // This system ignores case, so it cannot have two such names.
        return;
    }
    disk.write("Kit/b.wav", b"one");
    disk.write("KIT/c.wav", b"other");
    let dir = disk.dir();
    assert_eq!(read(&dir, "Kit/a.wav").expect("exact"), b"one");
    assert_eq!(read(&dir, "Kit/A.wav").expect("exact"), b"other");
    // `Kit` is exact, so `KIT` does not count.
    assert_eq!(read(&dir, "Kit/B.WAV").expect("one in Kit"), b"one");

    let file = read(&dir, "Kit/A.WAV").expect_err("two files");
    assert!(
        matches!(&file, SampleDirError::Ambiguous { first, second }
            if *first == disk.0.join("Kit/A.wav") && *second == disk.0.join("Kit/a.wav")),
        "{file:?}"
    );
    let on_the_way = read(&dir, "kit/b.wav").expect_err("two directories");
    assert!(
        matches!(&on_the_way, SampleDirError::Ambiguous { first, second }
            if *first == disk.0.join("KIT") && *second == disk.0.join("Kit")),
        "{on_the_way:?}"
    );
}

#[test]
fn dot_dot_leads_out_of_the_directory_and_an_absolute_name_is_taken_as_it_is() {
    let disk = Scratch::new();
    disk.write("outside/Tone.wav", b"tone");
    disk.write("sfz/piano.sfz", b"");
    let dir = SampleDir::new(disk.0.join("sfz"));
    assert_eq!(read(&dir, "../outside/Tone.wav").expect("exact"), b"tone");
    assert_eq!(
        read(&dir, "../Outside/tone.wav").expect("in any case"),
        b"tone"
    );
    let absolute = disk.0.join("outside/tone.WAV");
    let absolute = absolute.to_str().expect("a UTF-8 temporary directory");
    assert_eq!(read(&dir, absolute).expect("absolute"), b"tone");
}

/// The bare file name of the main file gives the empty path for its directory.
#[test]
fn an_empty_path_is_the_current_directory() {
    let manifest = read(&SampleDir::new(""), "CARGO.TOML").expect("this crate's manifest");
    assert!(manifest.starts_with(b"[package]"));
}

#[test]
fn what_is_not_a_regular_file_is_not_opened() {
    let disk = Scratch::new();
    disk.write("Kit/a.wav", b"a");
    let mut dir = disk.dir();
    let error = read(&dir, "kit").expect_err("a directory");
    assert!(
        matches!(error, SampleDirError::NotAFile { .. }),
        "{error:?}"
    );
    #[cfg(unix)]
    {
        let error = dir.include(b"/dev/zero", 8).expect_err("a device");
        assert!(
            matches!(error, SampleDirError::NotAFile { .. }),
            "{error:?}"
        );
    }
}

#[test]
fn an_include_is_read_to_one_byte_past_the_limit() {
    let disk = Scratch::new();
    disk.write("long.sfz", &[b' '; 1000]);
    let mut dir = disk.dir();
    assert_eq!(dir.include(b"long.sfz", 10).expect("read").len(), 11);
    assert_eq!(dir.include(b"long.sfz", 2000).expect("read").len(), 1000);
}

/// A directory that may be entered and not listed: its files are found as spelled. For any other
/// name the error is the listing's, since whether a file differs only in case is not known.
#[cfg(unix)]
#[test]
fn a_directory_that_cannot_be_listed_says_so() {
    use std::os::unix::fs::PermissionsExt;

    let disk = Scratch::new();
    disk.write("closed/a.wav", b"a");
    let closed = disk.0.join("closed");
    let mode = |bits| fs::set_permissions(&closed, fs::Permissions::from_mode(bits));
    mode(0o111).expect("permissions");
    // Whoever runs as root lists it all the same.
    if fs::read_dir(&closed).is_err() {
        let dir = disk.dir();
        let exact = read(&dir, "closed/a.wav");
        let other = read(&dir, "closed/b.wav");
        mode(0o755).expect("permissions");
        assert_eq!(exact.expect("as spelled"), b"a");
        let error = other.expect_err("no listing");
        assert!(
            matches!(&error, SampleDirError::Io { path, source }
                if *path == closed && source.kind() == io::ErrorKind::PermissionDenied),
            "{error:?}"
        );
    } else {
        mode(0o755).expect("permissions");
    }
}

/// A name's bytes are the path's, whether or not they are UTF-8.
#[cfg(target_os = "linux")]
#[test]
fn a_name_that_is_not_utf8_is_found_by_its_bytes() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let disk = Scratch::new();
    disk.write(OsStr::from_bytes(b"caf\xe9.wav"), b"latin");
    let dir = disk.dir();
    for name in [&b"caf\xe9.wav"[..], b"CAF\xe9.WAV"] {
        let mut bytes = Vec::new();
        let mut file = dir.open(&Text::from(name)).expect("found");
        file.read_to_end(&mut bytes).expect("a read");
        assert_eq!(bytes, b"latin");
    }
}

/// A streamed bank keeps its source and reads from it on other threads.
#[test]
fn a_directory_can_be_the_source_of_a_streamed_load() {
    fn streams<S>()
    where
        S: Clone + Send + Sync + 'static + for<'a> SampleSource<Reader<'a> = fs::File>,
        S::Error: Send + Sync + 'static,
    {
    }
    streams::<SampleDir>();
}
