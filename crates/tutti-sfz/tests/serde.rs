//! The `serde` feature: stream settings come back equal, a field that is absent reads as its
//! default, and a value the constructors refuse is refused.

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

#[test]
fn an_absent_field_reads_as_its_default() {
    let read = |json| serde_json::from_str::<StreamSettings>(json).unwrap();
    assert_eq!(read("{}"), StreamSettings::default());
    assert_eq!(
        read(r#"{"open_files":3}"#).lead,
        StreamSettings::default().lead
    );
    assert_eq!(
        read(r#"{"lead":0.5}"#).open_files,
        StreamSettings::default().open_files
    );
}

#[test]
fn a_value_no_setting_has_is_refused() {
    for json in [
        r#"{"lead":0.009}"#,
        r#"{"lead":-1}"#,
        r#"{"lead":null}"#,
        r#"{"open_files":0}"#,
    ] {
        assert!(
            serde_json::from_str::<StreamSettings>(json).is_err(),
            "{json}"
        );
    }
}
