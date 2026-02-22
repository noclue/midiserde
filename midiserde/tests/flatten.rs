//! Tests for #[mini(flatten)] attribute.
//!
//! Run: `cargo test -p midiserde --features full flatten`

use midiserde::{from_value, json, to_value, MidiDeserialize, MidiSerialize};
use std::collections::HashMap;

// --- Use case 1: Capture unknown fields ---

#[derive(Debug, MidiDeserialize, MidiSerialize)]
struct UserWithExtra {
    id: String,
    username: String,
    #[mini(flatten)]
    extra: HashMap<String, miniserde::json::Value>,
}

#[test]
fn flatten_capture_unknown_fields() {
    let json_str = r#"{"id": "123", "username": "alice", "mascot": "Ferris", "score": 42}"#;
    let value: miniserde::json::Value = json::from_str(json_str).unwrap();
    let v: UserWithExtra = from_value(&value).unwrap();
    assert_eq!(v.id, "123");
    assert_eq!(v.username, "alice");
    assert!(v.extra.contains_key("mascot"));
    assert!(v.extra.contains_key("score"));
    assert_eq!(v.extra.len(), 2);
}

#[test]
fn flatten_capture_roundtrip() {
    let original = UserWithExtra {
        id: "456".into(),
        username: "bob".into(),
        extra: [("mascot".into(), miniserde::json::Value::String("crab".into()))]
            .into_iter()
            .collect(),
    };
    let value = to_value(&original);
    let restored: UserWithExtra = from_value(&value).unwrap();
    assert_eq!(original.id, restored.id);
    assert_eq!(original.username, restored.username);
    assert_eq!(original.extra.len(), restored.extra.len());
}

// --- Use case 2: Factor out grouped keys ---

#[derive(Debug, PartialEq, MidiDeserialize, MidiSerialize)]
struct Pagination {
    limit: u64,
    offset: u64,
    total: u64,
}

#[derive(Debug, PartialEq, MidiDeserialize, MidiSerialize)]
struct UsersPaginated {
    users: Vec<String>,
    #[mini(flatten)]
    pagination: Pagination,
}

#[test]
fn flatten_factor_out_struct() {
    let json_str = r#"{"users": ["a", "b"], "limit": 100, "offset": 200, "total": 1053}"#;
    let value: miniserde::json::Value = json::from_str(json_str).unwrap();
    let v: UsersPaginated = from_value(&value).unwrap();
    assert_eq!(v.users, vec!["a", "b"]);
    assert_eq!(v.pagination.limit, 100);
    assert_eq!(v.pagination.offset, 200);
    assert_eq!(v.pagination.total, 1053);
}

// --- Use case 3: Combination (pagination + extra fields) ---

#[derive(Debug, MidiDeserialize, MidiSerialize)]
struct UsersWithExtra {
    users: Vec<String>,
    #[mini(flatten = "limit, offset, total")]
    pagination: Pagination,
    #[mini(flatten)]
    extra: HashMap<String, miniserde::json::Value>,
}

#[test]
fn flatten_combination() {
    let json_str = r#"{"users": ["a"], "limit": 10, "offset": 0, "total": 1, "mascot": "Ferris"}"#;
    let value: miniserde::json::Value = json::from_str(json_str).unwrap();
    let v: UsersWithExtra = from_value(&value).unwrap();
    assert_eq!(v.users, vec!["a"]);
    assert_eq!(v.pagination.limit, 10);
    assert_eq!(v.pagination.offset, 0);
    assert_eq!(v.pagination.total, 1);
    assert!(v.extra.contains_key("mascot"));
}

#[test]
fn flatten_combination_roundtrip() {
    let original = UsersWithExtra {
        users: vec!["x".into(), "y".into()],
        pagination: Pagination {
            limit: 10,
            offset: 0,
            total: 25,
        },
        extra: [
            ("mascot".into(), miniserde::json::Value::String("Ferris".into())),
            (
                "score".into(),
                miniserde::json::Value::Number(miniserde::json::Number::F64(42.0)),
            ),
        ]
        .into_iter()
        .collect(),
    };
    let value = to_value(&original);
    let restored: UsersWithExtra = from_value(&value).unwrap();
    assert_eq!(original.users, restored.users);
    assert_eq!(original.pagination.limit, restored.pagination.limit);
    assert_eq!(original.pagination.offset, restored.pagination.offset);
    assert_eq!(original.pagination.total, restored.pagination.total);
    assert_eq!(original.extra.len(), restored.extra.len());
    assert!(restored.extra.contains_key("mascot"));
    assert!(restored.extra.contains_key("score"));
}

#[test]
fn flatten_factor_out_roundtrip() {
    let original = UsersPaginated {
        users: vec!["x".into(), "y".into()],
        pagination: Pagination {
            limit: 10,
            offset: 0,
            total: 25,
        },
    };
    let value = to_value(&original);
    let restored: UsersPaginated = from_value(&value).unwrap();
    assert_eq!(original.users, restored.users);
    assert_eq!(original.pagination.limit, restored.pagination.limit);
    assert_eq!(original.pagination.offset, restored.pagination.offset);
    assert_eq!(original.pagination.total, restored.pagination.total);
}
