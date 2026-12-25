//! The instrument's own controllers: those above 137 that its text names and ARIA does not
//! define (`extensions/midi_ccs`), which the caller sets.

use tutti_sfz::ControllerError;

use crate::*;

/// Keys 60 on of a region that says nothing else.
const NONE: [usize; 0] = [];

fn numbers(rig: &Rig) -> Vec<u16> {
    rig.bank
        .instrument_controllers()
        .iter()
        .map(|n| n.get())
        .collect()
}

/// Every way the text names a number: the list holds each that is the instrument's own, and no
/// MIDI controller, computed source or source of ARIA's.
#[test]
fn the_instruments_controllers_are_those_it_names() {
    let rig = Rig::new(
        "<control> set_cc300=10 label_cc301=Knob set_cc7=1 set_cc131=1 set_cc142=1 set_cc156=1
         <region> sample=*silence volume_oncc302=1 locc303=1 on_locc304=1 stop_locc305=1
         reverse_locc306=1 xfin_locc307=1 xfin_hicc307=2
         var01_oncc308=1 var01_cutoff=100 cutoff=100 pitch_oncc138=1 pitch_oncc155=1
         <effect> type=fverb reverb_wet_oncc309=1",
    );
    let mut want = vec![138, 156];
    want.extend(300..=309);
    assert_eq!(numbers(&rig), want);
}

/// A voice reads the file's value until the caller sets another, and a sounding voice follows:
/// `amplitude` is the controller's value of a sample that is 0.5 throughout.
///
/// Spec: sfz-synth/extensions/midi_ccs#own
#[test]
fn a_voice_reads_the_value_set() {
    let disk = || Disk(vec![("d.wav".into(), wav(&[&[0.5_f32; 4000]], None, None))]);
    let text = "<control> set_hdcc300=0.25 <region> sample=d.wav amplitude_oncc300=100";
    let mut rig = Rig::flat(text, disk());
    let on = rig.on(60);
    let mut voice = rig.voice(&on);
    // The gain is read every 64 frames and reached in a line across the next 64.
    rig.render(&mut voice, 64);
    close(&rig.render(&mut voice, 64), |_| 0.125);
    assert_eq!(rig.set(300, 0.75), []);
    rig.render(&mut voice, 64);
    close(&rig.render(&mut voice, 64), |_| 0.375);
}

/// A number that is not the instrument's own is refused and changes nothing: a MIDI controller,
/// a computed source, one of ARIA's and one the text does not name.
#[test]
fn a_number_that_is_not_the_instruments_is_refused() {
    let mut rig = Rig::new(
        "<control> set_cc7=1 set_cc131=1 set_cc142=1 set_cc300=1 <region> sample=*silence",
    );
    for number in [7, 131, 142, 299] {
        let number = SourceNumber::new(number);
        let mut out = Record(Vec::new());
        assert_eq!(
            rig.selector.set_instrument_controller(
                &rig.bank,
                number,
                Normalized::MAX,
                &rig.world,
                &mut out
            ),
            Err(ControllerError::Unknown(number))
        );
    }
    let other = Rig::new("<control> set_cc300=1 <region> sample=*silence");
    let mut out = Record(Vec::new());
    assert_eq!(
        rig.selector.set_instrument_controller(
            &other.bank,
            SourceNumber::new(300),
            Normalized::MAX,
            &rig.world,
            &mut out
        ),
        Err(ControllerError::OtherBank)
    );
    assert_eq!(rig.selector.refused(), tutti_units::Losses::refused(1));
}

