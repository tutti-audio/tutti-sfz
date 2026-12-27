//! Which regions a message starts.

use crate::{Disk, Order, Rig, key, releases, starts, strikes};
use tutti_midi1::{MidiChannel, U7};
use tutti_sfz::{Note, Selector, Transport};
use tutti_sfz_file::SourceNumber;
use tutti_units::{Beat, Bpm, Db};

const NONE: [usize; 0] = [];

/// Spec: sfz-synth/opcode/key, sfz-synth/opcode/lokey, sfz-synth/opcode/hikey,
/// sfz-synth/opcode/lovel, sfz-synth/opcode/hivel, sfz-synth/opcode/lochan,
/// sfz-synth/opcode/hichan, sfz-synth/header/region, sfz-synth/header/group,
/// sfz-synth/header/global, sfz-synth/header/master
#[test]
fn key_velocity_and_channel_ranges() {
    let mut rig = Rig::new(
        "<global> sample=*silence <master> lochan=1 hichan=2 <group> lovel=64 hivel=100
         <region> lokey=c4 hikey=d4 <region> key=60",
    );
    assert_eq!(starts(&rig.on_at(60, 64)), [0, 1]);
    assert_eq!(starts(&rig.on_at(62, 100)), [0]);
    for (k, velocity) in [(59, 64), (63, 64), (60, 63), (60, 101)] {
        assert_eq!(starts(&rig.on_at(k, velocity)), NONE, "{k} {velocity}");
    }
    rig.channel = tutti_midi1::MidiChannel::new(1).unwrap();
    assert_eq!(starts(&rig.on_at(61, 80)), [0]);
    rig.channel = tutti_midi1::MidiChannel::new(2).unwrap();
    assert_eq!(starts(&rig.on_at(61, 80)), NONE);
}

/// Spec: sfz-synth/opcode/loccN, sfz-synth/opcode/hiccN, sfz-synth/opcode/lohdccN,
/// sfz-synth/opcode/hihdccN, sfz-synth/opcode/lobend, sfz-synth/opcode/hibend,
/// sfz-synth/opcode/lochanaft, sfz-synth/opcode/hichanaft, sfz-synth/opcode/lopolyaft,
/// sfz-synth/opcode/hipolyaft, sfz-synth/opcode/loprog, sfz-synth/opcode/hiprog
#[test]
fn channel_state_ranges() {
    let mut rig = Rig::new(
        "<global> sample=*silence key=60
         <region> locc1=10 hicc1=20
         <region> lohdcc2=0.5 hihdcc2=0.6
         <region> lobend=-4096 hibend=0
         <region> lochanaft=30 hichanaft=40
         <region> lopolyaft=50 hipolyaft=60
         <region> loprog=3 hiprog=4",
    );
    // At rest only the bend range, which has 0 in it, holds.
    assert_eq!(starts(&rig.on(60)), [2]);
    rig.cc(1, 10);
    rig.cc(2, 70); // 70/127 = 0.551
    assert_eq!(starts(&rig.on(60)), [0, 1, 2]);
    rig.cc(1, 21);
    rig.cc(2, 77); // 0.606
    rig.here().wheel = 0.01;
    assert_eq!(starts(&rig.on(60)), NONE);
    rig.here().wheel = -0.5;
    assert_eq!(starts(&rig.on(60)), [2]);
    rig.here().wheel = -0.51;
    rig.here().pressure = 40;
    rig.here().program = 4;
    assert_eq!(starts(&rig.on(60)), [3, 5]);
    rig.here().pressure = 41;
    rig.here().program = 5;
    rig.here().polyphonic[60] = 55;
    assert_eq!(starts(&rig.on(60)), [4]);
}

/// Spec: sfz-synth/opcode/lobpm, sfz-synth/opcode/hibpm
#[test]
fn tempo_range_is_closed_below_and_open_above() {
    let mut rig = Rig::new("<region> sample=*silence key=60 lobpm=100 hibpm=120");
    assert_eq!(starts(&rig.on(60)), NONE, "no transport");
    for (tempo, sounds) in [(99.9, false), (100.0, true), (119.9, true), (120.0, false)] {
        rig.world.transport = Some(Transport {
            tempo: Bpm::new(tempo).unwrap(),
            position: Beat::new(0.0),
            playing: true,
        });
        assert_eq!(!starts(&rig.on(60)).is_empty(), sounds, "{tempo}");
    }
}

