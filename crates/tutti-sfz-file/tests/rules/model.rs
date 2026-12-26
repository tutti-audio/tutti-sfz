//! The model: inheritance, offsets, defaults, modulations, curves, effects and metadata.

use tutti_midi1::channel_voice::NoteNumber;
use tutti_sfz_file::{
    Amount, Bus, Combine, CurveIndex, DepthSource, EffectKind, EffectParameter, End, EnvelopeId,
    FilterSlot, FilterType, FrequencyDepth, Generator, Keycenter, LegatoPriority, LfoField,
    LoopMode, OffMode, PolyphonyScope, Region, SampleRef, Source, SourceNumber, Text, TriggerKind,
};
use tutti_units::{Bpm, Cents, Hz, Samples, Seconds, Semitones};

use super::read;

fn note(n: u8) -> NoteNumber {
    NoteNumber::new(n).unwrap()
}

fn keys(region: &Region) -> (u8, u8) {
    let keys = region.keys.clone().unwrap();
    (keys.start().get(), keys.end().get())
}

/// Each level replaces what the one above it states, and a header drops the levels below it.
///
/// Spec: sfz/header/global, sfz/header/master, sfz/header/group, text/inheritance#order,
/// text/inheritance#reset
#[test]
fn region_over_group_over_master_over_global() {
    let sfz = read(
        "<global> volume=-1 pan=1 tune=1 offset=1\n\
         <master> volume=-2 pan=2 tune=2\n\
         <group> volume=-3 pan=3\n\
         <region> sample=a.wav volume=-4\n\
         <master> pan=5 <region> sample=b.wav\n\
         <global> <region> sample=c.wav",
    );
    let read = |i: usize| {
        let r = &sfz.regions()[i];
        (
            r.amplifier.volume.get(),
            r.amplifier.pan.get(),
            r.pitch.tune.get(),
            r.playback.offset.get(),
        )
    };
    assert_eq!(read(0), (-4.0, 0.03, 2.0, 1));
    assert_eq!(read(1), (-1.0, 0.05, 1.0, 1));
    assert_eq!(read(2), (0.0, 0.0, 0.0, 0));
    assert_ne!(sfz.regions()[0].headers, sfz.regions()[1].headers);
}

/// `key` expands where it stands, and a note may be named.
///
/// Spec: text/key#expansion, text/syntax#notes
#[test]
fn key_expands_where_it_stands() {
    let sfz = read(
        "<region> sample=a key=72 lokey=70\n<region> sample=a lokey=70 key=72\n\
         <region> sample=a lokey=c-1 hikey=G9 pitch_keycenter=db4",
    );
    let [first, second, third] = sfz.regions() else {
        panic!();
    };
    assert_eq!(keys(first), (70, 72));
    assert_eq!(first.pitch.keycenter, Keycenter::Note(note(72)));
    assert_eq!(keys(second), (72, 72));
    assert_eq!(keys(third), (0, 127));
    assert_eq!(third.pitch.keycenter, Keycenter::Note(note(61)));
}

/// With `octave_offset=-1` the file's `c4` answers the note 48, as a region's key and as a key
/// switch; a key left at its default does not move; the switch offsets move switches further.
///
/// Spec: text/offsets#keys, text/offsets#switches, text/offsets#defaults
#[test]
fn an_octave_offset_moves_the_keys() {
    let sfz = read(
        "<control> octave_offset=-1\n<region> sample=a lokey=c4 sw_last=c4 sw_lokey=36\n\
         <control> note_offset=1 sw_octave_offset=1\n<region> sample=a key=60 sw_last=60",
    );
    let [first, second] = sfz.regions() else {
        panic!();
    };
    assert_eq!(keys(first), (48, 127));
    assert_eq!(first.pitch.keycenter, Keycenter::Note(note(60)));
    assert_eq!(first.conditions.switches.last, Some(note(48)..=note(48)));
    assert_eq!(first.conditions.switches.low, Some(note(24)));
    assert_eq!(keys(second), (49, 49));
    assert_eq!(second.conditions.switches.last, Some(note(61)..=note(61)));
}

