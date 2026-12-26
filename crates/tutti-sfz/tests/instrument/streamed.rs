//! A streamed load: which frames stay in memory, which samples stay whole, and the file a feeder
//! opens again.

use std::io::Cursor;
use std::sync::{Arc, Mutex};

use tutti_buffers::AudioBuf;
use tutti_dsp_paging::SampleId;
use tutti_sfz::{
    Bank, BankLoader, Lead, OpenSampleError, SampleSource, StreamSettings, WholeReason,
};
use tutti_sfz_file::Text;
use tutti_units::{SampleRate, Seconds};

use crate::{NoSample, parse};

/// Sample files any thread can open, by path. The contents can be changed under a bank.
#[derive(Debug, Clone, Default)]
pub(crate) struct Files(Arc<Mutex<Vec<(String, Arc<[u8]>)>>>);

impl Files {
    pub(crate) fn with(files: impl IntoIterator<Item = (&'static str, Vec<u8>)>) -> Self {
        let files = files
            .into_iter()
            .map(|(name, bytes)| (name.to_owned(), bytes.into()))
            .collect();
        Self(Arc::new(Mutex::new(files)))
    }

    pub(crate) fn put(&self, name: &str, bytes: Option<Vec<u8>>) {
        let mut files = self.0.lock().unwrap();
        files.retain(|(n, _)| n != name);
        if let Some(bytes) = bytes {
            files.push((name.to_owned(), bytes.into()));
        }
    }
}

impl SampleSource for Files {
    type Reader<'a> = Cursor<Arc<[u8]>>;
    type Error = NoSample;

    fn open(&self, path: &Text) -> Result<Cursor<Arc<[u8]>>, NoSample> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .find(|(name, _)| name.as_bytes() == path.as_bytes())
            .map(|(_, file)| Cursor::new(file.clone()))
            .ok_or(NoSample)
    }
}

/// A mono 16-bit WAV file at 48 kHz whose frame `i` is `i` in its low 16 bits.
pub(crate) fn counting(frames: usize) -> Vec<u8> {
    let samples: Vec<i16> = (0..frames).map(|i| i as i16).collect();
    tutti_wav::encode(&AudioBuf::from_mono(SampleRate::HZ_48000, &samples)).unwrap()
}

/// The frames of a page of a mono 16-bit file.
const PAGE: usize = 32_768;

/// The frames a note needs in 10 ms at the file's own pitch, without what interpolation reaches.
const LEAD: usize = 480;

/// The frames of the test file.
const LENGTH: usize = 200_000;

pub(crate) fn settings() -> StreamSettings {
    StreamSettings {
        lead: Lead::MIN,
        ..StreamSettings::default()
    }
}

pub(crate) fn streamed(text: &str, files: &Files) -> Bank {
    BankLoader::new(parse(text), files.clone())
        .streamed(settings())
        .run()
        .unwrap()
}

pub(crate) fn first(bank: &Bank) -> SampleId {
    SampleId {
        instrument: bank.instrument(),
        sample: 0,
    }
}

/// The frames in memory of the file that a region of `opcodes` plays at key 60 alone, its pitch
/// at most the file's own unless the opcodes raise it.
fn resident(opcodes: &str) -> Vec<(usize, usize)> {
    let files = Files::with([("a.wav", counting(LENGTH))]);
    let text = format!(
        "<global> bend_up=0 bend_down=0 pitch_keycenter=60 <region> sample=a.wav key=60 {opcodes}"
    );
    let bank = streamed(&text, &files);
    assert_eq!(bank.whole(), [], "{opcodes}");
    let spans: Vec<(usize, usize)> = bank
        .paged_sample(first(&bank))
        .unwrap()
        .resident
        .iter()
        .map(|span| (span.start.get(), span.end.get()))
        .collect();
    let frames: usize = spans.iter().map(|&(from, to)| to - from).sum();
    assert_eq!(bank.resident_bytes(), 2 * frames, "{opcodes}");
    spans
}

