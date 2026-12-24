# tutti-sfz

SFZ instruments in Rust. No crate here opens a file, a device or a thread: the text is read from
bytes the caller has, and the caller's resolver supplies each `#include`.

## Crates

A crate's level is one above the highest crate of this repository it depends on, and 0 if it
depends on none. Dependencies go one way: a crate depends only on crates at a lower level. CI runs
`ci/check-layers.sh`, which fails on a dependency that does not point to a lower level and on a row
of the table that is not at its crate's level.

| Level | Crate | What it is |
|---|---|---|
| 0 | [`tutti-sfz-file`](crates/tutti-sfz-file) | Reads SFZ text into a typed, fully inherited model: no I/O, no synthesis. `no_std`. |

`crates/tutti-sfz` (selection and a voice) is not published: it depends on git revisions.

Both crates build for `thumbv7em-none-eabihf`, a target with no 64-bit atomics and no std. CI checks it.

## The specification

The specification is [sfzformat.com](https://sfzformat.com): the repository `sfz/sfz.github.io`
(CC0) at the revision in `ci/sfz-revision`, its opcode, header and modulation pages and
`data/sfz/syntax.yml`. It is read as one format; a row's version tag says where a name came from.
Where the site is silent the behaviour of sfizz is followed, read from its source, and where the
text is unclear the documentation of the item concerned states the reading chosen. Neither the
site's prose nor sfizz's code is copied here.

## Conformance

`conformance/<crate>.txt` lists what each crate answers for, each row `covered` by a tagged test,
`missing`, or not applicable with a citation. A test claims a row with a `/// Spec: id` line.
`cargo xtask check-conformance` holds the lists and the tags to each other and runs in CI; the
`missing` rows are the work list.

The rows for names are generated from the list, and so is one test case for every name: the
instrument of a text without the opcode, changed where `ci/sfz-paths.txt` says the name lands, in
its unit, and equal to the instrument of the text with it. That file is where to review a path or a
conversion. `ci/sfz-rows.py write <syntax.yml>` writes the rows, the range table and the cases, and
`check <syntax.yml>` fails when a file differs from it. `ci/fetch-syntax.sh` fetches the list. The
script needs Python's standard library only; `ci/yaml_subset.py` reads the list.

## Minimum Rust version

Rust 1.100, the toolchain `rust-toolchain.toml` pins. Raising it is a minor release.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in
these crates by you, as defined in the Apache-2.0 license, shall be dual licensed as above,
without any additional terms or conditions.
