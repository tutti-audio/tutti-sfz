//! What the `serde` feature saves.

#![cfg(feature = "serde")]

use tutti_sfz_file::SourceNumber;

#[test]
fn a_source_number_is_saved_as_its_number() {
    let own = SourceNumber::new(300);
    assert_eq!(serde_json::to_string(&own).unwrap(), "300");
    assert_eq!(serde_json::from_str::<SourceNumber>("300").unwrap(), own);
    assert!(serde_json::from_str::<SourceNumber>("65536").is_err());
}