/// The page's two round-robin instruments: `lorand`/`hirand` divide one draw a note, and
/// `seq_position` steps through `seq_length`.
///
/// Spec: sfz-synth/opcode/lorand, sfz-synth/opcode/hirand, sfz-synth/opcode/seq_length,
/// sfz-synth/opcode/seq_position
#[test]
fn random_and_sequence_pick_one_region() {
    let mut rig = Rig::new(
        "<global> sample=*silence
         <region> key=60 lorand=0 hirand=0.25
         <region> key=60 lorand=0.25 hirand=1
         <region> key=62 seq_length=3 seq_position=1
         <region> key=62 seq_length=3 seq_position=2
         <region> key=62 seq_length=3 seq_position=3",
    );
    let mut first = 0;
    for _ in 0..400 {
        let got = starts(&rig.on(60));
        assert_eq!(got.len(), 1, "one draw picks one region");
        first += usize::from(got[0] == 0);
        rig.off(60);
    }
    // 400 draws of probability 1/4: 100, within five standard deviations (8.7).
    assert!((57..=143).contains(&first), "{first}");
    let steps: Vec<_> = (0..6).flat_map(|_| starts(&rig.on(62))).collect();
    assert_eq!(steps, [2, 3, 4, 2, 3, 4]);
}

/// Spec: sfz-synth/opcode/lotimer, sfz-synth/opcode/hitimer
#[test]
fn timers_count_from_the_last_start_of_the_group() {
    let mut rig = Rig::new(
        "<global> sample=*silence
         <region> key=60 group=1 lotimer=1
         <region> key=61 group=2 hitimer=1",
    );
    assert_eq!(starts(&rig.on(60)), [0], "nothing started yet");
    rig.world.now = 0.9;
    assert_eq!(starts(&rig.on(60)), NONE);
    rig.world.now = 1.0;
    assert_eq!(starts(&rig.on(60)), [0]);
    assert_eq!(starts(&rig.on(61)), [1], "group 2 has its own timer");
    rig.world.now = 2.5;
    assert_eq!(starts(&rig.on(61)), NONE);
}

/// Spec: sfz-synth/opcode/sw_lokey, sfz-synth/opcode/sw_hikey, sfz-synth/opcode/sw_last,
/// sfz-synth/opcode/sw_default, sfz-synth/opcode/sw_lolast, sfz-synth/opcode/sw_hilast
#[test]
fn a_key_switch_chooses_until_the_next() {
    let mut rig = Rig::new(
        "<global> sample=*silence sw_lokey=24 sw_hikey=28 sw_default=24
         <region> key=60 sw_last=24
         <region> key=60 sw_last=25
         <region> key=60 sw_lolast=26 sw_hilast=27",
    );
    assert_eq!(starts(&rig.on(60)), [0]);
    for (switch, chosen) in [(25, 1), (26, 2), (27, 2), (24, 0)] {
        rig.on(switch);
        rig.off(switch);
        assert_eq!(starts(&rig.on(60)), [chosen], "switch {switch}");
    }
    rig.on(28);
    assert_eq!(starts(&rig.on(60)), NONE, "a switch no region has");
}

/// Spec: sfz-synth/opcode/sw_down, sfz-synth/opcode/sw_up, sfz-synth/opcode/sw_previous
#[test]
fn switches_on_keys_down_and_the_key_before() {
    let mut rig = Rig::new(
        "<global> sample=*silence
         <region> key=60 sw_down=30
         <region> key=60 sw_up=30
         <region> key=62 sw_previous=60",
    );
    assert_eq!(starts(&rig.on(60)), [1]);
    assert_eq!(starts(&rig.on(62)), [2]);
    assert_eq!(starts(&rig.on(62)), NONE);
    rig.on(30);
    assert_eq!(starts(&rig.on(60)), [0]);
    rig.off(30);
    assert_eq!(starts(&rig.on(60)), [1]);
}

