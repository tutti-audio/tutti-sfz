//! The opcodes of an `<effect>` section and the bus levels.

use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::vec::Vec;

use tutti_units::{Db, Hz, Octaves, Seconds};

use crate::apply::{self, BAND_TYPES, Entry, FILTER_TYPES, set, some};
use crate::name::{self, Modifier, Skeleton};
use crate::value::Value;
use crate::*;

/// Sets a bus level. `false` where the name is none of them.
pub(crate) fn routing(routing: &mut Routing, name: &Skeleton, v: &mut Value<'_>) -> bool {
    let bus = match name.numbers.as_slice() {
        [n @ 1..=4] => Some(*n as usize - 1),
        _ => None,
    };
    match (name.text.as_str(), bus) {
        ("directtomain", _) => set(&mut routing.direct_to_main, v.percent()),
        ("fxNtomain", Some(bus)) => set(&mut routing.to_main[bus], v.percent()),
        ("fxNtomix", Some(bus)) => set(&mut routing.to_mix[bus], v.percent()),
        _ => return false,
    }
    true
}

fn bus(v: &mut Value<'_>) -> Option<Bus> {
    let number = |prefix: &[u8]| {
        v.text
            .strip_prefix(prefix)
            .and_then(|n| core::str::from_utf8(n).ok()?.parse::<u8>().ok())
    };
    if v.text == b"main" {
        Some(Bus::Main)
    } else if v.text == b"midi" {
        Some(Bus::Midi)
    } else if let Some(n @ 1..=8) = number(b"aux") {
        Some(Bus::Aux(n))
    } else if let Some(n @ 1..=4) = number(b"fx") {
        Some(Bus::Fx(n))
    } else {
        // Lists the value as malformed.
        v.keyword(&[])
    }
}

fn kind(v: &mut Value<'_>) -> Option<EffectKind> {
    Some(match v.text {
        b"apan" => EffectKind::AutoPan(AutoPanParams::default()),
        b"comp" => EffectKind::Compressor(CompressorParams::default()),
        b"delay" => EffectKind::Delay(Box::default()),
        b"disto" => EffectKind::Distortion(DistortionParams::default()),
        b"eq" => EffectKind::Equalizer(EqualizerBand::new(1)),
        b"filter" => EffectKind::Filter(FilterSettings::default()),
        b"fverb" => EffectKind::Reverb(ReverbParams::default()),
        b"gate" => EffectKind::Gate(GateParams::default()),
        b"limiter" => EffectKind::Limiter,
        b"lofi" => EffectKind::LoFi(LoFiParams::default()),
        b"mverb" => EffectKind::ModernReverb,
        b"phaser" => EffectKind::Phaser(PhaserParams::default()),
        b"static" => EffectKind::Static(StaticParams::default()),
        b"strings" => EffectKind::Strings(StringsParams::default()),
        b"tdfir" => EffectKind::Convolution(ConvolutionParams::default()),
        _ => EffectKind::Vendor(v.text()?),
    })
}

