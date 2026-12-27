//! Which regions a message starts, releases and turns off.

use alloc::vec;
use alloc::vec::Vec;

use tutti_midi1::channel_voice::NoteNumber;
use tutti_midi1::{MidiChannel, U7};
use tutti_sfz_file::{
    Amount, ControllerRange, Pedal, Pedals, Region, RegionIndex, SourceNumber, SwitchVelocity,
    TriggerKind,
};
use tutti_units::{Db, Losses, Normalized, Seconds};

use crate::bank::{Bank, BankId};
use crate::inputs::{ALTERNATE, ChannelInputs, InstrumentState, World};
use crate::random::Random;

/// The sets of regions a waiting place has: the releases waiting, the release regions waiting,
/// those sostenuto took, and the release regions that wait no longer.
const SETS: usize = 4;

/// Channels times keys.
const KEYS: usize = 16 * 128;

/// A key going down: what you give [`Selector::note_on`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Note {
    /// Its channel.
    pub channel: MidiChannel,
    /// Its key.
    pub key: NoteNumber,
    /// Its velocity.
    pub velocity: U7,
}

/// A ticket for one note-on, which ties the voices it started to the key that started them.
///
/// A key struck again while it is still down keeps its record. See [`Selector`] for an example of
/// the orders that carry it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NoteRecord(u64);

impl NoteRecord {
    /// Returns the record's number, which is larger for a later note-on.
    ///
    /// See [`Selector`] for an example of where records come from.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// The random numbers of one voice, each from 0 to 1.
///
/// An opcode such as `pitch_random` adds its own value times one of these. sfizz does the same, by
/// drawing from 0 to the value.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[non_exhaustive]
pub struct Draws {
    /// `delay_random` and `delay_beats_random`.
    pub delay: f64,
    /// `offset_random`.
    pub offset: f64,
    /// `pitch_random`.
    pub pitch: f64,
    /// `amp_random`.
    pub amplitude: f64,
    /// `amp_veltrack_random`.
    pub velocity_tracking: f64,
    /// `fil_random` and `cutoff2_random`.
    pub cutoff: f64,
    /// `resonance_random`.
    pub resonance: f64,
    /// `pan_random`.
    pub pan: f64,
    /// `position_random`.
    pub position: f64,
}

impl Draws {
    /// The draw of a `*_random` that moves `amount`.
    pub(crate) fn of(&self, amount: Amount) -> f64 {
        match amount {
            Amount::Volume(_) | Amount::Amplitude(_) => self.amplitude,
            Amount::Pan(_) => self.pan,
            Amount::Position(_) => self.position,
            Amount::Cutoff(..) => self.cutoff,
            Amount::Resonance(..) => self.resonance,
            _ => 0.0,
        }
    }

    fn new(random: &mut Random) -> Self {
        Self {
            delay: random.unit(),
            offset: random.unit(),
            pitch: random.unit(),
            amplitude: random.unit(),
            velocity_tracking: random.unit(),
            cutoff: random.unit(),
            resonance: random.unit(),
            pan: random.unit(),
            position: random.unit(),
        }
    }
}

/// A voice to start: which region, for which note.
///
/// A [`Selector`] creates it and [`Voice::start`](crate::Voice::start) takes it.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Strike {
    /// The region to sound.
    pub region: RegionIndex,
    /// The note it sounds: for a release region the note-on's velocity, for a controller's
    /// region its keycenter at velocity 127.
    pub note: Note,
    /// The note-on it came from.
    pub record: NoteRecord,
    /// How much quieter it is: `rt_decay` for a release region.
    pub attenuation: Db,
    /// Its random numbers.
    pub draws: Draws,
    /// The bank of the selector that asked for it.
    pub(crate) bank: BankId,
}

/// Why [`Selector::set_instrument_controller`] or
/// [`Selector::restore_instrument_controller`] did nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ControllerError {
    /// The number is not one of the bank's
    /// [`instrument_controllers`](Bank::instrument_controllers): a MIDI controller, a source that
    /// is computed, or a number the instrument does not name.
    #[error("controller {} is not one of the instrument's own", .0.get())]
    Unknown(SourceNumber),
    /// The bank is not the one the selector was made for; the call is counted
    /// ([`Selector::losses`]).
    #[error("the selector was made for another bank")]
    OtherBank,
}

/// What a [`Selector`] tells your voices to do. You implement it.
///
/// The turn-offs of one message come before its starts, so no voice is turned off by the message
/// that starts it. See [`Selector`] for an example.
pub trait Orders {
    /// Start a voice.
    fn start(&mut self, strike: Strike);
    /// Release the voices of `region` that the note-on of `record` started.
    ///
    /// It can name a region that started none, such as the other turns of a round robin.
    fn release(&mut self, record: NoteRecord, region: RegionIndex);
    /// Turn off the voices of `region` (`stop_loccN`).
    fn stop(&mut self, region: RegionIndex);
    /// Turn off the voices whose region has `off_by` equal to `group`, which is not 0.
    fn choke(&mut self, group: i32);
}

#[derive(Debug, Clone, Copy, Default)]
struct Key {
    down: bool,
    record: NoteRecord,
    velocity: u8,
    on: f64,
}

/// A released key that a pedal keeps from ending.
#[derive(Debug, Clone, Copy, Default)]
struct Waiting {
    used: bool,
    channel: u8,
    key: u8,
    record: NoteRecord,
    velocity: u8,
    /// How long the key was down.
    down_for: f64,
}

/// A controller's value as each channel last had it.
#[derive(Debug, Clone, Copy)]
struct Seen {
    number: SourceNumber,
    values: [f64; 16],
}

fn bit(words: &[u64], n: usize) -> bool {
    words[n / 64] & (1 << (n % 64)) != 0
}

fn set_bit(words: &mut [u64], n: usize, on: bool) {
    if on {
        words[n / 64] |= 1 << (n % 64);
    } else {
        words[n / 64] &= !(1 << (n % 64));
    }
}

/// The numbers of the bits set in `words`.
fn ones(words: &[u64]) -> impl Iterator<Item = usize> + '_ {
    words.iter().enumerate().flat_map(|(w, &word)| {
        core::iter::successors(Some(word), |&left| Some(left & left.wrapping_sub(1)))
            .take_while(|&left| left != 0)
            .map(move |left| w * 64 + left.trailing_zeros() as usize)
    })
}

/// Marks the `group` of the region at `i` as one to turn off with; group 0 turns off nothing.
fn mark(choking: &mut [bool], started: &[(i32, Option<f64>)], bank: &Bank, i: u32) {
    let Some((_, region)) = bank.at(i) else {
        return;
    };
    let group = region.lifecycle.group;
    if group != 0
        && let Ok(at) = started.binary_search_by_key(&group, |g| g.0)
    {
        choking[at] = true;
    }
}

/// The regions a message matched, each with its draws. A clone has the same room: a derived one
/// would cut it to the length, and the copy would allocate at its first match.
#[derive(Debug)]
struct Matched(Vec<(u32, Draws)>);