/// Spec: sfz-synth/opcode/sw_vel, sfz-synth/value/sw_vel/current,
/// sfz-synth/value/sw_vel/previous
#[test]
fn sw_vel_previous_uses_the_velocity_before() {
    let mut rig = Rig::new(
        "<global> sample=*silence lovel=100
         <region> key=62 sw_vel=previous
         <region> key=62 sw_vel=current",
    );
    rig.on_at(60, 120);
    let got = rig.on_at(62, 10);
    assert_eq!(starts(&got), [0]);
    assert_eq!(strikes(&got)[0].note.velocity.get(), 120);
    let got = rig.on_at(62, 110);
    assert_eq!(starts(&got), [1], "the velocity before is 10");
    assert_eq!(strikes(&got)[0].note.velocity.get(), 110);
}

/// Spec: sfz-synth/opcode/trigger, sfz-synth/value/trigger/attack,
/// sfz-synth/value/trigger/first, sfz-synth/value/trigger/legato
#[test]
fn first_and_legato_count_the_other_keys() {
    let mut rig = Rig::new(
        "<global> sample=*silence
         <region> trigger=attack <region> trigger=first <region> trigger=legato",
    );
    assert_eq!(starts(&rig.on(60)), [0, 1]);
    assert_eq!(starts(&rig.on(62)), [0, 2]);
    rig.off(60);
    rig.off(62);
    assert_eq!(starts(&rig.on(64)), [0, 1]);
}

/// A note-on gives the record its voices carry, the release region's that a pedal starts
/// later among them, where the note-on started none: a key struck again under the pedal is
/// told apart from the note before.
///
/// Spec: sfz-synth/value/trigger/release, sfz-synth/opcode/rt_dead
#[test]
fn a_note_on_gives_the_record_of_its_later_voices() {
    let mut rig = Rig::new("<region> sample=*silence key=60 trigger=release rt_dead=on");
    let note = Note {
        channel: rig.channel,
        key: key(60),
        velocity: U7::new(100).unwrap(),
    };
    let mut records = Vec::with_capacity(2);
    rig.cc(64, 127);
    for _ in 0..2 {
        let on = rig.call(|s, bank, world, out| {
            records.push(s.note_on(bank, note, world, out));
        });
        assert_eq!(starts(&on), NONE);
        rig.off(60);
    }
    let lifted: Vec<_> = strikes(&rig.cc(64, 0))
        .iter()
        .map(|strike| Some(strike.record))
        .collect();
    assert_eq!(lifted, records);
    assert_ne!(records[0], records[1]);
}

/// A release region sounds at note-off with the note-on's velocity, and only while the note's
/// voices sound unless `rt_dead=on`.
///
/// Spec: sfz-synth/value/trigger/release, sfz-synth/opcode/rt_dead, sfz-synth/value/rt_dead/on,
/// sfz-synth/value/rt_dead/off
#[test]
fn release_regions_follow_the_note() {
    let mut rig = Rig::new(
        "<global> sample=*silence key=60
         <region>
         <region> trigger=release lovel=90
         <region> trigger=release rt_dead=on
         <region> trigger=release rt_dead=off",
    );
    let on = rig.on_at(60, 90);
    assert_eq!(starts(&on), [0]);
    let off = rig.off(60);
    assert_eq!(releases(&off), [0]);
    assert_eq!(starts(&off), [1, 2, 3]);
    let strike = strikes(&off)[0];
    assert_eq!(strike.note.velocity.get(), 90);
    assert_eq!(strike.record, strikes(&on)[0].record);
    rig.world.sounding = false;
    rig.on_at(60, 90);
    assert_eq!(starts(&rig.off(60)), [2]);
}

/// Spec: sfz-synth/value/trigger/release_key, sfz-synth/opcode/sustain_cc,
/// sfz-synth/opcode/sustain_lo, sfz-synth/opcode/sustain_sw, sfz-synth/value/sustain_sw/on,
/// sfz-synth/value/sustain_sw/off
#[test]
fn the_sustain_pedal_delays_a_release() {
    let mut rig = Rig::new(
        "<global> sample=*silence key=60
         <region>
         <region> sustain_sw=off
         <region> sustain_cc=2 sustain_lo=100
         <region> trigger=release sustain_sw=on
         <region> trigger=release_key",
    );
    rig.on(60);
    rig.cc(64, 127);
    rig.cc(2, 99);
    let off = rig.off(60);
    assert_eq!(releases(&off), [1, 2], "64 down; CC 2 below its threshold");
    assert_eq!(starts(&off), [4], "release_key ignores the pedal");
    let up = rig.cc(64, 0);
    assert_eq!(releases(&up), [0]);
    assert_eq!(starts(&up), [3]);
    rig.on(60);
    rig.cc(2, 100);
    let off = rig.off(60);
    assert_eq!(releases(&off), [0, 1]);
}

