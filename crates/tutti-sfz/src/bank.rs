//! An instrument's regions.

use alloc::vec::Vec;

use tutti_sfz_file::{Control, PolyphonyLimit, Region, RegionIndex, Sfz, SourceNumber};
use tutti_units::Normalized;

/// Why a bank was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BankError {
    /// The instrument has more regions than a bank numbers.
    #[error("an instrument of {0} regions is too large for a bank")]
    TooManyRegions(usize),
}

/// Where a controller's value before any message comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// `set_ccN`.
    SetCc,
    /// `set_hdccN`.
    SetHdcc,
    /// Not stated: volume 100, pan 64, expression 127 (as sfizz).
    Default,
}

/// What a controller reads before any message.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct InitialController {
    /// The controller.
    pub number: SourceNumber,
    /// The value.
    pub value: Normalized,
    /// Where it comes from.
    pub origin: Origin,
}

/// An instrument ready to be played: its regions and what `<control>` sets.
#[derive(Debug, Clone)]
pub struct Bank {
    regions: Vec<(RegionIndex, Region)>,
    control: Control,
    polyphony: Vec<PolyphonyLimit>,
    initial: Vec<InitialController>,
    /// The regions a note of each key may start or release, by number.
    pub(crate) by_key: Vec<Vec<u32>>,
    /// The regions a controller message may start (`on_loccN`) or stop (`stop_loccN`).
    pub(crate) by_controller: Vec<u32>,
    /// The keys that are key switches.
    pub(crate) switch_keys: [bool; 128],
}

impl Bank {
    /// The bank of `sfz`.
    ///
    /// # Errors
    ///
    /// [`BankError::TooManyRegions`] past `u32::MAX` regions.
    pub fn new(sfz: &Sfz) -> Result<Self, BankError> {
        let count = sfz.regions().len();
        if u32::try_from(count).is_err() {
            return Err(BankError::TooManyRegions(count));
        }
        let regions: Vec<(RegionIndex, Region)> = sfz
            .indexed_regions()
            .map(|(index, region)| (index, region.clone()))
            .collect();

        let mut by_key: Vec<Vec<u32>> = (0..128).map(|_| Vec::new()).collect();
        let mut by_controller = Vec::new();
        let mut switch_keys = [false; 128];
        for (i, (_, region)) in regions.iter().enumerate() {
            let i = i as u32;
            if !region.trigger.on.is_empty() || !region.trigger.stop.is_empty() {
                by_controller.push(i);
            }
            // `on_loccN` takes the place of the note trigger (`opcodes/on_loccN`).
            if region.trigger.on.is_empty()
                && let Some(keys) = &region.keys
            {
                for k in keys.start().get()..=keys.end().get() {
                    by_key[usize::from(k)].push(i);
                }
            }
            let switches = &region.conditions.switches;
            if let (Some(low), Some(high)) = (switches.low, switches.high) {
                for k in low.get()..=high.get() {
                    switch_keys[usize::from(k)] = true;
                }
            }
            if let Some(last) = &switches.last {
                for k in last.start().get()..=last.end().get() {
                    switch_keys[usize::from(k)] = true;
                }
            }
        }

        Ok(Self {
            initial: initial_controllers(sfz.control()),
            control: sfz.control().clone(),
            polyphony: sfz.polyphony_limits().to_vec(),
            regions,
            by_key,
            by_controller,
            switch_keys,
        })
    }

    /// The number of regions.
    pub fn len(&self) -> usize {
        self.regions.len()
    }

    /// Whether there is no region.
    pub fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }

    /// The region numbered `index`.
    ///
    /// # Panics
    ///
    /// The index is of another instrument with more regions.
    pub fn region(&self, index: RegionIndex) -> &Region {
        &self.regions[usize::from(index)].1
    }

    pub(crate) fn at(&self, i: u32) -> (RegionIndex, &Region) {
        let (index, region) = &self.regions[i as usize];
        (*index, region)
    }

    /// The polyphony limits.
    pub fn polyphony_limits(&self) -> &[PolyphonyLimit] {
        &self.polyphony
    }

    /// What `<control>` sets.
    pub fn control(&self) -> &Control {
        &self.control
    }

    /// What a channel reads before any message, one for each controller: every `set_ccN` and
    /// `set_hdccN`, and volume (CC 7), pan (CC 10) and expression (CC 11) where the text sets
    /// none. The caller writes them to its channels' state.
    pub fn initial_controllers(&self) -> &[InitialController] {
        &self.initial
    }

    pub(crate) fn initial(&self, number: SourceNumber) -> Option<f64> {
        let at = self
            .initial
            .binary_search_by_key(&number, |c| c.number)
            .ok()?;
        Some(self.initial[at].value.get())
    }

    /// The root key of a region: `pitch_keycenter`, and note 0 for `pitch_keycenter=sample`,
    /// where no sample file is read (`opcodes/pitch_keycenter`).
    pub(crate) fn keycenter(&self, index: RegionIndex) -> u8 {
        match self.region(index).pitch.keycenter {
            tutti_sfz_file::Keycenter::Note(note) => note.get(),
            _ => 0,
        }
    }
}

fn initial_controllers(control: &Control) -> Vec<InitialController> {
    let mut out: Vec<InitialController> = control
        .controllers
        .iter()
        .map(|c| InitialController {
            number: c.number,
            value: c.value,
            origin: if c.high_resolution {
                Origin::SetHdcc
            } else {
                Origin::SetCc
            },
        })
        .collect();
    for (number, value) in [(7, 100.0 / 127.0), (10, 64.0 / 127.0), (11, 1.0)] {
        let number = SourceNumber::new(number);
        if !out.iter().any(|c| c.number == number) {
            out.push(InitialController {
                number,
                value: Normalized::clamped(value),
                origin: Origin::Default,
            });
        }
    }
    out.sort_by_key(|c| c.number);
    out
}
