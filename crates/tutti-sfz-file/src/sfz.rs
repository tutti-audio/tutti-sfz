//! The instrument a text states.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::ops::Index;

use tutti_midi1::channel_voice::NoteNumber;
use tutti_units::Normalized;

use crate::{
    CurveIndex, Effect, FileId, HeaderId, Ignored, Region, RegionIndex, Routing, SourceNumber, Text,
};

/// Where a controller stands before you touch it, as the text sets it (`set_ccN`, `set_hdccN`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SetController {
    /// The controller.
    pub number: SourceNumber,
    /// The position, from 0 to 1.
    pub value: Normalized,
    /// Whether `set_hdccN` stated it, which takes a fraction rather than 0 to 127.
    pub high_resolution: bool,
}

/// The settings of the `<control>` header, which hold for the whole instrument.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Control {
    /// The starting positions of controllers, one each, in order of their number.
    pub controllers: Vec<SetController>,
    /// The last `note_offset`: semitones added to every key the text states.
    pub note_offset: i32,
    /// The last `octave_offset`: octaves added to every key the text states.
    pub octave_offset: i32,
    /// The last `sw_note_offset`: semitones added to the key switches only.
    pub switch_note_offset: i32,
    /// The last `sw_octave_offset`: octaves added to the key switches only.
    pub switch_octave_offset: i32,
}

/// Names and hints for an app to show or load by. None of them changes the sound.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Metadata {
    /// The names of controllers (`label_ccN`), by number.
    pub controllers: BTreeMap<u32, Text>,
    /// The names of keys (`label_keyN`), by number.
    pub keys: BTreeMap<u32, Text>,
    /// The names of outputs (`label_outputN`), by number.
    pub outputs: BTreeMap<u32, Text>,
    /// The names of headers (`global_label`, `master_label`, `group_label`).
    pub headers: BTreeMap<HeaderId, Text>,
    /// The names of regions (`region_label`).
    pub regions: BTreeMap<RegionIndex, Text>,
    /// The names of key switches (`sw_label`), by region.
    pub switches: BTreeMap<RegionIndex, Text>,
    /// A picture of the instrument (`image`).
    pub image: Option<Text>,
    /// The checksum the text gives for a region's file (`md5`).
    pub checksums: BTreeMap<RegionIndex, Text>,
    /// Where to load from: 0 is from disk, 1 from memory (`load_mode`).
    pub load_mode: Option<u8>,
    /// `load_start`.
    pub load_start: Option<u32>,
    /// `load_end`.
    pub load_end: Option<u32>,
}

/// Which regions a limit on voices counts together (`opcodes/polyphony`).
///
/// *Polyphony* is how many voices sound at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum PolyphonyScope {
    /// Every region under one header.
    Header(HeaderId),
    /// Every region with one `group` number.
    Group(i32),
    /// One region.
    Region(RegionIndex),
}

/// Which note wins where only one voice may sound (`polyphony=legato_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LegatoPriority {
    /// `legato_high`: the highest note.
    High,
    /// `legato_last`: the newest note.
    Last,
    /// `legato_low`: the lowest note.
    Low,
}

/// The limits on voices stated for one set of regions.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PolyphonyLimit {
    /// The regions it counts.
    pub scope: PolyphonyScope,
    /// The most voices at once (`polyphony`).
    pub voices: Option<u32>,
    /// Which note wins where only one may sound (`polyphony=legato_*`).
    pub legato: Option<LegatoPriority>,
    /// The most voices of one key (`note_polyphony`).
    pub note_voices: Option<u32>,
    /// Whether only a softer or equal note gives way to a new one of the same key
    /// (`note_selfmask`). `true` where unstated.
    pub self_mask: bool,
    /// `polyphony_stealing`. The specification gives its numbers no meaning.
    pub stealing: Option<u32>,
}

/// A `<curve>`: an amount for each of 128 positions of a controller.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Curve {
    /// The points the text states, by number.
    pub stated: BTreeMap<u8, f64>,
}

impl Curve {
    /// Returns the amount at position `at`, from 0 to 127.
    ///
    /// A position the text states has its own amount. Between two stated positions the amount is on
    /// the straight line from one to the other. Position 0 is 0 and position 127 is 1 where the
    /// text does not state them (`headers/curve`). An `at` above 127 reads as 127.
    ///
    /// # Examples
    ///
    /// A curve with one point in the middle:
    ///
    /// ```
    /// use tutti_sfz_file::{CurveIndex, Limits, NoIncludes};
    ///
    /// let text = b"<curve> curve_index=7 v064=1";
    /// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
    /// let curve = sfz.curve(CurveIndex::new(7).unwrap()).unwrap();
    ///
    /// assert_eq!(curve.value(0), 0.0);
    /// assert_eq!(curve.value(32), 0.5); // halfway up
    /// assert_eq!(curve.value(100), 1.0);
    /// assert_eq!(curve.value(255), curve.value(127));
    /// # Ok::<(), tutti_sfz_file::ParseError<tutti_sfz_file::IncludeRefused>>(())
    /// ```
    pub fn value(&self, at: u8) -> f64 {
        let at = at.min(127);
        let below = self
            .stated
            .range(..=at)
            .next_back()
            .map_or((0, 0.0), |(&x, &y)| (x, y));
        let above = self
            .stated
            .range(at..)
            .next()
            .map_or((127, 1.0), |(&x, &y)| (x, y));
        if above.0 == below.0 {
            return below.1;
        }
        below.1 + (above.1 - below.1) * f64::from(at - below.0) / f64::from(above.0 - below.0)
    }
}

/// A `<midi>` section, kept as written.
///
/// It sets up a processor of MIDI messages, which this crate does not interpret.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct MidiProcessor {
    /// Its opcodes and their values, in order.
    pub opcodes: Vec<(Text, Text)>,
}

