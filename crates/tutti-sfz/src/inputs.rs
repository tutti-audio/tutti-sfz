//! What selection and a voice read and do not own.

use alloc::boxed::Box;
use alloc::vec;

use tutti_midi1::control_change::ControllerNumber;
use tutti_midi1::{MidiChannel, U7};
use tutti_sfz_file::SourceNumber;
use tutti_units::{Beat, Bipolar, Bpm, Normalized, Seconds};

use crate::NoteRecord;
use crate::bank::Bank;

/// The state of one MIDI channel. You implement it and keep it up to date.
///
/// When an instrument is loaded, write [`Bank::initial_controllers`] into it. See
/// [`Voice`](crate::Voice) for an example.
pub trait ChannelInputs {
    /// A Control Change, 0 to 127, at full resolution.
    fn controller(&self, number: ControllerNumber) -> Normalized;
    /// The pitch wheel, 0 at rest.
    fn pitch_wheel(&self) -> Bipolar;
    /// Channel pressure.
    fn channel_pressure(&self) -> U7;
    /// The program number.
    fn program(&self) -> U7;
}

/// The tempo and the place in the song.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transport {
    /// Beats a minute.
    pub tempo: Bpm,
    /// The song position.
    pub position: Beat,
    /// Whether the song is playing.
    pub playing: bool,
}

/// What surrounds the instrument: the channels, the time and the song. You implement it.
///
/// See [`Voice`](crate::Voice) for an example.
pub trait World {
    /// A channel's state.
    type Channel: ChannelInputs;

    /// The state of `channel`.
    fn channel(&self, channel: MidiChannel) -> &Self::Channel;
    /// The time of the message being handled, from any fixed origin.
    fn now(&self) -> Seconds;
    /// The host's transport; `None` where there is none.
    fn transport(&self) -> Option<Transport>;
    /// Whether a voice that the note-on of `record` started still sounds.
    fn is_sounding(&self, record: NoteRecord) -> bool;
}

/// The sources a channel's state does not hold: those of `extensions/midi_ccs` that follow the
/// notes, polyphonic pressure, and the instrument's own controllers
/// ([`Bank::instrument_controllers`]). A [`Selector`](crate::Selector) keeps it.
#[derive(Debug, Clone)]
pub struct InstrumentState {
    pub(crate) note_on_velocity: f64,
    pub(crate) note_off_velocity: f64,
    pub(crate) key: f64,
    pub(crate) keys_down: u32,
    pub(crate) unipolar: f64,
    pub(crate) bipolar: f64,
    pub(crate) alternate: f64,
    pub(crate) poly_pressure: Box<[[u8; 128]; 16]>,
    /// The instrument's own controllers, by number.
    pub(crate) own: Box<[Own]>,
}

/// One of the instrument's own controllers.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Own {
    pub(crate) number: SourceNumber,
    pub(crate) value: f64,
    /// What `set_ccN` sets, 0 where it does not.
    pub(crate) initial: f64,
}

/// Source 137 before the first note-on, which turns it to 0.
pub(crate) const ALTERNATE: f64 = 1.0;

impl InstrumentState {
    pub(crate) fn new(bank: &Bank) -> Self {
        let own = bank
            .instrument_controllers()
            .iter()
            .map(|&number| {
                let initial = bank.initial(number).unwrap_or(0.0);
                Own {
                    number,
                    value: initial,
                    initial,
                }
            })
            .collect();
        Self {
            own,
            note_on_velocity: 0.0,
            note_off_velocity: 0.0,
            key: 0.0,
            keys_down: 0,
            unipolar: 0.0,
            bipolar: 0.0,
            alternate: ALTERNATE,
            poly_pressure: vec![[0_u8; 128]; 16]
                .into_boxed_slice()
                .try_into()
                .unwrap_or_else(|_| unreachable!("16 channels were made")),
        }
    }

    /// Where the instrument's own controller `number` is kept.
    pub(crate) fn own_at(&self, number: SourceNumber) -> Option<usize> {
        self.own.binary_search_by_key(&number, |o| o.number).ok()
    }

    pub(crate) fn pressure(&self, channel: MidiChannel, key: u8) -> u8 {
        self.poly_pressure[usize::from(channel.get() & 15)][usize::from(key & 127)]
    }

    /// The value of source `number` for a note of `channel` and `key`, as a condition and a curve
    /// read it: 0 to 1, the pitch wheel (128) and bipolar random (136) -1 to 1 (as sfizz).
    ///
    /// 128 is the pitch wheel, 129 channel pressure, 130 polyphonic pressure, 131 and 132 the
    /// velocities of the last note-on and note-off, 133 the last key over 127, 134 whether a key
    /// is down, 135 and 136 a random number drawn at each note, 137 0 and 1 in turn. Above those,
    /// one of the instrument's own controllers reads what the caller last set, and `set_ccN`'s
    /// value before that; one of ARIA's sources (140 to 155) reads `set_ccN`'s value.
    pub(crate) fn source<C: ChannelInputs>(
        &self,
        bank: &Bank,
        inputs: &C,
        number: SourceNumber,
        channel: MidiChannel,
        key: u8,
    ) -> f64 {
        match number.get() {
            n @ 0..=127 => {
                ControllerNumber::new(n as u8).map_or(0.0, |n| inputs.controller(n).get())
            }
            128 => inputs.pitch_wheel().get(),
            129 => f64::from(inputs.channel_pressure().get()) / 127.0,
            130 => f64::from(self.pressure(channel, key)) / 127.0,
            131 => self.note_on_velocity,
            132 => self.note_off_velocity,
            133 => self.key,
            134 => f64::from(u8::from(self.keys_down > 0)),
            135 => self.unipolar,
            136 => self.bipolar,
            137 => self.alternate,
            _ => match self.own_at(number) {
                Some(at) => self.own[at].value,
                None => bank.initial(number).unwrap_or(0.0),
            },
        }
    }
}