/// Sostenuto takes only the keys down when the pedal goes down.
///
/// Spec: sfz-synth/opcode/sostenuto_cc, sfz-synth/opcode/sostenuto_lo,
/// sfz-synth/opcode/sostenuto_sw, sfz-synth/value/sostenuto_sw/on,
/// sfz-synth/value/sostenuto_sw/off
#[test]
fn sostenuto_takes_the_keys_down_at_that_moment() {
    let mut rig = Rig::new(
        "<global> sample=*silence
         <region> <region> sostenuto_sw=off
         <region> sostenuto_cc=67 sostenuto_lo=10 sostenuto_sw=on",
    );
    rig.on(60);
    rig.cc(66, 127);
    rig.cc(67, 9);
    rig.on(62);
    assert_eq!(releases(&rig.off(62)), [0, 1, 2], "struck after the pedal");
    assert_eq!(releases(&rig.off(60)), [1, 2], "taken by 66; 67 below 10");
    assert_eq!(releases(&rig.cc(66, 0)), [0]);
    rig.on(64);
    rig.cc(67, 10);
    assert_eq!(releases(&rig.off(64)), [0, 1]);
    assert_eq!(releases(&rig.cc(67, 0)), [2]);
}

/// Spec: sfz-synth/opcode/on_loccN, sfz-synth/opcode/start_loccN, sfz-synth/opcode/on_hiccN,
/// sfz-synth/opcode/start_hiccN, sfz-synth/opcode/on_lohdccN,
/// sfz-synth/opcode/start_lohdccN, sfz-synth/opcode/on_hihdccN,
/// sfz-synth/opcode/start_hihdccN, sfz-synth/opcode/stop_loccN, sfz-synth/opcode/stop_hiccN,
/// sfz-synth/opcode/stop_lohdccN, sfz-synth/opcode/stop_hihdccN
#[test]
fn a_controller_starts_and_stops_regions() {
    let mut rig = Rig::new(
        "<global> sample=*silence
         <region> on_locc4=64 on_hicc4=127 pitch_keycenter=50
         <region> start_locc4=64 start_hicc4=127
         <region> on_lohdcc5=0.5 on_hihdcc5=1
         <region> start_lohdcc5=0.5 start_hihdcc5=1
         <region> key=60 stop_locc6=10 stop_hicc6=20
         <region> key=61 stop_lohdcc6=0.5 stop_hihdcc6=1",
    );
    let got = rig.cc(4, 64);
    assert_eq!(starts(&got), [0, 1]);
    let strike = strikes(&got)[0];
    assert_eq!(
        (strike.note.key.get(), strike.note.velocity.get()),
        (50, 127)
    );
    assert_eq!(starts(&rig.cc(4, 64)), NONE, "the value did not change");
    assert_eq!(starts(&rig.cc(4, 63)), NONE);
    assert_eq!(starts(&rig.cc(5, 64)), [2, 3]);
    assert_eq!(
        starts(&rig.on(60)),
        [4],
        "a key does not start an on_loccN region"
    );
    assert_eq!(rig.cc(6, 10), [Order::Stop(4)]);
    assert_eq!(rig.cc(6, 64), [Order::Stop(5)]);
}

/// A new region's `group` turns off what has it in `off_by`; group 0 turns off nothing.
///
/// Spec: sfz-synth/opcode/group, sfz-synth/opcode/polyphony_group, sfz-synth/opcode/off_by,
/// sfz-synth/opcode/offby
#[test]
fn a_new_group_chokes_before_it_starts() {
    let mut rig = Rig::new(
        "<global> sample=*silence
         <region> key=60 group=1 off_by=2
         <region> key=61 polyphony_group=2 offby=1
         <region> key=61 polyphony_group=2
         <region> key=62",
    );
    let got = rig.on(61);
    assert_eq!(got[0], Order::Choke(2), "before the start, once");
    assert_eq!(starts(&got), [1, 2]);
    assert_eq!(got.len(), 3);
    assert_eq!(rig.on(60)[0], Order::Choke(1));
    assert_eq!(rig.on(62).len(), 1);
}