impl Clone for Matched {
    fn clone(&self) -> Self {
        let mut matched = Vec::with_capacity(self.0.capacity());
        matched.extend_from_slice(&self.0);
        Self(matched)
    }
}

/// Decides which regions a key or a controller starts, releases and turns off.
///
/// It makes no sound. It remembers what the instrument's rules ask about: the keys down, the
/// pedals, the key switches, whose turn it is in each round robin, and when each group last played.
/// You give it each MIDI message and it calls your [`Orders`].
///
/// One selector is made for one [`Bank`], and every call is lent that bank. A call with another
/// bank changes nothing and is counted ([`losses`](Self::losses)). It allocates only in
/// [`new`](Self::new), so it can run in a real-time audio callback.
///
/// # Examples
///
/// Two regions take turns as a key is struck, and a third sounds when the key comes up:
///
/// ```
/// # use tutti_midi1::control_change::ControllerNumber;
/// # use tutti_midi1::{MidiChannel, U7};
/// # use tutti_sfz::{ChannelInputs, NoteRecord, Transport, World};
/// # use tutti_units::{Bipolar, Normalized, Seconds};
/// #
/// # // What the caller keeps for each MIDI channel. Here every channel is the same.
/// # struct Channel {
/// #     controllers: [Normalized; 128],
/// # }
/// #
/// # impl ChannelInputs for Channel {
/// #     fn controller(&self, number: ControllerNumber) -> Normalized {
/// #         self.controllers[usize::from(number.get())]
/// #     }
/// #     fn pitch_wheel(&self) -> Bipolar {
/// #         Bipolar::clamped(0.0)
/// #     }
/// #     fn channel_pressure(&self) -> U7 {
/// #         U7::new(0).unwrap()
/// #     }
/// #     fn poly_pressure(&self, _: NoteNumber) -> U7 {
/// #         U7::new(0).unwrap()
/// #     }
/// #     fn program(&self) -> U7 {
/// #         U7::new(0).unwrap()
/// #     }
/// # }
/// #
/// # // What surrounds the instrument: the channels, the time and the song.
/// # struct Host(Channel);
/// #
/// # impl World for Host {
/// #     type Channel<'a> = &'a Channel;
/// #     fn channel(&self, _: MidiChannel) -> &Channel {
/// #         &self.0
/// #     }
/// #     fn now(&self) -> Seconds {
/// #         Seconds::new(0.0)
/// #     }
/// #     fn transport(&self) -> Option<Transport> {
/// #         None
/// #     }
/// #     fn is_sounding(&self, _: NoteRecord) -> bool {
/// #         true
/// #     }
/// # }
/// #
/// # use tutti_sfz::{SampleSource, SliceReader};
/// # use tutti_sfz_file::Text;
/// #
/// # // The instruments here play tones the crate makes, so there is no file to open.
/// # struct NoFiles;
/// #
/// # impl SampleSource for NoFiles {
/// #     type Reader<'a> = SliceReader<'a>;
/// #     type Error = std::fmt::Error;
/// #     fn open(&self, _: &Text) -> Result<SliceReader<'_>, Self::Error> {
/// #         Err(std::fmt::Error)
/// #     }
/// # }
/// #
/// # use tutti_midi1::channel_voice::NoteNumber;
/// # use tutti_sfz::{Bank, Note, Orders, Selector, Strike};
/// # use tutti_sfz_file::{Limits, NoIncludes, RegionIndex};
/// // What the selector asks the voices to do, written down.
/// #[derive(Default)]
/// struct Log(Vec<(&'static str, usize)>);
///
/// impl Orders for Log {
///     fn start(&mut self, strike: Strike) {
///         self.0.push(("start", usize::from(strike.region)));
///     }
///     fn release(&mut self, _: NoteRecord, region: RegionIndex) {
///         self.0.push(("release", usize::from(region)));
///     }
///     fn stop(&mut self, _: RegionIndex) {}
///     fn choke(&mut self, _: i32) {}
/// }
///
/// // Region 0 sounds when the key comes up. Regions 1 and 2 take turns when it goes down.
/// let text = b"<region> key=c4 sample=*noise trigger=release
/// <group> key=c4 seq_length=2
/// <region> seq_position=1 sample=*sine
/// <region> seq_position=2 sample=*saw";
/// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
/// let bank = Bank::new(&sfz, &mut NoFiles)?;
/// # let host = Host(Channel { controllers: [Normalized::MIN; 128] });
/// let mut selector = Selector::new(&bank, 1);
/// let mut log = Log::default();
///
/// let channel = MidiChannel::new(0).unwrap();
/// let (key, velocity) = (NoteNumber::new(60).unwrap(), U7::new(100).unwrap());
/// let note = Note { channel, key, velocity };
///
/// selector.note_on(&bank, note, &host, &mut log);
/// assert_eq!(log.0, [("start", 1)]);
///
/// log.0.clear();
/// selector.note_off(&bank, channel, key, velocity, &host, &mut log);
/// // A release is asked of every region of the key, the one that did not start too: it has no
/// // voice of this note, so there is nothing to do for it.
/// assert_eq!(log.0, [("release", 1), ("release", 2), ("start", 0)]);
///
/// log.0.clear();
/// selector.note_on(&bank, note, &host, &mut log);
/// assert_eq!(log.0, [("start", 2)]); // the other turn of the round robin
/// # let _ = host.0.controllers;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// # Which regions a note starts
///
/// - A key struck again while it is down keeps its [`NoteRecord`]. A note-on at velocity 0 is a
///   note-off.
/// - One random number is drawn for each message and must be in `lorand <= r < hirand`. So ranges
///   that adjoin never both sound.
/// - A region's *round robin* (`seq_length`, `seq_position`: taking turns at a key) counts every
///   message for its key, whatever its other conditions.
/// - `first` and `legato` count the other keys down on every channel.
/// - Key switches are one state for the whole instrument. `sw_down` and `sw_up` look at the keys
///   down now.
/// - `lotimer` and `hitimer` count from the last start of a region of the same `group`. Before
///   there is one, they are met.
///
/// # Pedals and release regions
///
/// - Each region follows its own pedal opcodes. A `trigger=release` region waits for the pedal and
///   a `release_key` one does not.
/// - Sostenuto takes the keys that are down when its controller rises past its threshold.
/// - A release region checks its conditions when the key comes up, and its velocity range against
///   the velocity of the note-on.
/// - Unless `rt_dead=on`, it sounds only while a voice of the note still does.
///
/// # Controllers that start regions
///
/// - An `on_loccN` region ignores notes. It starts when a message changes the controller to a value
///   in range, at velocity 127 and its `pitch_keycenter`.
/// - A controller above 137 that the instrument names is one of its own: a knob that no MIDI
///   message carries. It has one value for the whole instrument, set by
///   [`set_instrument_controller`](Self::set_instrument_controller), and it does what a controller
///   does (as sfizz's `sfizz_automate_hdcc`).
/// - A region it starts plays on the lowest channel the region admits.
/// - Of the numbers above 127 (`extensions/midi_ccs`), 128 to 137 follow the channel and the notes,
///   and are computed.
/// - The page gives 138 and 139 no source, so they are the instrument's own.
/// - 140 to 155 are sources of the ARIA player, whose values are that player's own. None is
///   computed here yet. Each reads what `set_ccN` sets, and you cannot set one.
///
/// # Turning other voices off
///
/// *`off_by`* lets one note silence others, as a closed hi-hat silences an open one.
///
/// - The turn-offs of a message come before its starts. So a region is never turned off by the
///   message that starts it.
/// - That covers the layers of one note-on, and the release regions of all the notes that one pedal
///   or one [`all_notes_off`](Self::all_notes_off) ends.
/// - Release regions of notes that come up one message after another do turn each other off, as
///   their `off_by` says (`opcodes/off_by`).
///
/// # Where sfizz differs
///
/// - A new region turns off a release region's voice by its `off_by`, as any other. The page
///   `opcodes/off_by` names no exception. sfizz turns off only voices that a note-on or a
///   controller started.
/// - A release region that waited for a pedal turns others off when it starts, as the page asks.
///   sfizz turns off nothing there.
/// - A voice cut by `off_by` starts no release region, since a release region plays on a note-off
///   and a cut is none. sfizz starts the note's.
#[derive(Debug, Clone)]
pub struct Selector {
    /// The bank it was made for.
    bank: BankId,
    /// The messages that came with another.
    refused: u64,
    random: Random,
    records: u64,
    state: InstrumentState,
    keys: Vec<Key>,
    /// The channels each key is down on.
    down: [u8; 128],
    previous_key: Option<u8>,
    previous_velocity: Option<u8>,
    last_switch: Option<u8>,
    /// The note-ons each region's key has had.
    counts: Vec<u32>,
    /// Whether each region's sequence step was its own at the last of them.
    in_step: Vec<bool>,
    /// When a region of each `group` number last started.
    started: Vec<(i32, Option<f64>)>,
    seen: Vec<Seen>,
    /// The words of one key's set of regions.
    words: usize,
    /// The keys the message being handled lifted, and for each the release regions it starts.
    lifted: [u64; KEYS / 64],
    fired: Vec<u64>,
    /// The waiting places with release regions the message starts.
    ready: [u64; Self::WAITING / 64],
    /// The `on_loccN` regions it starts, by their place among the bank's.
    triggered: Vec<u64>,
    /// Those it has asked, which it asks once.
    asked: Vec<u64>,
    /// The `group` numbers it turns off with, by their place in `started`.
    choking: Vec<bool>,
    /// For each channel and key, the regions whose sostenuto took its note.
    taken: Vec<u64>,
    waiting: Vec<Waiting>,
    /// For each waiting key, the regions still to release, to fire and taken by sostenuto.
    waits: Vec<u64>,
    matched: Matched,
    overflows: u64,
}