/// A setting of the effect's type. `false` where the type has no such setting.
fn setting(kind: &mut EffectKind, name: &str, v: &mut Value<'_>) -> bool {
    let part = |v: &mut Value<'_>| v.percent();
    let seconds = |v: &mut Value<'_>| v.number().map(Seconds::new);
    let hertz = |v: &mut Value<'_>| v.number().map(Hz::new);
    match kind {
        EffectKind::AutoPan(p) => match name {
            "apan_freq" => some(&mut p.rate, hertz(v)),
            "apan_depth" => some(&mut p.depth, part(v)),
            "apan_dry" => some(&mut p.dry, part(v)),
            "apan_wet" => some(&mut p.wet, part(v)),
            "apan_phase" => some(&mut p.phase, v.number()),
            "apan_waveform" => some(&mut p.waveform, v.text()),
            _ => return false,
        },
        EffectKind::Compressor(p) => match name {
            "comp_threshold" => some(&mut p.threshold, v.number().map(Db::new)),
            "comp_ratio" => some(&mut p.ratio, v.number()),
            "comp_attack" => some(&mut p.attack, seconds(v)),
            "comp_release" => some(&mut p.release, seconds(v)),
            "comp_gain" => some(&mut p.gain, v.number()),
            "comp_stlink" => some(&mut p.stereo_link, v.switch()),
            _ => return false,
        },
        EffectKind::Delay(p) => match name {
            "delay_mode" => some(&mut p.mode, v.text()),
            "delay_input" => some(&mut p.input, part(v)),
            "delay_dry" => some(&mut p.dry, part(v)),
            "delay_wet" => some(&mut p.wet, part(v)),
            "delay_feedback" => some(&mut p.feedback, part(v)),
            "delay_timel" => some(&mut p.left.time, seconds(v)),
            "delay_timec" => some(&mut p.center.time, seconds(v)),
            "delay_timer" => some(&mut p.right.time, seconds(v)),
            "delay_levell" => some(&mut p.left.level, part(v)),
            "delay_levelc" => some(&mut p.center.level, part(v)),
            "delay_levelr" => some(&mut p.right.level, part(v)),
            "delay_panl" => some(&mut p.left.pan, part(v)),
            "delay_panc" => some(&mut p.center.pan, part(v)),
            "delay_panr" => some(&mut p.right.pan, part(v)),
            "delay_time_tap" => some(&mut p.time_tap, v.text()),
            "delay_spread" => some(&mut p.spread, part(v)),
            "delay_damplo" => some(&mut p.damp_low, part(v)),
            "delay_damphi" => some(&mut p.damp_high, part(v)),
            "delay_filter" => some(&mut p.filter, v.text()),
            "delay_cutoff" => some(&mut p.cutoff, hertz(v)),
            "delay_resonance" => some(&mut p.resonance, v.number()),
            "delay_lfofreq" => some(&mut p.lfo_rate, hertz(v)),
            "delay_moddepth" => some(&mut p.mod_depth, part(v)),
            _ => return false,
        },
        EffectKind::Distortion(p) => match name {
            "disto_depth" => some(&mut p.depth, part(v)),
            "disto_tone" => some(&mut p.tone, part(v)),
            "disto_stages" => some(&mut p.stages, v.count()),
            "disto_dry" => some(&mut p.dry, part(v)),
            "disto_wet" => some(&mut p.wet, part(v)),
            _ => return false,
        },
        EffectKind::Equalizer(band) => match name {
            "eq_type" => set(&mut band.kind, v.keyword(&BAND_TYPES)),
            "eq_freq" => set(&mut band.frequency, hertz(v)),
            "eq_bw" => set(&mut band.bandwidth, v.number().map(Octaves::new)),
            "eq_gain" => set(&mut band.gain, v.number().map(Db::new)),
            _ => return false,
        },
        EffectKind::Filter(filter) => match name {
            "filter_type" => set(&mut filter.kind, v.keyword(&FILTER_TYPES)),
            "filter_cutoff" => some(&mut filter.cutoff, hertz(v)),
            "filter_resonance" => set(&mut filter.resonance, v.number().map(Db::new)),
            _ => return false,
        },
        EffectKind::Reverb(p) => match name {
            "reverb_type" => some(&mut p.preset, v.text()),
            "reverb_size" => some(&mut p.size, part(v)),
            "reverb_damp" => some(&mut p.damp, part(v)),
            "reverb_tone" => some(&mut p.tone, part(v)),
            "reverb_predelay" => some(&mut p.predelay, seconds(v)),
            "reverb_input" => some(&mut p.input, part(v)),
            "reverb_dry" => some(&mut p.dry, part(v)),
            "reverb_wet" => some(&mut p.wet, part(v)),
            _ => return false,
        },
        EffectKind::Gate(p) => match name {
            "gate_threshold" => some(&mut p.threshold, v.number().map(Db::new)),
            "gate_attack" => some(&mut p.attack, seconds(v)),
            "gate_release" => some(&mut p.release, seconds(v)),
            "gate_stlink" => some(&mut p.stereo_link, v.switch()),
            _ => return false,
        },
        EffectKind::LoFi(p) => match name {
            "bitred" => some(&mut p.bit_reduction, v.number()),
            "decim" => some(&mut p.decimation, v.number()),
            _ => return false,
        },
        EffectKind::Phaser(p) => match name {
            "phaser_freq" => some(&mut p.rate, hertz(v)),
            "phaser_depth" => some(&mut p.depth, part(v)),
            "phaser_feedback" => some(&mut p.feedback, part(v)),
            "phaser_stages" => some(&mut p.stages, v.count()),
            "phaser_waveform" => some(&mut p.waveform, v.text()),
            "phaser_wet" => some(&mut p.wet, part(v)),
            _ => return false,
        },
        EffectKind::Static(p) => match name {
            "static_level" => some(&mut p.level, part(v)),
            "static_tone" => some(&mut p.tone, part(v)),
            "static_filter" => some(&mut p.filter, v.text()),
            "static_stereo" => some(&mut p.stereo, v.text()),
            "static_cyclic_level" => some(&mut p.cyclic_level, part(v)),
            "static_cyclic_time" => some(&mut p.cyclic_time, seconds(v)),
            "static_random_level" => some(&mut p.random_level, part(v)),
            "static_random_mintime" => some(&mut p.random_min, seconds(v)),
            "static_random_maxtime" => some(&mut p.random_max, seconds(v)),
            _ => return false,
        },
        EffectKind::Strings(p) => match name {
            "strings_number" => some(&mut p.number, v.count()),
            _ => return false,
        },
        EffectKind::Convolution(p) => match name {
            "tdfir_impulse" => some(&mut p.impulse, v.text()),
            "tdfir_gain" => some(&mut p.gain, v.number()),
            "tdfir_dry" => some(&mut p.dry, part(v)),
            "tdfir_wet" => some(&mut p.wet, part(v)),
            _ => return false,
        },
        _ => return false,
    }
    true
}