/// Every frame a note can start at has a head after it: what `lead` seconds take at the highest
/// ratio the region reads at, and the reach of its interpolation either side.
#[test]
fn a_head_is_at_every_start() {
    for (opcodes, spans) in [
        ("", vec![(0, LEAD + 2)]),
        ("offset=1000", vec![(998, 1000 + LEAD + 2)]),
        (
            "offset=1000 offset_random=500",
            vec![(998, 1500 + LEAD + 2)],
        ),
        ("offset=1000 offset_cc1=100", vec![(898, 1100 + LEAD + 2)]),
        (
            "offset=25 offset_mode=percent",
            vec![(LENGTH / 4 - 2, LENGTH / 4 + LEAD + 2)],
        ),
        ("offset=1000 end=1199", vec![(998, 1202)]),
        ("direction=reverse", vec![(LENGTH - LEAD - 2, LENGTH)]),
        (
            "reverse_locc1=64",
            vec![(0, LEAD + 2), (LENGTH - LEAD - 2, LENGTH)],
        ),
        ("transpose=12", vec![(0, 2 * LEAD + 2)]),
        ("transpose=48", vec![(0, 4 * LEAD + 2)]),
        ("lokey=48 hikey=72", vec![(0, 2 * LEAD + 2)]),
        ("bend_up=1200", vec![(0, 2 * LEAD + 2)]),
        ("bend_down=1200", vec![(0, 2 * LEAD + 2)]),
        ("pitch_veltrack=1200", vec![(0, 2 * LEAD + 2)]),
        ("pitch_random=1200", vec![(0, 2 * LEAD + 2)]),
        ("pitch_oncc1=1200", vec![(0, 2 * LEAD + 2)]),
        (
            "pitchlfo_freq=1 pitchlfo_depth=1200",
            vec![(0, 2 * LEAD + 2)],
        ),
        (
            "pitcheg_attack=1 pitcheg_depth=1200",
            vec![(0, 2 * LEAD + 2)],
        ),
        ("sample_quality=10", vec![(0, LEAD + 145)]),
        ("delay=1", vec![(0, LEAD + 2)]),
    ] {
        assert_eq!(resident(opcodes), spans, "{opcodes}");
    }
}

/// Regions that play one file have the union of their heads, those that meet joined.
#[test]
fn regions_of_one_file_have_the_union_of_their_heads() {
    let text = "offset=0 <region> sample=a.wav key=60 offset=400 \
                <region> sample=a.wav key=60 offset=5000";
    assert_eq!(
        resident(text),
        [(0, 400 + LEAD + 2), (4998, 5000 + LEAD + 2)]
    );
}

/// A loop no longer than a page is in memory with what it crossfades from; of a longer one the
/// head alone, and after its end a head where a release leaves it.
#[test]
fn a_loop_keeps_what_comes_round_too_soon_for_a_page() {
    let head = (0, LEAD + 2);
    let short = "loop_mode=loop_continuous loop_start=5000 loop_end=5999";
    assert_eq!(resident(short), [head, (4998, 6002)]);
    assert_eq!(
        resident(&format!("{short} loop_crossfade=0.01")),
        [head, (4518, 6002)]
    );
    // The points a controller can move: every place they can be.
    assert_eq!(
        resident(&format!("{short} loop_start_cc1=100")),
        [head, (4898, 6002)]
    );
    assert_eq!(
        resident(&format!("{short} loop_length_cc1=100")),
        [head, (4998, 6102)]
    );
    let long = "loop_mode=loop_continuous loop_start=5000 loop_end=99999";
    assert_eq!(resident(long), [head]);
    let sustained = "loop_mode=loop_sustain loop_start=5000 loop_end=99999";
    assert_eq!(resident(sustained), [head, (99_998, 100_000 + LEAD + 2)]);
    // A loop of exactly one page is short, one frame more is not.
    let of = |frames: usize| {
        let end = 4999 + frames;
        resident(&format!(
            "loop_mode=loop_continuous loop_start=5000 loop_end={end}"
        ))
        .len()
    };
    assert_eq!((of(PAGE), of(PAGE + 1)), (2, 1));
}

/// A sample stays whole when paging would leave out no more than a page, or when something needs
/// all of it, and the bank says which and why.
#[test]
fn a_sample_that_is_not_paged_says_why() {
    let region = "<global> bend_up=0 bend_down=0 pitch_keycenter=60 <region> key=60 sample=a.wav";
    let flac = {
        let samples: Vec<i16> = (0..LENGTH).map(|i| i as i16).collect();
        let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &samples);
        tutti_flac::encode(&audio).unwrap()
    };
    for (opcodes, file, reason) in [
        ("", counting(LEAD + 2 + PAGE), Some(WholeReason::Short)),
        ("", counting(LEAD + 3 + PAGE), None),
        (
            "hint_ram_based=1",
            counting(LENGTH),
            Some(WholeReason::RamHint),
        ),
        (
            "oscillator=on",
            counting(LENGTH),
            Some(WholeReason::Wavetable),
        ),
        ("", flac, None),
        #[cfg(feature = "decode-vorbis")]
        ("", chained(), Some(WholeReason::NotPaged)),
    ] {
        let files = Files::with([("a.wav", file)]);
        let bank = streamed(&format!("{region} {opcodes}"), &files);
        let reasons: Vec<WholeReason> = bank.whole().iter().map(|w| w.reason).collect();
        assert_eq!(reasons, reason.into_iter().collect::<Vec<_>>(), "{opcodes}");
        // The source gives no table, so the region that reads a wave is left out too.
        let skipped = usize::from(reason == Some(WholeReason::Wavetable));
        assert_eq!(bank.skipped().len(), skipped, "{opcodes}");
        let paged = bank.paged_sample(first(&bank)).is_some();
        assert_eq!(paged, reason.is_none(), "{opcodes}");
    }
    let files = Files::with([("a.wav", counting(LENGTH))]);
    let whole = Bank::new(&parse(region), &mut files.clone()).unwrap();
    assert_eq!(whole.whole(), []);
    assert!(whole.paged_sample(first(&whole)).is_none());
    assert_eq!(whole.stream_settings(), None);
    assert_eq!(whole.resident_bytes(), 2 * LENGTH);
    assert_eq!(streamed(region, &files).stream_settings(), Some(settings()));
}

