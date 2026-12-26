# tutti-sfz

[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](Cargo.toml)
[![CI](https://github.com/tutti-audio/tutti-sfz/actions/workflows/ci.yml/badge.svg)](https://github.com/tutti-audio/tutti-sfz/actions/workflows/ci.yml)

Load and play SFZ sampled instruments in Rust: pianos, drum kits and other sounds made of recordings.

An SFZ instrument is a text file beside a folder of recordings. The text says which recording each key plays, and how.

- Read SFZ version 1, version 2 and ARIA opcodes, and see what was passed over.
- Play the notes, with velocity layers, round robins, pedals, loops, envelopes and filters.
- Stream instruments too large for memory.

## Example

```toml
[dependencies]
tutti-sfz-file = { git = "https://github.com/tutti-audio/tutti-sfz" }
```

Three lines of SFZ: two keys (`key`), each with its own recording (`sample`), sharing a release of 0.3 seconds, the time a note takes to die away.

```rust
use tutti_sfz_file::{Limits, NoIncludes, SampleRef};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let text = b"<group> ampeg_release=0.3
<region> sample=C4.wav key=c4
<region> sample=D4.wav key=d4";
    let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;

    assert_eq!(sfz.regions().len(), 2);
    assert_eq!(sfz.regions()[0].source, SampleRef::File("C4.wav".into()));
    assert_eq!(sfz.regions()[1].envelopes.amplitude.release.get(), 0.3);
    assert!(sfz.ignored().is_empty());
    Ok(())
}
```

To play the notes, see the example of [`tutti-sfz`](crates/tutti-sfz). In a program built on [the tutti audio graph](https://github.com/tutti-audio/tutti-graph), use the ready-made node of [`tutti-nodes-sfz`](https://github.com/tutti-audio/tutti-nodes/tree/main/crates/tutti-nodes-sfz).

## The crates

| Looking for | Use |
|---|---|
| Reading an instrument's text into regions and their settings | [`tutti-sfz-file`](crates/tutti-sfz-file) |
| Playing an instrument: loading its recordings, choosing what a key starts, rendering the notes | [`tutti-sfz`](crates/tutti-sfz) |

## Good to know

Neither crate opens a device or starts a thread. Your code supplies the files, so an instrument can come from disk, an archive or memory.

Every SFZ opcode and whether it is supported is listed, one a line, in [`conformance/`](conformance).

Both crates work without the standard library (`no_std`, with `alloc`); streaming needs `std`. They need Rust 1.100 or later; that minimum is raised only in a minor release. They are not on crates.io yet. To work on this repository, see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in these crates by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