impl Selector {
    /// How many released keys a pedal can keep waiting. A key past them ends at once and is
    /// counted in [`overflows`](Self::overflows). What a host keeps for each waiting note (its
    /// tuning, say) needs room for this many beside the notes sounding.
    pub const WAITING: usize = 256;

    /// Creates a selector for `bank`. The same `seed` gives the same random numbers.
    ///
    /// See [`Selector`] for an example.
    pub fn new(bank: &Bank, seed: u64) -> Self {
        let longest = bank.by_key.iter().map(Vec::len).max().unwrap_or(0);
        let words = longest.div_ceil(64).max(1);
        let mut groups: Vec<(i32, Option<f64>)> = bank
            .numbered()
            .map(|(_, region)| (region.lifecycle.group, None))
            .collect();
        groups.sort_by_key(|g| g.0);
        groups.dedup_by_key(|g| g.0);
        let mut numbers: Vec<SourceNumber> = Vec::new();
        for (_, region) in bank.numbered() {
            numbers.push(region.pedals.sustain.controller);
            numbers.push(region.pedals.sostenuto.controller);
            numbers.extend(region.trigger.on.iter().map(|r| r.number));
        }
        numbers.sort_unstable();
        numbers.dedup();
        let seen = numbers
            .into_iter()
            .map(|number| Seen {
                number,
                values: [bank.initial(number).unwrap_or(0.0); 16],
            })
            .collect();
        Self {
            bank: bank.id(),
            refused: 0,
            random: Random::new(seed),
            records: 0,
            state: InstrumentState::new(bank),
            keys: vec![Key::default(); KEYS],
            down: [0; 128],
            previous_key: None,
            previous_velocity: None,
            last_switch: None,
            counts: vec![0; bank.len()],
            in_step: vec![false; bank.len()],
            choking: vec![false; groups.len()],
            started: groups,
            seen,
            words,
            taken: vec![0; KEYS * words],
            waiting: vec![Waiting::default(); Self::WAITING],
            waits: vec![0; Self::WAITING * SETS * words],
            lifted: [0; KEYS / 64],
            fired: vec![0; KEYS * words],
            ready: [0; Self::WAITING / 64],
            triggered: vec![0; bank.by_controller.len().div_ceil(64)],
            asked: vec![0; bank.by_controller.len().div_ceil(64)],
            matched: Matched(Vec::with_capacity(longest)),
            overflows: 0,
        }
    }

    /// Returns the sources that no channel keeps, for a voice to read.
    ///
    /// See [`Voice`](crate::Voice) for an example.
    pub fn state(&self) -> &InstrumentState {
        &self.state
    }

    /// Returns the key switch pressed last, or `None` before the first.
    ///
    /// A *key switch* is a key that chooses a way of playing and makes no sound. Only keys in the
    /// range of some region's `sw_lokey` and `sw_hikey` count, and `sw_last` is compared with this
    /// one (`opcodes/sw_last`). Before the first, each region reads its own `sw_default`.
    pub fn last_switch(&self) -> Option<NoteNumber> {
        self.last_switch.and_then(NoteNumber::new)
    }

    /// Returns how many released keys found no room to wait for their pedal, and ended at once.
    ///
    /// [`WAITING`](Self::WAITING) can wait. The count only grows.
    pub fn overflows(&self) -> u64 {
        self.overflows
    }

    /// Returns how many calls came with a bank this selector was not made for.
    ///
    /// Those calls did nothing. [`reset`](Self::reset) keeps the count.
    pub fn losses(&self) -> Losses {
        Losses::refused(self.refused)
    }

    /// Whether `bank` is the selector's own, counting the message where it is not.
    fn is_for(&mut self, bank: &Bank) -> bool {
        let own = bank.id() == self.bank;
        if !own {
            self.refused = self.refused.saturating_add(1);
        }
        own
    }

