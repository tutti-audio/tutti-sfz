# tutti-sfz

[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](https://github.com/tutti-audio/tutti-sfz/blob/main/Cargo.toml)

Play SFZ sampled instruments: pianos, drum kits and other sounds made of recordings.

- Picks the recordings for each key, by velocity, pedals, key switches and round robins.
- Plays them with their loops, envelopes, filters and modulation.
- Plays WAV, AIFF, FLAC, Ogg Vorbis and MP3 files, each behind its own feature.
- Streams instruments too large for memory.
- Safe to run in a real-time audio callback.

## Example

```toml
[dependencies]
tutti-sfz = { git = "https://github.com/tutti-audio/tutti-sfz" }
tutti-sfz-file = { git = "https://github.com/tutti-audio/tutti-sfz" }
tutti-midi1 = { git = "https://github.com/tutti-audio/tutti-midi-spec", rev = "d361eac8f261bba60dfaf7f31cbbe60b7934d824" }
tutti-units = { git = "https://github.com/tutti-audio/tutti-units", rev = "3c1b1b05e59207b4966eac702d26c956ed9b8d39" }
```

Each `rev` must be the one in this repository's [`Cargo.toml`](https://github.com/tutti-audio/tutti-sfz/blob/main/Cargo.toml), or Cargo builds two copies of a crate whose types do not match.

Three lines of SFZ, a key pressed, and one second of its note. The instrument uses tones the crate makes, so the example needs no sound files:

```rust
use tutti_midi1::control_change::ControllerNumber;
use tutti_midi1::{MidiChannel, U7};
use tutti_sfz::{ChannelInputs, NoteRecord, Transport, World};
use tutti_units::{Bipolar, Normalized, Seconds};

// What the caller keeps for each MIDI channel. Here every channel is the same.
struct Channel {
    controllers: [Normalized; 128],
}

impl ChannelInputs for Channel {
    fn controller(&self, number: ControllerNumber) -> Normalized {
        self.controllers[usize::from(number.get())]
    }
    fn pitch_wheel(&self) -> Bipolar {
        Bipolar::clamped(0.0)
    }
    fn channel_pressure(&self) -> U7 {
        U7::new(0).unwrap()
    }
    fn program(&self) -> U7 {
        U7::new(0).unwrap()
    }
}

// What surrounds the instrument: the channels, the time and the song.
struct Host(Channel);

impl World for Host {
    type Channel = Channel;
    fn channel(&self, _: MidiChannel) -> &Channel {
        &self.0
    }
    fn now(&self) -> Seconds {
        Seconds::new(0.0)
    }
    fn transport(&self) -> Option<Transport> {
        None
    }
    fn is_sounding(&self, _: NoteRecord) -> bool {
        true
    }
}

use tutti_sfz::{SampleSource, SliceReader};
use tutti_sfz_file::Text;

// The instruments here play tones the crate makes, so there is no file to open.
struct NoFiles;

impl SampleSource for NoFiles {
    type Reader<'a> = SliceReader<'a>;
    type Error = std::fmt::Error;
    fn open(&self, _: &Text) -> Result<SliceReader<'_>, Self::Error> {
        Err(std::fmt::Error)
    }
}

use tutti_sfz::{Orders, Strike};
use tutti_sfz_file::RegionIndex;

// What the selector asks for. This caller has one voice, so it keeps the last start.
#[derive(Default)]
struct Started(Option<Strike>);

impl Orders for Started {
    fn start(&mut self, strike: Strike) {
        self.0 = Some(strike);
    }
    fn release(&mut self, _: NoteRecord, _: RegionIndex) {}
    fn stop(&mut self, _: RegionIndex) {}
    fn choke(&mut self, _: i32) {}
}

use tutti_midi1::channel_voice::NoteNumber;
use tutti_sfz::{Bank, Inputs, Note, Selector, SincTables, Tuning, Voice, VoiceOutputs};
use tutti_sfz::{VoiceSettings, Window};
use tutti_sfz_file::{Limits, NoIncludes};
use tutti_units::SampleRate;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Three lines of SFZ: a low and a high half of the keyboard, each a sine tone.
    let text = b"<group> ampeg_release=0.3
<region> sample=*sine lokey=0 hikey=59 volume=-6
<region> sample=*sine lokey=60 hikey=127";
    let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
    // A bank holds the regions and their decoded recordings.
    let bank = Bank::new(&sfz, &mut NoFiles)?;

    // The bank says where each controller starts, volume (CC 7) among them.
    let mut channel = Channel { controllers: [Normalized::MIN; 128] };
    for initial in bank.initial_controllers() {
        let number = usize::from(initial.number.get());
        if let Some(value) = channel.controllers.get_mut(number) {
            *value = initial.value;
        }
    }
    let host = Host(channel);

    // Press A4, the key above middle C that sounds at 440 Hz.
    let mut selector = Selector::new(&bank, 1); // 1 seeds its random numbers
    let mut started = Started::default();
    let note = Note {
        channel: MidiChannel::new(0).unwrap(),
        key: NoteNumber::new(69).unwrap(),
        velocity: U7::new(127).unwrap(),
    };
    selector.note_on(&bank, note, &host, &mut started);
    let strike = started.0.ok_or("no region plays this key")?;
    assert_eq!(usize::from(strike.region), 1); // the high half

    // Play the region that started.
    let sinc = SincTables::<f32>::new(&bank)?;
    let window = Window::new(); // for streamed samples; empty here
    let inputs = Inputs {
        instrument: selector.state(),
        world: &host,
        sinc: &sinc,
        window: &window,
    };
    let mut voice = Voice::<f32>::new(VoiceSettings {
        sample_rate: SampleRate::HZ_48000,
    });
    voice.start(&bank, strike, &inputs);

    // One second of stereo. The voice adds to what is there.
    let mut left = vec![0.0; 48_000];
    let mut right = vec![0.0; 48_000];
    let out = VoiceOutputs {
        outputs: &mut [[&mut left, &mut right]],
        sends: [
            [&mut [], &mut []],
            [&mut [], &mut []],
            [&mut [], &mut []],
            [&mut [], &mut []],
        ],
    };
    voice.render(&bank, &inputs, Tuning::default(), out);

    // A sine at 440 Hz goes upward through zero 440 times a second.
    let rises = left.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
    assert!((439..=440).contains(&rises));
    Ok(())
}
```

The [documentation of the crate](https://github.com/tutti-audio/tutti-sfz/blob/main/crates/tutti-sfz/src/lib.rs) says which type does what. Build it with `cargo doc --open --all-features -p tutti-sfz`.

The crate is `no_std` (with `alloc`); streaming needs the `std` feature. It needs Rust 1.100 or later; that minimum is raised only in a minor release. It is not on crates.io.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/tutti-audio/tutti-sfz/blob/main/LICENSE-APACHE) or [MIT license](https://github.com/tutti-audio/tutti-sfz/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in these crates by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
