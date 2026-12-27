//! A channel of a [`Receiver`], read as an instrument's inputs.

use tutti_midi_receiver::tutti_ump::midi2::ControlValue;
use tutti_midi_receiver::{PerNote, Receiver};
use tutti_midi1::channel_voice::NoteNumber;
use tutti_midi1::control_change::ControllerNumber;
use tutti_midi1::{MidiChannel, U7};
use tutti_sfz_file::SourceNumber;
use tutti_units::{Bipolar, Normalized, RoundFrom};

use crate::bank::Bank;
use crate::inputs::ChannelInputs;

/// The value a controller has in SFZ when it was sent `value`: its place on the scale of 7 bits,
/// over 127, as `set_ccN` gives one, with a MIDI 2.0 value's further bits kept.
///
/// [`ReceivedChannel`] reads a controller so. Use it where you keep a value of your own, such as
/// a note's timbre.
///
/// # Examples
///
/// ```
/// use tutti_sfz::normalized_from_control_value;
/// use tutti_sfz::tutti_midi_receiver::tutti_ump::midi2::ControlValue;
/// use tutti_sfz::tutti_midi1::U7;
///
/// let sent = ControlValue::from(U7::new(64).unwrap());
/// assert_eq!(normalized_from_control_value(sent).get(), 64.0 / 127.0);
/// assert_eq!(normalized_from_control_value(ControlValue::MAX).get(), 1.0);
/// ```
#[must_use]
pub fn normalized_from_control_value(value: ControlValue) -> Normalized {
    Normalized::clamped(value.to_u7_steps() / 127.0)
}

/// One channel of a [`Receiver`], as an instrument of `bank` reads it. You make one where
/// [`World::channel`](crate::World::channel) asks, so there is no state of your own to keep or to
/// fill with [`Bank::initial_controllers`].
///
/// A controller is the value its number was last sent, on the scale of 7 bits over 127 as
/// `set_ccN` is, with a MIDI 2.0 value's further bits kept. One that was sent nothing reads what
/// the bank's file sets, else 0. A Member Channel, one the receiver was given another channel to
/// manage ([`Receiver::set_manager`]), reads a wheel of 0. Behind an MPE receiver
/// (`tutti_general_midi::mpe`), a Manager Channel's controllers, pedals and program are each
/// Member Channel's own, so there is nothing to merge. A value you put in the receiver's
/// [`Config::start`](tutti_midi_receiver::Config::start) counts as sent.
///
/// # Examples
///
/// ```
/// use std::num::NonZeroUsize;
/// use tutti_sfz::tutti_midi_receiver::{ChannelSettings, Config, Receiver, midi1::receiver};
/// use tutti_sfz::tutti_midi_receiver::tutti_ump::Group;
/// use tutti_sfz::tutti_midi1::MidiChannel;
/// use tutti_sfz::tutti_midi1::control_change::ControllerNumber;
/// use tutti_sfz::{Bank, ChannelInputs, ReceivedChannel};
/// # struct NoFiles;
/// # impl tutti_sfz::SampleSource for NoFiles {
/// #     type Reader<'a> = tutti_sfz::SliceReader<'a>;
/// #     type Error = std::fmt::Error;
/// #     fn open(
/// #         &self,
/// #         _: &tutti_sfz::tutti_sfz_file::Text,
/// #     ) -> Result<tutti_sfz::SliceReader<'_>, Self::Error> {
/// #         Err(std::fmt::Error)
/// #     }
/// # }
/// # let text = b"<control> set_cc1=127 <region> sample=*sine";
/// # let limits = tutti_sfz::tutti_sfz_file::Limits::default();
/// # let sfz = tutti_sfz::tutti_sfz_file::parse(
/// #     text,
/// #     &mut tutti_sfz::tutti_sfz_file::NoIncludes,
/// #     &limits,
/// # )?;
/// # let bank = Bank::new(&sfz, &mut NoFiles)?;
///
/// let notes = receiver::Config::new(NonZeroUsize::new(64).unwrap());
/// let config = Config::new(notes, ChannelSettings::DEFAULT);
/// let receiver = Receiver::<u32>::new(Group::MIN, config);
///
/// // Nothing has arrived, so controller 1 is where the file sets it.
/// let channel = ReceivedChannel::new(&receiver, MidiChannel::MIN, &bank);
/// assert_eq!(channel.controller(ControllerNumber::MODULATION_WHEEL).get(), 1.0);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy)]
pub struct ReceivedChannel<'a, Id> {
    receiver: &'a Receiver<Id>,
    channel: MidiChannel,
    bank: &'a Bank,
}

impl<'a, Id: Copy + Eq + core::hash::Hash> ReceivedChannel<'a, Id> {
    /// Reads `channel` of `receiver` for an instrument of `bank`.
    #[must_use]
    pub const fn new(receiver: &'a Receiver<Id>, channel: MidiChannel, bank: &'a Bank) -> Self {
        Self {
            receiver,
            channel,
            bank,
        }
    }
}

impl<Id: Copy + Eq + core::hash::Hash> ChannelInputs for ReceivedChannel<'_, Id> {
    fn controller(&self, number: ControllerNumber) -> Normalized {
        let sent = self.receiver.channel(self.channel).last_told(number);
        sent.map_or_else(
            || {
                let number = SourceNumber::new(u16::from(number.get()));
                Normalized::clamped(self.bank.initial(number).unwrap_or(0.0))
            },
            normalized_from_control_value,
        )
    }

    fn pitch_wheel(&self) -> Bipolar {
        let manager = self.receiver.manager(self.channel);
        if manager.is_some_and(|manager| manager != self.channel) {
            return Bipolar::NEUTRAL;
        }
        self.receiver.channel(self.channel).pitch_bend()
    }

    fn channel_pressure(&self) -> U7 {
        let pressure = self.receiver.channel(self.channel).pressure();
        ControlValue::round_from(pressure).to_u7()
    }

    fn poly_pressure(&self, key: NoteNumber) -> U7 {
        let value = self.receiver.per_note(self.channel, key, PerNote::Pressure);
        value.map_or(U7::MIN, ControlValue::to_u7)
    }

    fn program(&self) -> U7 {
        let program = self.receiver.channel(self.channel).program();
        program.map_or(U7::MIN, |program| program.number)
    }
}
