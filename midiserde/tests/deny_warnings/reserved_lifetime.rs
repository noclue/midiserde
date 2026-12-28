//! A raw lifetime that matches a generated helper must not collide.
#![deny(warnings)]

use midiserde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
struct Wrap<'r#midiserde_a> {
    id: u64,
    #[mini(skip)]
    keep: Option<&'r#midiserde_a ()>,
}

fn main() {
    let wrap: Wrap = midiserde::json::from_str(r#"{"id":3}"#).unwrap();
    assert_eq!(wrap.id, 3);
    assert!(wrap.keep.is_none());
    assert_eq!(midiserde::json::to_string(&wrap), r#"{"id":3}"#);
}