    /// Forgets every key, pedal, switch, turn and timer.
    ///
    /// The instrument's own controllers go back to what the file sets. The random numbers carry on.
    /// Restoring the channels and ending the voices is up to you.
    pub fn reset(&mut self) {
        for own in &mut self.state.own {
            own.value = own.initial;
        }
        let state = &mut self.state;
        state.note_on_velocity = 0.0;
        state.note_off_velocity = 0.0;
        state.key = 0.0;
        state.keys_down = 0;
        state.unipolar = 0.0;
        state.bipolar = 0.0;
        state.alternate = ALTERNATE;
        self.keys.fill(Key::default());
        self.down = [0; 128];
        self.previous_key = None;
        self.previous_velocity = None;
        self.last_switch = None;
        self.counts.fill(0);
        self.in_step.fill(false);
        self.started.iter_mut().for_each(|g| g.1 = None);
        self.taken.fill(0);
        self.waiting.fill(Waiting::default());
        self.waits.fill(0);
    }

    fn draw_note_sources(&mut self) {
        self.state.unipolar = self.random.unit();
        self.state.bipolar = 2.0 * self.random.unit() - 1.0;
    }

    /// Handles a key going down. At velocity 0 it is a note-off.
    ///
    /// Returns the note's [`NoteRecord`], which every voice of the note carries in
    /// [`Strike::record`], a release voice that starts later included. It does so even if no region
    /// starts now. A key already down keeps its record.
    ///
    /// Returns `None` for a note-off, and for a bank the selector was not made for. See
    /// [`Selector`] for an example.
    pub fn note_on<W: World, O: Orders>(
        &mut self,
        bank: &Bank,
        note: Note,
        world: &W,
        out: &mut O,
    ) -> Option<NoteRecord> {
        if !self.is_for(bank) {
            return None;
        }
        if note.velocity.get() == 0 {
            self.note_off(bank, note.channel, note.key, note.velocity, world, out);
            return None;
        }
        let channel = usize::from(note.channel.get() & 15);
        let key = note.key.get();
        let now = world.now().get();
        self.state.note_on_velocity = f64::from(note.velocity.get()) / 127.0;
        self.state.key = f64::from(key) / 127.0;
        self.state.alternate = 1.0 - self.state.alternate;
        self.draw_note_sources();

        let slot = &mut self.keys[channel * 128 + usize::from(key)];
        if !slot.down {
            self.records += 1;
            slot.record = NoteRecord(self.records);
            slot.down = true;
            self.down[usize::from(key)] += 1;
            self.state.keys_down += 1;
        }
        slot.velocity = note.velocity.get();
        slot.on = now;
        let record = slot.record;

        if bank.switch_keys[usize::from(key)] {
            self.last_switch = Some(key);
        }

        let random = self.random.unit();
        let previous = self.previous_velocity;
        self.matched.0.clear();
        for &i in &bank.by_key[usize::from(key)] {
            let Some((index, region)) = bank.at(i) else {
                continue;
            };
            let n = usize::from(index);
            let length = u32::from(region.conditions.sequence_length.max(1));
            self.in_step[n] =
                self.counts[n] % length + 1 == u32::from(region.conditions.sequence_position);
            self.counts[n] = self.counts[n].wrapping_add(1);

            let others = self.state.keys_down > 1;
            let triggered = match region.trigger.kind {
                TriggerKind::Attack => true,
                TriggerKind::First => !others,
                TriggerKind::Legato => others,
                _ => false,
            };
            let velocity = velocity_for(region, note.velocity.get(), previous);
            if triggered
                && region.velocities.0.contains(&tutti_u7(velocity))
                && self.holds(bank, region, index, note.channel, key, random, world)
            {
                let draws = Draws::new(&mut self.random);
                self.matched.0.push((i, draws));
            }
        }
        self.previous_key = Some(key);
        self.previous_velocity = Some(note.velocity.get());

        self.choke(bank, out);
        for m in 0..self.matched.0.len() {
            let (i, draws) = self.matched.0[m];
            let Some((index, region)) = bank.at(i) else {
                continue;
            };
            let velocity = tutti_u7(velocity_for(region, note.velocity.get(), previous));
            self.start(
                region,
                now,
                Strike {
                    region: index,
                    note: Note { velocity, ..note },
                    record,
                    attenuation: Db::new(0.0),
                    draws,
                    bank: self.bank,
                },
                out,
            );
        }
        Some(record)
    }

    /// Handles a key coming up.
    ///
    /// Each region follows its own pedals. While one of them keeps the key, its release waits, and
    /// so does a `trigger=release` region. See [`Selector`] for an example.
    pub fn note_off<W: World, O: Orders>(
        &mut self,
        bank: &Bank,
        channel: MidiChannel,
        key: NoteNumber,
        velocity: U7,
        world: &W,
        out: &mut O,
    ) {
        if !self.is_for(bank) {
            return;
        }
        let random = self.random.unit();
        self.lift(bank, channel, key, velocity, random, world, out);
        self.flush(bank, None, world, out);
    }

    /// Lifts every key that is down on `channels`, as one message.
    ///
    /// Use it for All Notes Off, or a mode message that does the same. Each key comes up as by
    /// [`note_off`](Self::note_off), except that no release region started here is turned off by
    /// another of them. See [`Selector`] for how a selector is set up.
    pub fn all_notes_off<W: World, O: Orders>(
        &mut self,
        bank: &Bank,
        channels: impl IntoIterator<Item = MidiChannel>,
        velocity: U7,
        world: &W,
        out: &mut O,
    ) {
        if !self.is_for(bank) {
            return;
        }
        let random = self.random.unit();
        for channel in channels {
            for key in (0..128).filter_map(NoteNumber::new) {
                self.lift(bank, channel, key, velocity, random, world, out);
            }
        }
        self.flush(bank, None, world, out);
    }

