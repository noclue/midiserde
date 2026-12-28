//! Tests for `from_value` and `to_value` (two-stage deserialization).
//!
//! Run: `cargo test -p midiserde --features full value`

mod common;

#[cfg(feature = "base64")]
use common::WithBase64;
use common::{Basic, WithDefaults};
use midiserde::{from_value, json, to_value};

#[test]
fn from_value_basic() {
    let json_str = r#"{"name": "hello", "count": 42}"#;
    let value: miniserde::json::Value = json::from_str(json_str).unwrap();
    let v: Basic = from_value(&value).unwrap();
    assert_eq!(v.name, "hello");
    assert_eq!(v.count, 42);
}

#[test]
fn from_value_with_defaults() {
    let json_str = r#"{"name": "partial"}"#;
    let value: miniserde::json::Value = json::from_str(json_str).unwrap();
    let v: WithDefaults = from_value(&value).unwrap();
    assert_eq!(v.name, "partial");
    assert_eq!(v.retries, 0);
    assert_eq!(v.timeout_ms, 0);
}

#[cfg(feature = "base64")]
#[test]
fn from_value_with_base64() {
    let json_str = r#"{"name": "test", "payload": "SGVsbG8="}"#;
    let value: miniserde::json::Value = json::from_str(json_str).unwrap();
    let v: WithBase64 = from_value(&value).unwrap();
    assert_eq!(v.name, "test");
    assert_eq!(v.payload, b"Hello");
}

#[test]
fn roundtrip_through_value() {
    let original = Basic {
        name: "roundtrip".into(),
        count: 99,
    };
    let j = json::to_string(&original);
    let value: miniserde::json::Value = json::from_str(&j).unwrap();
    let restored: Basic = from_value(&value).unwrap();
    assert_eq!(original, restored);
}

#[test]
fn to_value_basic() {
    let v = Basic {
        name: "test".into(),
        count: 42,
    };
    let value = to_value(&v).unwrap();
    let j = json::to_string(&value);
    assert!(j.contains(r#""name":"test""#));
    assert!(j.contains(r#""count":42"#));
}

#[test]
fn to_value_roundtrip() {
    let original = Basic {
        name: "roundtrip".into(),
        count: 99,
    };
    let value = to_value(&original).unwrap();
    let restored: Basic = from_value(&value).unwrap();
    assert_eq!(original, restored);
}

#[cfg(feature = "base64")]
#[test]
fn to_value_with_base64() {
    let v = WithBase64 {
        name: "encoded".into(),
        payload: b"Hello".to_vec(),
    };
    let value = to_value(&v).unwrap();
    let j = json::to_string(&value);
    assert!(j.contains(r#""payload":"SGVsbG8=""#));
}

#[cfg(feature = "base64")]
#[test]
fn from_value_invalid_base64() {
    let json_str = r#"{"name": "test", "payload": "!!invalid!!"}"#;
    let value: miniserde::json::Value = json::from_str(json_str).unwrap();
    let result: Result<WithBase64, _> = from_value(&value);
    assert!(result.is_err());
}

#[test]
fn signed_values_deserialize_into_unsigned_types() {
    use miniserde::json::{Number, Value};

    // `to_value` stores a non-negative integer as `U64`, as the parser does.
    let v = to_value(&5i32).unwrap();
    assert!(matches!(v, Value::Number(Number::U64(5))));
    assert_eq!(from_value::<u32>(&v).unwrap(), 5);
    assert_eq!(from_value::<u8>(&Value::Number(Number::I64(0))).unwrap(), 0);
    assert_eq!(from_value::<i64>(&v).unwrap(), 5);

    // Negative values still reach `negative`.
    let v = to_value(&-5i32).unwrap();
    assert_eq!(from_value::<i32>(&v).unwrap(), -5);
    assert!(from_value::<u32>(&v).is_err());
    assert_eq!(
        from_value::<i64>(&Value::Number(Number::I64(i64::MIN))).unwrap(),
        i64::MIN
    );
}

#[test]
fn signed_fields_move_into_unsigned_fields() {
    #[derive(midiserde::Serialize)]
    struct Signed {
        port: i32,
    }
    #[derive(Debug, PartialEq, midiserde::Deserialize)]
    struct Unsigned {
        port: u16,
    }
    let v = to_value(&Signed { port: 8080 }).unwrap();
    assert_eq!(from_value::<Unsigned>(&v).unwrap(), Unsigned { port: 8080 });
}

#[test]
fn non_negative_i64_replays_like_parsed_json() {
    use miniserde::json::{Number, Value};

    // Replaying into `Value` gives what parsing the JSON text gives: the
    // parser stores non-negative integers as `U64`.
    let five = Value::Number(Number::I64(5));
    let parsed: Value = json::from_str("5").unwrap();
    assert!(matches!(parsed, Value::Number(Number::U64(5))));
    assert!(matches!(
        from_value::<Value>(&five).unwrap(),
        Value::Number(Number::U64(5))
    ));
    assert!(matches!(
        from_value::<Number>(&five).unwrap(),
        Number::U64(5)
    ));
    assert_eq!(
        json::to_string(&from_value::<Value>(&five).unwrap()),
        json::to_string(&five)
    );
}

fn nested_arrays(depth: usize) -> miniserde::json::Value {
    let mut text = String::new();
    for _ in 0..depth {
        text.push('[');
    }
    text.push('0');
    for _ in 0..depth {
        text.push(']');
    }
    json::from_str(&text).unwrap()
}

fn nested_objects(depth: usize) -> miniserde::json::Value {
    let mut text = String::new();
    for _ in 0..depth {
        text.push_str("{\"a\":");
    }
    text.push('0');
    for _ in 0..depth {
        text.push('}');
    }
    json::from_str(&text).unwrap()
}

#[test]
fn from_value_and_to_value_accept_128_containers_and_reject_129() {
    use miniserde::json::Value;
    for nested in [nested_arrays, nested_objects] {
        assert!(from_value::<Value>(&nested(128)).is_ok());
        assert!(from_value::<Value>(&nested(129)).is_err());
        assert!(to_value(&nested(128)).is_ok());
        assert!(to_value(&nested(129)).is_err());
    }
}

#[test]
fn out_of_range_signed_values_are_rejected() {
    use miniserde::json::{Number, Value};

    // Like the JSON parser, an `I64` too large for the target is an error.
    // It used to be truncated.
    let big = Value::Number(Number::I64(5_000_000_000));
    assert!(from_value::<i32>(&big).is_err());
    assert!(json::from_str::<i32>("5000000000").is_err());
    assert_eq!(from_value::<i64>(&big).unwrap(), 5_000_000_000);
}
