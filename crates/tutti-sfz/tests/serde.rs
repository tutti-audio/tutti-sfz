//! The `serde` feature reaches the stream settings, which `tutti-audio-paging` defines and tests.

#![cfg(feature = "serde")]

use std::num::NonZeroUsize;

use tutti_sfz::{Lead, StreamSettings};
use tutti_units::Seconds;

#[test]
fn stream_settings_save_and_read_back() {
    let settings = StreamSettings {
        lead: Lead::new(Seconds::new(0.25)).unwrap(),
        open_files: NonZeroUsize::new(7).unwrap(),
    };
    let json = r#"{"lead":0.25,"open_files":7}"#;
    assert_eq!(serde_json::to_string(&settings).unwrap(), json);
    assert_eq!(
        serde_json::from_str::<StreamSettings>(json).unwrap(),
        settings
    );
}
