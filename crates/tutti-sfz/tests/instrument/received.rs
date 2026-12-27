//! A receiver's channel read as the instrument's inputs.

use core::num::NonZeroUsize;

use tutti_general_midi::{mpe, receiver as general_midi};
use tutti_midi1::channel_voice::{Message as Midi1, NoteNumber};
use tutti_midi1::control_change::ControllerNumber;
use tutti_midi1::{MidiChannel, U7};
use tutti_sfz::tutti_midi_receiver::midi1::receiver;
use tutti_sfz::tutti_midi_receiver::tutti_ump::midi2::{BendValue, ChannelVoice, ControlValue};
use tutti_sfz::tutti_midi_receiver::tutti_ump::{Group, Message};
use tutti_sfz::tutti_midi_receiver::{ChannelSettings, Config, Receiver};
use tutti_sfz::{ChannelInputs, ReceivedChannel};
use tutti_units::Semitones;
use tutti_universal_sysex::DeviceId;
use tutti_universal_sysex::tuning::Capacity;
use tutti_universal_sysex::universal::Reader;

use crate::{Disk, Rig};

fn u7(value: u8) -> U7 {
    U7::new(value).unwrap()
}

fn number(raw: u8) -> ControllerNumber {
    ControllerNumber::new(raw).unwrap()
}

fn receiver() -> Receiver<u32> {
    let notes = receiver::Config::new(NonZeroUsize::new(64).unwrap());
    Receiver::new(Group::MIN, Config::new(notes, ChannelSettings::DEFAULT))
}

fn send(receiver: &mut Receiver<u32>, message: ChannelVoice) {
    receiver.receive(MidiChannel::MIN, message, 1, |_| None);
}

fn control(receiver: &mut Receiver<u32>, raw: u8, value: ControlValue) {
    send(receiver, ChannelVoice::control_change(number(raw), value));
}

/// A controller reads the value it was sent over 127, and the file's where it was sent none:
/// `set_ccN`'s, then volume 100, pan in the middle and expression 127 (RP-015 sends 127 too).
#[test]
fn a_controller_is_what_was_sent_else_what_the_file_sets() {
    let rig = Rig::with(
        "<control> set_cc1=64 <region> sample=*sine",
        Disk(Vec::new()),
    );
    let mut receiver = receiver();
    let reads = |receiver: &Receiver<u32>, raw: u8| {
        ReceivedChannel::new(receiver, MidiChannel::MIN, &rig.bank)
            .controller(number(raw))
            .get()
    };
    let is = |got: f64, want: f64| assert!((got - want).abs() < 1e-6, "{got} {want}");
    for (raw, want) in [
        (1, 64.0 / 127.0),
        (2, 0.0),
        (7, 100.0 / 127.0),
        (10, 0.5),
        (11, 1.0),
    ] {
        is(reads(&receiver, raw), want);
    }

    for (raw, value) in [(1, 10), (2, 20), (7, 90), (11, 3), (39, 65)] {
        control(&mut receiver, raw, ControlValue::from(u7(value)));
    }
    for (raw, want) in [(1, 10.0), (2, 20.0), (7, 90.0), (11, 3.0), (39, 65.0)] {
        is(reads(&receiver, raw), want / 127.0);
    }
    // Half way from 64 to 65, which only MIDI 2.0 can say.
    let half = ControlValue::new(0x8000_0000 + (0x7fff_ffff / 126));
    control(&mut receiver, 2, half);
    is(reads(&receiver, 2), 64.5 / 127.0);

    control(&mut receiver, 121, ControlValue::MIN);
    is(reads(&receiver, 11), 1.0);
}

#[test]
fn the_wheel_the_pressures_and_the_program_are_the_channel_s() {
    let rig = Rig::with("<region> sample=*sine", Disk(Vec::new()));
    let mut receiver = receiver();
    let key = NoteNumber::new(60).unwrap();
    let other = NoteNumber::new(61).unwrap();
    send(
        &mut receiver,
        ChannelVoice::PolyPressure {
            note: key,
            value: ControlValue::from(u7(55)),
        },
    );
    send(
        &mut receiver,
        ChannelVoice::ChannelPressure(ControlValue::from(u7(40))),
    );
    send(
        &mut receiver,
        ChannelVoice::ProgramChange {
            program: u7(5),
            bank: None,
        },
    );
    send(&mut receiver, ChannelVoice::PitchBend(BendValue::MIN));
    let channel = ReceivedChannel::new(&receiver, MidiChannel::MIN, &rig.bank);
    assert_eq!(channel.poly_pressure(key), u7(55));
    assert_eq!(channel.poly_pressure(other), u7(0));
    assert_eq!(channel.channel_pressure(), u7(40));
    assert_eq!(channel.program(), u7(5));
    assert_eq!(channel.pitch_wheel().get(), -1.0);
}

