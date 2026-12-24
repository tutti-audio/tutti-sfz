//! Every name of the specification's list, against the model it must give: the instrument of the
//! text without the opcode, changed where the opcode lands and nowhere else.
//!
//! The cases are generated from `ci/sfz-paths.txt`, which says where each name lands.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use tutti_midi1::channel_voice::NoteNumber;
use tutti_units::{
    Beat, Bipolar, Bpm, Cents, Db, FrameOffset, Hz, Normalized, Octaves, Samples, Seconds,
    Semitones, StereoWidth,
};

use crate::region::{key as note, u7};
use crate::*;

#[rustfmt::skip]
mod generated;

/// The text without an opcode, the text with it, and what the opcode changes.
type Case = (&'static str, &'static str, fn(&mut Sfz));

fn read(text: &str) -> Sfz {
    crate::parse(text.as_bytes(), &mut NoIncludes, &Limits::default()).unwrap()
}

fn check(cases: &[Case]) {
    let failed: Vec<String> = cases
        .iter()
        .filter_map(|&(base, text, edit)| {
            let mut expected = read(base);
            assert!(
                expected.ignored.is_empty(),
                "{base:?}: {:?}",
                expected.ignored
            );
            edit(&mut expected);
            let got = read(text);
            (got != expected).then(|| format!("{text:?}\n  got  {got:?}\n  want {expected:?}"))
        })
        .collect();
    assert!(
        failed.is_empty(),
        "{} of {} cases:\n{}",
        failed.len(),
        cases.len(),
        failed[..failed.len().min(5)].join("\n")
    );
}

fn text(text: &str) -> Text {
    Text::from(text)
}

fn key(n: i64) -> NoteNumber {
    note(n.clamp(0, 127) as u8)
}

fn curve(n: u8) -> CurveIndex {
    CurveIndex::new(n).unwrap()
}

fn width(amount: f64, swapped: bool) -> Width {
    Width {
        amount: StereoWidth::clamped(amount),
        swapped,
    }
}

/// The keys of the offset cases, `key=60 sw_last=24`, moved.
fn moved(s: &mut Sfz, keys: i64, switches: i64) {
    let region = &mut s.regions[0];
    let at = key(60 + keys);
    region.keys = Some(at..=at);
    region.pitch.keycenter = Keycenter::Note(at);
    let switch = key(24 + switches);
    region.conditions.switches.last = Some(switch..=switch);
}

fn set_controller(number: u16, value: Normalized, high_resolution: bool) -> SetController {
    SetController {
        number: SourceNumber::new(number),
        value,
        high_resolution,
    }
}

fn combine_of(amount: Amount) -> Combine {
    match amount {
        Amount::Amplitude(_) => Combine::Multiply,
        _ => Combine::Add,
    }
}

fn modulation(source: Source, amount: Amount) -> Modulation {
    Modulation {
        source,
        amount,
        curve: None,
        smooth: Seconds::new(0.0),
        step: None,
        combine: combine_of(amount),
        depth: Vec::new(),
    }
}

fn push(s: &mut Sfz, source: Source, amount: Amount) {
    s.regions[0].modulations.push(modulation(source, amount));
}

fn effect_push(s: &mut Sfz, source: Source, amount: Amount) {
    s.effects[0].modulations.push(modulation(source, amount));
}

fn effect(parameter: EffectParameter, x: f64) -> Amount {
    Amount::Effect(parameter, x)
}

fn last(s: &mut Sfz) -> &mut Modulation {
    s.regions[0].modulations.last_mut().unwrap()
}

fn depth(s: &mut Sfz, source: DepthSource, add: Amount) {
    last(s).depth.push(DepthModulation {
        source,
        add,
        curve: None,
        smooth: Seconds::new(0.0),
        step: None,
    });
}

fn end_of(ranges: &mut Vec<ControllerRange>, number: u16, high: bool, x: Normalized) {
    let (low, top) = if high {
        (Normalized::MIN, x)
    } else {
        (x, Normalized::MAX)
    };
    ranges.push(ControllerRange {
        number: SourceNumber::new(number),
        range: low..=top,
    });
}

/// An end of a trigger or stop range, which `-1` leaves unset.
fn trigger_end(
    ranges: &mut Vec<ControllerRange>,
    number: u16,
    high: bool,
    raw: impl Into<f64>,
    x: Normalized,
) {
    if raw.into() >= 0.0 {
        end_of(ranges, number, high, x);
    }
}