/// `default_path` is a textual prefix that holds until the next `<control>`; a generator takes
/// none.
///
/// Spec: text/default_path#reset, text/default_path#prefix
#[test]
fn a_control_header_resets_default_path() {
    let sfz = read(
        "<control> default_path=kit\\a_ <region> sample=k.wav <region> sample=*sine\n\
         <control> set_cc1=1 <region> sample=k.wav",
    );
    let sources: Vec<_> = sfz.regions().iter().map(|r| r.source.clone()).collect();
    assert_eq!(
        sources,
        [
            SampleRef::File(Text::from("kit/a_k.wav")),
            SampleRef::Generator(Generator::Sine),
            SampleRef::File(Text::from("k.wav")),
        ]
    );
}

/// What a region states nothing about has the specification's default.
///
/// Spec: text/defaults#region
#[test]
fn an_unstated_setting_has_its_default() {
    let sfz = read("<region> sample=a");
    let r = &sfz.regions()[0];
    assert_eq!(keys(r), (0, 127));
    assert_eq!(r.velocities.0.start().get(), 1);
    assert_eq!(r.envelopes.amplitude.release.get(), 0.001);
    assert_eq!(r.envelopes.amplitude.sustain.get(), 1.0);
    assert_eq!(r.envelopes.pitch.sustain.get(), 0.0);
    assert_eq!(r.envelopes.filter.sustain.get(), 0.0);
    assert_eq!(r.amplifier.width.amount.get(), 1.0);
    assert_eq!(r.lifecycle.off_mode, tutti_sfz_file::OffMode::Fast);
    assert_eq!(r.conditions.switches.low, None);
    assert_eq!(r.filters, [None, None]);
}

/// The second filter and the second resonance are targets of their own.
///
/// Spec: text/filters#second
#[test]
fn cutoff2_is_not_cutoff() {
    let sfz = read("<region> sample=a cutoff=100 cutoff2=200 resonance2=3 fil2_type=hpf_1p");
    let [first, second] = &sfz.regions()[0].filters;
    let (first, second) = (first.as_ref().unwrap(), second.as_ref().unwrap());
    assert_eq!(
        (first.cutoff, second.cutoff),
        (Some(Hz::new(100.0)), Some(Hz::new(200.0)))
    );
    assert_eq!((first.resonance.get(), second.resonance.get()), (0.0, 3.0));
    assert_eq!(
        (first.kind, second.kind),
        (FilterType::Lpf2p, FilterType::Hpf1p)
    );
}

/// Every modulation is one entry per source and target: its depth, curve, smoothing and step
/// join on it, `amplitude` multiplies and `_mod` overrides, and a frequency's unit follows its
/// `mode`.
///
/// Spec: text/modulation#entries, text/modulation#combine, text/modulation#modes,
/// text/values/modifiers#curvecc, text/values/modifiers#smoothcc, text/values/modifiers#stepcc,
/// text/values/fil_mode#cents, text/values/fil_mode#hz
#[test]
fn modulations_join_by_source_and_target() {
    let sfz = read(
        "<region> sample=a cutoff_curvecc1=4 cutoff_oncc1=100 cutoff_smoothcc1=20\n\
         cutoff_stepcc1=5 amplitude_oncc7=50 cutoff2_oncc1=9 fil2_mode=hz pan_oncc3=1\n\
         pan_mod=mult pan_random=50 ampeg_vel2release=2",
    );
    let m = &sfz.regions()[0].modulations;
    let find = |source, pick: fn(&Amount) -> bool| {
        m.iter()
            .find(|m| m.source == source && pick(&m.amount))
            .unwrap()
    };
    let cc = |n| Source::Controller(SourceNumber::new(n));
    let cutoff = find(cc(1), |a| matches!(a, Amount::Cutoff(FilterSlot::First, _)));
    assert_eq!(
        cutoff.amount,
        Amount::Cutoff(FilterSlot::First, FrequencyDepth::Cents(Cents::new(100.0)))
    );
    assert_eq!(cutoff.curve, CurveIndex::new(4));
    assert_eq!((cutoff.smooth.get(), cutoff.step), (0.02, Some(5.0)));
    assert_eq!(cutoff.combine, Combine::Add);
    let second = find(cc(1), |a| {
        matches!(a, Amount::Cutoff(FilterSlot::Second, _))
    });
    assert_eq!(
        second.amount,
        Amount::Cutoff(FilterSlot::Second, FrequencyDepth::Hertz(Hz::new(9.0)))
    );
    assert_eq!(find(cc(7), |_| true).combine, Combine::Multiply);
    assert_eq!(find(cc(3), |_| true).combine, Combine::Multiply);
    assert_eq!(find(Source::Random, |_| true).combine, Combine::Multiply);
    assert!(matches!(
        find(Source::Velocity, |_| true).amount,
        Amount::Envelope(EnvelopeId::Amplitude, _)
    ));
    assert_eq!(m.len(), 6);
}