/// `rt_decay` takes its decibels for each second the key was down; the stages of `rt_decayN`
/// each for their own time.
///
/// Spec: sfz-synth/opcode/rt_decay, sfz-synth/opcode/rt_decayN, sfz-synth/opcode/rt_decayN_time
#[test]
fn release_decay_grows_with_the_time_down() {
    let mut rig = Rig::new(
        "<global> sample=*silence key=60 trigger=release
         <region> rt_decay=6
         <region> rt_decay1=12 rt_decay1_time=1 rt_decay2=2",
    );
    rig.on(60);
    rig.world.now = 2.5;
    let got = strikes(&rig.off(60));
    assert_eq!(got[0].attenuation, Db::new(15.0));
    assert_eq!(got[1].attenuation, Db::new(12.0 + 1.5 * 2.0));
}

/// Spec: sfz-synth/opcode/note_offset, sfz-synth/opcode/octave_offset,
/// sfz-synth/opcode/sw_note_offset, sfz-synth/opcode/sw_octave_offset,
/// sfz-synth/opcode/set_ccN, sfz-synth/opcode/set_hdccN, sfz-synth/opcode/set_realccN,
/// sfz-synth/directive/define, sfz-synth/header/control
#[test]
fn control_header_sets_offsets_and_controllers() {
    let mut rig = Rig::new(
        "#define $K 60
         <control> note_offset=1 octave_offset=1 sw_note_offset=2 sw_octave_offset=1
         set_cc20=127 set_hdcc21=0.25 set_realcc22=0.75
         <global> sample=*silence sw_lokey=20 sw_hikey=22 sw_default=22
         <region> key=$K locc20=127 locc21=31 hicc21=32 locc22=95 sw_last=22",
    );
    // Keys move by 1 + 12; switch keys by that and 2 + 12 more.
    assert_eq!(starts(&rig.on(73)), [0]);
    assert_eq!(starts(&rig.on(60)), NONE);
    rig.on(48);
    assert_eq!(starts(&rig.on(73)), NONE, "switch 48 is 21, not 22");
    rig.on(49);
    assert_eq!(starts(&rig.on(73)), [0]);
}

/// A clone of a selector has the room of the one it is made from: its first note-on allocates
/// nothing. `Rig` calls the selector under `assert_no_alloc`.
#[test]
fn a_clone_allocates_nothing_on_its_first_note() {
    let mut rig = Rig::new("<region> sample=*silence key=60 <region> sample=*silence key=60");
    rig.selector = rig.selector.clone();
    assert_eq!(starts(&rig.on(60)), [0, 1]);
}

/// Spec: sfz-synth/opcode/sw_last, sfz-synth/opcode/sw_lokey, sfz-synth/opcode/sw_hikey
#[test]
fn the_last_switch_key_is_read() {
    let mut rig = Rig::new(
        "<global> sample=*silence sw_lokey=24 sw_hikey=26 sw_default=24
         <region> key=60 sw_last=24 <region> key=60 sw_last=26",
    );
    assert_eq!(rig.selector.last_switch(), None, "a default is no press");
    for (pressed, want) in [(26, 26), (60, 26), (24, 24), (27, 24)] {
        rig.on(pressed);
        rig.off(pressed);
        assert_eq!(
            rig.selector.last_switch(),
            Some(crate::key(want)),
            "{pressed}"
        );
    }
    rig.selector.reset();
    assert_eq!(rig.selector.last_switch(), None);
}