    /// A key that is down comes up: its releases are asked for or wait, and its release regions
    /// are marked for [`flush`](Self::flush) or wait.
    fn lift<W: World, O: Orders>(
        &mut self,
        bank: &Bank,
        channel: MidiChannel,
        key: NoteNumber,
        velocity: U7,
        random: f64,
        world: &W,
        out: &mut O,
    ) {
        let c = usize::from(channel.get() & 15);
        let k = key.get();
        let at = c * 128 + usize::from(k);
        if !self.keys[at].down {
            return;
        }
        let Key {
            record,
            velocity: struck,
            on,
            ..
        } = self.keys[at];
        self.keys[at].down = false;
        self.down[usize::from(k)] -= 1;
        self.state.keys_down -= 1;
        self.state.note_off_velocity = f64::from(velocity.get()) / 127.0;
        self.state.key = f64::from(k) / 127.0;
        self.draw_note_sources();

        let down_for = (world.now().get() - on).max(0.0);
        let words = self.words;
        // A free place to wait, its sets cleared.
        let place = self.waiting.iter().position(|w| !w.used);
        if let Some(p) = place {
            self.waits[p * SETS * words..(p + 1) * SETS * words].fill(0);
        }
        let mut waits = false;
        let mut lost = false;
        for (j, &i) in bank.by_key[usize::from(k)].iter().enumerate() {
            let Some((index, region)) = bank.at(i) else {
                continue;
            };
            let taken = bit(&self.taken[at * words..(at + 1) * words], j);
            let kept = self.pedal_keeps(bank, region, world, channel, k, taken);
            let release = match region.trigger.kind {
                TriggerKind::Release => true,
                TriggerKind::ReleaseKey => false,
                _ => {
                    match place {
                        Some(p) if kept => {
                            set_bit(&mut self.waits[p * SETS * words..][..words], j, true);
                            set_bit(&mut self.waits[(p * SETS + 2) * words..][..words], j, taken);
                            waits = true;
                        }
                        _ => {
                            lost |= kept;
                            out.release(record, index);
                        }
                    }
                    continue;
                }
            };
            let velocity = velocity_for(region, struck, self.previous_velocity);
            if !region.velocities.0.contains(&tutti_u7(velocity))
                || !self.holds(bank, region, index, channel, k, random, world)
            {
                continue;
            }
            match place {
                Some(p) if release && kept => {
                    set_bit(&mut self.waits[(p * SETS + 1) * words..][..words], j, true);
                    set_bit(&mut self.waits[(p * SETS + 2) * words..][..words], j, taken);
                    waits = true;
                }
                _ => {
                    lost |= release && kept;
                    if region.lifecycle.rt_dead || world.is_sounding(record) {
                        set_bit(&mut self.fired[at * words..][..words], j, true);
                        set_bit(&mut self.lifted, at, true);
                    }
                }
            }
        }
        self.taken[at * words..(at + 1) * words].fill(0);
        if let Some(p) = place.filter(|_| waits) {
            self.waiting[p] = Waiting {
                used: true,
                channel: c as u8,
                key: k,
                record,
                velocity: struck,
                down_for,
            };
        }
        if lost {
            self.overflows = self.overflows.saturating_add(1);
        }
    }

    /// Handles a controller that moved: `numbers` changed on `channel`.
    ///
    /// Pass one number for a Control Change, and every number that moved for Reset All Controllers.
    /// `reached` is the channels the message reaches: `channel` alone, or every channel of the zone
    /// for a message from the Manager Channel of an MPE zone. `world` must already give the new
    /// values.
    ///
    /// The pedals of each channel reached move, and what waited for them there ends. Its
    /// `trigger=release` regions play on the channel the note was struck on. The `on_loccN` and
    /// `stop_loccN` regions are asked once, for `channel`, so one message starts a region once.
    /// Their `lochan` and `hichan` are tested against `channel`.
    ///
    /// One of the instrument's own controllers belongs to no channel. Set it with
    /// [`set_instrument_controller`](Self::set_instrument_controller). Passing its number here does
    /// nothing. See [`Selector`] for how a selector is set up.
    pub fn controller<W: World, O: Orders>(
        &mut self,
        bank: &Bank,
        channel: MidiChannel,
        reached: impl IntoIterator<Item = MidiChannel>,
        numbers: &[SourceNumber],
        world: &W,
        out: &mut O,
    ) {
        if !self.is_for(bank) {
            return;
        }
        let reached = reached
            .into_iter()
            .fold(0_u16, |set, c| set | 1 << (c.get() & 15));
        let reached = || MidiChannel::all().filter(move |c| reached & (1 << c.get()) != 0);
        let c = usize::from(channel.get() & 15);
        let mut moved = false;
        for &number in numbers {
            if self.state.own_at(number).is_some() {
                continue;
            }
            let value = self.state.source(bank, &world.channel(channel), number, 0);
            // The controllers a pedal or a trigger reads; the value each channel had of one.
            let at = self.seen.binary_search_by_key(&number, |s| s.number).ok();
            let changed = at.is_none_or(|at| self.seen[at].values[c] != value);
            if let Some(at) = at {
                moved = true;
                for reached in reached() {
                    let r = usize::from(reached.get());
                    let now = self.state.source(bank, &world.channel(reached), number, 0);
                    let before = core::mem::replace(&mut self.seen[at].values[r], now);
                    self.sostenuto(bank, r, number, before, now);
                }
                self.seen[at].values[c] = value;
            }
            self.triggers(bank, Some(channel), number, changed, value, world, out);
        }
        if moved {
            for reached in reached() {
                self.release_waiting(bank, reached, world, true, out);
            }
        }
        self.flush(bank, Some(channel), world, out);
    }