/// The controller modulations of an effect's parameters.
fn modulation(effect: &mut Effect, name: &Skeleton, v: &mut Value<'_>) -> bool {
    let Some((stem, numbers, modifier, Some(controller))) = name::modifier(name) else {
        return false;
    };
    let Some(parameter) = EffectParameter::from_name(stem) else {
        return false;
    };
    if !numbers.is_empty() {
        return false;
    }
    let number = SourceNumber::new(u16::try_from(controller).unwrap_or(u16::MAX));
    let source = Source::Controller(number);
    let at = effect.modulations.iter().position(|m| {
        m.source == source && matches!(m.amount, Amount::Effect(a, _) if a == parameter)
    });
    let at = at.unwrap_or_else(|| {
        effect.modulations.push(Modulation {
            source,
            amount: Amount::Effect(parameter, 0.0),
            curve: None,
            smooth: Seconds::new(0.0),
            step: None,
            combine: Combine::Add,
            depth: Vec::new(),
        });
        effect.modulations.len() - 1
    });
    let entry = &mut effect.modulations[at];
    match modifier {
        Modifier::Curve => some(&mut entry.curve, apply::curve_index(v)),
        Modifier::Smooth => set(
            &mut entry.smooth,
            v.number().map(|ms| Seconds::new(ms.max(0.0) / 1000.0)),
        ),
        Modifier::Step => some(&mut entry.step, v.number()),
        _ => set(
            &mut entry.amount,
            v.number().map(|x| Amount::Effect(parameter, x)),
        ),
    }
    true
}

/// One `<effect>` section, with the bus levels it states.
pub(crate) fn effect(
    entries: &[Entry],
    levels: &mut Routing,
    ignored: &mut BTreeSet<Ignored>,
) -> Effect {
    let mut effect = Effect::default();
    // The settings depend on the type, wherever in the section it is stated.
    for pass in 0..2 {
        for entry in entries {
            let Some(skeleton) = Skeleton::new(&entry.name) else {
                if pass == 1 {
                    let name = Text::from(entry.name.as_slice());
                    ignored.insert(Ignored::UnknownOpcode(entry.at, name));
                }
                continue;
            };
            if (skeleton.text == "type") != (pass == 0) {
                continue;
            }
            let mut v = Value {
                name: &entry.name,
                text: &entry.value,
                at: entry.at,
                skeleton: &skeleton.text,
                ignored,
            };
            let known = match skeleton.text.as_str() {
                "type" => {
                    set(&mut effect.kind, kind(&mut v));
                    true
                }
                "bus" => {
                    set(&mut effect.bus, bus(&mut v));
                    true
                }
                "dsp_order" => {
                    some(&mut effect.dsp_order, v.bounded(0, 14).map(|x| x as u16));
                    true
                }
                "param_offset" => {
                    some(
                        &mut effect.param_offset,
                        v.bounded(0, i64::from(u16::MAX))
                            .map(|x| SourceNumber::new(x as u16)),
                    );
                    true
                }
                "internal" => {
                    some(&mut effect.internal, v.switch());
                    true
                }
                "vendor_specific" => {
                    some(&mut effect.vendor_specific, v.text());
                    true
                }
                name => {
                    routing(levels, &skeleton, &mut v)
                        || setting(&mut effect.kind, name, &mut v)
                        || modulation(&mut effect, &skeleton, &mut v)
                }
            };
            if !known {
                let name = v.name();
                v.ignored.insert(Ignored::MisplacedOpcode(entry.at, name));
            }
        }
    }
    effect
}
