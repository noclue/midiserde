//! `#[mini(skip_serializing_if = "path")]` — conditionally omit fields when serializing.
//!
//! Run with: `cargo run -p midiserde_examples --example skip_serializing_if`
//!
//! See https://serde.rs/field-attrs.html#skip_serializing_if for the serde equivalent.

use midiserde::{json, MidiDeserialize, MidiSerialize};

#[derive(Debug, MidiDeserialize, MidiSerialize)]
struct Resource {
    name: String,
    #[mini(skip_serializing_if = "Option::is_none")]
    metadata: Option<std::collections::HashMap<String, String>>,
}

fn main() {
    println!("=== Option::is_none ===\n");

    let with_metadata = Resource {
        name: "GitHub".into(),
        metadata: {
            let mut m = std::collections::HashMap::new();
            m.insert("headquarters".into(), "San Francisco".into());
            Some(m)
        },
    };
    let json_full = json::to_string(&with_metadata);
    println!("  With metadata: {}", json_full);

    let without_metadata = Resource {
        name: "Stack Overflow".into(),
        metadata: None,
    };
    let json_minimal = json::to_string(&without_metadata);
    println!("  Without metadata (field omitted): {}", json_minimal);
    assert!(!json_minimal.contains("metadata"));
}