fn limit(s: &mut Sfz) -> &mut PolyphonyLimit {
    s.polyphony.push(PolyphonyLimit {
        scope: PolyphonyScope::Region(RegionIndex(0)),
        voices: None,
        legato: None,
        note_voices: None,
        self_mask: true,
        stealing: None,
    });
    s.polyphony.last_mut().unwrap()
}

fn filter(s: &mut Sfz, slot: usize) -> &mut FilterSettings {
    s.regions[0].filters[slot].get_or_insert_with(FilterSettings::default)
}

fn band(s: &mut Sfz, number: u32) -> &mut EqualizerBand {
    s.regions[0].equalizer.push(EqualizerBand::new(number));
    s.regions[0].equalizer.last_mut().unwrap()
}

fn stage(s: &mut Sfz, number: u32) -> &mut ReleaseDecayStage {
    let stages = &mut s.regions[0].amplifier.release_decay_stages;
    stages.push(ReleaseDecayStage {
        number,
        time: None,
        rate: None,
    });
    stages.last_mut().unwrap()
}

fn fade(s: &mut Sfz, number: u16) -> &mut ControllerFade {
    let ends = |n| Fade {
        start: u7(n),
        end: u7(n),
    };
    let fades = &mut s.regions[0].amplifier.crossfades.controllers;
    fades.push(ControllerFade {
        number: SourceNumber::new(number),
        fade_in: ends(0),
        fade_out: ends(127),
    });
    fades.last_mut().unwrap()
}

fn variable(s: &mut Sfz, number: u32) -> &mut Variable {
    let variables = &mut s.regions[0].variables;
    if variables.is_empty() {
        variables.push(Variable {
            number,
            combine: Combine::Add,
            sources: Vec::new(),
        });
    }
    &mut variables[0]
}

fn variable_source(number: u16, amount: Normalized) -> VariableSource {
    VariableSource {
        number: SourceNumber::new(number),
        amount,
        curve: None,
    }
}

fn flex(s: &mut Sfz, number: u32) -> &mut FlexEnvelope {
    let flex = &mut s.regions[0].envelopes.flex;
    flex.push(FlexEnvelope {
        number,
        points: Vec::new(),
        count: None,
        sustain: None,
        loop_to: None,
        loop_count: None,
        dynamic: false,
        amplitude: false,
    });
    flex.last_mut().unwrap()
}

fn point(s: &mut Sfz, envelope: u32, number: u32) -> &mut EnvelopePoint {
    let points = &mut flex(s, envelope).points;
    points.push(EnvelopePoint {
        number,
        time: Seconds::new(0.0),
        level: Bipolar::clamped(0.0),
        shape: None,
        curve: None,
    });
    points.last_mut().unwrap()
}

fn lfo(s: &mut Sfz, number: u32) -> &mut Lfo {
    let lfos = &mut s.regions[0].lfos.assigned;
    lfos.push((number, Lfo::default()));
    &mut lfos.last_mut().unwrap().1
}

fn wave(s: &mut Sfz, number: u32, wave: u32) -> &mut SubWave {
    let waves = &mut lfo(s, number).waves;
    waves.push(SubWave {
        number: wave,
        wave: 1,
        offset: 0.0,
        ratio: 1.0,
        scale: 1.0,
    });
    waves.last_mut().unwrap()
}

macro_rules! kind {
    ($name:ident, $variant:ident, $params:ty) => {
        fn $name(s: &mut Sfz) -> &mut $params {
            match &mut s.effects[0].kind {
                EffectKind::$variant(params) => params,
                other => panic!("not {}: {other:?}", stringify!($variant)),
            }
        }
    };
}
kind!(auto_pan, AutoPan, AutoPanParams);
kind!(compressor, Compressor, CompressorParams);
kind!(delay, Delay, Box<DelayParams>);
kind!(distortion, Distortion, DistortionParams);
kind!(equalizer, Equalizer, EqualizerBand);
kind!(effect_filter, Filter, FilterSettings);
kind!(reverb, Reverb, ReverbParams);
kind!(gate, Gate, GateParams);
kind!(lofi, LoFi, LoFiParams);
kind!(phaser, Phaser, PhaserParams);
kind!(static_, Static, StaticParams);
kind!(strings, Strings, StringsParams);
kind!(convolution, Convolution, ConvolutionParams);
