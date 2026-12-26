# tutti-sfz-file

[![license](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](#license)
[![rust 1.100+](https://img.shields.io/badge/rust-1.100%2B-orange.svg)](https://github.com/tutti-audio/tutti-sfz/blob/main/Cargo.toml)

Read SFZ sampled instruments: which recording each key plays, and how.

- Reads SFZ version 1, version 2 and ARIA opcodes as one format.
- Gives every region with all the settings it inherits.
- Lists what it passed over, with file and line, so an author can fix it.
- Opens no file, so it reads instruments from disk, an archive or memory alike.

## Example

```toml
[dependencies]
tutti-sfz-file = { git = "https://github.com/tutti-audio/tutti-sfz" }
```

Three lines of SFZ: two keys, each with its own recording, sharing a release of 0.3 seconds.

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

The [documentation of the crate](https://github.com/tutti-audio/tutti-sfz/blob/main/crates/tutti-sfz-file/src/lib.rs) says where each opcode ends up. Build it with `cargo doc --open -p tutti-sfz-file`.

The crate is `no_std` (with `alloc`). It needs Rust 1.100 or later; that minimum is raised only in a minor release.

## License

Licensed under either of [Apache License, Version 2.0](https://github.com/tutti-audio/tutti-sfz/blob/main/LICENSE-APACHE) or [MIT license](https://github.com/tutti-audio/tutti-sfz/blob/main/LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in these crates by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