/// A message of an MPE Manager Channel reaches the channels of its zone: the pedal of each
/// lets go of what waited there, and the `on_loccN` region starts once, on the channel the
/// message came on.
#[test]
fn a_message_that_reaches_a_zone_moves_each_pedal_and_triggers_once() {
    let mut rig = Rig::new(
        "<region> sample=*silence lokey=0 hikey=127
         <region> sample=*silence hikey=0 lokey=0 on_locc64=0 on_hicc64=63
         <region> sample=*silence lokey=0 hikey=127 trigger=release",
    );
    let zone = [0, 1, 2].map(|c| MidiChannel::new(c).unwrap());
    let pedal = |rig: &mut Rig, value: u8| {
        for member in zone {
            rig.world.channels[usize::from(member.get())].controllers[64] =
                f64::from(value) / 127.0;
        }
        rig.call(|s, bank, world, out| {
            s.controller(bank, zone[0], zone, &[SourceNumber::new(64)], world, out);
        })
    };
    assert_eq!(pedal(&mut rig, 127), []);
    let mut struck = Vec::new();
    for member in &zone[1..] {
        rig.channel = *member;
        let on = rig.on(60);
        struck.push(strikes(&on)[0]);
        assert!(
            releases(&rig.off(60)).is_empty(),
            "the pedal keeps the note"
        );
    }
    let up = pedal(&mut rig, 0);
    assert_eq!(
        up.iter()
            .filter_map(|o| match o {
                Order::Release(record, _) => Some(*record),
                _ => None,
            })
            .collect::<Vec<_>>(),
        struck.iter().map(|s| s.record).collect::<Vec<_>>()
    );
    let triggered: Vec<_> = strikes(&up)
        .iter()
        .map(|s| (usize::from(s.region), s.note.channel.get()))
        .collect();
    assert_eq!(triggered, [(2, 1), (2, 2), (1, 0)]);
}

/// `lochan` and `hichan` are asked of the channel a message came on, for `on_loccN` and for
/// `stop_loccN`, whatever it reaches.
#[test]
fn a_controllers_regions_are_asked_of_the_messages_channel() {
    let mut rig = Rig::new(
        "<region> sample=*silence hikey=0 lokey=0 lochan=2 hichan=2 on_locc20=64 on_hicc20=127
         <region> sample=*silence hikey=0 lokey=0 lochan=2 hichan=2 stop_locc21=64 stop_hicc21=127",
    );
    // Channel 0 manages a zone with channel 1, whose own messages reach itself alone.
    let send = |rig: &mut Rig, from: u8, number: u16| {
        let reached = (from..2).map(|c| MidiChannel::new(c).unwrap());
        for member in reached.clone() {
            rig.world.channels[usize::from(member.get())].controllers[usize::from(number)] = 1.0;
        }
        rig.call(|s, bank, world, out| {
            let from = MidiChannel::new(from).unwrap();
            s.controller(
                bank,
                from,
                reached,
                &[SourceNumber::new(number)],
                world,
                out,
            );
        })
    };
    assert_eq!(send(&mut rig, 0, 20), []);
    assert_eq!(send(&mut rig, 0, 21), []);
    for number in [20, 21] {
        rig.channel = MidiChannel::new(1).unwrap();
        assert_eq!(rig.cc(number, 0), []);
    }
    assert_eq!(starts(&send(&mut rig, 1, 20)).len(), 1);
    assert_eq!(send(&mut rig, 1, 21), [Order::Stop(1)]);
}

/// The records and regions of the voices still sounding after `orders`: each choke turns off
/// those of the regions that have its group in `off_by`, and each start adds one.
fn ringing(rig: &Rig, orders: &[Order]) -> Vec<(u8, usize)> {
    let mut voices = Vec::new();
    for order in orders {
        match order {
            Order::Start(strike) => voices.push((strike.note.key.get(), strike.region)),
            Order::Choke(group) => voices
                .retain(|&(_, region)| rig.bank.region(region).unwrap().lifecycle.off_by != *group),
            _ => {}
        }
    }
    voices
        .into_iter()
        .map(|(key, region)| (key, usize::from(region)))
        .collect()
}