/// A controller on an envelope's or LFO's depth moves that entry alone.
///
/// Spec: text/modulation#depth
#[test]
fn a_controller_on_an_envelope_depth_moves_only_that_target() {
    let sfz = read(
        "<region> sample=a eg1_pan=50 eg1_pitch=100 eg1_pan_oncc20=10 eg1_pan_curvecc20=2\n\
         lfo2_volume_oncc21=3 pitcheg_depth=10 pitcheg_vel2depth=4",
    );
    let m = &sfz.regions()[0].modulations;
    assert_eq!(m.len(), 4, "{m:?}");
    let pan = &m[0];
    assert_eq!(pan.source, Source::Envelope(EnvelopeId::Flex(1)));
    let [depth] = pan.depth.as_slice() else {
        panic!("{:?}", pan.depth);
    };
    assert_eq!(depth.source, DepthSource::Controller(SourceNumber::new(20)));
    assert_eq!(depth.curve, CurveIndex::new(2));
    assert!(m[1].depth.is_empty());
    // A controller with no plain depth moves a depth of nothing.
    assert!(matches!(m[2].amount, Amount::Volume(db) if db.get() == 0.0));
    assert_eq!(m[3].depth[0].source, DepthSource::Velocity);
    assert!(sfz.ignored().is_empty(), "{:?}", sfz.ignored());
}

/// A `varNN` sums or multiplies its controllers and moves its targets.
///
/// Spec: text/modulation#variables
#[test]
fn a_variable_has_its_controllers_and_targets() {
    let sfz =
        read("<region> sample=a var01_mod=mult var01_oncc20=0.5 var01_curvecc20=1 var01_pitch=100");
    let r = &sfz.regions()[0];
    let [variable] = r.variables.as_slice() else {
        panic!();
    };
    assert_eq!((variable.number, variable.combine), (1, Combine::Multiply));
    assert_eq!(variable.sources[0].amount.get(), 0.5);
    assert_eq!(variable.sources[0].curve, CurveIndex::new(1));
    assert_eq!(r.modulations[0].source, Source::Variable(1));
}

/// A curve is a line through its points, with `v000=0` and `v127=1` where unstated, and one with
/// no index takes the next free one from 7.
///
/// Spec: sfz/header/curve, text/curve#points, text/curve#index
#[test]
fn a_curve_is_a_line_through_its_points() {
    let sfz = read("<curve> curve_index=7 v063=1 <curve> v000=1 <curve> curve_index=3");
    let curve = |n| sfz.curve(CurveIndex::new(n).unwrap()).unwrap();
    assert_eq!(curve(7).value(0), 0.0);
    assert_eq!(curve(7).value(21), 1.0 / 3.0);
    assert_eq!(curve(7).value(127), 1.0);
    assert_eq!(curve(8).value(0), 1.0);
    // A built-in index cannot be written: the section is dropped and listed.
    assert_eq!(sfz.ignored().len(), 1);
    assert!(sfz.curve(CurveIndex::new(3).unwrap()).is_none());
}

