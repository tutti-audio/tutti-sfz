//! `polyphony`, `note_polyphony` and `note_selfmask` (`opcodes/polyphony`,
//! `opcodes/note_polyphony`): which voices give way to a new one.

use tutti_midi1::U7;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_sfz_file::{LegatoPriority, PolyphonyLimit, PolyphonyScope, Region, RegionIndex};
use tutti_units::Amplitude;

use crate::Bank;

/// A voice the caller has sounding, as a limit sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoundingVoice {
    /// The region it sounds.
    pub region: RegionIndex,
    /// The key of its note-on.
    pub key: NoteNumber,
    /// The velocity of its note-on.
    pub velocity: U7,
    /// Whether it has been released.
    pub released: bool,
    /// How loud it is.
    pub level: Amplitude,
    /// Larger for a voice started later.
    pub age_order: u64,
    /// Set by [`Bank::admit`]: the voice is to be turned off, by its region's `off_mode`.
    pub gives_way: bool,
}

/// Whether a limit's scope holds `region`, numbered `index`.
fn covers(scope: PolyphonyScope, index: RegionIndex, region: &Region) -> bool {
    match scope {
        PolyphonyScope::Header(header) => [
            region.headers.global,
            region.headers.master,
            region.headers.group,
        ]
        .contains(&Some(header)),
        PolyphonyScope::Group(group) => region.lifecycle.group == group,
        PolyphonyScope::Region(one) => one == index,
        _ => false,
    }
}

impl Bank {
    /// Applies the limits that cover `region` to a new voice of it for `key` at `velocity`, over
    /// the voices in `sounding`: sets [`gives_way`](SoundingVoice::gives_way) on those to turn
    /// off and says whether the new voice may start.
    ///
    /// - `polyphony=N`: at most N voices of the regions under the header, group number or region
    ///   the opcode stands on. The released voices give way first, then the quietest, then the
    ///   oldest.
    /// - `polyphony=legato_high`, `legato_last`, `legato_low`: one voice. The newest wins with
    ///   `legato_last`; with the others a new note below (above) a sounding one does not start.
    /// - `note_polyphony=N`: at most N voices of one key and one `group` number. With
    ///   `note_selfmask` on, only voices of a velocity at or below the new one give way, the
    ///   softest first, and the new voice starts even where that leaves more than N; off, the
    ///   oldest give way.
    ///
    /// A voice already marked does not count, and neither does one of a region this bank does
    /// not have; a new voice of such a region may not start.
    pub fn admit(
        &self,
        region: RegionIndex,
        key: NoteNumber,
        velocity: U7,
        sounding: &mut [SoundingVoice],
    ) -> bool {
        let Some(new) = self.region(region) else {
            return false;
        };
        for limit in self.polyphony_limits() {
            if !covers(limit.scope, region, new) {
                continue;
            }
            if let Some(priority) = limit.legato
                && !self.admit_legato(limit, priority, key, sounding)
            {
                return false;
            }
            if let Some(most) = limit.note_voices {
                self.admit_note(limit, most, new, key, velocity, sounding);
            }
            if let Some(most) = limit.voices {
                if most == 0 {
                    return false;
                }
                self.admit_count(limit, most, sounding);
            }
        }
        true
    }

    fn member(&self, limit: &PolyphonyLimit, voice: &SoundingVoice) -> bool {
        !voice.gives_way
            && self
                .region(voice.region)
                .is_some_and(|region| covers(limit.scope, voice.region, region))
    }

    fn admit_legato(
        &self,
        limit: &PolyphonyLimit,
        priority: LegatoPriority,
        key: NoteNumber,
        sounding: &mut [SoundingVoice],
    ) -> bool {
        let outranked = sounding.iter().any(|voice| {
            self.member(limit, voice)
                && !voice.released
                && match priority {
                    LegatoPriority::High => voice.key > key,
                    LegatoPriority::Low => voice.key < key,
                    _ => false,
                }
        });
        if outranked {
            return false;
        }
        for voice in sounding.iter_mut() {
            if self.member(limit, voice) {
                voice.gives_way = true;
            }
        }
        true
    }

    fn admit_note(
        &self,
        limit: &PolyphonyLimit,
        most: u32,
        new: &Region,
        key: NoteNumber,
        velocity: U7,
        sounding: &mut [SoundingVoice],
    ) {
        let group = new.lifecycle.group;
        let of_note = |voice: &SoundingVoice| {
            !voice.gives_way
                && voice.key == key
                && self
                    .region(voice.region)
                    .is_some_and(|region| region.lifecycle.group == group)
        };
        let mut count = sounding.iter().filter(|v| of_note(v)).count();
        while count >= most as usize {
            let candidate = sounding
                .iter_mut()
                .filter(|v| of_note(v) && (!limit.self_mask || v.velocity <= velocity))
                .min_by_key(|v| {
                    let softness = if limit.self_mask { v.velocity.get() } else { 0 };
                    (softness, v.age_order)
                });
            let Some(voice) = candidate else {
                break;
            };
            voice.gives_way = true;
            count -= 1;
        }
    }

    fn admit_count(&self, limit: &PolyphonyLimit, most: u32, sounding: &mut [SoundingVoice]) {
        let mut count = sounding.iter().filter(|v| self.member(limit, v)).count();
        while count >= most as usize {
            let candidate = sounding
                .iter_mut()
                .filter(|v| self.member(limit, v))
                .min_by(|a, b| {
                    b.released
                        .cmp(&a.released)
                        .then(a.level.get().total_cmp(&b.level.get()))
                        .then(a.age_order.cmp(&b.age_order))
                });
            let Some(voice) = candidate else {
                break;
            };
            voice.gives_way = true;
            count -= 1;
        }
    }
}
