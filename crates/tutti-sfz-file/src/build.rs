//! Headers and inheritance: the opcodes gathered into sections, and each section read.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use tutti_units::Normalized;

use crate::apply::{self, Builder, Built, Entry, Level, Offsets};
use crate::name::{self, Skeleton};
use crate::scan::{Item, Scan};
use crate::value::Value;
use crate::*;

#[derive(Default)]
struct Section {
    id: Option<HeaderId>,
    entries: Vec<Entry>,
}

#[derive(Clone, Copy, PartialEq)]
enum Current {
    Outside,
    Global,
    Master,
    Group,
    Region,
    Control,
    Curve,
    Effect,
    Midi,
    Sample,
    Unknown,
}

struct State<'a> {
    limits: &'a Limits,
    sfz: Sfz,
    ignored: BTreeSet<Ignored>,
    current: Current,
    global: Section,
    master: Section,
    group: Section,
    /// The entries of the section open now, where it is not an inherited level.
    open: Vec<Entry>,
    /// Where the open section's header stands.
    at: Location,
    /// The names the open section has, to list a repeat.
    seen: BTreeSet<Vec<u8>>,
    headers: u32,
    default_path: Vec<u8>,
    offsets: Offsets,
    controllers: BTreeMap<SourceNumber, SetController>,
    /// Each region's `sample` as written and the `default_path` it had.
    samples: Vec<(Text, Vec<u8>)>,
    sample_name: Option<Text>,
    limits_by_scope: BTreeMap<PolyphonyScope, PolyphonyLimit>,
}

