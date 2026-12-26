//! Which voices give way.

use crate::Rig;
use tutti_midi1::U7;
use tutti_sfz::SoundingVoice;
use tutti_sfz_file::RegionIndex;
use tutti_units::Amplitude;

struct Playing {
    rig: Rig,
    regions: Vec<RegionIndex>,
    voices: Vec<SoundingVoice>,
}

impl Playing {
    fn new(text: &str) -> Self {
        let mut rig = Rig::new(text);
        // The indices of the regions, from a key that starts each.
        let regions = crate::strikes(&rig.on(0))
            .iter()
            .map(|s| s.region)
            .collect();
        rig.selector.reset();
        Self {
            rig,
            regions,
            voices: Vec::with_capacity(16),
        }
    }

    /// Admits a voice and adds it; answers which of the earlier ones give way, or `None` where
    /// the new one may not start.
    fn play(&mut self, region: usize, key: u8, velocity: u8) -> Option<Vec<usize>> {
        let region = self.regions[region];
        let velocity = U7::new(velocity).unwrap();
        let bank = &self.rig.bank;
        let voices = &mut self.voices;
        let may = assert_no_alloc::assert_no_alloc(|| {
            bank.admit(region, crate::key(key), velocity, voices)
        });
        if !may {
            return None;
        }
        let gone = self
            .voices
            .iter()
            .filter(|v| v.gives_way)
            .map(|v| v.age_order as usize)
            .collect();
        self.voices.retain(|v| !v.gives_way);
        let age_order = self
            .voices
            .iter()
            .map(|v| v.age_order + 1)
            .max()
            .unwrap_or(0);
        self.voices.push(SoundingVoice {
            region,
            key: crate::key(key),
            velocity,
            released: false,
            level: Amplitude::new(1.0).unwrap(),
            age_order,
            gives_way: false,
        });
        Some(gone)
    }
}

/// Spec: sfz-synth/opcode/polyphony
#[test]
fn a_full_group_gives_up_released_then_quietest_then_oldest() {
    let mut p = Playing::new(
        "<group> sample=*silence polyphony=3 <region> <group> sample=*silence <region>",
    );
    for key in [60, 61, 62] {
        assert_eq!(p.play(0, key, 100), Some(vec![]));
    }
    assert_eq!(p.play(1, 63, 100), Some(vec![]), "another group");
    assert_eq!(p.play(0, 64, 100), Some(vec![0]), "the oldest");
    p.voices[1].level = Amplitude::new(0.5).unwrap(); // voice 2
    assert_eq!(p.play(0, 65, 100), Some(vec![2]), "the quietest");
    p.voices[3].released = true; // voice 5
    p.voices[0].level = Amplitude::new(0.1).unwrap();
    assert_eq!(
        p.play(0, 66, 100),
        Some(vec![5]),
        "the released, not voice 1, the quietest"
    );
}

/// Spec: sfz-synth/opcode/note_polyphony, sfz-synth/opcode/note_selfmask,
/// sfz-synth/value/note_selfmask/on, sfz-synth/value/note_selfmask/off
#[test]
fn note_polyphony_counts_one_key() {
    let mut p = Playing::new("<region> sample=*silence group=1 note_polyphony=2");
    assert_eq!(p.play(0, 60, 90), Some(vec![]));
    assert_eq!(p.play(0, 60, 40), Some(vec![]));
    assert_eq!(p.play(0, 61, 10), Some(vec![]), "another key");
    assert_eq!(p.play(0, 60, 95), Some(vec![1]), "the softest");
    assert_eq!(p.play(0, 60, 1), Some(vec![]), "masks no louder voice");

    let mut p = Playing::new("<region> sample=*silence group=1 note_polyphony=2 note_selfmask=off");
    p.play(0, 60, 90);
    p.play(0, 60, 40);
    assert_eq!(p.play(0, 60, 1), Some(vec![0]), "the oldest");

    let mut p = Playing::new("<region> sample=*silence group=1 note_polyphony=1");
    p.play(0, 60, 50);
    assert_eq!(
        p.play(0, 60, 50),
        Some(vec![0]),
        "an equal velocity gives way"
    );
}

/// Spec: sfz-synth/opcode/polyphony
#[test]
fn legato_priorities_choose_one_voice() {
    let mut p = Playing::new("<region> sample=*silence group=1 polyphony=legato_high");
    p.play(0, 60, 1);
    assert_eq!(p.play(0, 59, 1), None);
    assert_eq!(p.play(0, 62, 1), Some(vec![0]));
    let mut p = Playing::new("<region> sample=*silence group=1 polyphony=legato_low");
    p.play(0, 60, 1);
    assert_eq!(p.play(0, 61, 1), None);
    assert_eq!(p.play(0, 58, 1), Some(vec![0]));
    let mut p = Playing::new("<region> sample=*silence group=1 polyphony=legato_last");
    p.play(0, 60, 1);
    assert_eq!(p.play(0, 59, 1), Some(vec![0]));
}

/// A limit of no voices admits none, and asks no sounding one to give way.
///
/// Spec: sfz-synth/opcode/note_polyphony, sfz-synth/opcode/polyphony
#[test]
fn a_limit_of_zero_admits_nothing() {
    for limit in ["note_polyphony=0", "polyphony=0"] {
        let mut p = Playing::new(&format!("<region> sample=*silence group=1 {limit}"));
        assert_eq!(p.play(0, 60, 100), None, "{limit}");
    }
    // A voice already there, started before the limit applied, is left sounding.
    let mut p = Playing::new("<region> sample=*silence group=1 note_polyphony=0");
    p.voices.push(SoundingVoice {
        region: p.regions[0],
        key: crate::key(60),
        velocity: U7::new(1).unwrap(),
        released: false,
        level: Amplitude::new(1.0).unwrap(),
        age_order: 0,
        gives_way: false,
    });
    assert_eq!(p.play(0, 60, 100), None);
    assert!(!p.voices[0].gives_way);
}
