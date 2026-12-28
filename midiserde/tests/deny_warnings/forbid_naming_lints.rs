//! Derives add no naming `allow` for ordinary names: rustc rejects one under
//! `forbid`.
#![forbid(non_snake_case, non_camel_case_types)]

use midiserde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
struct Row<T: 'static> {
    id: u64,
    _tag2: Option<String>,
    r#type: T,
    #[mini(flatten)]
    extra: std::collections::BTreeMap<String, u64>,
}

#[derive(Deserialize, Serialize)]
enum Kind {
    Queued,
}

fn main() {
    let json = r#"{"id":1,"_tag2":null,"type":"Queued","n":2}"#;
    let row: Row<Kind> = midiserde::json::from_str(json).unwrap();
    assert_eq!(midiserde::json::to_string(&row), json);
}