impl State<'_> {
    /// Reads the section that is open, before another header or at the end.
    fn close<E: core::error::Error>(&mut self) -> Result<(), ParseError<E>> {
        let entries = core::mem::take(&mut self.open);
        match self.current {
            Current::Region => self.region(entries)?,
            Current::Control => {
                for entry in &entries {
                    self.control(entry);
                }
            }
            Current::Curve => self.curve(&entries),
            Current::Effect => {
                let effect = effects::effect(&entries, &mut self.sfz.routing, &mut self.ignored);
                self.sfz.effects.push(effect);
            }
            Current::Midi => self.sfz.midi.push(MidiProcessor {
                opcodes: entries
                    .iter()
                    .map(|e| (e.name.as_slice().into(), e.value.as_slice().into()))
                    .collect(),
            }),
            _ => {}
        }
        Ok(())
    }

    fn header<E: core::error::Error>(
        &mut self,
        name: &[u8],
        at: Location,
    ) -> Result<(), ParseError<E>> {
        self.close()?;
        self.seen.clear();
        self.at = at;
        let mut id = || {
            self.headers = self.headers.saturating_add(1);
            Some(HeaderId(self.headers - 1))
        };
        self.current = match name {
            b"global" => {
                self.global = Section {
                    id: id(),
                    entries: Vec::new(),
                };
                self.master = Section::default();
                self.group = Section::default();
                Current::Global
            }
            b"master" => {
                self.master = Section {
                    id: id(),
                    entries: Vec::new(),
                };
                self.group = Section::default();
                Current::Master
            }
            b"group" => {
                self.group = Section {
                    id: id(),
                    entries: Vec::new(),
                };
                Current::Group
            }
            b"region" => Current::Region,
            b"control" => {
                // `default_path` holds until the next `<control>` (`headers/control`).
                self.default_path.clear();
                Current::Control
            }
            b"curve" => Current::Curve,
            b"effect" => Current::Effect,
            b"midi" => Current::Midi,
            b"sample" => {
                self.sample_name = None;
                Current::Sample
            }
            _ => {
                self.ignored
                    .insert(Ignored::UnknownHeader(at, Text::from(name)));
                Current::Unknown
            }
        };
        Ok(())
    }

    fn opcode(&mut self, entry: Entry) {
        let name = || Text::from(entry.name.as_slice());
        let skeleton = Skeleton::new(&entry.name);
        if let Some(skeleton) = &skeleton
            && skeleton.text.starts_with("hint_")
            // The one hint a player of a large instrument acts on.
            && skeleton.text != "hint_ram_based"
        {
            self.ignored.insert(Ignored::Hint(entry.at, name()));
            return;
        }
        match self.current {
            Current::Outside => {
                self.ignored
                    .insert(Ignored::OpcodeOutsideSection(entry.at, name()));
                return;
            }
            Current::Unknown => {
                self.ignored
                    .insert(Ignored::MisplacedOpcode(entry.at, name()));
                return;
            }
            _ => {}
        }
        if !self.seen.insert(entry.name.clone()) {
            self.ignored
                .insert(Ignored::RepeatedOpcode(entry.at, name()));
        }
        // `script` belongs to `<global>` and to the instrument (`opcodes/script`).
        if entry.name == b"script" {
            if self.current == Current::Global {
                if entry.value.is_empty() {
                    self.ignored.insert(Ignored::Malformed(entry.at, name()));
                } else {
                    self.sfz.script = Some(entry.value.as_slice().into());
                }
            } else {
                self.ignored
                    .insert(Ignored::MisplacedOpcode(entry.at, name()));
            }
            return;
        }
        match self.current {
            Current::Global => self.global.entries.push(entry),
            Current::Master => self.master.entries.push(entry),
            Current::Group => self.group.entries.push(entry),
            Current::Sample => {
                if entry.name == b"name" {
                    self.sample_name = Some(entry.value.as_slice().into());
                } else {
                    self.ignored
                        .insert(Ignored::MisplacedOpcode(entry.at, name()));
                }
            }
            _ => self.open.push(entry),
        }
    }

    fn region<E: core::error::Error>(&mut self, entries: Vec<Entry>) -> Result<(), ParseError<E>> {
        if self.sfz.regions.len() >= self.limits.regions {
            return Err(ParseError::TooManyRegions { at: self.at });
        }
        let levels = [
            (Level::Global, &self.global.entries),
            (Level::Master, &self.master.entries),
            (Level::Group, &self.group.entries),
            (Level::Region, &entries),
        ];
        let mut routed = Vec::new();
        let mut builder = Builder::new(self.limits.outputs, &mut self.ignored);
        for (level, list) in levels {
            for entry in list {
                // Bus levels under `<global>` are the instrument's, not a region's.
                match Skeleton::new(&entry.name) {
                    Some(s)
                        if matches!(s.text.as_str(), "directtomain" | "fxNtomain" | "fxNtomix") =>
                    {
                        routed.push((entry.clone(), s));
                    }
                    _ => builder.apply(level, entry),
                }
            }
        }
        let Built {
            mut region,
            sample,
            aside,
        } = builder.finish(self.offsets, self.at);
        for (entry, skeleton) in routed {
            let mut v = Value {
                name: &entry.name,
                text: &entry.value,
                at: entry.at,
                skeleton: &skeleton.text,
                ignored: &mut self.ignored,
            };
            if !effects::routing(&mut self.sfz.routing, &skeleton, &mut v) {
                let name = v.name();
                self.ignored.insert(Ignored::UnknownOpcode(entry.at, name));
            }
        }
        let Some(sample) = sample else {
            self.ignored
                .insert(Ignored::RegionWithoutSample(self.at, Text::from("region")));
            return Ok(());
        };
        let index = RegionIndex(u32::try_from(self.sfz.regions.len()).unwrap_or(u32::MAX));
        region.headers = HeaderIds {
            global: self.global.id,
            master: self.master.id,
            group: self.group.id,
        };
        self.metadata(index, region.headers, &aside);
        self.polyphony(index, region.headers, region.lifecycle.group, &aside.limit);
        self.samples.push((sample, self.default_path.clone()));
        self.sfz.regions.push(region);
        Ok(())
    }

    fn metadata(&mut self, index: RegionIndex, headers: HeaderIds, aside: &apply::Aside) {
        let metadata = &mut self.sfz.metadata;
        for (level, text) in &aside.labels {
            let header = match level {
                Level::Global => headers.global,
                Level::Master => headers.master,
                Level::Group => headers.group,
                Level::Region => None,
            };
            match header {
                Some(header) => metadata.headers.insert(header, text.clone()),
                None => metadata.regions.insert(index, text.clone()),
            };
        }
        if let Some(label) = &aside.switch_label {
            metadata.switches.insert(index, label.clone());
        }
        if let Some(checksum) = &aside.checksum {
            metadata.checksums.insert(index, checksum.clone());
        }
    }

    /// A limit stated under a header covers its regions together, or its `group` where one is
    /// set; one stated on a region covers its `group`, or the region alone
    /// (`opcodes/polyphony`; the `group` cases as sfizz reads them).
    fn polyphony(
        &mut self,
        index: RegionIndex,
        headers: HeaderIds,
        group: i32,
        limit: &apply::Limit,
    ) {
        let scope = |level: Level| match level {
            Level::Global => headers.global.map(PolyphonyScope::Header),
            _ if group != 0 => Some(PolyphonyScope::Group(group)),
            Level::Master => headers.master.map(PolyphonyScope::Header),
            Level::Group => headers.group.map(PolyphonyScope::Header),
            Level::Region => Some(PolyphonyScope::Region(index)),
        };
        let limits = &mut self.limits_by_scope;
        let mut on = |level: Level, set: &dyn Fn(&mut PolyphonyLimit)| {
            let Some(scope) = scope(level) else {
                return;
            };
            set(limits.entry(scope).or_insert(PolyphonyLimit {
                scope,
                voices: None,
                legato: None,
                note_voices: None,
                self_mask: true,
                stealing: None,
            }));
        };
        if let Some((level, n)) = limit.voices {
            on(level, &|l| l.voices = Some(n));
        }
        if let Some((level, x)) = limit.legato {
            on(level, &|l| l.legato = Some(x));
        }
        if let Some((level, n)) = limit.note_voices {
            on(level, &|l| l.note_voices = Some(n));
        }
        if let Some((level, x)) = limit.self_mask {
            on(level, &|l| l.self_mask = x);
        }
        if let Some((level, n)) = limit.stealing {
            on(level, &|l| l.stealing = Some(n));
        }
    }

    fn control(&mut self, entry: &Entry) {
        let at = entry.at;
        let text = Text::from(entry.name.as_slice());
        let Some(skeleton) = Skeleton::new(&entry.name) else {
            self.ignored.insert(Ignored::UnknownOpcode(at, text));
            return;
        };
        let number = skeleton.numbers.first().copied().unwrap_or(0);
        let mut v = Value {
            name: &entry.name,
            text: &entry.value,
            at,
            skeleton: &skeleton.text,
            ignored: &mut self.ignored,
        };
        let metadata = &mut self.sfz.metadata;
        let control = &mut self.sfz.control;
        match name::canonical(&skeleton.text) {
            "default_path" => {
                self.default_path = entry.value.clone();
            }
            "note_offset" => {
                if let Some(x) = v.integer() {
                    self.offsets.note = x;
                    control.note_offset = saturate(x);
                }
            }
            "octave_offset" => {
                if let Some(x) = v.integer() {
                    self.offsets.octave = x;
                    control.octave_offset = saturate(x);
                }
            }
            "sw_note_offset" => {
                if let Some(x) = v.integer() {
                    self.offsets.switch_note = x;
                    control.switch_note_offset = saturate(x);
                }
            }
            "sw_octave_offset" => {
                if let Some(x) = v.integer() {
                    self.offsets.switch_octave = x;
                    control.switch_octave_offset = saturate(x);
                }
            }
            name @ ("set_ccN" | "set_hdccN") => {
                let high_resolution = name == "set_hdccN";
                if let Some(x) = v.number() {
                    let number = SourceNumber::new(u16::try_from(number).unwrap_or(u16::MAX));
                    let value = Normalized::clamped(if high_resolution { x } else { x / 127.0 });
                    self.controllers.insert(
                        number,
                        SetController {
                            number,
                            value,
                            high_resolution,
                        },
                    );
                }
            }
            "label_ccN" => {
                if let Some(label) = v.text() {
                    metadata.controllers.insert(number, label);
                }
            }
            "label_keyN" => {
                if let Some(label) = v.text() {
                    metadata.keys.insert(number, label);
                }
            }
            "label_outputN" => {
                if let Some(label) = v.text() {
                    metadata.outputs.insert(number, label);
                }
            }
            "image" => apply::some(&mut metadata.image, v.text()),
            "load_mode" => apply::some(&mut metadata.load_mode, v.bounded(0, 1).map(|x| x as u8)),
            "load_start" => apply::some(&mut metadata.load_start, v.count()),
            "load_end" => apply::some(&mut metadata.load_end, v.count()),
            _ => {
                if !effects::routing(&mut self.sfz.routing, &skeleton, &mut v) {
                    let name = v.name();
                    self.ignored.insert(Ignored::MisplacedOpcode(at, name));
                }
            }
        }
    }

    fn curve(&mut self, entries: &[Entry]) {
        let mut index = None;
        let mut stated = BTreeMap::new();
        for entry in entries {
            let text = Text::from(entry.name.as_slice());
            let Some(skeleton) = Skeleton::new(&entry.name) else {
                self.ignored.insert(Ignored::UnknownOpcode(entry.at, text));
                continue;
            };
            let mut v = Value {
                name: &entry.name,
                text: &entry.value,
                at: entry.at,
                skeleton: &skeleton.text,
                ignored: &mut self.ignored,
            };
            match (skeleton.text.as_str(), skeleton.numbers.as_slice()) {
                ("curve_index", _) => {
                    // 0..6 are built in and cannot be written (`headers/curve`), so
                    // such a section is dropped.
                    if let Some(x) = v.integer() {
                        match u8::try_from(x) {
                            Ok(n @ 7..=254) => index = Some(n),
                            _ => {
                                let name = v.name();
                                v.ignored.insert(Ignored::OutOfRange(entry.at, name));
                                return;
                            }
                        }
                    }
                }
                ("vN", &[point @ 0..=127]) => {
                    if let Some(y) = v.number() {
                        stated.insert(point as u8, y);
                    }
                }
                _ => {
                    let name = v.name();
                    self.ignored
                        .insert(Ignored::MisplacedOpcode(entry.at, name));
                }
            }
        }
        // A curve with no index takes the next free one from 7.
        let index = index.or_else(|| {
            (7..=254)
                .find(|&n| CurveIndex::new(n).is_some_and(|i| !self.sfz.curves.contains_key(&i)))
        });
        if let Some(index) = index.and_then(CurveIndex::new) {
            self.sfz.curves.insert(index, Curve { stated });
        }
    }

    /// Names each region's sample, once every `<sample>` is read.
    fn sources(&mut self) {
        for (region, (sample, prefix)) in self.sfz.regions.iter_mut().zip(&self.samples) {
            region.source = if let Some(name) = sample.as_bytes().strip_prefix(b"*") {
                let generator = match name {
                    b"sine" => Some(Generator::Sine),
                    b"saw" => Some(Generator::Saw),
                    b"square" => Some(Generator::Square),
                    b"triangle" | b"tri" => Some(Generator::Triangle),
                    b"noise" => Some(Generator::Noise),
                    b"silence" => Some(Generator::Silence),
                    _ => None,
                };
                match generator {
                    Some(generator) => SampleRef::Generator(generator),
                    None => SampleRef::File(sample.clone()),
                }
            } else if self.sfz.embedded.contains_key(sample) {
                SampleRef::Embedded(sample.clone())
            } else {
                // A textual prefix (`opcodes/default_path`).
                let mut path = prefix.clone();
                for b in &mut path {
                    if *b == b'\\' {
                        *b = b'/';
                    }
                }
                path.extend_from_slice(sample.as_bytes());
                SampleRef::File(path.as_slice().into())
            };
        }
    }
}

