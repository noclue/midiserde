//! `#[mini(default)]` — missing fields get `Default::default()`.
//!
//! Run with: `cargo run -p midiserde_examples --example defaults`

use midiserde::{json, MidiDeserialize, MidiSerialize};

#[derive(Debug, PartialEq, MidiDeserialize, MidiSerialize)]
struct Config {
    name: String,
    #[mini(default)]
    retries: u32,
    #[mini(default)]
    timeout_ms: u64,
}

fn main() {
    // Partial JSON — missing fields use Default::default()
    let j_partial = r#"{"name": "my-service"}"#;
    let config: Config = json::from_str(j_partial).unwrap();
    assert_eq!(config.name, "my-service");
    assert_eq!(config.retries, 0);
    assert_eq!(config.timeout_ms, 0);

    // Full JSON — all fields present
    let j_full = r#"{"name": "full", "retries": 3, "timeout_ms": 5000}"#;
    let config: Config = json::from_str(j_full).unwrap();
    assert_eq!(config.name, "full");
    assert_eq!(config.retries, 3);
    assert_eq!(config.timeout_ms, 5000);

    println!("Defaults OK: partial → {:?}", config);
}
