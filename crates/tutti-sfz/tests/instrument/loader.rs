//! A bank loaded a file at a time is the bank loaded in one call, and a step reads one file.

use std::cell::RefCell;
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::sync::Arc;

use tutti_dsp_synthesis::Wavetable;
use tutti_sfz::{Bank, BankLoader, SampleSource, SkipReason, SliceReader};
use tutti_sfz_file::{RegionIndex, Text};

use crate::{Disk, NoSample, Rig, parse, ramp, wav};

/// Regions that share files, name a missing one and a broken one between good ones, play a
/// generator, and read a file as a wave with a table and without.
const TEXT: &str = "<region> sample=a.wav key=60
<region> sample=*sine key=61
<region> sample=a.wav key=62
<region> sample=cycle.wav oscillator=on key=63
<region> sample=missing.wav key=64
<region> sample=broken.wav key=65
<region> sample=a.wav oscillator=on key=66
<region> sample=b.wav key=67";

/// What was asked of a source.
#[derive(Debug, Clone, PartialEq)]
enum Asked {
    Sample(String),
    Wavetable(String),
}

/// A disk that writes down what is asked of it.
#[derive(Debug, Default)]
struct Watched {
    disk: Disk,
    asked: RefCell<Vec<Asked>>,
}

impl SampleSource for Watched {
    type Reader<'a>
        = SliceReader<'a>
    where
        Self: 'a;
    type Error = NoSample;

    fn open(&self, path: &Text) -> Result<SliceReader<'_>, NoSample> {
        let name = String::from_utf8_lossy(path.as_bytes()).into_owned();
        self.asked.borrow_mut().push(Asked::Sample(name));
        self.disk.open(path)
    }

    fn wavetable(&mut self, path: &Text, cycle: &[f32]) -> Option<Arc<Wavetable<f32>>> {
        let name = String::from_utf8_lossy(path.as_bytes()).into_owned();
        self.asked.get_mut().push(Asked::Wavetable(name));
        self.disk.wavetable(path, cycle)
    }
}

fn disk() -> Disk {
    let file = |frames: usize| wav(&[&ramp(frames)], None, None);
    Disk(vec![
        ("a.wav".into(), file(200)),
        ("b.wav".into(), file(300)),
        ("cycle.wav".into(), file(64)),
        ("broken.wav".into(), b"RIFF no more".to_vec()),
    ])
}

fn watched() -> Watched {
    Watched {
        disk: disk(),
        asked: RefCell::new(Vec::new()),
    }
}

fn samples_asked(source: &Watched) -> usize {
    source
        .asked
        .borrow()
        .iter()
        .filter(|asked| matches!(asked, Asked::Sample(_)))
        .count()
}

fn stepped(text: &str) -> (Bank, Watched) {
    let mut loader = BankLoader::new(parse(text), watched());
    while loader.step().unwrap().is_continue() {}
    let (bank, _, source) = loader.into_parts();
    (bank.expect("a loaded bank"), source)
}

/// What a bank says of itself, and what each of its keys sounds.
fn heard(bank: Bank) -> (Vec<(RegionIndex, SkipReason)>, usize, Vec<Vec<f32>>) {
    let skipped = bank
        .skipped()
        .iter()
        .map(|s| (s.region, s.reason))
        .collect();
    let len = bank.len();
    let mut rig = Rig::flat("<region> sample=*silence", Disk::default());
    rig.selector = tutti_sfz::Selector::new(&bank, 1);
    rig.sinc = tutti_sfz::SincTables::new(&bank).unwrap();
    rig.bank = bank;
    let sounds = (60..=67)
        .map(|k| {
            let on = rig.on(k);
            if on.is_empty() {
                return Vec::new();
            }
            let mut voice = rig.voice(&on);
            rig.render(&mut voice, 256)
        })
        .collect();
    (skipped, len, sounds)
}

#[test]
fn stepping_gives_the_bank_that_one_call_gives() {
    let mut source = watched();
    let at_once = Bank::new(&parse(TEXT), &mut source).unwrap();
    let (by_steps, stepping) = stepped(TEXT);
    let runner = BankLoader::new(parse(TEXT), watched()).run().unwrap();

    assert_eq!(stepping.asked, source.asked);
    let expected = heard(at_once);
    assert_eq!(expected.0.len(), 3, "{:?}", expected.0);
    assert!(expected.2.iter().any(|s| s.iter().any(|&x| x != 0.0)));
    assert_eq!(heard(by_steps), expected);
    assert_eq!(heard(runner), expected);
}

#[test]
fn a_step_reads_at_most_one_file_and_counts_it() {
    let mut loader = BankLoader::new(parse(TEXT), watched());
    assert_eq!((loader.files_read(), loader.files()), (0, 5));
    let mut counts = Vec::new();
    loop {
        let done = loader.step().unwrap().is_break();
        counts.push(loader.files_read());
        if done {
            break;
        }
    }
    assert_eq!(counts, [1, 2, 3, 4, 4, 5]);
    // A finished loader stays finished and asks nothing more.
    assert!(loader.step().unwrap().is_break());
    let (bank, _, source) = loader.into_parts();
    assert!(bank.is_some());
    assert_eq!(samples_asked(&source), 5);
}