    /// Takes `channels` as they now read, without playing anything.
    ///
    /// Call it when what a channel reads has changed and no message of a controller said so: a
    /// channel joined or left an MPE zone, or you put its state back. From then on a controller is
    /// compared with its value in `world`, so sending that value again starts no `on_loccN`
    /// region. It is the counterpart for channels of
    /// [`restore_instrument_controller`](Self::restore_instrument_controller).
    ///
    /// No region starts, no `group` is turned off and no round robin moves. Lift the keys of such a
    /// channel before you call it, with [`all_notes_off`](Self::all_notes_off). The pedals of
    /// `world` then decide what stays:
    ///
    /// - A note that waits for a pedal is released where no pedal keeps it any longer, through
    ///   [`Orders::release`], so that no voice waits for a pedal that is already up. Its
    ///   `trigger=release` regions do not play. A note whose pedal is still down goes on waiting
    ///   for it.
    /// - A sostenuto pedal that now reads up lets go of the keys it caught. One that reads down
    ///   keeps what it caught, and catches nothing more until it goes down again.
    ///
    /// `stop_loccN` regions are asked at messages only, and are not asked here.
    ///
    /// A bank the selector was not made for does nothing, and is counted in
    /// [`losses`](Self::losses).
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_midi1::channel_voice::NoteNumber;
    /// # use tutti_midi1::control_change::ControllerNumber;
    /// # use tutti_midi1::{MidiChannel, U7};
    /// # use tutti_sfz::{ChannelInputs, NoteRecord, Orders, Strike, Transport, World};
    /// # use tutti_sfz_file::RegionIndex;
    /// # use tutti_units::{Bipolar, Normalized, Seconds};
    /// # struct NoFiles;
    /// # impl tutti_sfz::SampleSource for NoFiles {
    /// #     type Reader<'a> = tutti_sfz::SliceReader<'a>;
    /// #     type Error = std::fmt::Error;
    /// #     fn open(
    /// #         &self,
    /// #         _: &tutti_sfz_file::Text,
    /// #     ) -> Result<tutti_sfz::SliceReader<'_>, Self::Error> {
    /// #         Err(std::fmt::Error)
    /// #     }
    /// # }
    /// # struct Channel(Normalized);
    /// # impl ChannelInputs for Channel {
    /// #     fn controller(&self, _: ControllerNumber) -> Normalized { self.0 }
    /// #     fn pitch_wheel(&self) -> Bipolar { Bipolar::NEUTRAL }
    /// #     fn channel_pressure(&self) -> U7 { U7::MIN }
    /// #     fn poly_pressure(&self, _: NoteNumber) -> U7 { U7::MIN }
    /// #     fn program(&self) -> U7 { U7::MIN }
    /// # }
    /// # struct Host(Channel);
    /// # impl World for Host {
    /// #     type Channel<'a> = &'a Channel;
    /// #     fn channel(&self, _: MidiChannel) -> &Channel { &self.0 }
    /// #     fn now(&self) -> Seconds { Seconds::new(0.0) }
    /// #     fn transport(&self) -> Option<Transport> { None }
    /// #     fn is_sounding(&self, _: NoteRecord) -> bool { true }
    /// # }
    /// # #[derive(Default)]
    /// # struct Started(u32);
    /// # impl Orders for Started {
    /// #     fn start(&mut self, _: Strike) { self.0 += 1; }
    /// #     fn release(&mut self, _: NoteRecord, _: RegionIndex) {}
    /// #     fn stop(&mut self, _: RegionIndex) {}
    /// #     fn choke(&mut self, _: i32) {}
    /// # }
    /// #
    /// # use tutti_sfz::{Bank, Selector};
    /// # use tutti_sfz_file::{Limits, NoIncludes, SourceNumber};
    /// // The mod wheel at full plays a tone.
    /// let text = b"<region> sample=*sine on_locc1=127 on_hicc1=127";
    /// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
    /// let bank = Bank::new(&sfz, &mut NoFiles)?;
    /// let mut selector = Selector::new(&bank, 1);
    /// let mut started = Started::default();
    ///
    /// // The channel joins a zone whose wheel is already at full.
    /// let host = Host(Channel(Normalized::MAX));
    /// let channel = MidiChannel::MIN;
    /// selector.restore_channels(&bank, [channel], &host, &mut started);
    ///
    /// // A message that says the same again is a repeat.
    /// let wheel = [SourceNumber::new(1)];
    /// selector.controller(&bank, channel, [channel], &wheel, &host, &mut started);
    /// assert_eq!(started.0, 0);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn restore_channels<W: World, O: Orders>(
        &mut self,
        bank: &Bank,
        channels: impl IntoIterator<Item = MidiChannel>,
        world: &W,
        out: &mut O,
    ) {
        if !self.is_for(bank) {
            return;
        }
        for channel in channels {
            let c = usize::from(channel.get() & 15);
            for at in 0..self.seen.len() {
                let number = self.seen[at].number;
                if self.state.own_at(number).is_some() {
                    continue;
                }
                let now = self.state.source(bank, &world.channel(channel), number, 0);
                self.seen[at].values[c] = now;
                // No press: the pedal is where it was, so it can only let go.
                self.sostenuto(bank, c, number, now, now);
            }
            self.release_waiting(bank, channel, world, false, out);
        }
    }

    /// Moves one of the instrument's own controllers
    /// ([`Bank::instrument_controllers`]).
    ///
    /// It does what a controller message does: it starts the `on_loccN` regions and stops the
    /// `stop_loccN` ones. A region it starts plays on the lowest channel that its `lochan` and
    /// `hichan` admit. `world` gives the channels' state for the regions' other conditions. No
    /// pedal moves, since `sustain_cc` and `sostenuto_cc` name a MIDI controller, 0 to 127. Voices
    /// and conditions read the value from [`state`](Self::state).
    ///
    /// # Errors
    ///
    /// - Returns [`ControllerError::Unknown`] if `number` is not one of the instrument's own.
    /// - Returns [`ControllerError::OtherBank`] if `bank` is not the selector's.
    ///
    /// Nothing changes in either case.
    ///
    /// See [`Bank::instrument_controllers`] for an example.
    pub fn set_instrument_controller<W: World, O: Orders>(
        &mut self,
        bank: &Bank,
        number: SourceNumber,
        value: Normalized,
        world: &W,
        out: &mut O,
    ) -> Result<(), ControllerError> {
        let value = value.get();
        let changed = self.give(bank, number, value)?;
        self.triggers(bank, None, number, changed, value, world, out);
        self.flush(bank, None, world, out);
        Ok(())
    }

    /// Puts back the value of one of the instrument's own controllers, without playing anything.
    ///
    /// No region starts or stops and no round robin moves. Use it for a value you had set before,
    /// on a selector that does not have it: a new one, or one just [`reset`](Self::reset). Voices
    /// and conditions read the value from then on, and setting the same value again starts nothing.
    ///
    /// # Errors
    ///
    /// As [`set_instrument_controller`](Self::set_instrument_controller).
    ///
    /// See [`Bank::instrument_controllers`] for an example.
    pub fn restore_instrument_controller(
        &mut self,
        bank: &Bank,
        number: SourceNumber,
        value: Normalized,
    ) -> Result<(), ControllerError> {
        self.give(bank, number, value.get()).map(|_| ())
    }

    /// Writes an own controller's value, saying whether it is another than it had.
    fn give(
        &mut self,
        bank: &Bank,
        number: SourceNumber,
        value: f64,
    ) -> Result<bool, ControllerError> {
        if !self.is_for(bank) {
            return Err(ControllerError::OtherBank);
        }
        let at = self
            .state
            .own_at(number)
            .ok_or(ControllerError::Unknown(number))?;
        let own = &mut self.state.own[at];
        let changed = own.value != value;
        own.value = value;
        Ok(changed)
    }

    /// Takes the keys down into each sostenuto pedal that `number` pushed down, and lets go of
    /// those of one it let up.
    fn sostenuto(&mut self, bank: &Bank, c: usize, number: SourceNumber, before: f64, now: f64) {
        let words = self.words;
        for k in 0..128 {
            let at = c * 128 + k;
            if !self.keys[at].down {
                continue;
            }
            for (j, &i) in bank.by_key[k].iter().enumerate() {
                let Some((_, region)) = bank.at(i) else {
                    continue;
                };
                let pedal = region.pedals.sostenuto;
                if !pedal.enabled || pedal.controller != number {
                    continue;
                }
                let set = &mut self.taken[at * words..(at + 1) * words];
                if !down(pedal, now) {
                    set_bit(set, j, false);
                } else if !down(pedal, before) {
                    set_bit(set, j, true);
                }
            }
        }
    }

    /// Releases what no pedal keeps any longer, and marks its release regions for
    /// [`flush`](Self::flush). Where `play` is false those are dropped instead.
    fn release_waiting<W: World, O: Orders>(
        &mut self,
        bank: &Bank,
        channel: MidiChannel,
        world: &W,
        play: bool,
        out: &mut O,
    ) {
        let words = self.words;
        for p in 0..self.waiting.len() {
            let waiting = self.waiting[p];
            if !waiting.used || usize::from(waiting.channel) != usize::from(channel.get() & 15) {
                continue;
            }
            let mut still = false;
            for (j, &i) in bank.by_key[usize::from(waiting.key)].iter().enumerate() {
                let sets = &self.waits[p * SETS * words..(p + 1) * SETS * words];
                let attack = bit(&sets[..words], j);
                let release = bit(&sets[words..2 * words], j);
                if !attack && !release {
                    continue;
                }
                let taken = bit(&sets[2 * words..3 * words], j);
                let Some((index, region)) = bank.at(i) else {
                    continue;
                };
                if self.pedal_keeps(bank, region, world, channel, waiting.key, taken) {
                    still = true;
                    continue;
                }
                set_bit(&mut self.waits[p * SETS * words..][..words], j, false);
                set_bit(&mut self.waits[(p * SETS + 1) * words..][..words], j, false);
                if attack {
                    out.release(waiting.record, index);
                } else if play && (region.lifecycle.rt_dead || world.is_sounding(waiting.record)) {
                    set_bit(&mut self.waits[(p * SETS + 3) * words..][..words], j, true);
                    set_bit(&mut self.ready, p, true);
                }
            }
            self.waiting[p].used = still;
        }
    }

    /// Starts and stops the regions of controller `number`, on `channel`, or, where it is no
    /// channel's, each on the lowest the region admits.
    fn triggers<W: World, O: Orders>(
        &mut self,
        bank: &Bank,
        channel: Option<MidiChannel>,
        number: SourceNumber,
        changed: bool,
        value: f64,
        world: &W,
        out: &mut O,
    ) {
        let within = |ranges: &[ControllerRange]| {
            ranges.iter().any(|r| {
                r.number == number && value >= r.range.start().get() && value <= r.range.end().get()
            })
        };
        let random = self.random.unit();
        for (place, &i) in bank.by_controller.iter().enumerate() {
            let Some((index, region)) = bank.at(i) else {
                continue;
            };
            // The instrument's own controller is no channel's, so no `lochan` is asked of it.
            let heard = channel.is_none_or(|c| region.conditions.channels.contains(&(c.get() + 1)));
            if heard && within(&region.trigger.stop) {
                out.stop(index);
            }
            // A message that repeats the value starts nothing (as sfizz), and one message
            // asks a region once: one step of its sequence, and one start.
            if !changed || !within(&region.trigger.on) || bit(&self.asked, place) {
                continue;
            }
            set_bit(&mut self.asked, place, true);
            let n = usize::from(index);
            let length = u32::from(region.conditions.sequence_length.max(1));
            self.in_step[n] =
                self.counts[n] % length + 1 == u32::from(region.conditions.sequence_position);
            self.counts[n] = self.counts[n].wrapping_add(1);
            let key = bank.keycenter(index);
            let channel = channel.unwrap_or_else(|| lowest_channel(region));
            if self.holds(bank, region, index, channel, key, random, world) {
                set_bit(&mut self.triggered, place, true);
            }
        }
    }

    /// Ends a message: turns off by each `group` of the regions it marked, once, and then starts
    /// them, so that no voice is turned off by the message that starts it. `channel` is that of
    /// the `on_loccN` regions, `None` for one of the instrument's own controllers.
    fn flush<W: World, O: Orders>(
        &mut self,
        bank: &Bank,
        channel: Option<MidiChannel>,
        world: &W,
        out: &mut O,
    ) {
        let words = self.words;
        self.asked.fill(0);
        for at in ones(&self.lifted) {
            for j in ones(&self.fired[at * words..(at + 1) * words]) {
                mark(
                    &mut self.choking,
                    &self.started,
                    bank,
                    bank.by_key[at % 128][j],
                );
            }
        }
        for p in ones(&self.ready) {
            let key = usize::from(self.waiting[p].key);
            for j in ones(&self.waits[(p * SETS + 3) * words..][..words]) {
                mark(&mut self.choking, &self.started, bank, bank.by_key[key][j]);
            }
        }
        for place in ones(&self.triggered) {
            mark(
                &mut self.choking,
                &self.started,
                bank,
                bank.by_controller[place],
            );
        }
        for (at, choking) in self.choking.iter_mut().enumerate() {
            if core::mem::take(choking) {
                out.choke(self.started[at].0);
            }
        }

        let now = world.now().get();
        for n in 0..self.lifted.len() {
            let mut keys = core::mem::take(&mut self.lifted[n]);
            while keys != 0 {
                let at = n * 64 + keys.trailing_zeros() as usize;
                keys &= keys - 1;
                let lifted = self.keys[at];
                let key = NoteNumber::new((at % 128) as u8).unwrap_or(NoteNumber::MIN);
                let note = MidiChannel::new((at / 128) as u8).unwrap_or(MidiChannel::MIN);
                for w in 0..words {
                    let mut regions = core::mem::take(&mut self.fired[at * words + w]);
                    while regions != 0 {
                        let j = w * 64 + regions.trailing_zeros() as usize;
                        regions &= regions - 1;
                        let down_for = (now - lifted.on).max(0.0);
                        self.start_release(
                            bank,
                            bank.by_key[at % 128][j],
                            (note, key, lifted.velocity, lifted.record, down_for),
                            now,
                            out,
                        );
                    }
                }
            }
        }
        for n in 0..self.ready.len() {
            let mut places = core::mem::take(&mut self.ready[n]);
            while places != 0 {
                let p = n * 64 + places.trailing_zeros() as usize;
                places &= places - 1;
                let waiting = self.waiting[p];
                let key = NoteNumber::new(waiting.key).unwrap_or(NoteNumber::MIN);
                let note = MidiChannel::new(waiting.channel).unwrap_or(MidiChannel::MIN);
                for w in 0..words {
                    let mut regions = core::mem::take(&mut self.waits[(p * SETS + 3) * words + w]);
                    while regions != 0 {
                        let j = w * 64 + regions.trailing_zeros() as usize;
                        regions &= regions - 1;
                        self.start_release(
                            bank,
                            bank.by_key[usize::from(waiting.key)][j],
                            (
                                note,
                                key,
                                waiting.velocity,
                                waiting.record,
                                waiting.down_for,
                            ),
                            now,
                            out,
                        );
                    }
                }
            }
        }
        for n in 0..self.triggered.len() {
            let mut places = core::mem::take(&mut self.triggered[n]);
            while places != 0 {
                let place = n * 64 + places.trailing_zeros() as usize;
                places &= places - 1;
                let Some((index, region)) = bank.at(bank.by_controller[place]) else {
                    continue;
                };
                self.records += 1;
                let strike = Strike {
                    region: index,
                    note: Note {
                        channel: channel.unwrap_or_else(|| lowest_channel(region)),
                        key: NoteNumber::new(bank.keycenter(index)).unwrap_or(NoteNumber::MIN),
                        velocity: U7::MAX,
                    },
                    record: NoteRecord(self.records),
                    attenuation: Db::new(0.0),
                    draws: Draws::new(&mut self.random),
                    bank: self.bank,
                };
                self.start(region, now, strike, out);
            }
        }
    }

    /// Starts the release region at `i` of the note given.
    fn start_release<O: Orders>(
        &mut self,
        bank: &Bank,
        i: u32,
        (channel, key, velocity, record, down_for): (MidiChannel, NoteNumber, u8, NoteRecord, f64),
        now: f64,
        out: &mut O,
    ) {
        let Some((index, region)) = bank.at(i) else {
            return;
        };
        let draws = Draws::new(&mut self.random);
        let strike = released(
            self.bank, region, index, channel, key, velocity, record, down_for, draws,
        );
        self.start(region, now, strike, out);
    }

    /// Whether a pedal of `region` keeps a note of `channel` from ending.
    fn pedal_keeps<W: World>(
        &self,
        bank: &Bank,
        region: &Region,
        world: &W,
        channel: MidiChannel,
        key: u8,
        taken: bool,
    ) -> bool {
        let value = |pedal: Pedal| {
            self.state
                .source(bank, &world.channel(channel), pedal.controller, key)
        };
        let Pedals {
            sustain, sostenuto, ..
        } = region.pedals;
        (sustain.enabled && down(sustain, value(sustain)))
            || (sostenuto.enabled && taken && down(sostenuto, value(sostenuto)))
    }

    /// Whether everything a region asks, besides its key, velocity and trigger, holds.
    fn holds<W: World>(
        &self,
        bank: &Bank,
        region: &Region,
        index: RegionIndex,
        channel: MidiChannel,
        key: u8,
        random: f64,
        world: &W,
    ) -> bool {
        let when = &region.conditions;
        let inputs = &world.channel(channel);
        let number = channel.get() + 1;
        if !when.channels.contains(&number) || !self.in_step[usize::from(index)] {
            return false;
        }
        let bend = inputs.pitch_wheel().get() * 8192.0;
        if bend < f64::from(*when.bend.start()) || bend > f64::from(*when.bend.end()) {
            return false;
        }
        if !when.channel_pressure.contains(&inputs.channel_pressure())
            || !when
                .poly_pressure
                .contains(&NoteNumber::new(key).map_or(U7::MIN, |k| inputs.poly_pressure(k)))
            || !when.programs.contains(&inputs.program())
        {
            return false;
        }
        for range in &when.controllers {
            let value = self.state.source(bank, inputs, range.number, key);
            if value < range.range.start().get() || value > range.range.end().get() {
                return false;
            }
        }
        // `lorand <= r < hirand`; the draw is below 1, so `hirand=1` takes it.
        if random < when.random.start().get() || random >= when.random.end().get() {
            return false;
        }
        if when.tempo_at_least.is_some() || when.tempo_below.is_some() {
            let Some(transport) = world.transport() else {
                return false;
            };
            let tempo = transport.tempo.get();
            if when.tempo_at_least.is_some_and(|lo| tempo < lo.get())
                || when.tempo_below.is_some_and(|hi| tempo >= hi.get())
            {
                return false;
            }
        }
        // With no sample started in the group yet, a timer holds (as sfizz).
        if let Some(last) = self.last_start(region.lifecycle.group) {
            let since = world.now().get() - last;
            if when.since_at_least.is_some_and(|lo| since < lo.get())
                || when.since_at_most.is_some_and(|hi| since > hi.get())
            {
                return false;
            }
        }
        self.switched(region)
    }

    fn switched(&self, region: &Region) -> bool {
        let switches = &region.conditions.switches;
        if let Some(last) = &switches.last {
            let key = self.last_switch.or(switches.default.map(NoteNumber::get));
            let met = key
                .and_then(NoteNumber::new)
                .is_some_and(|k| last.contains(&k));
            if !met {
                return false;
            }
        }
        switches
            .down
            .is_none_or(|k| self.down[usize::from(k.get())] > 0)
            && switches
                .up
                .is_none_or(|k| self.down[usize::from(k.get())] == 0)
            && switches
                .previous
                .is_none_or(|k| self.previous_key == Some(k.get()))
    }

    fn last_start(&self, group: i32) -> Option<f64> {
        let at = self.started.binary_search_by_key(&group, |g| g.0).ok()?;
        self.started[at].1
    }

    /// Turns off what the matched regions' groups turn off, each group once.
    fn choke<O: Orders>(&self, bank: &Bank, out: &mut O) {
        for (m, &(i, _)) in self.matched.0.iter().enumerate() {
            let Some((_, region)) = bank.at(i) else {
                continue;
            };
            let group = region.lifecycle.group;
            // `off_by=0` turns off nothing, so group 0 turns off nobody.
            let new = self.matched.0[..m]
                .iter()
                .all(|&(p, _)| bank.at(p).is_none_or(|(_, r)| r.lifecycle.group != group));
            if group != 0 && new {
                out.choke(group);
            }
        }
    }

    fn start<O: Orders>(&mut self, region: &Region, now: f64, strike: Strike, out: &mut O) {
        if let Ok(at) = self
            .started
            .binary_search_by_key(&region.lifecycle.group, |g| g.0)
        {
            self.started[at].1 = Some(now);
        }
        out.start(strike);
    }
}