/// Each `<effect>` is read into its type, bus, order and typed settings, wherever `type` stands,
/// with its controllers and the bus levels.
///
/// Spec: sfz/header/effect, sfz/header/midi, text/effect#type, text/effect#routing
#[test]
fn each_effect_section_parses_into_its_declaration() {
    let sfz = read(
        "<effect> delay_wet=50 bus=fx2 dsp_order=3 type=delay delay_timel=0.5\n\
         delay_wet_oncc1=20 comp_ratio=2 fx2tomain=25 fx2tomix=50\n\
         <effect> type=com.mda.Leslie\n\
         <midi> foo=1\n\
         <control> directtomain=75\n\
         <region> sample=a effect2=30",
    );
    let [delay, outside] = sfz.effects() else {
        panic!();
    };
    assert_eq!((delay.bus, delay.dsp_order), (Bus::Fx(2), Some(3)));
    let EffectKind::Delay(params) = &delay.kind else {
        panic!("{:?}", delay.kind);
    };
    assert_eq!(params.wet.unwrap().get(), 0.5);
    assert_eq!(params.left.time.unwrap().get(), 0.5);
    assert_eq!(delay.modulations.len(), 1);
    assert_eq!(
        outside.kind,
        EffectKind::Vendor(Text::from("com.mda.Leslie"))
    );
    assert_eq!(sfz.routing().to_main[1].get(), 0.25);
    assert_eq!(sfz.routing().to_mix[1].get(), 0.5);
    assert_eq!(sfz.routing().direct_to_main.get(), 0.75);
    assert_eq!(sfz.regions()[0].sends[1].get(), 0.3);
    assert_eq!(sfz.midi_processors().len(), 1);
    // `comp_ratio` is no setting of a delay.
    assert_eq!(sfz.ignored().len(), 1, "{:?}", sfz.ignored());
}

/// A polyphony limit keeps what it covers: a header's regions together, a `group` number, or one
/// region.
///
/// Spec: text/polyphony#scope, text/values/polyphony#legato_high,
/// text/values/polyphony#legato_last, text/values/polyphony#legato_low
#[test]
fn a_polyphony_limit_keeps_its_scope() {
    let sfz = read(
        "<global> polyphony=8\n<group> polyphony=2 <region> sample=a <region> sample=a\n\
         <group> group=5 polyphony=legato_high <region> sample=a\n\
         <group> <region> sample=a note_polyphony=1\n\
         <region> sample=a polyphony=legato_last <region> sample=a polyphony=legato_low",
    );
    let limits = sfz.polyphony_limits();
    let scopes: Vec<_> = limits.iter().map(|l| l.scope).collect();
    assert!(
        matches!(
            scopes.as_slice(),
            [
                PolyphonyScope::Header(_),
                PolyphonyScope::Header(_),
                PolyphonyScope::Group(5),
                PolyphonyScope::Region(_),
                PolyphonyScope::Region(_),
                PolyphonyScope::Region(_),
            ]
        ),
        "{scopes:?}"
    );
    let legato: Vec<_> = limits.iter().filter_map(|l| l.legato).collect();
    assert_eq!(
        legato,
        [
            LegatoPriority::High,
            LegatoPriority::Last,
            LegatoPriority::Low
        ]
    );
    assert_eq!((limits[0].voices, limits[1].voices), (Some(8), Some(2)));
}

/// Labels and hints are kept for the app and change no region; `script` is the instrument's.
///
/// Spec: text/metadata#labels, text/metadata#script
#[test]
fn metadata_is_read_apart_from_the_regions() {
    let text = "<global> script=ui.ksp global_label=Kit\n\
                <control> label_cc1=Mod label_key36=Kick image=k.png set_hdcc2=0.25 set_cc2=127 set_cc3=64\n\
                <region> sample=a region_label=Snare sw_label=Soft";
    let sfz = read(text);
    let plain = read("<region> sample=a");
    assert_eq!(sfz.script(), Some(&Text::from("ui.ksp")));
    assert_eq!(sfz.metadata().controllers[&1], Text::from("Mod"));
    assert_eq!(sfz.metadata().keys[&36], Text::from("Kick"));
    let index = *sfz.metadata().regions.keys().next().unwrap();
    assert_eq!(usize::from(index), 0);
    assert_eq!(sfz[index], sfz.regions()[0]);
    assert_eq!(sfz.metadata().regions[&index], Text::from("Snare"));
    assert_eq!(sfz.metadata().switches[&index], Text::from("Soft"));
    let header = sfz.regions()[0].headers.global.unwrap();
    assert_eq!(sfz.metadata().headers[&header], Text::from("Kit"));
    // The later of `set_hdcc2` and `set_cc2` holds, one for each controller.
    let controllers = &sfz.control().controllers;
    assert_eq!(controllers.len(), 2);
    assert_eq!(controllers[0].value.get(), 1.0);
    assert!((controllers[1].value.get() - 64.0 / 127.0).abs() < 1e-12);
    let mut region = sfz.regions()[0].clone();
    region.headers = plain.regions()[0].headers;
    assert_eq!(region, plain.regions()[0]);
}

