//! The rules of the text: the order of work, inheritance, offsets, what is refused and what is
//! listed. Every instrument is built here.

mod model;
mod text;

use tutti_sfz_file::{Limits, NoIncludes, Sfz};

fn read(text: &str) -> Sfz {
    tutti_sfz_file::parse(text.as_bytes(), &mut NoIncludes, &Limits::default()).unwrap()
}