/// Release regions whose own group turns them off all sound when one message lets their notes
/// go: a pedal, over one channel or a zone, and All Notes Off.
#[test]
fn a_message_that_ends_several_notes_lets_every_release_region_sound() {
    let text = "<region> sample=*silence
                <region> sample=*silence trigger=release group=1 off_by=1";
    let all = [(60, 0), (64, 0), (60, 1), (64, 1)];

    let mut rig = Rig::new(text);
    let mut orders = rig.cc(64, 127);
    for k in [60, 64] {
        orders.extend(rig.on(k));
    }
    for k in [60, 64] {
        orders.extend(rig.off(k));
    }
    let lifted = rig.cc(64, 0);
    let turned: Vec<_> = lifted
        .iter()
        .filter(|o| !matches!(o, Order::Release(..)))
        .collect();
    assert_eq!(*turned[0], Order::Choke(1), "before the starts, once");
    assert_eq!(turned.len(), 3);
    orders.extend(lifted);
    assert_eq!(ringing(&rig, &orders), all);

    let mut rig = Rig::new(text);
    let mut orders = Vec::new();
    for k in [60, 64] {
        orders.extend(rig.on(k));
    }
    orders.extend(rig.call(|s, bank, world, out| {
        let velocity = U7::new(64).unwrap();
        s.all_notes_off(bank, MidiChannel::all(), velocity, world, out);
    }));
    assert_eq!(ringing(&rig, &orders), all);

    // The pedal of an MPE Manager Channel, over the notes of two member channels.
    let mut rig = Rig::new(text);
    let zone = [0, 1, 2].map(|c| MidiChannel::new(c).unwrap());
    let pedal = |rig: &mut Rig, value: f64| {
        for member in zone {
            rig.world.channels[usize::from(member.get())].controllers[64] = value;
        }
        rig.call(|s, bank, world, out| {
            s.controller(bank, zone[0], zone, &[SourceNumber::new(64)], world, out);
        })
    };
    let mut orders = pedal(&mut rig, 1.0);
    for (member, k) in zone[1..].iter().zip([60, 64]) {
        rig.channel = *member;
        orders.extend(rig.on(k));
        orders.extend(rig.off(k));
    }
    orders.extend(pedal(&mut rig, 0.0));
    assert_eq!(ringing(&rig, &orders), all);
}

/// One message that moves several pedals is one message: the notes each let go all sound.
#[test]
fn a_message_that_moves_several_controllers_turns_off_before_it_starts() {
    let mut rig = Rig::new(
        "<region> sample=*silence key=60
         <region> sample=*silence key=60 trigger=release group=1 off_by=1
         <region> sample=*silence key=62 sustain_cc=2
         <region> sample=*silence key=62 sustain_cc=2 trigger=release group=1 off_by=1
         <region> sample=*silence on_locc2=0 on_hicc2=0 on_locc64=0 on_hicc64=0
                  seq_length=2 seq_position=1",
    );
    let mut orders = rig.cc(64, 127);
    orders.extend(rig.cc(2, 127));
    for k in [60, 62] {
        orders.extend(rig.on(k));
        orders.extend(rig.off(k));
    }
    let both = |rig: &mut Rig, value: f64| {
        let channel = rig.channel;
        for number in [2, 64] {
            rig.here().controllers[number] = value;
        }
        rig.call(|s, bank, world, out| {
            let numbers = [2, 64].map(SourceNumber::new);
            s.controller(bank, channel, [channel], &numbers, world, out);
        })
    };
    let lifted = both(&mut rig, 0.0);
    // The region of both controllers starts once, and the message is one step of its sequence.
    assert_eq!(starts(&lifted), [1, 3, 4]);
    orders.extend(lifted);
    assert_eq!(
        ringing(&rig, &orders),
        [(60, 0), (62, 2), (60, 1), (62, 3), (60, 4)]
    );
    both(&mut rig, 1.0);
    assert_eq!(starts(&both(&mut rig, 0.0)), [0_usize; 0]);
    both(&mut rig, 1.0);
    assert_eq!(starts(&both(&mut rig, 0.0)), [4]);
}

/// Notes that come up one message after another are turned off as `off_by` says: the later
/// release region turns off the earlier one, and a new note-on a sounding one.
#[test]
fn a_later_message_turns_off_a_release_region() {
    let mut rig = Rig::new(
        "<region> sample=*silence
         <region> sample=*silence trigger=release group=1 off_by=1
         <region> sample=*silence key=67 group=1",
    );
    let mut orders = rig.on(60);
    orders.extend(rig.on(64));
    orders.extend(rig.off(60));
    orders.extend(rig.off(64));
    assert_eq!(ringing(&rig, &orders), [(60, 0), (64, 0), (64, 1)]);
    orders.extend(rig.on(67));
    assert_eq!(ringing(&rig, &orders), [(60, 0), (64, 0), (67, 0), (67, 2)]);
}

