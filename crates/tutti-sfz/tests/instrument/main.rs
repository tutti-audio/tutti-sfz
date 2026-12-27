//! An instrument played from its text, selection and voice. Selection and renders run under
//! `assert_no_alloc`, which aborts the test on an allocation.

mod amplitude;
mod banks;
mod controllers;
mod decode;
mod effects;
#[cfg(feature = "std")]
mod file;
mod filter;
mod flac;
mod generators;
mod loader;
mod modulation;
mod parts;
mod playback;
mod polyphony;
mod received;
#[cfg(feature = "std")]
mod sample_dir;
mod select;
#[cfg(feature = "std")]
mod streamed;

use std::sync::Arc;

use assert_no_alloc::{AllocDisabler, assert_no_alloc};
use tutti_dsp_synthesis::{TableSize, Wavetable};
use tutti_midi1::channel_voice::NoteNumber;
use tutti_midi1::control_change::ControllerNumber;
use tutti_midi1::{MidiChannel, U7};
use tutti_sfz::{
    Bank, ChannelInputs, Inputs, Note, NoteRecord, Orders, SampleSource, Selector, SincTables,
    Strike, Transport, Voice, VoiceOutputs, VoiceSettings, Window, World,
};
use tutti_sfz::{SliceReader, Tuning};
use tutti_sfz_file::{Limits, NoIncludes, RegionIndex, Sfz, SourceNumber, Text};
use tutti_units::{Bipolar, Normalized, SampleRate, Seconds};

#[global_allocator]
static ALLOCATOR: AllocDisabler = AllocDisabler;

const RATE: u32 = 48_000;

fn parse(text: &str) -> Sfz {
    tutti_sfz_file::parse(text.as_bytes(), &mut NoIncludes, &Limits::default()).unwrap()
}

/// The sample files of a test, by path.
#[derive(Debug, Default)]
struct Disk(Vec<(String, Vec<u8>)>);

#[derive(Debug, thiserror::Error)]
#[error("no such file")]
struct NoSample;

impl SampleSource for Disk {
    type Reader<'a> = SliceReader<'a>;
    type Error = NoSample;

    fn open(&self, path: &Text) -> Result<SliceReader<'_>, NoSample> {
        self.0
            .iter()
            .find(|(name, _)| name.as_bytes() == path.as_bytes())
            .map(|(_, file)| SliceReader::new(file))
            .ok_or(NoSample)
    }

    /// A cycle of 64 samples that holds one harmonic, which each of the five levels is alike.
    /// Any other length has no table.
    fn wavetable(&mut self, _: &Text, cycle: &[f32]) -> Option<Arc<Wavetable<f32>>> {
        let size = TableSize::new(64)?;
        (cycle.len() == size.get())
            .then(|| Wavetable::from_levels(size, cycle.repeat(5)).ok())?
            .map(Arc::new)
    }
}

/// A WAV file of 32-bit float frames at 48 kHz, one slice a channel, with a `smpl` chunk where a
/// root key or a loop (the last frame included) is given.
fn wav(channels: &[&[f32]], root: Option<u8>, looped: Option<(u32, u32)>) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
        out.extend_from_slice(id);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
    }
    let count = channels.len() as u16;
    let mut body = b"WAVE".to_vec();
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&3_u16.to_le_bytes());
    fmt.extend_from_slice(&count.to_le_bytes());
    fmt.extend_from_slice(&RATE.to_le_bytes());
    fmt.extend_from_slice(&(RATE * 4 * u32::from(count)).to_le_bytes());
    fmt.extend_from_slice(&(4 * count).to_le_bytes());
    fmt.extend_from_slice(&32_u16.to_le_bytes());
    chunk(&mut body, b"fmt ", &fmt);
    if root.is_some() || looped.is_some() {
        let loops = u32::from(looped.is_some());
        let note = u32::from(root.unwrap_or(60));
        let mut smpl = Vec::new();
        for word in [0, 0, 20_833, note, 0, 0, 0, loops, 0] {
            smpl.extend_from_slice(&u32::to_le_bytes(word));
        }
        if let Some((start, last)) = looped {
            for word in [0, 0, start, last, 0, 0] {
                smpl.extend_from_slice(&u32::to_le_bytes(word));
            }
        }
        chunk(&mut body, b"smpl", &smpl);
    }
    let mut data = Vec::new();
    for i in 0..channels[0].len() {
        for channel in channels {
            data.extend_from_slice(&channel[i].to_le_bytes());
        }
    }
    chunk(&mut body, b"data", &data);
    let mut file = Vec::new();
    chunk(&mut file, b"RIFF", &body);
    file
}