/// The values a page defines and the list does not.
///
/// Spec: text/values/pitch_keycenter#sample, text/values/sample#saw, text/values/sample#square,
/// text/values/sample#triangle, text/values/sample#tri, text/values/sample#noise,
/// text/values/sample#silence, text/values/lfoN_wave#numbers, text/values/eqN_mode#cents,
/// text/values/eqN_mode#hz
#[test]
fn values_the_pages_add_are_read() {
    let sfz = read("<region> sample=a pitch_keycenter=sample");
    assert_eq!(sfz.regions()[0].pitch.keycenter, Keycenter::Sample);
    for (name, generator) in [
        ("saw", Generator::Saw),
        ("square", Generator::Square),
        ("triangle", Generator::Triangle),
        ("tri", Generator::Triangle),
        ("noise", Generator::Noise),
        ("silence", Generator::Silence),
    ] {
        let sfz = read(&format!("<region> sample=*{name}"));
        assert_eq!(sfz.regions()[0].source, SampleRef::Generator(generator));
    }
    for wave in [-1, 8, 9, 10, 11, 12, 13] {
        let sfz = read(&format!("<region> sample=a lfo1_wave={wave}"));
        assert_eq!(sfz.regions()[0].lfos.assigned[0].1.waves[0].wave, wave);
        assert!(sfz.ignored().is_empty(), "{:?}", sfz.ignored());
    }
    for (mode, expected) in [
        ("cents", FrequencyDepth::Cents(Cents::new(2.0))),
        ("hz", FrequencyDepth::Hertz(Hz::new(2.0))),
    ] {
        let sfz = read(&format!(
            "<region> sample=a eq1_mode={mode} eq1_freq_oncc1=2"
        ));
        assert_eq!(
            sfz.regions()[0].modulations[0].amount,
            Amount::BandFrequency(1, expected)
        );
    }
}

/// Each value lands in its own field, in the unit of the field: milliseconds as seconds,
/// percentages as parts of one, and controller values of 127 as parts of one.
///
/// Spec: text/values#units
#[test]
fn a_value_lands_in_its_field_in_its_unit() {
    let sfz = read(
        "<region> sample=a lovel=10 hivel=20 lochan=2 hichan=3 lobend=-100 hibend=100 lobpm=90 hibpm=120\n\
         locc7=0 hicc7=127 trigger=release group=2 off_by=3 off_mode=time off_time=0.5 output=2\n\
         delay=0.25 offset=100 end=200 loop_start=10 loop_end=20 loop_mode=loop_sustain count=2\n\
         transpose=-12 tune=50 bend_up=1200 pitch_keytrack=0\n\
         volume=-6 amplitude=50 pan=-100 width=-50 amp_veltrack=25 rt_decay=3\n\
         xfin_lovel=1 xfin_hivel=64 ampeg_attack=2 ampeg_sustain=50 amplfo_freq=4 effect1=10",
    );
    assert!(sfz.ignored().is_empty(), "{:?}", sfz.ignored());
    let r = &sfz.regions()[0];
    assert_eq!(
        (r.velocities.0.start().get(), r.velocities.0.end().get()),
        (10, 20)
    );
    assert_eq!(r.conditions.channels, 2..=3);
    assert_eq!(r.conditions.bend, -100..=100);
    assert_eq!(r.conditions.tempo_at_least.map(Bpm::get), Some(90.0));
    assert_eq!(r.conditions.tempo_below.map(Bpm::get), Some(120.0));
    let range = &r.conditions.controllers[0];
    assert_eq!(
        (range.range.start().get(), range.range.end().get()),
        (0.0, 1.0)
    );
    assert_eq!(r.trigger.kind, TriggerKind::Release);
    assert_eq!(
        (r.lifecycle.group, r.lifecycle.off_by, r.lifecycle.output),
        (2, 3, 2)
    );
    assert_eq!(r.lifecycle.off_mode, OffMode::Time);
    assert_eq!(r.lifecycle.off_time.get(), 0.5);
    let p = &r.playback;
    assert_eq!(
        (p.delay.get(), p.offset.get(), p.count),
        (0.25, 100, Some(2))
    );
    assert_eq!(p.end, Some(End::Frame(Samples::new(200))));
    assert_eq!(p.loop_start.map(Samples::get), Some(10));
    assert_eq!(p.loop_end.map(Samples::get), Some(20));
    assert_eq!(p.loop_mode, Some(LoopMode::Sustain));
    assert_eq!(r.pitch.transpose.get(), -12.0);
    assert_eq!((r.pitch.tune.get(), r.pitch.bend_up.get()), (50.0, 1200.0));
    assert_eq!(r.pitch.keytrack.get(), 0.0);
    let a = &r.amplifier;
    assert_eq!(
        (a.volume.get(), a.amplitude.get(), a.pan.get()),
        (-6.0, 0.5, -1.0)
    );
    assert_eq!((a.width.amount.get(), a.width.swapped), (0.5, true));
    assert_eq!((a.veltrack.get(), a.release_decay.get()), (0.25, 3.0));
    assert_eq!(a.crossfades.velocity_in.end.get(), 64);
    assert_eq!(r.envelopes.amplitude.attack.get(), 2.0);
    assert_eq!(r.envelopes.amplitude.sustain.get(), 0.5);
    assert_eq!(r.lfos.amplitude.frequency.get(), 4.0);
    assert_eq!(r.sends[0].get(), 0.1);
}

