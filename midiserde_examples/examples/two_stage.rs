//! Two-stage deserialization: JSON string → Value → concrete type.
//!
//! Run with: `cargo run -p midiserde_examples --example two_stage`
//!
//! ## Why two-stage?
//!
//! - **Extra fields**: Parse to `Value`, capture unknown keys, then deserialize
//!   the known structure with `from_value`.
//! - **Polymorphic buffers**: When a discriminator isn't first in the JSON,
//!   buffer the whole object as `Value`, then replay into the correct type.
//! - **Conditional deserialization**: Inspect or transform the `Value` before
//!   committing to a specific Rust type.

use midiserde::{from_value, json, to_value, MidiDeserialize, MidiSerialize};

#[derive(Debug, MidiDeserialize, MidiSerialize)]
struct Dog {
    name: String,
    breed: String,
}

fn main() -> miniserde::Result<()> {
    let json_str = r#"{"name": "Rex", "breed": "Golden Retriever"}"#;

    // ── Stage 1: Parse JSON string → untyped Value ─────────────────────
    let value: miniserde::json::Value = json::from_str(json_str)?;

    // You could inspect, filter, or transform the Value here.
    // For example: extract extra fields, check a discriminator, etc.

    // ── Stage 2: Deserialize Value → concrete type ─────────────────────
    let dog: Dog = from_value(&value)?;

    println!("Dog: {} ({})", dog.name, dog.breed);
    assert_eq!(dog.name, "Rex");
    assert_eq!(dog.breed, "Golden Retriever");

    // Round-trip: T → Value → T (using to_value + from_value)
    let value2 = to_value(&dog);
    let dog2: Dog = from_value(&value2)?;
    assert_eq!(dog.name, dog2.name);
    assert_eq!(dog.breed, dog2.breed);

    println!("Two-stage deserialization OK (from_value ↔ to_value symmetric)");
    Ok(())
}
