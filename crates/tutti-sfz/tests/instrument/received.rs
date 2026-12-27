//! A receiver's channel read as the instrument's inputs.

use core::num::NonZeroUsize;

use tutti_midi1::channel_voice::NoteNumber;
use tutti_midi1::control_change::ControllerNumber;
use tutti_midi1::{MidiChannel, U7};
use tutti_sfz::tutti_midi_receiver::midi1::receiver;
use tutti_sfz::tutti_midi_receiver::tutti_ump::Group;
use tutti_sfz::tutti_midi_receiver::tutti_ump::midi2::{BendValue, ChannelVoice, ControlValue};
use tutti_sfz::tutti_midi_receiver::{ChannelSettings, Config, Receiver};
use tutti_sfz::{ChannelInputs, ReceivedChannel};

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
