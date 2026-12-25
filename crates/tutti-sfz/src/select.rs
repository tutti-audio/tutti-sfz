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

/// How many released keys a pedal can keep waiting.
const WAITING: usize = 256;

/// The sets of regions a waiting place has: the releases waiting, the release regions waiting,
/// those sostenuto took, and the release regions that wait no longer.
const SETS: usize = 4;

/// Channels times keys.
const KEYS: usize = 16 * 128;

/// A note-on as selection reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Note {
    /// Its channel.
    pub channel: MidiChannel,
    /// Its key.
    pub key: NoteNumber,
    /// Its velocity.
    pub velocity: U7,
}

/// Which note-on a voice came from: a key struck again while down keeps its record.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NoteRecord(u64);

impl NoteRecord {
    /// Its number, larger for a later note-on.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// The random numbers of one voice, each uniform in 0 to 1. An opcode's `*_random` adds its own
/// times its value (as sfizz, which draws from 0 to the value).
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

/// A voice to start.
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
    /// ([`Selector::refused`]).
    #[error("the selector was made for another bank")]
    OtherBank,
}

/// What selection asks the caller's voices to do, in order. The turn-offs of one message come
/// before its starts, so no voice is turned off by the message that starts it.
pub trait Orders {
    /// Start a voice.
    fn start(&mut self, strike: Strike);
    /// Release the voices of `region` that the note-on of `record` started.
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

/// The state selection keeps: the keys down, the pedals, the switches, the sequence counters,
/// the timers, one random stream and the sources no channel holds.
///
/// It allocates only in [`new`](Self::new), and every method takes the bank it was made for: a
/// message that comes with another bank changes nothing, asks nothing and is counted
/// ([`losses`](Self::losses)).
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
    ready: [u64; WAITING / 64],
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
    /// A selector for `bank`, whose random numbers follow `seed`.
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
            waiting: vec![Waiting::default(); WAITING],
            waits: vec![0; WAITING * SETS * words],
            lifted: [0; KEYS / 64],
            fired: vec![0; KEYS * words],
            ready: [0; WAITING / 64],
            triggered: vec![0; bank.by_controller.len().div_ceil(64)],
            asked: vec![0; bank.by_controller.len().div_ceil(64)],
            matched: Matched(Vec::with_capacity(longest)),
            overflows: 0,
        }
    }

    /// The sources no channel holds, for a voice to read.
    pub fn state(&self) -> &InstrumentState {
        &self.state
    }

    /// The switch key pressed last, of those in the range of a region's `sw_lokey` and
    /// `sw_hikey`: what `sw_last` compares (`opcodes/sw_last`). None before the first, when each
    /// region reads its own `sw_default`.
    pub fn last_switch(&self) -> Option<NoteNumber> {
        self.last_switch.and_then(NoteNumber::new)
    }

    /// How many released keys found no place to wait for their pedal and ended at once; a count
    /// that only grows. 256 can wait.
    pub fn overflows(&self) -> u64 {
        self.overflows
    }

    /// Returns the messages refused for coming with a bank this selector was not made for, since it was
    /// made; [`reset`](Self::reset) keeps the count.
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

    /// Forgets every key, pedal, switch, counter and timer, and puts the instrument's own
    /// controllers back to what the file sets. The random stream goes on, the channels' state is
    /// the caller's to restore, and the caller ends its own voices.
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
        state.poly_pressure.iter_mut().for_each(|c| c.fill(0));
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

    /// Takes the polyphonic pressure of a key, for `lopolyaft`, `hipolyaft` and source 130.
    pub fn poly_pressure(&mut self, channel: MidiChannel, key: NoteNumber, value: U7) {
        self.state.poly_pressure[usize::from(channel.get() & 15)][usize::from(key.get())] =
            value.get();
    }

    fn draw_note_sources(&mut self) {
        self.state.unipolar = self.random.unit();
        self.state.bipolar = 2.0 * self.random.unit() - 1.0;
    }

    /// A note-on; at velocity 0 it is a note-off.
    ///
    /// Returns the note's record, the [`Strike::record`] of every voice the note leads to, a
    /// release region's that starts later among them, also where no region starts now. A
    /// note-on of a key already down keeps that key's record. `None` for a note-off, and for a
    /// bank the selector was not made for.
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

    /// The key came up. Each region's own pedals are applied: a release waits while one of them
    /// holds, and a `trigger=release` region with it.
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

    /// Every key down on `channels` comes up, each as by [`note_off`](Self::note_off), in one
    /// message: All Notes Off, or a mode message that does as it. No release region it starts is
    /// turned off by another of them.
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

    /// A message on `channel` that changes the controllers `numbers`, one of them for a Control
    /// Change and many for Reset All Controllers, which reaches the channels `reached`: `channel`
    /// alone, or, from the Manager Channel of an MPE zone, every channel of the zone. `world`
    /// already has the new value on each of them.
    ///
    /// The pedals of each channel reached move, and what waited for them there ends, with its
    /// `trigger=release` regions on the channel the note was struck on. The `on_loccN` and
    /// `stop_loccN` regions are asked once, of `channel`, so one message starts a region once:
    /// their `lochan` and `hichan` are of `channel`.
    ///
    /// One of the instrument's own controllers is no channel's: it is set by
    /// [`set_instrument_controller`](Self::set_instrument_controller), and here it changes
    /// nothing.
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
            let value = self
                .state
                .source(bank, world.channel(channel), number, channel, 0);
            // The controllers a pedal or a trigger reads; the value each channel had of one.
            let at = self.seen.binary_search_by_key(&number, |s| s.number).ok();
            let changed = at.is_none_or(|at| self.seen[at].values[c] != value);
            if let Some(at) = at {
                moved = true;
                for reached in reached() {
                    let r = usize::from(reached.get());
                    let now = self
                        .state
                        .source(bank, world.channel(reached), number, reached, 0);
                    let before = core::mem::replace(&mut self.seen[at].values[r], now);
                    self.sostenuto(bank, r, number, before, now);
                }
                self.seen[at].values[c] = value;
            }
            self.triggers(bank, Some(channel), number, changed, value, world, out);
        }
        if moved {
            for reached in reached() {
                self.release_waiting(bank, reached, world, out);
            }
        }
        self.flush(bank, Some(channel), world, out);
    }

    /// Sets one of the instrument's own controllers
    /// ([`Bank::instrument_controllers`]), and does what a controller's message does: it starts
    /// the `on_loccN` regions and stops the `stop_loccN` ones. A region it starts plays on the
    /// lowest channel its `lochan` and `hichan` admit, the controller being no channel's.
    /// `world` gives the channels' state for the regions' other conditions. No pedal is moved:
    /// `sustain_cc` and `sostenuto_cc` name a MIDI controller, 0 to 127.
    ///
    /// Voices and conditions read the value from [`state`](Self::state).
    ///
    /// # Errors
    ///
    /// [`ControllerError::Unknown`] where `number` is not one of the instrument's own, and
    /// [`ControllerError::OtherBank`] where `bank` is not the selector's. Nothing changes.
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

    /// Gives one of the instrument's own controllers a value that is no message: no region
    /// starts or stops and no round robin moves. Voices and conditions read it from then on, and
    /// setting the same value again starts nothing. It is for a value the caller had set already,
    /// on a selector that has not got it: one made for the same instrument or for a new one, or
    /// one [`reset`](Self::reset) has just put back.
    ///
    /// # Errors
    ///
    /// As [`set_instrument_controller`](Self::set_instrument_controller).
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
    /// [`flush`](Self::flush).
    fn release_waiting<W: World, O: Orders>(
        &mut self,
        bank: &Bank,
        channel: MidiChannel,
        world: &W,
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
                } else if region.lifecycle.rt_dead || world.is_sounding(waiting.record) {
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
                .source(bank, world.channel(channel), pedal.controller, channel, key)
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
        let inputs = world.channel(channel);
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
                .contains(&tutti_u7(self.state.pressure(channel, key)))
            || !when.programs.contains(&inputs.program())
        {
            return false;
        }
        for range in &when.controllers {
            let value = self.state.source(bank, inputs, range.number, channel, key);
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