/// A Member Channel's wheel is its notes' own bend, which the voice is handed in
/// `Tuning::bend`; the Manager Channel's and a channel outside a zone keep theirs.
#[test]
fn a_member_channel_gives_no_wheel() {
    let rig = Rig::with("<region> sample=*sine", Disk(Vec::new()));
    let mut receiver = receiver();
    let [manager, member, alone] = [0, 1, 2].map(|at| MidiChannel::new(at).unwrap());
    receiver.set_manager(manager, Some(manager));
    receiver.set_manager(member, Some(manager));
    for channel in [manager, member, alone] {
        let top = ChannelVoice::PitchBend(BendValue::MAX);
        receiver.receive(channel, top, 1, |_| None);
    }
    let wheel = |channel| {
        ReceivedChannel::new(&receiver, channel, &rig.bank)
            .pitch_wheel()
            .get()
    };
    assert_eq!(wheel(member), 0.0);
    assert_eq!(wheel(manager), 1.0);
    assert_eq!(wheel(alone), 1.0);
}

/// Behind an MPE receiver a Manager Channel's controllers, pedal and program are each Member
/// Channel's own (M1-100 sections 2.1 and 2.3), in MIDI 1.0 as in MIDI 2.0, and a Member's wheel
/// is its notes' bend.
#[test]
fn a_member_channel_of_an_mpe_zone_reads_its_manager_s_controllers() {
    let rig = Rig::with("<region> sample=*sine", Disk(Vec::new()));
    let notes = NonZeroUsize::new(64).unwrap();
    let config = general_midi::Config::new(notes, Semitones::new(48.0), Capacity::DEFAULT);
    let mut mpe = mpe::Receiver::<u32>::new(Group::MIN, config);
    let [manager, member] = [0, 1].map(|at| MidiChannel::new(at).unwrap());
    let mut reader = Reader::new(Group::MIN, DeviceId::DEFAULT);
    let mut wire = |mpe: &mut mpe::Receiver<u32>, on, message| {
        let packet = Message::midi1(on, message).into();
        mpe.receive_ump(&mut reader, packet, 1, |_| None);
    };
    let change = |raw, value| Midi1::ControlChange {
        controller: number(raw),
        value: u7(value),
    };
    // The MPE Configuration Message: RPN 6, two Member Channels.
    for message in [change(101, 0), change(100, 6), change(6, 2)] {
        wire(&mut mpe, manager, message);
    }
    wire(&mut mpe, manager, change(1, 10));
    wire(&mut mpe, manager, change(64, 127));
    wire(&mut mpe, manager, Midi1::ProgramChange(u7(5)));
    let breath = ChannelVoice::control_change(number(2), ControlValue::from(u7(20)));
    mpe.receive(manager, breath, 2, |_| None);
    let bend = ChannelVoice::PitchBend(BendValue::MAX);
    mpe.receive(member, bend, 3, |_| None);

    let receiver = mpe
        .general_midi()
        .universal_receiver()
        .channel_voice_receiver();
    let channel = ReceivedChannel::new(receiver, member, &rig.bank);
    for (raw, want) in [(1, 10.0), (2, 20.0), (64, 127.0)] {
        let got = channel.controller(number(raw)).get();
        assert!((got - want / 127.0).abs() < 1e-6, "CC {raw}: {got}");
    }
    assert_eq!(channel.program(), u7(5));
    assert_eq!(channel.pitch_wheel().get(), 0.0);
}

/// A value on the scale of 7 bits is that over 127, and one between two steps lies between them.
#[test]
fn a_control_value_is_on_the_scale_of_seven_bits() {
    for raw in [0, 1, 64, 100, 127] {
        let got = tutti_sfz::normalized_from_control_value(ControlValue::from(u7(raw)));
        let want = f64::from(raw) / 127.0;
        assert!((got.get() - want).abs() < 1e-6, "{raw}: {}", got.get());
    }
    let between = ControlValue::new(0x8000_0000 + (0x7fff_ffff / 126));
    let got = tutti_sfz::normalized_from_control_value(between).get();
    assert!(got > 64.0 / 127.0 && got < 65.0 / 127.0, "{got}");
    assert_eq!(
        tutti_sfz::normalized_from_control_value(ControlValue::MAX).get(),
        1.0
    );
}
