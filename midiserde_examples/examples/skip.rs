//! Skip attributes: `#[mini(skip)]`, `#[mini(skip_serializing)]`, `#[mini(skip_deserializing)]`.
//!
//! Run with: `cargo run -p midiserde_examples --example skip`
//!
//! See https://serde.rs/attr-skip-serializing.html for the serde equivalent.

use midiserde::{from_value, json, Deserialize, Serialize};

// skip_serializing: omit from output when serializing; still deserialize from input
#[derive(Debug, Deserialize, Serialize)]
struct Resource {
    name: String,
    #[mini(skip_serializing)]
    hash: String,
}

// skip_deserializing: never read from input; use Default when absent
#[derive(Debug, Deserialize, Serialize)]
struct ApiResponse {
    status: String,
    #[mini(skip_deserializing)]
    version: u32,
}

// skip: omit from both directions; always Default on deserialize
#[derive(Debug, Deserialize, Serialize)]
struct User {
    username: String,
    #[mini(skip)]
    internal_id: u64,
}

fn main() -> miniserde::Result<()> {
    println!("=== skip_serializing ===\n");
    let resource = Resource {
        name: "example.txt".into(),
        hash: "sha256:abc123...".into(),
    };
    let json_out = json::to_string(&resource);
    println!("  Serialized (hash omitted): {}", json_out);
    assert!(!json_out.contains("hash"));

    let json_in = r#"{"name": "other.txt", "hash": "sha256:xyz789"}"#;
    let value: miniserde::json::Value = json::from_str(json_in)?;
    let parsed: Resource = from_value(&value)?;
    println!("  Deserialized: name={}, hash={}", parsed.name, parsed.hash);

    println!("\n=== skip_deserializing ===\n");
    let response = ApiResponse {
        status: "ok".into(),
        version: 2,
    };
    let json_out = json::to_string(&response);
    println!("  Serialized (version included): {}", json_out);

    let json_in = r#"{"status": "ok"}"#;
    let value: miniserde::json::Value = json::from_str(json_in)?;
    let parsed: ApiResponse = from_value(&value)?;
    println!(
        "  Deserialized (version absent → Default 0): status={}, version={}",
        parsed.status, parsed.version
    );

    println!("\n=== skip ===\n");
    let user = User {
        username: "alice".into(),
        internal_id: 999,
    };
    let json_out = json::to_string(&user);
    println!("  Serialized (internal_id omitted): {}", json_out);
    assert!(!json_out.contains("internal_id"));

    let json_in = r#"{"username": "bob"}"#;
    let value: miniserde::json::Value = json::from_str(json_in)?;
    let parsed: User = from_value(&value)?;
    println!(
        "  Deserialized (internal_id always Default 0): username={}, internal_id={}",
        parsed.username, parsed.internal_id
    );

    Ok(())
}
