//! Basic round-trip serialization.
//!
//! Run: `cargo test -p midiserde --features full basic`

use midiserde::{json, MidiDeserialize, MidiSerialize};

#[derive(Debug, PartialEq, MidiDeserialize, MidiSerialize)]
struct Basic {
    name: String,
    count: u32,
}

#[test]
fn roundtrip() {
    let value = Basic {
        name: "hello".into(),
        count: 42,
    };
    let j = json::to_string(&value);
    let parsed: Basic = json::from_str(&j).unwrap();
    assert_eq!(value, parsed);
}

/// Wrong type for field (count as string) returns Err, does not panic.
#[test]
fn invalid_count_type() {
    let j = r#"{"name": "test", "count": "42"}"#;
    let result: Result<Basic, _> = json::from_str(j);
    assert!(result.is_err());
}
