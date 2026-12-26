//! `polyphony`, `note_polyphony` and `note_selfmask` (`opcodes/polyphony`,
//! `opcodes/note_polyphony`): which voices give way to a new one.

use tutti_midi1::U7;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_sfz_file::{LegatoPriority, PolyphonyLimit, PolyphonyScope, Region, RegionIndex};
use tutti_units::Amplitude;

use crate::Bank;

/// One of your voices, as the limits on voices see it. See [`Bank::admit`] for an example.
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
    /// Set by [`Bank::admit`]: turn this voice off, by its region's `off_mode`.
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
    /// Asks whether a new voice of `region` may start, and marks the voices it turns off.
    ///
    /// `sounding` is the voices you have now. The limits that cover `region` set
    /// [`gives_way`](SoundingVoice::gives_way) on those to turn off.
    ///
    /// - `polyphony=N`: at most N voices of the regions under the header, group number or region
    ///   that has the opcode. Released voices give way first, then the quietest, then the oldest.
    /// - `polyphony=legato_high`, `legato_last` and `legato_low`: one voice. With `legato_last` the
    ///   newest wins. With the others a new note below (above) a sounding one does not start.
    /// - `note_polyphony=N`: at most N voices of one key and one `group` number. With
    ///   `note_selfmask` on, only voices no louder in velocity than the new one give way, the
    ///   softest first. The new voice then starts even if more than N remain. With it off, the
    ///   oldest give way.
    ///
    /// A voice already marked does not count, nor does one of a region this bank lacks. Returns
    /// `false` for a `region` this bank lacks.
    ///
    /// `polyphony_stealing` is not applied, because the specification gives its values no meaning.
    ///
    /// # Examples
    ///
    /// ```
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
    /// # use tutti_midi1::U7;
    /// # use tutti_midi1::channel_voice::NoteNumber;
    /// # use tutti_sfz::{Bank, SoundingVoice};
    /// # use tutti_sfz_file::{Limits, NoIncludes};
    /// # use tutti_units::Amplitude;
    /// let text = b"<region> sample=*sine polyphony=1";
    /// let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
    /// let bank = Bank::new(&sfz, &mut NoFiles)?;
    /// let (region, _) = sfz.indexed_regions().next().ok_or("one region")?;
    ///
    /// // One voice of the region sounds already.
    /// let (key, velocity) = (NoteNumber::new(60).unwrap(), U7::new(100).unwrap());
    /// let mut sounding = [SoundingVoice {
    ///     region,
    ///     key,
    ///     velocity,
    ///     released: false,
    ///     level: Amplitude::clamped(0.5),
    ///     age_order: 1,
    ///     gives_way: false,
    /// }];
    ///
    /// // A new note may start, and the old voice must be turned off.
    /// assert!(bank.admit(region, key, velocity, &mut sounding));
    /// assert!(sounding[0].gives_way);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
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
        let covering = || {
            self.polyphony_limits()
                .iter()
                .filter(|limit| covers(limit.scope, region, new))
        };
        // Refused before any voice is asked to give way.
        if covering().any(|limit| limit.voices == Some(0) || limit.note_voices == Some(0)) {
            return false;
        }
        for limit in covering() {
            if let Some(priority) = limit.legato
                && !self.admit_legato(limit, priority, key, sounding)
            {
                return false;
            }
            if let Some(most) = limit.note_voices {
                self.admit_note(limit, most, new, key, velocity, sounding);
            }
            if let Some(most) = limit.voices {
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
