//! Flatten attribute: factor out grouped keys and capture unknown fields.
//!
//! Run with: `cargo run -p midiserde_examples --example flatten`
//!
//! See https://serde.rs/attr-flatten.html for the serde equivalent.

use midiserde::{from_value, json, to_value, Deserialize, Serialize};
use std::collections::HashMap;

// Factor out grouped keys (e.g. pagination metadata)
#[derive(Debug, Deserialize, Serialize)]
struct Pagination {
    limit: u64,
    offset: u64,
    total: u64,
}

#[derive(Debug, Deserialize, Serialize)]
struct UsersResponse {
    users: Vec<String>,
    #[mini(flatten)]
    pagination: Pagination,
}

// Capture unknown fields
#[derive(Debug, Deserialize, Serialize)]
struct UserWithExtra {
    id: String,
    username: String,
    #[mini(flatten)]
    extra: HashMap<String, miniserde::json::Value>,
}

// Extended: factor out struct + capture unknown fields
// No field list needed — accepts_key routes keys automatically
#[derive(Debug, Deserialize, Serialize)]
struct UsersWithExtra {
    users: Vec<String>,
    #[mini(flatten)]
    pagination: Pagination,
    #[mini(flatten)]
    extra: HashMap<String, miniserde::json::Value>,
}

fn main() -> miniserde::Result<()> {
    println!("=== Factor out (pagination) ===\n");
    let json = r#"{"users": ["alice", "bob"], "limit": 100, "offset": 0, "total": 2}"#;
    let value: miniserde::json::Value = json::from_str(json)?;
    let r: UsersResponse = from_value(&value)?;
    println!("  users: {:?}", r.users);
    println!(
        "  pagination: limit={}, offset={}, total={}",
        r.pagination.limit, r.pagination.offset, r.pagination.total
    );

    println!("\n=== Capture unknown fields ===\n");
    let json2 = r#"{"id": "123", "username": "alice", "mascot": "Ferris", "score": 42}"#;
    let value2: miniserde::json::Value = json::from_str(json2)?;
    let u: UserWithExtra = from_value(&value2)?;
    println!("  id: {}", u.id);
    println!("  username: {}", u.username);
    println!("  extra keys: {:?}", u.extra.keys().collect::<Vec<_>>());

    println!("\n=== Factor out + map (auto key routing) ===\n");
    let json3 =
        r#"{"users": ["a", "b"], "limit": 10, "offset": 0, "total": 2, "mascot": "Ferris"}"#;
    let value3: miniserde::json::Value = json::from_str(json3)?;
    let w: UsersWithExtra = from_value(&value3)?;
    println!("  users: {:?}", w.users);
    println!(
        "  pagination: limit={}, offset={}, total={}",
        w.pagination.limit, w.pagination.offset, w.pagination.total
    );
    println!("  extra keys: {:?}", w.extra.keys().collect::<Vec<_>>());

    println!("\n=== Round-trip ===\n");
    let back = to_value(&r)?;
    let restored: UsersResponse = from_value(&back)?;
    println!("  UsersResponse round-trip OK: users={:?}", restored.users);
    let back2 = to_value(&w)?;
    let restored2: UsersWithExtra = from_value(&back2)?;
    println!(
        "  UsersWithExtra round-trip OK: users={:?}, extra={:?}",
        restored2.users,
        restored2.extra.keys().collect::<Vec<_>>()
    );
    Ok(())
}