/// `eq1_bw=2.5` is a band two and a half octaves wide, 30 semitones, as `eq_bw` is for an
/// equalizer effect and `eq1_bw_oncc3` for the width a controller adds.
#[test]
fn a_band_width_is_in_octaves() {
    let sfz = read("<region> sample=a eq1_bw=2.5 eq1_bw_oncc3=0.5\n<effect> type=eq eq_bw=1.5");
    let region = &sfz.regions()[0];
    let width = region.equalizer[0].bandwidth;
    assert_eq!(width.to_semitones(), Semitones::new(30.0));
    let Amount::BandWidth(1, added) = region.modulations[0].amount else {
        panic!("{:?}", region.modulations[0].amount);
    };
    assert_eq!(added.to_semitones(), Semitones::new(6.0));
    let EffectKind::Equalizer(band) = &sfz.effects()[0].kind else {
        panic!("{:?}", sfz.effects()[0].kind);
    };
    assert_eq!(band.bandwidth.to_semitones(), Semitones::new(18.0));
}

/// `lfoN_smooth` is in milliseconds, as `smoothccN` is (the site and sfizz give that in
/// milliseconds; neither gives `lfoN_smooth` a unit of its own).
///
/// Spec: sfz/opcode/lfoN_smooth, sfz/opcode/lfoN_smooth_onccX
#[test]
fn an_lfo_smoothing_is_in_milliseconds() {
    let sfz = read("<region> sample=a lfo1_smooth=25 lfo1_smooth_oncc1=40 lfo1_smooth_stepcc1=8");
    let region = &sfz.regions()[0];
    assert_eq!(region.lfos.assigned[0].1.smooth, Seconds::new(0.025));
    let moved = region
        .modulations
        .iter()
        .find(|m| matches!(m.amount, Amount::Lfo(_, LfoField::Smooth(_))))
        .unwrap();
    assert!(matches!(
        moved.amount,
        Amount::Lfo(_, LfoField::Smooth(s)) if s == Seconds::new(0.04)
    ));
    assert_eq!(moved.step, Some(0.008));
}