/// A pedal keeps `Selector::WAITING` released keys waiting; the next one ends at once and is
/// counted.
#[test]
fn a_released_key_past_the_waiting_room_ends_at_once() {
    let mut rig = Rig::flat("<region> sample=*sine", Disk(Vec::new()));
    for at in 0..Selector::WAITING + 1 {
        rig.channel = MidiChannel::new((at / 128) as u8).unwrap();
        let key = (at % 128) as u8;
        rig.cc(64, 127);
        rig.on(key);
        let ended = rig.off(key);
        assert_eq!(ended.is_empty(), at < Selector::WAITING, "release {at}");
    }
    assert_eq!(rig.selector.overflows(), 1);
}

/// What a channel reads can change with no message of a controller, as at a change of MPE zones:
/// restoring it plays nothing and moves no round robin, and the value it then has is a repeat.
#[test]
fn a_restored_channel_takes_a_repeat_as_one() {
    let mut rig = Rig::new(
        "<global> sample=*silence
         <group> on_locc1=64 on_hicc1=127 seq_length=2
         <region> seq_position=1 <region> seq_position=2
         <group> on_locc2=0 on_hicc2=0 <region>",
    );
    assert_eq!(starts(&rig.cc(1, 100)), [0]);
    rig.here().controllers[1] = 90.0 / 127.0;
    rig.here().controllers[2] = 1.0;
    let channel = rig.channel;
    let restore = |rig: &mut Rig| {
        rig.call(|s, bank, world, out| s.restore_channels(bank, [channel], world, out))
    };
    assert_eq!(restore(&mut rig), []);
    assert_eq!(starts(&rig.cc(1, 90)), NONE, "a repeat of what it reads");
    assert_eq!(starts(&rig.cc(1, 91)), [1], "the round robin stood still");
    // Back where it started, a region asking that value plays at no restore.
    rig.here().controllers[2] = 0.0;
    assert_eq!(restore(&mut rig), []);
    assert_eq!(starts(&rig.cc(2, 0)), NONE);
}

/// A note that waits for a pedal the restored channel no longer has down is released, with no
/// release region; one whose pedal is still down waits for it.
#[test]
fn a_restored_channel_releases_what_no_pedal_keeps() {
    let text = "<global> sample=*silence key=60 <region> <region> trigger=release";
    for down in [true, false] {
        let mut rig = Rig::new(text);
        rig.on(60);
        rig.cc(64, 127);
        assert_eq!(releases(&rig.off(60)), NONE);
        rig.here().controllers[64] = f64::from(u8::from(down));
        let channel = rig.channel;
        let got = rig.call(|s, bank, world, out| s.restore_channels(bank, [channel], world, out));
        assert_eq!(starts(&got), NONE);
        assert_eq!(releases(&got), if down { vec![] } else { vec![0] });
        let up = rig.cc(64, 0);
        assert_eq!(releases(&up), if down { vec![0] } else { vec![] });
        // The release region of a note let go by the restore is dropped, not kept for later.
        assert_eq!(starts(&up), if down { vec![1] } else { vec![] });
    }
}

/// A sostenuto pedal a restored channel reads up lets go of the keys it caught; one it reads down
/// keeps them and catches no more.
#[test]
fn a_restored_channel_lets_go_of_its_sostenuto() {
    let text = "<region> sample=*silence";
    let restore = |rig: &mut Rig, value: f64| {
        rig.here().controllers[66] = value;
        let channel = rig.channel;
        rig.call(|s, bank, world, out| s.restore_channels(bank, [channel], world, out))
    };

    // Caught, then up: the key ends with its note-off.
    let mut rig = Rig::new(text);
    rig.on(60);
    rig.cc(66, 127);
    restore(&mut rig, 0.0);
    rig.here().controllers[66] = 1.0;
    assert_eq!(releases(&rig.off(60)), [0]);

    // Caught, and still down: it waits for the pedal.
    let mut rig = Rig::new(text);
    rig.on(60);
    rig.cc(66, 127);
    restore(&mut rig, 1.0);
    assert_eq!(releases(&rig.off(60)), NONE);
    assert_eq!(releases(&rig.cc(66, 0)), [0]);

    // Down at the restore: a repeat of it catches nothing.
    let mut rig = Rig::new(text);
    restore(&mut rig, 1.0);
    rig.on(60);
    rig.cc(66, 127);
    assert_eq!(releases(&rig.off(60)), [0]);
}