#[test]
fn each_step_asks_for_one_file() {
    // The source is lent through a type that counts, so that it can be read between steps.
    struct Counted<'a>(&'a std::cell::Cell<usize>);

    impl SampleSource for Counted<'_> {
        type Reader<'f>
            = SliceReader<'f>
        where
            Self: 'f;
        type Error = NoSample;

        fn open(&self, _: &Text) -> Result<SliceReader<'_>, NoSample> {
            self.0.set(self.0.get() + 1);
            Err(NoSample)
        }
    }

    let asked = std::cell::Cell::new(0);
    let mut loader = BankLoader::new(parse(TEXT), Counted(&asked));
    let mut before = 0;
    loop {
        let done = loader.step().unwrap().is_break();
        assert_eq!(asked.get(), before + 1);
        before = asked.get();
        if done {
            break;
        }
    }
    assert_eq!(before, 5);
}

/// A file that fails in the middle stops no step: its region is skipped and the rest load.
#[test]
fn a_file_that_fails_midway_is_skipped_and_the_load_goes_on() {
    let text = "<region> sample=a.wav <region> sample=missing.wav <region> sample=b.wav";
    let (bank, source) = stepped(text);
    assert_eq!(samples_asked(&source), 3);
    let skipped: Vec<_> = bank.skipped().iter().map(|s| s.reason).collect();
    assert_eq!(skipped, [SkipReason::Missing]);
}

#[test]
fn an_instrument_with_no_file_loads_in_one_step() {
    let mut loader = BankLoader::new(parse("<region> sample=*sine"), watched());
    assert_eq!(loader.files(), 0);
    assert!(loader.step().unwrap().is_break());
    assert!(loader.run().is_ok());
}

#[test]
fn a_loader_dropped_midway_has_read_only_what_it_stepped() {
    let mut source = watched();

    /// The source lent to a loader.
    struct Lent<'a>(&'a mut Watched);

    impl SampleSource for Lent<'_> {
        type Reader<'f>
            = SliceReader<'f>
        where
            Self: 'f;
        type Error = NoSample;

        fn open(&self, path: &Text) -> Result<SliceReader<'_>, NoSample> {
            self.0.open(path)
        }
    }

    let mut loader = BankLoader::new(parse(TEXT), Lent(&mut source));
    assert!(loader.step().unwrap().is_continue());
    assert!(loader.step().unwrap().is_continue());
    drop(loader);
    assert_eq!(samples_asked(&source), 2);
    // A loader that has not finished has no bank.
    let mut loader = BankLoader::new(parse(TEXT), source);
    assert!(loader.step().unwrap().is_continue());
    assert!(loader.into_parts().0.is_none());
}

#[test]
fn a_step_asks_for_one_table() {
    let files = ["a.wav", "b.wav", "cycle.wav"];
    let read = files.map(|file| format!("<region> sample={file}\n"));
    let waves = files.map(|file| format!("<region> sample={file} oscillator=on\n"));
    let mut loader = BankLoader::new(parse(&(read.concat() + &waves.concat())), watched());
    let mut steps = 1;
    while loader.step().unwrap().is_continue() {
        steps += 1;
    }
    assert_eq!(steps, 6, "three files, then three tables");
    assert_eq!(loader.into_parts().2.asked.borrow().len(), 6);
}

#[test]
fn a_bank_equals_itself_and_its_clones_and_no_other_of_the_same_files() {
    let load = || Bank::new(&parse(TEXT), &mut disk()).expect("a bank");
    let (one, other) = (load(), load());
    assert!(one == one.clone());
    assert!(one != other);
    let hashed = |bank: &Bank| BuildHasherDefault::<DefaultHasher>::default().hash_one(bank);
    assert_eq!(hashed(&one.clone()), hashed(&one));
    assert_ne!(hashed(&one), hashed(&other));
}

/// The instrument names five files, so each is a sixth of the load, and finishing the bank is one.
#[test]
fn each_file_read_adds_the_same_progress() {
    let mut loader = BankLoader::new(parse(TEXT), disk());
    assert_eq!((loader.files(), loader.progress()), (5, 0.0));
    let mut seen = Vec::new();
    loop {
        let done = loader.step().expect("a step").is_break();
        let read = loader.files_read() as f32;
        if !done {
            assert_eq!(loader.progress(), read / 6.0);
        }
        seen.push(loader.progress());
        if done {
            break;
        }
    }
    assert!(seen.windows(2).all(|pair| pair[0] <= pair[1]), "{seen:?}");
    assert_eq!(seen[0], 1.0 / 6.0);
    assert_eq!(seen.last(), Some(&1.0));
}