/// Two Ogg Vorbis streams one after another.
#[cfg(feature = "decode-vorbis")]
fn chained() -> Vec<u8> {
    let samples: Vec<f32> = (0..LENGTH).map(|i| (i % 100) as f32 / 200.0).collect();
    let audio = AudioBuf::from_mono(SampleRate::HZ_48000, &samples);
    let quality = tutti_vorbis::Quality::new(0.0).unwrap();
    tutti_vorbis::encode(&audio, quality).unwrap().repeat(2)
}

/// A `<sample>` of the text is in memory already, and says so.
#[test]
fn an_embedded_sample_is_whole() {
    let mut text = b"<sample> name=a.wav data=".to_vec();
    text.extend_from_slice(&tutti_sfz_testing::encode_data(&counting(100), 64));
    text.extend_from_slice(b"\n<region> sample=a.wav");
    let sfz = tutti_sfz_file::parse(
        &text,
        &mut tutti_sfz_file::NoIncludes,
        &tutti_sfz_file::Limits::default(),
    )
    .unwrap();
    let bank = BankLoader::new(sfz, Files::default())
        .streamed(settings())
        .run()
        .unwrap();
    assert_eq!(bank.skipped(), []);
    let reasons: Vec<WholeReason> = bank.whole().iter().map(|w| w.reason).collect();
    assert_eq!(reasons, [WholeReason::Embedded]);
}

/// A bank opens a paged sample's file again for its feeder, and says when the file is not the one
/// it loaded.
#[test]
fn a_file_opened_again_is_compared_with_the_one_loaded() {
    let files = Files::with([("a.wav", counting(LENGTH))]);
    let bank = streamed("<region> sample=a.wav", &files);
    let sample = first(&bank);
    let file = bank.open_sample(sample).unwrap();
    assert_eq!(file.frames().get(), LENGTH);
    assert_eq!(bank.sample_path(sample).unwrap().as_bytes(), b"a.wav");

    let other = SampleId {
        instrument: sample.instrument + 1,
        ..sample
    };
    assert!(matches!(
        bank.open_sample(other),
        Err(OpenSampleError::NotPaged)
    ));
    // The same frames in a file of more bytes: a chunk after them.
    let mut longer = counting(LENGTH);
    longer.extend_from_slice(b"junk\0\0\0\0");
    files.put("a.wav", Some(longer));
    assert!(matches!(
        bank.open_sample(sample),
        Err(OpenSampleError::Changed)
    ));
    files.put("a.wav", Some(counting(LENGTH - 1)));
    assert!(matches!(
        bank.open_sample(sample),
        Err(OpenSampleError::Changed)
    ));
    // As long in bytes, at another rate.
    let mut slower = counting(LENGTH);
    slower[24..28].copy_from_slice(&44_100_u32.to_le_bytes());
    files.put("a.wav", Some(slower));
    assert!(matches!(
        bank.open_sample(sample),
        Err(OpenSampleError::Changed)
    ));
    files.put("a.wav", None);
    assert!(matches!(
        bank.open_sample(sample),
        Err(OpenSampleError::Source(_))
    ));
    files.put("a.wav", Some(counting(LENGTH)));
    assert!(bank.open_sample(sample).is_ok());
}

/// A lead is at least 10 ms and a finite number.
#[test]
fn a_lead_under_ten_milliseconds_is_refused() {
    let of = |seconds: f64| Lead::new(Seconds::new(seconds)).map(|lead| lead.get().get());
    assert_eq!(of(0.010), Some(0.010));
    assert_eq!(of(2.0), Some(2.0));
    for seconds in [0.009_999, 0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(of(seconds), None, "{seconds}");
    }
    assert_eq!(StreamSettings::default().lead.get().get(), 0.100);
    assert_eq!(StreamSettings::default().open_files.get(), 128);
}