/// A change into the range of `on_loccN` starts the region, once, on the lowest channel it
/// admits, where its other conditions are asked; one into `stop_loccN`'s stops it.
///
/// Spec: sfz-synth/extensions/midi_ccs#own
#[test]
fn a_value_set_starts_and_stops_regions() {
    let mut rig = Rig::new(
        "<region> sample=*silence on_locc300=64 on_hicc300=127 lochan=3 hichan=5 locc1=127
         <region> sample=*silence on_locc300=64 on_hicc300=127 stop_locc301=127",
    );
    rig.world.channels[2].controllers[1] = 1.0;
    let got = strikes(&rig.set(300, 1.0));
    let started: Vec<(usize, u8)> = got
        .iter()
        .map(|s| (usize::from(s.region), s.note.channel.get()))
        .collect();
    assert_eq!(started, [(0, 2), (1, 0)]);
    assert_eq!(rig.set(300, 1.0), [], "the same value again");
    assert_eq!(rig.set(301, 1.0), [Order::Stop(1)]);
    // No channel has it: a channel's message about the number does nothing.
    let channel = rig.channel;
    let got = rig.call(|s, bank, world, out| {
        s.controller(
            bank,
            channel,
            [channel],
            &[SourceNumber::new(300)],
            world,
            out,
        );
    });
    assert_eq!(got, []);
}

/// The conditions of a note read the value, on every channel.
///
/// Spec: sfz-synth/extensions/midi_ccs#own
#[test]
fn a_value_set_is_a_condition_of_a_note() {
    let mut rig = Rig::new("<region> sample=*silence key=60 locc300=64 hicc300=127");
    assert_eq!(starts(&rig.on(60)), NONE);
    rig.set(300, 1.0);
    for channel in [0, 9] {
        rig.channel = MidiChannel::new(channel).unwrap();
        assert_eq!(starts(&rig.on(60)), [0], "channel {channel}");
    }
}

/// A value given back is read by conditions and by a region that starts later, and is no
/// message: it starts and stops nothing, a set of it again is no change, and the round robin of
/// `on_loccN` is where it was.
#[test]
fn a_value_restored_is_no_message() {
    let mut rig = Rig::new(
        "<region> sample=*silence on_locc300=64 on_hicc300=127 seq_length=2 seq_position=1
         <region> sample=*silence key=60 locc300=64",
    );
    let number = SourceNumber::new(300);
    let restore = |rig: &mut Rig, value| {
        rig.selector
            .restore_instrument_controller(&rig.bank, number, value)
    };
    assert_eq!(restore(&mut rig, Normalized::MAX), Ok(()));
    assert_eq!(starts(&rig.on(60)), [1]);
    rig.off(60);
    assert_eq!(rig.set(300, 1.0), [], "the value it has");
    // Below the range and back into it: the first of the two turns.
    assert_eq!(rig.set(300, 0.0), []);
    assert_eq!(strikes(&rig.set(300, 1.0)).len(), 1);
}

/// A selector for a new instrument is given what the caller had set, where it has the
/// controller, and a reset puts each back to what its file sets.
#[test]
fn a_value_is_restored_to_a_new_selector_and_reset() {
    let mut rig = Rig::new(
        "<control> set_cc301=127
         <region> sample=*silence key=60 locc300=127
         <region> sample=*silence key=60 locc301=127",
    );
    for (number, value) in [(300, Normalized::MAX), (301, Normalized::MIN)] {
        let number = SourceNumber::new(number);
        let restored = rig
            .selector
            .restore_instrument_controller(&rig.bank, number, value);
        assert_eq!(restored, Ok(()));
    }
    assert_eq!(starts(&rig.on(60)), [0]);
    rig.off(60);
    rig.selector.reset();
    assert_eq!(starts(&rig.on(60)), [1]);

    let unknown = SourceNumber::new(302);
    assert_eq!(
        rig.selector
            .restore_instrument_controller(&rig.bank, unknown, Normalized::MAX),
        Err(ControllerError::Unknown(unknown))
    );
    let other = Rig::new("<control> set_cc300=1 <region> sample=*silence");
    assert_eq!(
        rig.selector.restore_instrument_controller(
            &other.bank,
            SourceNumber::new(300),
            Normalized::MAX
        ),
        Err(ControllerError::OtherBank)
    );
    assert_eq!(rig.selector.refused(), tutti_units::Losses::refused(1));
}
