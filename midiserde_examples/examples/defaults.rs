//! `#[mini(default)]` and `#[mini(default = "path")]` — missing fields get a default value.
//!
//! - `#[mini(default)]` — uses `Default::default()`. Requires `T: Default`.
//! - `#[mini(default = "path::to::func")]` — calls a custom `fn() -> T` when the field is missing.
//!
//! Run with: `cargo run -p midiserde_examples --example defaults`

use midiserde::{json, Deserialize, Serialize};

fn default_timeout_ms() -> u64 {
    5000
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Config {
    name: String,
    #[mini(default)]
    retries: u32,
    #[mini(default = "default_timeout_ms")]
    timeout_ms: u64,
}

fn main() {
    // Partial JSON — missing retries uses 0 (Default), missing timeout_ms uses default_timeout_ms()
    let j_partial = r#"{"name": "my-service"}"#;
    let config_partial: Config = json::from_str(j_partial).unwrap();
    assert_eq!(config_partial.name, "my-service");
    assert_eq!(config_partial.retries, 0);
    assert_eq!(config_partial.timeout_ms, 5000);

    // Full JSON — all fields present
    let j_full = r#"{"name": "full", "retries": 3, "timeout_ms": 1000}"#;
    let config_full: Config = json::from_str(j_full).unwrap();
    assert_eq!(config_full.name, "full");
    assert_eq!(config_full.retries, 3);
    assert_eq!(config_full.timeout_ms, 1000);

    println!(
        "Defaults OK: partial → {:?}, full → {:?}",
        config_partial, config_full
    );
}
