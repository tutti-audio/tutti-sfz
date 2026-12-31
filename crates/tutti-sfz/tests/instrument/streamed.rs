//! A streamed load: which frames stay in memory, which samples stay whole, and the file a feeder
//! opens again.

use std::io::Cursor;
use std::sync::{Arc, Mutex};

use assert_no_alloc::assert_no_alloc;
use tutti_audio_paging::{AnyPage, WindowPlanner, WindowStep};
use tutti_buffers::{AudioBuf, Float};
use tutti_dsp_sample::SamplePoint;
use tutti_sfz::{
    Bank, BankLoader, Inputs, Lead, OpenSampleError, ReadSeek, SampleFile, SampleId, SampleSource,
    SincTables, StreamSettings, TouchedSpans, Tuning, Voice, VoiceOutputs, VoiceSettings,
    WholeReason, Window,
};
use tutti_sfz_file::Text;
use tutti_units::{SampleRate, Samples, Seconds};

use crate::file::{FRAMES, audio, compressed, i24};
use crate::{NoSample, Rig, parse, strikes, unity};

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

/// A note that starts inside a loop longer than a page reaches the loop's end within its lead
/// and comes round to frames before where it started: those are in memory too.
#[test]
fn a_note_that_starts_near_a_loop_end_comes_round_in_memory() {
    let long = "loop_mode=loop_continuous loop_start=60000 loop_end=198999";
    for opcodes in [
        "offset=198900",
        "offset=198900 loop_type=backward",
        "offset=198900 loop_type=alternate",
        "offset=198900 direction=reverse",
        "offset=198900 loop_crossfade=0.01",
        "offset=198900 loop_type=backward loop_crossfade=0.001",
        // In the crossfade, a long way from the loop's end.
        "offset=160000 loop_crossfade=1",
        "offset=198500 offset_random=499",
        "offset=198000 loop_length_cc1=-1000",
        "offset=198900 loop_mode=loop_sustain",
    ] {
        let files = Files::with([("a.wav", counting(LENGTH))]);
        let text = format!(
            "<global> bend_up=0 bend_down=0 pitch_keycenter=60 \
             <region> sample=a.wav key=60 {long} {opcodes}"
        );
        let bank = streamed(&text, &files);
        assert!(bank.paged_sample(first(&bank)).is_some(), "{opcodes}");
        let mut play = Play::<f32>::new(bank, 60);
        play.render(LEAD);
        assert_eq!(play.voice.missing(), Samples::ZERO, "{opcodes}");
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

/// A lead longer than any file, read back from a save, keeps every sample whole, round a loop and
/// in either direction, and asking what a voice reads next that far ahead answers.
#[cfg(feature = "serde")]
#[test]
fn a_lead_too_long_to_count_keeps_all_of_a_sample() {
    let settings: StreamSettings = serde_json::from_str(r#"{"lead":1e300}"#).unwrap();
    let files = Files::with([("a.wav", counting(LENGTH))]);
    for opcodes in [
        "",
        "offset=1000 sample_quality=10",
        "direction=reverse",
        "loop_mode=loop_sustain loop_start=5000 loop_end=99999 loop_crossfade=1e6",
        "loop_mode=loop_continuous loop_start=5000 loop_end=99999 reverse_locc1=64",
    ] {
        let text = format!("<region> sample=a.wav {opcodes}");
        let bank = BankLoader::new(parse(&text), files.clone())
            .streamed(settings)
            .run()
            .unwrap();
        let reasons: Vec<WholeReason> = bank.whole().iter().map(|w| w.reason).collect();
        assert_eq!(reasons, [WholeReason::Short], "{opcodes}");
        assert_eq!(bank.resident_bytes(), 2 * LENGTH, "{opcodes}");

        // The same voice paged, to have something to ask about.
        let mut play = Play::<f32>::new(streamed(&text, &files), 60);
        play.render(64);
        let head = play.voice.playhead().unwrap();
        let ahead = Samples::new(usize::MAX);
        let (spans, _) = play.sinc.upcoming(&play.rig.bank, &head, ahead).unwrap();
        let to = spans.as_slice().iter().map(|span| span.end.get()).max();
        assert!(
            to.is_some_and(|to| (99_999..=LENGTH).contains(&to)),
            "{spans:?}"
        );
    }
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

/// An instrument, one voice of it, and the pages a feeder of its own sends the voice.
struct Play<F: Float> {
    rig: Rig,
    sinc: SincTables<F>,
    voice: Voice<F>,
    window: Window,
    planner: WindowPlanner,
    open: Option<(SampleId, SampleFile<Box<dyn ReadSeek>>)>,
}

/// The two planes a voice gave.
type Planes<F> = [Vec<F>; 2];

impl<F: Float + SamplePoint<F> + std::fmt::Debug> Play<F> {
    /// The voice of the first region `key` starts.
    fn new(bank: Bank, key: u8) -> Self {
        let mut rig = Rig::from_bank(bank);
        let on = rig.on(key);
        let sinc = SincTables::new(&rig.bank).unwrap();
        let mut voice = Voice::new(VoiceSettings {
            sample_rate: SampleRate::HZ_48000,
        });
        let window = Window::new();
        let inputs = Inputs {
            instrument: rig.selector.state(),
            world: &rig.world,
            sinc: &sinc,
            window: &window,
        };
        voice.start(&rig.bank, strikes(&on)[0], &inputs);
        Self {
            rig,
            sinc,
            voice,
            window,
            planner: WindowPlanner::new(),
            open: None,
        }
    }

    /// Sends the voice the pages of what it reads in its next `ahead` frames.
    fn feed(&mut self, ahead: usize) {
        let Some(head) = assert_no_alloc(|| self.voice.playhead()) else {
            return;
        };
        let bank = &self.rig.bank;
        let Some(paged) = bank.paged_sample(head.sample) else {
            return;
        };
        let (spans, turned) =
            assert_no_alloc(|| self.sinc.upcoming(bank, &head, Samples::new(ahead))).unwrap();
        loop {
            let mut plan = self.planner.plan();
            plan.want(&paged, spans.as_slice()).unwrap();
            if let Some(turned) = &turned {
                plan.want(&paged, turned.as_slice()).unwrap();
            }
            let swap = match plan.step() {
                WindowStep::Load(loading) => {
                    let file = match &mut self.open {
                        Some((of, file)) if *of == head.sample => file,
                        open => {
                            let file = bank.open_sample(head.sample).unwrap();
                            &mut open.insert((head.sample, file)).1
                        }
                    };
                    let start = loading.frames().start;
                    let page = AnyPage::new(file.format()).unwrap();
                    let mut page = loading.fill(page).unwrap();
                    file.fill(start, &mut page).unwrap();
                    page.send()
                }
                WindowStep::Empty(emptying) => emptying.send(),
                WindowStep::Waiting | WindowStep::Sent => break,
            };
            let answer = self.window.install(swap);
            self.planner.answered(answer).unwrap();
        }
    }

    /// The next `frames` of the voice's dry signal.
    fn render(&mut self, frames: usize) -> Planes<F> {
        let mut planes = [vec![F::ZERO; frames], vec![F::ZERO; frames]];
        let [l, r] = &mut planes;
        let mut outputs: [[&mut [F]; 2]; 1] = [[l, r]];
        let out = VoiceOutputs {
            outputs: &mut outputs,
            sends: [
                [&mut [], &mut []],
                [&mut [], &mut []],
                [&mut [], &mut []],
                [&mut [], &mut []],
            ],
        };
        let inputs = Inputs {
            instrument: self.rig.selector.state(),
            world: &self.rig.world,
            sinc: &self.sinc,
            window: &self.window,
        };
        let voice = &mut self.voice;
        assert_no_alloc(|| voice.render(&self.rig.bank, &inputs, Tuning::default(), out));
        planes
    }

    /// Renders `frames` in blocks of `block`, fed before each where `fed`, with `at` run once
    /// before the first block at or past its frame. The first block is of 64 frames at most:
    /// nothing is fed before the voice has rendered.
    fn run(&mut self, frames: usize, block: usize, fed: bool, at: (usize, Event)) -> Planes<F> {
        let mut all: Planes<F> = [Vec::new(), Vec::new()];
        let (when, event) = at;
        let mut done = false;
        while all[0].len() < frames {
            if !done && all[0].len() >= when {
                done = true;
                match event {
                    Event::None => {}
                    Event::Release => self.voice.release(&self.rig.bank),
                    Event::Controller => self.rig.here().controllers[1] = 1.0,
                }
            }
            if fed {
                self.feed(2 * (block + 64));
            }
            let first = all[0].is_empty();
            let planes = self.render(if first { block.min(64) } else { block });
            for (all, plane) in all.iter_mut().zip(planes) {
                all.extend(plane);
            }
        }
        all
    }
}

/// What happens to a voice on the way.
#[derive(Debug, Clone, Copy)]
enum Event {
    None,
    Release,
    /// CC 1 goes to the top.
    Controller,
}

/// The voice of `key` over `text` streamed gives, with nothing late, what it gives over `text`
/// loaded whole, to the bit, in frames of `F`.
fn equals_whole<F>(text: &str, files: &Files, key: u8, block: usize, at: (usize, Event))
where
    F: Float + SamplePoint<F> + std::fmt::Debug + PartialEq,
{
    let name = format!("{text} in blocks of {block} at {key}");
    let whole = Bank::new(&parse(text), &mut files.clone()).unwrap();
    let paged = streamed(text, files);
    assert_eq!(paged.whole(), [], "{name}");
    assert_eq!(paged.skipped(), [], "{name}");
    assert!(paged.resident_bytes() < whole.resident_bytes(), "{name}");
    // Blocks of one frame plan once a frame: fewer of them.
    let frames = if block == 1 { 2_000 } else { 120_000 };
    let mut over = [Play::<F>::new(whole, key), Play::<F>::new(paged, key)];
    let [want, got] = over
        .each_mut()
        .map(|play| play.run(frames, block, true, at));
    assert!(want[0].iter().any(|&x| x != F::ZERO), "{name}: silent");
    for channel in 0..2 {
        let at = (0..want[channel].len()).find(|&i| got[channel][i] != want[channel][i]);
        assert_eq!(at, None, "{name}: channel {channel}");
    }
    assert_eq!(over[1].voice.missing(), Samples::ZERO, "{name}");
}

/// A 16-bit stereo file over which `opcodes` are played.
fn stereo_text(opcodes: &str) -> (String, Files) {
    let stereo = tutti_wav::encode(&audio(2, |v| v as i16)).unwrap();
    let text = unity(&format!(
        "<global> pitch_keycenter=60 <region> sample=a.wav {opcodes}"
    ));
    (text, Files::with([("a.wav", stereo)]))
}

/// A loop longer than a page of the file.
const LONG: &str = "loop_start=5000 loop_end=90000";

/// Streamed, a voice gives what it gives whole from every start, in either direction and with
/// each interpolation.
#[test]
fn a_streamed_voice_equals_a_whole_one_from_every_start() {
    let none = (0, Event::None);
    for (opcodes, key, at) in [
        (String::new(), 60, none),
        (String::new(), 79, none),
        (String::new(), 41, none),
        ("offset=1000".to_owned(), 60, none),
        ("offset=40000 end=99000".to_owned(), 60, none),
        ("offset=20000 offset_random=30000".to_owned(), 60, none),
        ("direction=reverse".to_owned(), 67, none),
        ("direction=reverse offset=3000".to_owned(), 60, none),
    ] {
        let (text, files) = stereo_text(&opcodes);
        equals_whole::<f32>(&text, &files, key, 512, at);
    }
}

/// And round every loop.
#[test]
fn a_streamed_voice_equals_a_whole_one_round_every_loop() {
    let none = (0, Event::None);
    for (opcodes, key, at) in [
        (format!("loop_mode=loop_continuous {LONG}"), 72, none),
        (
            format!("loop_mode=loop_continuous {LONG} loop_crossfade=0.1"),
            72,
            none,
        ),
        (
            format!("loop_mode=loop_continuous {LONG} loop_type=alternate"),
            72,
            none,
        ),
        (
            format!("loop_mode=loop_continuous {LONG} loop_type=backward"),
            72,
            none,
        ),
        (
            format!("loop_mode=loop_continuous {LONG} direction=reverse"),
            72,
            none,
        ),
        (
            "loop_mode=loop_continuous loop_start=50000 loop_end=50999".to_owned(),
            60,
            none,
        ),
        (
            "loop_mode=loop_sustain loop_start=40000 loop_end=80000".to_owned(),
            72,
            (50_000, Event::Release),
        ),
        (
            "reverse_locc1=64".to_owned(),
            60,
            (40_000, Event::Controller),
        ),
        ("sample_quality=1".to_owned(), 66, none),
        ("sample_quality=10".to_owned(), 70, none),
        (
            format!("sample_quality=8 loop_mode=loop_continuous {LONG}"),
            84,
            none,
        ),
    ] {
        let (text, files) = stereo_text(&opcodes);
        equals_whole::<f32>(&text, &files, key, 512, at);
    }
}

/// And however its frames are cut into blocks.
#[test]
fn a_streamed_voice_equals_a_whole_one_in_any_blocks() {
    let none = (0, Event::None);
    let (plain, files) = stereo_text("");
    let (looped, _) = stereo_text(&format!(
        "loop_mode=loop_continuous {LONG} sample_quality=5"
    ));
    for block in [1, 64, 4_096] {
        equals_whole::<f32>(&plain, &files, 67, block, none);
        equals_whole::<f64>(&looped, &files, 67, block, none);
    }
}

/// Every format a bank keeps is read from its pages as from memory, into either frame type.
#[test]
fn a_streamed_voice_equals_a_whole_one_in_every_format() {
    let i16s = audio(2, |v| v as i16);
    let i24s = audio(1, i24);
    let i32s = audio(2, |v| v * 256 + 1);
    let f32s = audio(1, |v| v as f32 / 8_388_608.0);
    let f64s = audio(2, |v| f64::from(v) / 8_388_609.0);
    let companded: Vec<u8> = (0..FRAMES).map(|i| (i * 31 % 251) as u8).collect();
    let mut files: Vec<(&str, Vec<u8>)> = vec![
        ("u8", tutti_wav::encode(&audio(1, |v| v as u8)).unwrap()),
        ("i16", tutti_wav::encode(&i16s).unwrap()),
        ("i24", tutti_wav::encode(&i24s).unwrap()),
        ("i32", tutti_wav::encode(&i32s).unwrap()),
        ("f32", tutti_wav::encode(&f32s).unwrap()),
        ("f64", tutti_wav::encode(&f64s).unwrap()),
        ("mu-law", compressed(7, 8, 1, None, &companded)),
    ];
    #[cfg(feature = "decode-aiff")]
    files.push(("aiff i24", tutti_aiff::encode(&i24s).unwrap()));
    #[cfg(feature = "decode-flac")]
    files.push(("flac i24", tutti_flac::encode(&i24s).unwrap()));
    for (name, file) in files {
        eprintln!("{name}");
        let files = Files::with([("a.wav", file)]);
        let text = unity("<region> sample=a.wav pitch_keycenter=60");
        equals_whole::<f32>(&text, &files, 67, 512, (0, Event::None));
        let text = unity("<region> sample=a.wav pitch_keycenter=60 sample_quality=4");
        equals_whole::<f64>(&text, &files, 55, 512, (0, Event::None));
    }
}

/// A region at its file's own pitch that no bend moves.
const STILL: &str = "<region> sample=a.wav pitch_keycenter=60 key=60 bend_up=0 bend_down=0";

/// The first output frame that reads one not in memory, for a mono voice at its file's own
/// pitch: at a whole position it reads that frame alone, and the head is `LEAD + 2` frames.
const LATE_FROM: usize = LEAD + 2;

/// A voice whose first page is not there slides from the last frame to silence over 64 frames,
/// counts what differs from the sample's, and fades back in over 64 once the page comes,
/// having kept its time; a slide runs to its end, and a fade in cut short slides from where it
/// was. The frames of its blocks change none of it.
#[test]
fn a_late_page_slides_to_silence_and_fades_back() {
    let files = Files::with([("a.wav", counting(LENGTH))]);
    let text = unity(STILL);
    let whole = Bank::new(&parse(&text), &mut files.clone()).unwrap();
    let want = Play::<f32>::new(whole, 60).render(2_000)[0].clone();
    let last = f64::from(want[LATE_FROM - 1]);
    assert!(last > 0.01);
    let slid = |from: f64, n: usize| from * (63 - n) as f64 / 64.0;
    let faded = |at: usize, n: usize| f64::from(want[at]) * (n + 1) as f64 / 64.0;

    // The page comes after the voice is silent, at frame 700, and during the slide, at 500.
    for (arrives, back) in [(700, 700), (500, LATE_FROM + 64)] {
        for block in [1, 7, 100] {
            let mut play = Play::<f32>::new(streamed(&text, &files), 60);
            let mut got = Vec::new();
            while got.len() < 1_000 {
                let to = if got.len() < arrives { arrives } else { 1_000 };
                if got.len() == arrives {
                    play.feed(1_000);
                }
                got.extend(play.render(block.min(to - got.len()))[0].clone());
            }
            let expected = |t: usize| {
                if t < LATE_FROM {
                    f64::from(want[t])
                } else if t < LATE_FROM + 64 {
                    slid(last, t - LATE_FROM)
                } else if t < back {
                    0.0
                } else if t < back + 64 {
                    faded(t, t - back)
                } else {
                    f64::from(want[t])
                }
            };
            for (t, &x) in got.iter().enumerate() {
                let w = expected(t);
                assert!(
                    (f64::from(x) - w).abs() < 1e-7,
                    "page at {arrives}, blocks of {block}, frame {t}: {x}, expected {w}"
                );
            }
            // The fade back counts too, but for its last frame, which is at full level.
            assert_eq!(play.voice.missing().get(), back - LATE_FROM + 63);
        }
    }
}

/// A fade in that runs out of frames slides from the value it reached, and a voice whose sample
/// ends during a slide ends after it.
#[test]
fn a_slide_starts_where_the_voice_is_and_runs_to_its_end() {
    let pages = 3 * PAGE;
    let files = Files::with([("a.wav", counting(pages + 20))]);
    let text = unity(STILL);
    let whole = Bank::new(&parse(&text), &mut files.clone()).unwrap();
    let want = Play::<f32>::new(whole, 60).render(pages + 100)[0].clone();

    // Silent to 18 frames short of the second page, then given the first one alone.
    let mut play = Play::<f32>::new(streamed(&text, &files), 60);
    let start = PAGE - 18;
    play.render(start);
    play.feed(1);
    let got = play.render(100)[0].clone();
    // Frames `start` to `start + 17`, the last of the page, are there.
    let reached = f64::from(want[start + 17]) * 18.0 / 64.0;
    assert!(reached > 0.1);
    for (n, &x) in got.iter().enumerate() {
        let w = if n < 18 {
            f64::from(want[start + n]) * (n + 1) as f64 / 64.0
        } else if n < 82 {
            reached * (63 - (n - 18)) as f64 / 64.0
        } else {
            0.0
        };
        assert!(
            (f64::from(x) - w).abs() < 1e-6,
            "frame {n}: {x}, expected {w}"
        );
    }

    // Given every page but the last, which has 20 frames: the slide from the end of the one
    // before outlasts the sample.
    let mut play = Play::<f32>::new(streamed(&text, &files), 60);
    let mut got = Vec::new();
    while got.len() < pages {
        // Fed far enough ahead to have each page in time, and never as far as the last.
        if got.len() + 256 < pages {
            play.feed(128);
        }
        let n = 64.min(pages - got.len());
        got.extend(play.render(n)[0].clone());
    }
    assert_eq!(play.voice.missing(), Samples::ZERO);
    let last = f64::from(got[pages - 1]);
    let tail = play.render(63)[0].clone();
    assert!(!play.voice.is_ended(), "ended inside its slide");
    let end = play.render(64)[0].clone();
    assert!(play.voice.is_ended());
    for (n, &x) in tail.iter().chain(&end).enumerate() {
        let w = if n < 64 {
            last * (63 - n) as f64 / 64.0
        } else {
            0.0
        };
        assert!(
            (f64::from(x) - w).abs() < 1e-6,
            "frame {n}: {x}, expected {w}"
        );
    }
    assert_eq!(play.voice.missing().get(), 64);
}

/// What a feeder is to load for a voice: what its next output frames read, as far as its rate
/// takes them and its interpolation reaches, and, where `reverse_loccN` can turn it, what they
/// would read the other way, over half as many.
#[test]
fn a_playhead_says_what_is_read_next() {
    const AT: usize = 10_000;
    const AHEAD: usize = 1_000;
    let spans_of = |opcodes: &str, key: u8| {
        let (text, files) = stereo_text(opcodes);
        let mut play = Play::<f32>::new(streamed(&text, &files), key);
        assert_eq!(play.voice.playhead(), None, "before its first frame");
        play.render(AT);
        let head = play.voice.playhead().unwrap();
        let ahead = Samples::new(AHEAD);
        let (spans, turned) = play.sinc.upcoming(&play.rig.bank, &head, ahead).unwrap();
        let (other, _) = stereo_text(opcodes);
        let other = streamed(&other, &files);
        assert_eq!(play.sinc.upcoming(&other, &head, ahead), None);
        let one = |spans: &TouchedSpans| match spans.as_slice() {
            [span] => (span.start.get(), span.end.get()),
            spans => panic!("one span: {spans:?}"),
        };
        (one(&spans), turned.as_ref().map(one))
    };
    // `from..to` covers `first..=last` and no more than `reach` frames past either.
    let covers = |(from, to): (usize, usize), first: usize, last: usize, reach: usize| {
        assert!(
            (first - reach..=first).contains(&from) && (last..=last + reach + 1).contains(&to),
            "{from}..{to} for {first}..={last}"
        );
    };
    let (spans, turned) = spans_of("", 60);
    covers(spans, AT, AT + AHEAD, 2);
    assert_eq!(turned, None);
    // An octave up: twice the frames of the file for as many of the output.
    let (spans, _) = spans_of("", 72);
    covers(spans, 2 * AT, 2 * (AT + AHEAD), 3);
    // A sinc of 36 crossings reaches that far.
    let (spans, _) = spans_of("sample_quality=10", 60);
    covers(spans, AT, AT + AHEAD, 37);
    assert!(
        spans.0 <= AT - 35 && spans.1 >= AT + AHEAD + 35,
        "{spans:?}"
    );
    let (spans, turned) = spans_of("reverse_locc1=64", 60);
    covers(spans, AT, AT + AHEAD, 2);
    covers(turned.unwrap(), AT - AHEAD / 2, AT, 2);
}

/// A note sounds from its first frame with no page at all: what is in memory lasts the lead at
/// the highest key with the wheel full up.
#[test]
fn a_note_sounds_from_its_first_frame_with_nothing_fed() {
    let files = Files::with([("a.wav", counting(LENGTH))]);
    for quality in ["", "sample_quality=10"] {
        let text = unity(&format!(
            "<region> sample=a.wav pitch_keycenter=60 lokey=48 hikey=72 bend_up=1200 {quality}"
        ));
        let whole = Bank::new(&parse(&text), &mut files.clone()).unwrap();
        let mut over = [whole, streamed(&text, &files)].map(|bank| {
            let mut play = Play::<f32>::new(bank, 72);
            play.rig.here().wheel = 1.0;
            play
        });
        let [want, got] = over.each_mut().map(|play| play.render(LEAD)[0].clone());
        assert!(want == got, "{quality}");
        assert_eq!(over[1].voice.missing(), Samples::ZERO, "{quality}");
    }
}

/// A recording read before the load was made a streamed one is whole, and listed as such.
#[test]
fn a_file_read_before_streaming_is_listed_whole() {
    let files = Files::with([("a.wav", counting(LENGTH)), ("b.wav", counting(LENGTH))]);
    let mut loader = BankLoader::new(parse("<region> sample=a.wav <region> sample=b.wav"), files);
    assert!(loader.step().unwrap().is_continue());
    let bank = loader.streamed(settings()).run().unwrap();
    let whole: Vec<&[u8]> = bank.whole().iter().map(|w| w.path.as_bytes()).collect();
    assert_eq!(whole, [b"a.wav"]);
}

/// A page that comes shortly before a sample ends, or never: past the end the sample is silence,
/// so no frame there is counted, and the count does not turn on the blocks.
#[test]
fn a_late_page_counts_no_frame_past_the_end_of_the_sample() {
    const END: usize = 100_000;
    let files = Files::with([("a.wav", counting(END))]);
    let text = unity(STILL);
    // How many frames before the end the page comes.
    for short in [0, 1, 10, 40, 100] {
        // With the page, the frames up to it and then those of the fade back but for its last.
        let want = END - short - LATE_FROM + short.min(63);
        for block in [1, 7, 64, 4_096] {
            let mut play = Play::<f32>::new(streamed(&text, &files), 60);
            let mut at = 0;
            while at < END + 200 {
                let to = if at < END - short {
                    END - short
                } else {
                    END + 200
                };
                if at == END - short && short > 0 {
                    play.feed(2_000);
                }
                let frames = block.min(to - at);
                play.render(frames);
                at += frames;
            }
            assert_eq!(
                play.voice.missing().get(),
                want,
                "page {short} frames before the end, blocks of {block}"
            );
        }
    }
}
