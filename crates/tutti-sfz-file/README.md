# tutti-sfz-file

Reads SFZ instrument text into a typed, fully inherited model, with no I/O and no synthesis.

```rust
use tutti_sfz_file::{Limits, NoIncludes, SampleRef};

let text = b"<group> ampeg_release=0.3 <region> sample=C4.wav key=c4 <region> sample=D4.wav key=d4";
let sfz = tutti_sfz_file::parse(text, &mut NoIncludes, &Limits::default())?;
assert_eq!(sfz.regions().len(), 2);
assert_eq!(sfz.regions()[0].source, SampleRef::File("C4.wav".into()));
assert_eq!(sfz.regions()[1].envelopes.amplitude.release.get(), 0.3);
assert!(sfz.ignored().is_empty());
# Ok::<(), tutti_sfz_file::ParseError<tutti_sfz_file::IncludeRefused>>(())
```

`parse` takes the main file's bytes, a `Resolver` for its `#include`s and the `Limits` on an
untrusted text. What it could not use is listed, with file and line, by `Sfz::ignored`.
Sample files are named, never opened.
