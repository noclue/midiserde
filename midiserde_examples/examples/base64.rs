//! `#[mini(with = "midiserde::with::base64")]` — `Vec<u8>` ↔ base64 string.
//!
//! Requires the `base64` feature. Binary payloads serialize as base64-encoded JSON strings.
//!
//! Run with: `cargo run -p midiserde_examples --example base64`

use midiserde::{json, MidiDeserialize, MidiSerialize};

#[derive(Debug, PartialEq, MidiDeserialize, MidiSerialize)]
struct WithPayload {
    name: String,
    #[mini(with = "midiserde::with::base64")]
    payload: Vec<u8>,
}

fn main() {
    // Deserialize: "SGVsbG8=" is base64 for b"Hello"
    let j = r#"{"name": "test", "payload": "SGVsbG8="}"#;
    let v: WithPayload = json::from_str(j).unwrap();
    assert_eq!(v.name, "test");
    assert_eq!(v.payload, b"Hello");

    // Serialize
    let msg = WithPayload {
        name: "encoded".into(),
        payload: b"Hello".to_vec(),
    };
    let json_str = json::to_string(&msg);
    assert!(json_str.contains(r#""payload":"SGVsbG8=""#));

    // Round-trip with binary data
    let original = WithPayload {
        name: "roundtrip".into(),
        payload: vec![0, 1, 2, 255, 254, 253],
    };
    let j2 = json::to_string(&original);
    let parsed: WithPayload = json::from_str(&j2).unwrap();
    assert_eq!(original, parsed);

    println!("Base64 OK: {:?}", v);
}
