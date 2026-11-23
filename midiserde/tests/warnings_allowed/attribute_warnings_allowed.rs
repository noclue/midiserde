//! `#[allow(deprecated)]` on the struct or on the field silences the
//! attribute-mistake warnings, like for any other item.
#![deny(warnings)]

use std::collections::BTreeMap;

use midiserde::{json, Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[allow(deprecated)]
struct StructAllow {
    #[mini(rename = "x")]
    a: u32,
    #[mini(rename = "x", default)]
    b: u32,
}

#[derive(Serialize)]
#[allow(deprecated)]
struct StructAllowFlatten {
    #[mini(flatten, rename = "ignored")]
    extra: BTreeMap<String, u32>,
}

#[derive(Serialize)]
struct FieldAllow {
    id: u32,
    #[allow(deprecated)]
    #[mini(rename = "id")]
    other: u32,
    #[allow(deprecated)]
    #[mini(flatten, with = "no_such_module")]
    extra: BTreeMap<String, u32>,
}

fn main() {
    let v: StructAllow = json::from_str(r#"{"x":1}"#).unwrap();
    assert_eq!((v.a, v.b), (1, 0));
    let flat = StructAllowFlatten {
        extra: [("k".to_owned(), 1)].into_iter().collect(),
    };
    assert_eq!(json::to_string(&flat), r#"{"k":1}"#);
    let text = json::to_string(&FieldAllow {
        id: 1,
        other: 2,
        extra: BTreeMap::new(),
    });
    assert_eq!(text, r#"{"id":1,"id":2}"#);
}
