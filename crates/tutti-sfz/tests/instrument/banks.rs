//! A selector and a voice keep to the bank they were made for: a call with another is refused
//! and counted, whether the other bank has no such region or has another in its place.

use assert_no_alloc::assert_no_alloc;
use tutti_midi1::U7;
use tutti_sfz::{Inputs, Note, SoundingVoice, Voice, Window};
use tutti_sfz_file::SourceNumber;
use tutti_units::{Amplitude, Losses};

use crate::{Disk, Record, Rig, key, strikes};

/// Two regions, the second on key 61.
const OWN: &str = "<region> sample=*silence key=60 <region> sample=*sine key=61";
/// Banks to take for it: one with no second region, one with another in its place.
const OTHERS: [&str; 2] = [
    "<region> sample=*square key=61",
    "<region> sample=*silence key=60 <region> sample=*square key=61",
];

fn rig(text: &str) -> Rig {
    Rig::flat(text, Disk::default())
}

/// A voice of `OWN`'s second region, sounding.
fn sounding() -> (Rig, Voice<f32>) {
    let mut rig = rig(OWN);
    let on = rig.on(61);
    let mut voice = rig.voice(&on);
    assert!(rig.render(&mut voice, 64).iter().any(|&x| x != 0.0));
    (rig, voice)
}

/// Each call of a voice with another bank ends it, adds nothing and is counted; an idle voice
/// has nothing to refuse.
#[test]
fn a_voice_given_another_bank_ends_and_counts_it() {
    for other in OTHERS {
        let other = rig(other);
        let (mut own, mut voice) = sounding();
        let mine = std::mem::replace(&mut own.bank, other.bank.clone());
        let silent = own.render(&mut voice, 64);
        assert!(silent.iter().all(|&x| x == 0.0), "{silent:?}");
        assert!(voice.is_ended());
        assert_eq!(voice.losses(), Losses::refused(1));
        assert_no_alloc(|| voice.release(&other.bank));
        assert_eq!(voice.losses(), Losses::refused(1));
        own.bank = mine;

        let (_, mut voice) = sounding();
        assert_no_alloc(|| voice.release(&other.bank));
        assert!(voice.is_ended());
        assert_eq!(voice.losses(), Losses::refused(1));

        let (_, mut voice) = sounding();
        assert_no_alloc(|| voice.turn_off(&other.bank));
        assert!(voice.is_ended());
        assert_eq!(voice.losses(), Losses::refused(1));
    }
}

/// A strike started over a bank it is not of starts nothing and ends what sounded.
#[test]
fn a_strike_of_another_bank_starts_nothing() {
    for other in OTHERS {
        let other = rig(other);
        let (mut own, mut voice) = sounding();
        let strike = strikes(&own.on(61))[0];
        let inputs = Inputs {
            instrument: own.selector.state(),
            world: &own.world,
            sinc: &own.sinc,
            window: &Window::new(),
        };
        assert_no_alloc(|| voice.start(&other.bank, strike, &inputs));
        assert!(voice.is_ended());
        assert_eq!(voice.losses(), Losses::refused(1));
        assert_no_alloc(|| voice.start(&own.bank, strike, &inputs));
        assert!(!voice.is_ended());
    }
}

/// A clone of a bank is the same bank.
#[test]
fn a_clone_is_the_same_bank() {
    let (mut own, mut voice) = sounding();
    own.bank = own.bank.clone();
    assert!(own.render(&mut voice, 64).iter().any(|&x| x != 0.0));
    assert_eq!(voice.losses(), Losses::ZERO);
}

/// A message that comes to a selector with another bank asks nothing, changes nothing and is
/// counted.
#[test]
fn a_selector_given_another_bank_asks_nothing() {
    for other in OTHERS {
        let other = rig(other);
        let mut own = rig(OWN);
        let note = Note {
            channel: own.channel,
            key: key(61),
            velocity: U7::MAX,
        };
        let mut out = Record(Vec::with_capacity(16));
        let (selector, world) = (&mut own.selector, &own.world);
        assert_no_alloc(|| {
            selector.note_on(&other.bank, note, world, &mut out);
            selector.note_off(
                &other.bank,
                note.channel,
                note.key,
                U7::MAX,
                world,
                &mut out,
            );
            let number = SourceNumber::new(64);
            selector.controller(
                &other.bank,
                note.channel,
                [note.channel],
                &[number],
                world,
                &mut out,
            );
        });
        assert_eq!(out.0, []);
        assert_eq!(selector.losses(), Losses::refused(3));
        assert_eq!(strikes(&own.on(61)).len(), 1);
    }
}

/// A region number a bank does not have is no region, and a limit passes over it.
#[test]
fn a_region_a_bank_does_not_have_is_no_region() {
    let first = strikes(&rig(OWN).on(60))[0].region;
    let second = strikes(&rig(OWN).on(61))[0].region;
    let one = rig("<region> sample=*sine polyphony=1");
    assert!(one.bank.region(first).is_some());
    assert!(one.bank.region(second).is_none());
    let mut sounding = [SoundingVoice {
        region: second,
        key: key(61),
        velocity: U7::MAX,
        released: false,
        level: Amplitude::new(1.0).unwrap(),
        age_order: 0,
        gives_way: false,
    }];
    assert!(one.bank.admit(first, key(61), U7::MAX, &mut sounding));
    assert!(!sounding[0].gives_way);
    assert!(!one.bank.admit(second, key(61), U7::MAX, &mut sounding));
}