/// [`EffectParameter::setting`] and [`EffectParameter::unit`] agree for every parameter a type
/// has a setting of: a text's value is that many units.
///
/// Spec: sfz-synth/header/effect#onccN
#[test]
fn every_setting_is_its_value_in_the_parameters_unit() {
    use EffectParameter as P;
    let cases = [
        (P::AutoPanDepth, "apan", "apan_depth", 50.0),
        (P::AutoPanDry, "apan", "apan_dry", 50.0),
        (P::AutoPanRate, "apan", "apan_freq", 50.0),
        (P::AutoPanPhase, "apan", "apan_phase", 50.0),
        (P::AutoPanWet, "apan", "apan_wet", 50.0),
        (P::BitReduction, "lofi", "bitred", 50.0),
        (P::Decimation, "lofi", "decim", 50.0),
        (P::DelayCutoff, "delay", "delay_cutoff", 50.0),
        (P::DelayDampHigh, "delay", "delay_damphi", 50.0),
        (P::DelayDampLow, "delay", "delay_damplo", 50.0),
        (P::DelayDry, "delay", "delay_dry", 50.0),
        (P::DelayFeedback, "delay", "delay_feedback", 50.0),
        (P::DelayInput, "delay", "delay_input", 50.0),
        (P::DelayLfoRate, "delay", "delay_lfofreq", 50.0),
        (P::DelayModDepth, "delay", "delay_moddepth", 50.0),
        (P::DelayLevelCenter, "delay", "delay_levelc", 50.0),
        (P::DelayLevelLeft, "delay", "delay_levell", 50.0),
        (P::DelayLevelRight, "delay", "delay_levelr", 50.0),
        (P::DelayPanCenter, "delay", "delay_panc", 50.0),
        (P::DelayPanLeft, "delay", "delay_panl", 50.0),
        (P::DelayPanRight, "delay", "delay_panr", 50.0),
        (P::DelayResonance, "delay", "delay_resonance", 50.0),
        (P::DelaySpread, "delay", "delay_spread", 50.0),
        (P::DelayTimeCenter, "delay", "delay_timec", 50.0),
        (P::DelayTimeLeft, "delay", "delay_timel", 50.0),
        (P::DelayTimeRight, "delay", "delay_timer", 50.0),
        (P::DelayWet, "delay", "delay_wet", 50.0),
        (P::DistortionDepth, "disto", "disto_depth", 50.0),
        (P::DistortionDry, "disto", "disto_dry", 50.0),
        (P::DistortionTone, "disto", "disto_tone", 50.0),
        (P::DistortionWet, "disto", "disto_wet", 50.0),
        (P::BandWidth, "eq", "eq_bw", 2.0),
        (P::BandFrequency, "eq", "eq_freq", 50.0),
        (P::BandGain, "eq", "eq_gain", 12.0),
        (P::FilterCutoff, "filter", "filter_cutoff", 50.0),
        (P::FilterResonance, "filter", "filter_resonance", 12.0),
        (P::PhaserDepth, "phaser", "phaser_depth", 50.0),
        (P::PhaserFeedback, "phaser", "phaser_feedback", 50.0),
        (P::PhaserRate, "phaser", "phaser_freq", 50.0),
        (P::PhaserWet, "phaser", "phaser_wet", 50.0),
        (P::ReverbDamp, "fverb", "reverb_damp", 50.0),
        (P::ReverbDry, "fverb", "reverb_dry", 50.0),
        (P::ReverbInput, "fverb", "reverb_input", 50.0),
        (P::ReverbPredelay, "fverb", "reverb_predelay", 50.0),
        (P::ReverbSize, "fverb", "reverb_size", 50.0),
        (P::ReverbTone, "fverb", "reverb_tone", 50.0),
        (P::ReverbWet, "fverb", "reverb_wet", 50.0),
        (P::StaticLevel, "static", "static_level", 50.0),
        (P::ConvolutionDry, "tdfir", "tdfir_dry", 50.0),
        (P::ConvolutionWet, "tdfir", "tdfir_wet", 50.0),
    ];
    for (parameter, kind, opcode, value) in cases {
        let sfz = read(&format!("<effect> type={kind} {opcode}={value}"));
        let setting = parameter.setting(&sfz.effects()[0].kind);
        let wanted = value * parameter.unit();
        assert!(
            setting.is_some_and(|setting| (setting - wanted).abs() < 1e-12),
            "{opcode}: {setting:?} for {wanted}"
        );
    }
}

/// `hint_ram_based=1` asks for a region's sample to be in memory whole, and is the one hint read:
/// it is inherited as any opcode, and no other hint is.
#[test]
fn the_ram_based_hint_is_read() {
    let sfz = read(
        "<group> hint_ram_based=1 <region> sample=a <group> <region> sample=b \
         <region> sample=c hint_ram_based=0",
    );
    let ram: Vec<bool> = sfz.regions().iter().map(|r| r.playback.ram_based).collect();
    assert_eq!(ram, [true, false, false]);
    assert!(sfz.ignored().is_empty(), "{:?}", sfz.ignored());
}
