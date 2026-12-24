//! A written name taken apart: its numbers, its modifier and the spelling it stands for.

use alloc::string::String;
use alloc::vec::Vec;

/// A name with each run of digits as `N`, and the numbers in order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Skeleton {
    pub(crate) text: String,
    pub(crate) numbers: Vec<u32>,
}

impl Skeleton {
    pub(crate) fn new(name: &[u8]) -> Option<Self> {
        let name = core::str::from_utf8(name).ok()?;
        let mut text = String::with_capacity(name.len());
        let mut numbers = Vec::new();
        let mut current: Option<u32> = None;
        for c in name.chars() {
            if let Some(digit) = c.to_digit(10) {
                current = Some(
                    current
                        .unwrap_or(0)
                        .saturating_mul(10)
                        .saturating_add(digit),
                );
            } else {
                if let Some(n) = current.take() {
                    numbers.push(n);
                    text.push('N');
                }
                // `N` in a written name would pass for a number.
                if c == 'N' {
                    return None;
                }
                text.push(c);
            }
        }
        if let Some(n) = current {
            numbers.push(n);
            text.push('N');
        }
        Some(Self { text, numbers })
    }
}

/// What a suffix says of the name before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Modifier {
    Controller,
    Curve,
    Smooth,
    Step,
    ChannelPressure,
    PolyPressure,
}

/// The suffixes, the longest first where one ends another.
const SUFFIXES: [(&str, Modifier, bool); 11] = [
    ("_curveccN", Modifier::Curve, true),
    ("_smoothccN", Modifier::Smooth, true),
    ("_stepccN", Modifier::Step, true),
    ("_onccN", Modifier::Controller, true),
    ("_ccN", Modifier::Controller, true),
    ("ccN", Modifier::Controller, true),
    ("_chanaft", Modifier::ChannelPressure, false),
    ("_polyaft", Modifier::PolyPressure, false),
    ("chanaft", Modifier::ChannelPressure, false),
    ("polyaft", Modifier::PolyPressure, false),
    ("_curve", Modifier::Curve, false),
];

/// A skeleton split into the name a modifier is on and the modifier, with the controller's
/// number where it has one.
pub(crate) fn modifier(skeleton: &Skeleton) -> Option<(&str, &[u32], Modifier, Option<u32>)> {
    let (stem, modifier, numbered) =
        SUFFIXES.iter().find_map(|&(suffix, modifier, numbered)| {
            skeleton
                .text
                .strip_suffix(suffix)
                .map(|stem| (stem, modifier, numbered))
        })?;
    let mut numbers = skeleton.numbers.as_slice();
    let mut controller = None;
    if numbered {
        let (&last, head) = numbers.split_last()?;
        controller = Some(last);
        numbers = head;
    }
    Some((stem, numbers, modifier, controller))
}

/// The other spellings `syntax.yml` gives, as whole names or as the name before a modifier.
pub(crate) fn canonical(name: &str) -> &str {
    match name {
        "loopcount" => "loop_count",
        "loopend" => "loop_end",
        "loopmode" => "loop_mode",
        "loopstart" => "loop_start",
        "looptune" => "loop_tune",
        "looptype" => "loop_type",
        "offby" => "off_by",
        "offmode" => "off_mode",
        "polyphony_group" => "group",
        "bendup" => "bend_up",
        "benddown" => "bend_down",
        "bendstep" => "bend_step",
        "pitch" => "tune",
        "tune_keytrack" => "pitch_keytrack",
        "tune_random" => "pitch_random",
        "tune_veltrack" => "pitch_veltrack",
        "gain_random" => "amp_random",
        "cutoff_random" => "fil_random",
        "filtype" => "fil_type",
        "set_realccN" => "set_hdccN",
        "oscillator_mod" => "oscillator_mod_depth",
        "start_loccN" => "on_loccN",
        "start_hiccN" => "on_hiccN",
        "start_lohdccN" => "on_lohdccN",
        "start_hihdccN" => "on_hihdccN",
        "gain" => "volume",
        "amp_attack" => "ampeg_attack",
        "amp_decay" => "ampeg_decay",
        "amp_delay" => "ampeg_delay",
        "amp_hold" => "ampeg_hold",
        "amp_release" => "ampeg_release",
        "amp_sustain" => "ampeg_sustain",
        "fil_attack" => "fileg_attack",
        "fil_decay" => "fileg_decay",
        "fil_delay" => "fileg_delay",
        "fil_depth" => "fileg_depth",
        "fil_hold" => "fileg_hold",
        "fil_release" => "fileg_release",
        "fil_sustain" => "fileg_sustain",
        "pitch_attack" => "pitcheg_attack",
        "pitch_decay" => "pitcheg_decay",
        "pitch_delay" => "pitcheg_delay",
        "pitch_depth" => "pitcheg_depth",
        "pitch_hold" => "pitcheg_hold",
        "pitch_release" => "pitcheg_release",
        "pitch_sustain" => "pitcheg_sustain",
        _ => name,
    }
}
