//! Duplicate enum wire names keep the first declared variant.
//!
//! Run: `cargo test -p midiserde --test enum_duplicates`

use midiserde::{json, Deserialize, Serialize};

#[derive(Debug, PartialEq, Deserialize, Serialize)]
enum Eight {
    #[mini(rename = "x")]
    First,
    #[mini(rename = "x")]
    Second,
    V2,
    V3,
    V4,
    V5,
    V6,
    V7,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
enum Nine {
    #[mini(rename = "x")]
    First,
    #[mini(rename = "x")]
    Second,
    V2,
    V3,
    V4,
    V5,
    V6,
    V7,
    V8,
}

#[test]
fn eight_variants_keep_the_first_duplicate() {
    assert_eq!(json::from_str::<Eight>(r#""x""#).unwrap(), Eight::First);
}

#[test]
fn nine_variants_keep_the_first_duplicate() {
    assert_eq!(json::from_str::<Nine>(r#""x""#).unwrap(), Nine::First);
}
