//! Tests for `#[mini(skip_serializing_if = "path")]`.
//!
//! Run: `cargo test -p midiserde skip_serializing_if`

use midiserde::{from_value, json, to_value, Deserialize, Serialize};

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct WithOptionSkip {
    name: String,
    #[mini(skip_serializing_if = "Option::is_none")]
    friend: Option<String>,
}

#[test]
fn option_is_none_omits_when_none() {
    let v = WithOptionSkip {
        name: "alice".into(),
        friend: None,
    };
    let j = json::to_string(&v);
    assert!(j.contains(r#""name":"alice""#));
    assert!(!j.contains("friend"));
}

#[test]
fn option_is_none_includes_when_some() {
    let v = WithOptionSkip {
        name: "bob".into(),
        friend: Some("charlie".into()),
    };
    let j = json::to_string(&v);
    assert!(j.contains(r#""name":"bob""#));
    assert!(j.contains(r#""friend":"charlie""#));
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct WithVecSkip {
    name: String,
    #[mini(skip_serializing_if = "Vec::is_empty")]
    tags: Vec<String>,
}

#[test]
fn vec_is_empty_omits_when_empty() {
    let v = WithVecSkip {
        name: "x".into(),
        tags: vec![],
    };
    let j = json::to_string(&v);
    assert!(!j.contains("tags"));
}

#[test]
fn vec_is_empty_includes_when_non_empty() {
    let v = WithVecSkip {
        name: "x".into(),
        tags: vec!["a".into(), "b".into()],
    };
    let j = json::to_string(&v);
    assert!(j.contains("tags"));
}

// Custom predicate (must be in scope)
fn is_empty_str(s: &str) -> bool {
    s.is_empty()
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct WithCustomSkip {
    name: String,
    #[mini(skip_serializing_if = "crate::is_empty_str")]
    nickname: String,
}

#[test]
fn custom_skip_omits_when_empty() {
    let v = WithCustomSkip {
        name: "alice".into(),
        nickname: "".into(),
    };
    let j = json::to_string(&v);
    assert!(!j.contains("nickname"));
}

#[test]
fn custom_skip_includes_when_non_empty() {
    let v = WithCustomSkip {
        name: "alice".into(),
        nickname: "ali".into(),
    };
    let j = json::to_string(&v);
    assert!(j.contains(r#""nickname":"ali""#));
}

#[test]
fn roundtrip_option_skip() {
    let original = WithOptionSkip {
        name: "roundtrip".into(),
        friend: Some("pal".into()),
    };
    let value = to_value(&original).unwrap();
    let restored: WithOptionSkip = from_value(&value).unwrap();
    assert_eq!(original, restored);
}

#[test]
fn roundtrip_option_skip_none() {
    let original = WithOptionSkip {
        name: "solo".into(),
        friend: None,
    };
    let value = to_value(&original).unwrap();
    let restored: WithOptionSkip = from_value(&value).unwrap();
    assert_eq!(original, restored);
}

// A skipped field used to make the serializer drop the field after it, so
// every case below puts skipped fields before others.

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct SkipBeforeOthers {
    #[mini(skip_serializing_if = "Option::is_none")]
    a: Option<u32>,
    b: u32,
    #[mini(skip_serializing_if = "Option::is_none")]
    c: Option<u32>,
    #[mini(skip_serializing_if = "Option::is_none")]
    d: Option<u32>,
    e: u32,
}

#[test]
fn skipped_field_keeps_the_next_one() {
    let v = SkipBeforeOthers {
        a: None,
        b: 1,
        c: Some(2),
        d: None,
        e: 3,
    };
    assert_eq!(json::to_string(&v), r#"{"b":1,"c":2,"e":3}"#);
}

#[test]
fn skipped_field_keeps_a_present_optional_one() {
    let v = SkipBeforeOthers {
        a: Some(0),
        b: 1,
        c: None,
        d: Some(4),
        e: 3,
    };
    assert_eq!(json::to_string(&v), r#"{"a":0,"b":1,"d":4,"e":3}"#);
}

#[test]
fn all_optional_fields_skipped_round_trips() {
    let v = SkipBeforeOthers {
        a: None,
        b: 1,
        c: None,
        d: None,
        e: 3,
    };
    let j = json::to_string(&v);
    assert_eq!(j, r#"{"b":1,"e":3}"#);
    let back: SkipBeforeOthers = json::from_str(&j).unwrap();
    assert_eq!(back, v);
    let back: SkipBeforeOthers = from_value(&to_value(&v).unwrap()).unwrap();
    assert_eq!(back, v);
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct SkipWithFlatten {
    #[mini(skip_serializing_if = "Option::is_none")]
    a: Option<u32>,
    b: u32,
    #[mini(flatten)]
    extra: std::collections::BTreeMap<String, u32>,
}

#[test]
fn skipped_field_keeps_the_next_one_with_flatten() {
    let v = SkipWithFlatten {
        a: None,
        b: 1,
        extra: [("z".to_owned(), 9)].into_iter().collect(),
    };
    let j = json::to_string(&v);
    assert_eq!(j, r#"{"b":1,"z":9}"#);
    let back: SkipWithFlatten = json::from_str(&j).unwrap();
    assert_eq!(back, v);
}

fn zero(amount: &u64) -> bool {
    *amount == 0
}

mod codec {
    use midiserde::protocol::ser::Fragment;

    pub fn begin(out: &mut Option<u64>) -> &mut dyn midiserde::protocol::de::Visitor {
        midiserde::Deserialize::begin(out)
    }

    pub fn serialize(amount: &u64) -> Fragment<'_> {
        Fragment::U64(*amount)
    }
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct SkipWithAdapter {
    #[mini(with = "codec", skip_serializing_if = "zero")]
    amount: u64,
    tail: u64,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct SkipWithAdapterAndFlatten {
    #[mini(with = "codec", skip_serializing_if = "zero")]
    amount: u64,
    #[mini(flatten)]
    extra: std::collections::BTreeMap<String, u32>,
}

#[test]
fn adapter_still_honors_skip_serializing_if() {
    let skipped = SkipWithAdapter {
        amount: 0,
        tail: 42,
    };
    assert_eq!(json::to_string(&skipped), r#"{"tail":42}"#);
    let kept = SkipWithAdapter {
        amount: 7,
        tail: 42,
    };
    assert_eq!(json::to_string(&kept), r#"{"amount":7,"tail":42}"#);
}

#[test]
fn adapter_skip_still_works_with_flatten() {
    let skipped = SkipWithAdapterAndFlatten {
        amount: 0,
        extra: [("z".to_owned(), 9)].into_iter().collect(),
    };
    assert_eq!(json::to_string(&skipped), r#"{"z":9}"#);
}