/// The channel a region's `on_loccN` plays on when the controller is the instrument's and no
/// channel's: the lowest its `lochan` and `hichan` admit.
fn lowest_channel(region: &Region) -> MidiChannel {
    MidiChannel::from_one_based(*region.conditions.channels.start()).unwrap_or(MidiChannel::MIN)
}

/// Whether `value`, 0 to 1, is down for `pedal`, whose threshold is of 127.
fn down(pedal: Pedal, value: f64) -> bool {
    value * 127.0 >= pedal.threshold
}

fn tutti_u7(n: u8) -> U7 {
    U7::new(n).unwrap_or(U7::MAX)
}

/// The velocity a region plays a note of `velocity` at (`sw_vel`).
fn velocity_for(region: &Region, velocity: u8, previous: Option<u8>) -> u8 {
    match region.conditions.switches.velocity {
        SwitchVelocity::Previous => previous.unwrap_or(velocity),
        _ => velocity,
    }
}

/// The strike of a release region: the note-on's velocity, quieter by `rt_decay` for each second
/// the key was down.
fn released(
    bank: BankId,
    region: &Region,
    index: RegionIndex,
    channel: MidiChannel,
    key: NoteNumber,
    velocity: u8,
    record: NoteRecord,
    down_for: f64,
    draws: Draws,
) -> Strike {
    Strike {
        region: index,
        note: Note {
            channel,
            key,
            velocity: tutti_u7(velocity),
        },
        record,
        attenuation: release_decay(region, Seconds::new(down_for)),
        draws,
        bank,
    }
}

/// `rt_decay`, and `rt_decayN` over its own stretch of `rt_decayN_time`: the stages follow one
/// another in the order of N, one with no time lasting to the end (`opcodes/rt_decayN`). Where
/// both are stated the two add, which the page does not say.
fn release_decay(region: &Region, down_for: Seconds) -> Db {
    let amplifier = &region.amplifier;
    let mut total = amplifier.release_decay.get() * down_for.get();
    let mut left = down_for.get();
    let mut after = 0;
    // The stages in the order of their numbers, without sorting.
    while let Some(stage) = amplifier
        .release_decay_stages
        .iter()
        .filter(|s| s.number > after)
        .min_by_key(|s| s.number)
    {
        after = stage.number;
        let stretch = stage.time.map_or(left, |t| left.min(t.get()));
        total += stage.rate.map_or(0.0, |r| r.get()) * stretch;
        left -= stretch;
    }
    Db::new(total)
}
