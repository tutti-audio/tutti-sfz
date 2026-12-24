//! The instrument a text states.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::ops::Index;

use tutti_midi1::channel_voice::NoteNumber;
use tutti_units::Normalized;

use crate::{
    CurveIndex, Effect, FileId, HeaderId, Ignored, Region, RegionIndex, Routing, SourceNumber, Text,
};

/// A controller's value before any message (`set_ccN`, `set_hdccN`).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SetController {
    /// The controller.
    pub number: SourceNumber,
    /// The value.
    pub value: Normalized,
    /// Stated by `set_hdccN`, at full resolution.
    pub high_resolution: bool,
}

/// What `<control>` sets for the whole instrument.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Control {
    /// `set_ccN` and `set_hdccN`, one for each controller, by number.
    pub controllers: Vec<SetController>,
    /// The last `note_offset`.
    pub note_offset: i32,
    /// The last `octave_offset`.
    pub octave_offset: i32,
    /// The last `sw_note_offset`.
    pub switch_note_offset: i32,
    /// The last `sw_octave_offset`.
    pub switch_octave_offset: i32,
}

/// The names and settings an app shows or loads by, which change no sound.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Metadata {
    /// `label_ccN`.
    pub controllers: BTreeMap<u32, Text>,
    /// `label_keyN`.
    pub keys: BTreeMap<u32, Text>,
    /// `label_outputN`.
    pub outputs: BTreeMap<u32, Text>,
    /// `global_label`, `master_label`, `group_label`, by header.
    pub headers: BTreeMap<HeaderId, Text>,
    /// `region_label`, by region.
    pub regions: BTreeMap<RegionIndex, Text>,
    /// `sw_label`, by region.
    pub switches: BTreeMap<RegionIndex, Text>,
    /// `image`.
    pub image: Option<Text>,
    /// `md5`, by region.
    pub checksums: BTreeMap<RegionIndex, Text>,
    /// `load_mode`: 0 from disk, 1 from memory.
    pub load_mode: Option<u8>,
    /// `load_start`.
    pub load_start: Option<u32>,
    /// `load_end`.
    pub load_end: Option<u32>,
}

/// What a polyphony limit covers (`opcodes/polyphony`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum PolyphonyScope {
    /// Every region under one header.
    Header(HeaderId),
    /// Every region of one `group` number.
    Group(i32),
    /// One region.
    Region(RegionIndex),
}

/// Who a note over the limit takes a voice from (`polyphony=legato_*`, `note_selfmask`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LegatoPriority {
    /// `legato_high`.
    High,
    /// `legato_last`.
    Last,
    /// `legato_low`.
    Low,
}

/// The limits stated on one scope.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PolyphonyLimit {
    /// What it covers.
    pub scope: PolyphonyScope,
    /// `polyphony`.
    pub voices: Option<u32>,
    /// `polyphony=legato_*`.
    pub legato: Option<LegatoPriority>,
    /// `note_polyphony`: voices of one note.
    pub note_voices: Option<u32>,
    /// `note_selfmask`, on where unstated.
    pub self_mask: bool,
    /// `polyphony_stealing`; the specification gives no meaning to its number.
    pub stealing: Option<u32>,
}

/// A `<curve>`: a value at each of 128 points.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Curve {
    /// The points the text states, by number.
    pub stated: BTreeMap<u8, f64>,
}

impl Curve {
    /// The value at point `at`: the one stated, else on the line between the stated points
    /// either side, `v000=0` and `v127=1` where those are not stated (`headers/curve`).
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

/// A `<midi>` section, kept as written: its opcodes are those of its effect.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct MidiProcessor {
    /// Names and values, in order.
    pub opcodes: Vec<(Text, Text)>,
}

/// An instrument, as its text states it.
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
    /// The regions, in the order of the text.
    pub fn regions(&self) -> &[Region] {
        &self.regions
    }

    /// The regions with their numbers, in the order of the text.
    pub fn indexed_regions(&self) -> impl Iterator<Item = (RegionIndex, &Region)> {
        (0..).map(RegionIndex).zip(&self.regions)
    }

    /// What `<control>` sets.
    pub fn control(&self) -> &Control {
        &self.control
    }

    /// Labels and load hints.
    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    /// The polyphony limits, one for each scope that states one.
    pub fn polyphony_limits(&self) -> &[PolyphonyLimit] {
        &self.polyphony
    }

    /// The `<curve>` numbered `index`; `None` for a built-in one or one not stated.
    pub fn curve(&self, index: CurveIndex) -> Option<&Curve> {
        self.curves.get(&index)
    }

    /// The `<effect>` sections.
    pub fn effects(&self) -> &[Effect] {
        &self.effects
    }

    /// The bus levels.
    pub fn routing(&self) -> &Routing {
        &self.routing
    }

    /// The `<midi>` sections.
    pub fn midi_processors(&self) -> &[MidiProcessor] {
        &self.midi
    }

    /// `script`: the path of a LinuxSampler instrument script.
    pub fn script(&self) -> Option<&Text> {
        self.script.as_ref()
    }

    /// The data of the `<sample>` named `name`.
    pub fn embedded(&self, name: &[u8]) -> Option<&[u8]> {
        self.embedded.get(&Text::from(name)).map(Vec::as_slice)
    }

    /// What the text states and the model does not hold as written, each line once, in the
    /// order of the files and their lines.
    pub fn ignored(&self) -> &[Ignored] {
        &self.ignored
    }

    /// The path of a file, as its `#include` wrote it; empty for the main text.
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
