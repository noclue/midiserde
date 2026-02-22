//! `#[mini(rename = "...")]` — map JSON keys to different Rust field names.
//!
//! Works on struct fields and enum variants.
//!
//! Run with: `cargo run -p midiserde_examples --example rename`

use midiserde::{json, MidiDeserialize, MidiSerialize};

#[derive(Debug, PartialEq, MidiDeserialize, MidiSerialize)]
struct ApiResponse {
    #[mini(rename = "displayName")]
    display_name: String,
    #[mini(rename = "inner_count")]
    count: u32,
}

#[derive(Debug, PartialEq, MidiDeserialize, MidiSerialize)]
enum Tag {
    A,
    #[mini(rename = "renamedB")]
    B,
}

fn main() {
    // Struct rename: JSON uses displayName, Rust uses display_name
    let j = r#"{"displayName": "Foo", "inner_count": 99}"#;
    let resp: ApiResponse = json::from_str(j).unwrap();
    assert_eq!(resp.display_name, "Foo");
    assert_eq!(resp.count, 99);

    let back = json::to_string(&resp);
    assert!(back.contains(r#""displayName":"Foo""#));
    assert!(back.contains(r#""inner_count":99"#));

    // Enum rename: JSON uses "renamedB", Rust variant is B
    let tag: Tag = json::from_str(r#""renamedB""#).unwrap();
    assert!(matches!(tag, Tag::B));

    let tag_json = json::to_string(&Tag::B);
    assert_eq!(tag_json, r#""renamedB""#);

    println!("Rename OK: struct and enum");
}