/// Frame `i` is `i / 1000`, so a value read says where it was read.
fn ramp(frames: usize) -> Vec<f32> {
    (0..frames).map(|i| i as f32 / 1000.0).collect()
}

#[derive(Debug, Clone)]
struct Channel {
    controllers: [f64; 128],
    wheel: f64,
    pressure: u8,
    program: u8,
    polyphonic: [u8; 128],
}

impl ChannelInputs for Channel {
    fn controller(&self, number: ControllerNumber) -> Normalized {
        Normalized::clamped(self.controllers[usize::from(number.get())])
    }
    fn pitch_wheel(&self) -> Bipolar {
        Bipolar::clamped(self.wheel)
    }
    fn channel_pressure(&self) -> U7 {
        U7::new(self.pressure).unwrap()
    }
    fn poly_pressure(&self, key: NoteNumber) -> U7 {
        U7::new(self.polyphonic[usize::from(key.get())]).unwrap()
    }
    fn program(&self) -> U7 {
        U7::new(self.program).unwrap()
    }
}

#[derive(Debug)]
struct Surroundings {
    channels: Vec<Channel>,
    now: f64,
    transport: Option<Transport>,
    sounding: bool,
}

impl World for Surroundings {
    type Channel<'a> = &'a Channel;

    fn channel(&self, channel: MidiChannel) -> &Channel {
        &self.channels[usize::from(channel.get())]
    }
    fn now(&self) -> Seconds {
        Seconds::new(self.now)
    }
    fn transport(&self) -> Option<Transport> {
        self.transport
    }
    fn is_sounding(&self, _: NoteRecord) -> bool {
        self.sounding
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Order {
    Start(Strike),
    Release(NoteRecord, usize),
    Stop(usize),
    Choke(i32),
}

#[derive(Debug)]
struct Record(Vec<Order>);

impl Orders for Record {
    fn start(&mut self, strike: Strike) {
        self.0.push(Order::Start(strike));
    }
    fn release(&mut self, record: NoteRecord, region: RegionIndex) {
        self.0.push(Order::Release(record, usize::from(region)));
    }
    fn stop(&mut self, region: RegionIndex) {
        self.0.push(Order::Stop(usize::from(region)));
    }
    fn choke(&mut self, group: i32) {
        self.0.push(Order::Choke(group));
    }
}

/// `text` with every gain the amplitude stage applies by default at unity: no velocity tracking,
/// CC 7 at full, and a pan law that leaves the center alone.
fn unity(text: &str) -> String {
    let flat = "<global> amp_veltrack=0 pan_law=balance";
    let text = match text.strip_prefix("<global>") {
        Some(rest) => format!("{flat}{rest}"),
        None => format!("{flat}\n{text}"),
    };
    format!("<control> set_hdcc7=1\n{text}")
}

/// An instrument with its selector and channels.
#[derive(Debug)]
struct Rig {
    bank: Bank,
    selector: Selector,
    world: Surroundings,
    channel: MidiChannel,
    sinc: SincTables<f32>,
}

fn starts(orders: &[Order]) -> Vec<usize> {
    strikes(orders)
        .iter()
        .map(|s| usize::from(s.region))
        .collect()
}

fn strikes(orders: &[Order]) -> Vec<Strike> {
    orders
        .iter()
        .filter_map(|o| match o {
            Order::Start(strike) => Some(*strike),
            _ => None,
        })
        .collect()
}

fn releases(orders: &[Order]) -> Vec<usize> {
    orders
        .iter()
        .filter_map(|o| match o {
            Order::Release(_, region) => Some(*region),
            _ => None,
        })
        .collect()
}

fn key(n: u8) -> NoteNumber {
    NoteNumber::new(n).unwrap()
}

impl Rig {
    fn new(text: &str) -> Self {
        Self::with(text, Disk::default())
    }

    /// As [`with`](Self::with), over [`unity`]: a voice reads its file's frames unscaled.
    fn flat(text: &str, disk: Disk) -> Self {
        Self::with(&unity(text), disk)
    }

    fn with(text: &str, mut disk: Disk) -> Self {
        Self::from_bank(Bank::new(&parse(text), &mut disk).unwrap())
    }

    /// A rig over a bank already loaded.
    fn from_bank(bank: Bank) -> Self {
        let mut channel = Channel {
            controllers: [0.0; 128],
            wheel: 0.0,
            pressure: 0,
            program: 0,
            polyphonic: [0; 128],
        };
        for initial in bank.initial_controllers() {
            if let Some(c) = channel
                .controllers
                .get_mut(usize::from(initial.number.get()))
            {
                *c = initial.value.get();
            }
        }
        Self {
            selector: Selector::new(&bank, 1),
            sinc: SincTables::new(&bank).unwrap(),
            bank,
            world: Surroundings {
                channels: vec![channel; 16],
                now: 0.0,
                transport: None,
                sounding: true,
            },
            channel: MidiChannel::new(0).unwrap(),
        }
    }

    fn call(
        &mut self,
        f: impl FnOnce(&mut Selector, &Bank, &Surroundings, &mut Record),
    ) -> Vec<Order> {
        let mut out = Record(Vec::with_capacity(1024));
        assert_no_alloc(|| f(&mut self.selector, &self.bank, &self.world, &mut out));
        out.0
    }

    fn on_at(&mut self, k: u8, velocity: u8) -> Vec<Order> {
        let note = Note {
            channel: self.channel,
            key: key(k),
            velocity: U7::new(velocity).unwrap(),
        };
        self.call(|s, bank, world, out| {
            s.note_on(bank, note, world, out);
        })
    }

    /// A note-on at velocity 100.
    fn on(&mut self, k: u8) -> Vec<Order> {
        self.on_at(k, 100)
    }

    fn off(&mut self, k: u8) -> Vec<Order> {
        let channel = self.channel;
        self.call(|s, bank, world, out| {
            s.note_off(bank, channel, key(k), U7::new(64).unwrap(), world, out);
        })
    }

    fn cc(&mut self, number: u16, value: u8) -> Vec<Order> {
        let channel = self.channel;
        self.world.channels[usize::from(channel.get())].controllers[usize::from(number)] =
            f64::from(value) / 127.0;
        self.call(|s, bank, world, out| {
            s.controller(
                bank,
                channel,
                [channel],
                &[SourceNumber::new(number)],
                world,
                out,
            );
        })
    }

    /// Sets one of the instrument's own controllers.
    fn set(&mut self, number: u16, value: f64) -> Vec<Order> {
        self.call(|s, bank, world, out| {
            let value = Normalized::new(value).unwrap();
            s.set_instrument_controller(bank, SourceNumber::new(number), value, world, out)
                .unwrap();
        })
    }

    fn here(&mut self) -> &mut Channel {
        &mut self.world.channels[usize::from(self.channel.get())]
    }

    /// A voice of the first strike in `orders`.
    fn voice(&mut self, orders: &[Order]) -> Voice<f32> {
        let mut voice = Voice::new(VoiceSettings {
            sample_rate: SampleRate::new(f64::from(RATE)).unwrap(),
        });
        let inputs = Inputs {
            instrument: self.selector.state(),
            world: &self.world,
            sinc: &self.sinc,
            window: &Window::new(),
        };
        let strike = strikes(orders)[0];
        assert_no_alloc(|| voice.start(&self.bank, strike, &inputs));
        voice
    }

    /// The next `frames` of the first output's left and right planes and of each send's left.
    fn render_all(&self, voice: &mut Voice<f32>, frames: usize, tuning: Tuning) -> Rendered {
        let mut planes = vec![vec![0.0_f32; frames]; 12];
        {
            let [a, b, c, d, e, f, g, h, i, j, k, l] = &mut planes[..] else {
                unreachable!()
            };
            let mut outputs: [[&mut [f32]; 2]; 2] = [[a, b], [c, d]];
            let out = VoiceOutputs {
                outputs: &mut outputs,
                sends: [[e, f], [g, h], [i, j], [k, l]],
            };
            let inputs = Inputs {
                instrument: self.selector.state(),
                world: &self.world,
                sinc: &self.sinc,
                window: &Window::new(),
            };
            assert_no_alloc(|| voice.render(&self.bank, &inputs, tuning, out));
        }
        Rendered(planes)
    }

    fn render(&self, voice: &mut Voice<f32>, frames: usize) -> Vec<f32> {
        self.render_all(voice, frames, Tuning::default())
            .0
            .swap_remove(0)
    }
}

/// Twelve planes: two outputs of two, four sends of two.
#[derive(Debug)]
struct Rendered(Vec<Vec<f32>>);

fn close(got: &[f32], want: impl Fn(usize) -> f64) {
    for (i, &x) in got.iter().enumerate() {
        let w = want(i);
        assert!(
            (f64::from(x) - w).abs() < 1e-5,
            "frame {i}: {x}, expected {w}"
        );
    }
}