fn saturate(x: i64) -> i32 {
    i32::try_from(x).unwrap_or(if x < 0 { i32::MIN } else { i32::MAX })
}

pub(crate) fn build<E: core::error::Error>(
    scan: Scan,
    limits: &Limits,
) -> Result<Sfz, ParseError<E>> {
    let mut state = State {
        limits,
        sfz: Sfz {
            files: scan.files,
            ..Sfz::default()
        },
        ignored: scan.ignored,
        current: Current::Outside,
        global: Section::default(),
        master: Section::default(),
        group: Section::default(),
        open: Vec::new(),
        at: Location::default(),
        seen: BTreeSet::new(),
        headers: 0,
        default_path: Vec::new(),
        offsets: Offsets::default(),
        controllers: BTreeMap::new(),
        samples: Vec::new(),
        sample_name: None,
        limits_by_scope: BTreeMap::new(),
    };
    for item in scan.items {
        match item {
            Item::Header(name, at) => state.header(&name, at)?,
            Item::Opcode(name, value, at) => state.opcode(Entry { name, value, at }),
            Item::Data(data, at) => match state.sample_name.take() {
                Some(name) => {
                    state.sfz.embedded.insert(name, data);
                }
                None => {
                    state
                        .ignored
                        .insert(Ignored::MisplacedOpcode(at, Text::from("data")));
                }
            },
        }
    }
    state.close()?;
    state.sources();
    state.sfz.control.controllers = state.controllers.into_values().collect();
    state.sfz.polyphony = state.limits_by_scope.into_values().collect();
    let mut ignored: Vec<Ignored> = state.ignored.into_iter().collect();
    ignored.sort_by_key(|i| (i.location().file, i.location().line));
    state.sfz.ignored = ignored;
    Ok(state.sfz)
}