/// An instrument: everything an SFZ text says.
///
/// [`parse`](crate::parse) creates one. Its main part is the list of [`Region`]s, each with every
/// setting it has from the headers above it.
///
/// # Examples
///
/// Walking through the regions:
///
/// ```
/// use tutti_sfz_file::{Limits, NoIncludes, SampleRef};
///
/// let text = b"<group> ampeg_release=0.3
/// <region> sample=C4.wav key=c4
/// <region> sample=D4.wav key=d4";
/// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
///
/// for (index, region) in sfz.indexed_regions() {
///     let SampleRef::File(path) = &region.source else { continue };
///     println!("region {}: {path} on {:?}", usize::from(index), region.keys);
///     // The group's release is each region's.
///     assert_eq!(region.envelopes.amplitude.release.get(), 0.3);
/// }
/// assert_eq!(sfz.regions().len(), 2);
/// # Ok::<(), tutti_sfz_file::ParseError<tutti_sfz_file::IncludeRefused>>(())
/// ```
///
/// The regions can also be reached by number, or with a `for` loop over `&sfz`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sfz {
    pub(crate) regions: Vec<Region>,
    pub(crate) control: Control,
    pub(crate) metadata: Metadata,
    pub(crate) polyphony: Vec<PolyphonyLimit>,
    pub(crate) curves: BTreeMap<CurveIndex, Curve>,
    pub(crate) effects: Vec<Effect>,
    pub(crate) routing: Routing,
    pub(crate) midi: Vec<MidiProcessor>,
    pub(crate) script: Option<Text>,
    pub(crate) embedded: BTreeMap<Text, Vec<u8>>,
    pub(crate) ignored: Vec<Ignored>,
    pub(crate) files: Vec<Text>,
}

impl Sfz {
    /// Returns the regions, in the order of the text.
    pub fn regions(&self) -> &[Region] {
        &self.regions
    }

    /// Returns the regions, each with its number.
    pub fn indexed_regions(&self) -> impl Iterator<Item = (RegionIndex, &Region)> {
        (0..).map(RegionIndex).zip(&self.regions)
    }

    /// Returns what the `<control>` header sets.
    pub fn control(&self) -> &Control {
        &self.control
    }

    /// Returns the names and loading hints.
    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    /// Returns the limits on voices, one for each set of regions that states one.
    pub fn polyphony_limits(&self) -> &[PolyphonyLimit] {
        &self.polyphony
    }

    /// Returns the `<curve>` numbered `index`.
    ///
    /// Returns `None` for a built-in curve, and for a number the text does not state. See
    /// [`Curve::value`] for an example.
    pub fn curve(&self, index: CurveIndex) -> Option<&Curve> {
        self.curves.get(&index)
    }

    /// Returns the `<effect>` sections.
    pub fn effects(&self) -> &[Effect] {
        &self.effects
    }

    /// Returns how much of each bus reaches the output.
    pub fn routing(&self) -> &Routing {
        &self.routing
    }

    /// Returns the `<midi>` sections.
    pub fn midi_processors(&self) -> &[MidiProcessor] {
        &self.midi
    }

    /// Returns the path of a LinuxSampler instrument script (`script`).
    pub fn script(&self) -> Option<&Text> {
        self.script.as_ref()
    }

    /// Returns the data of the `<sample>` named `name`, or `None` where the text has none.
    ///
    /// A `<sample>` header carries a recording inside the text itself.
    ///
    /// # Examples
    ///
    /// Here the region plays a recording the text carries. The data is three bytes, in the format's
    /// own encoding:
    ///
    /// ```
    /// use tutti_sfz_file::{Limits, NoIncludes, SampleRef};
    ///
    /// let text = b"<sample> name=tiny.wav data=+,-$
    /// <region> sample=tiny.wav";
    /// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
    ///
    /// assert_eq!(sfz.regions()[0].source, SampleRef::Embedded("tiny.wav".into()));
    /// assert_eq!(sfz.embedded(b"tiny.wav").map(<[u8]>::len), Some(3));
    /// assert_eq!(sfz.embedded(b"other.wav"), None);
    /// # Ok::<(), tutti_sfz_file::ParseError<tutti_sfz_file::IncludeRefused>>(())
    /// ```
    pub fn embedded(&self, name: &[u8]) -> Option<&[u8]> {
        self.embedded.get(&Text::from(name)).map(Vec::as_slice)
    }

    /// Returns what the text says that was not taken as written, in the order of its files and
    /// lines.
    ///
    /// Each entry is listed once. See [`Ignored`] for an example.
    pub fn ignored(&self) -> &[Ignored] {
        &self.ignored
    }

    /// Returns the path of a file, as its `#include` wrote it, with `\` read as `/`.
    ///
    /// The main text has an empty path. Returns `None` for a number this instrument does not have.
    /// See [`Resolver`](crate::Resolver) for an example.
    pub fn file(&self, id: FileId) -> Option<&Text> {
        self.files.get(id.0 as usize)
    }
}

impl Index<RegionIndex> for Sfz {
    type Output = Region;

    /// # Panics
    ///
    /// The index is of another instrument with more regions.
    fn index(&self, index: RegionIndex) -> &Region {
        &self.regions[usize::from(index)]
    }
}

impl<'a> IntoIterator for &'a Sfz {
    type Item = &'a Region;
    type IntoIter = core::slice::Iter<'a, Region>;

    fn into_iter(self) -> Self::IntoIter {
        self.regions.iter()
    }
}

/// The key `note` moved by `by` semitones, at the ends of the keyboard at most.
pub(crate) fn moved(note: i64, by: i64) -> NoteNumber {
    crate::region::key(note.saturating_add(by).clamp(0, 127) as u8)
}
