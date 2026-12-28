//! SDK-shaped transcode fixture with derived types and an adapter.

use midiserde::protocol;
use midiserde::{from_value, json, to_value, transcode, Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Deserialize, Serialize)]
struct BaseError {
    kind: String,
    message: String,
    #[mini(flatten)]
    extra: BTreeMap<String, json::Value>,
}

#[derive(Debug, Deserialize, Serialize)]
struct InvalidClient {
    kind: String,
    message: String,
    challenge: String,
    #[mini(with = "midiserde::with::base64")]
    mac: Vec<u8>,
    #[mini(flatten)]
    extra: BTreeMap<String, json::Value>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Sibling {
    kind: String,
    message: String,
    challenge: String,
    #[mini(with = "midiserde::with::base64")]
    mac: Vec<u8>,
}

const KNOWN: &str = r#"{"kind":"invalid_client","message":"no","challenge":"abc","mac":"YWI=","hint":"later","future":{"items":[{"id":1,"label":"a"},{"id":2,"label":"b"}],"meta":{"n":-3,"ok":true}}}"#;
const UNKNOWN: &str = r#"{"kind":"other","message":"no","challenge":"abc","mac":"YWI="}"#;
const MISSING: &str = r#"{"kind":"invalid_client","message":"no","mac":"YWI="}"#;
const WRONG: &str = r#"{"kind":"invalid_client","message":"no","challenge":1,"mac":"YWI="}"#;

fn convert_known(base: &BaseError) -> protocol::Result<InvalidClient> {
    if base.kind != "invalid_client" {
        return Err(protocol::Error);
    }
    transcode(base)
}

fn assert_same_child(left: &InvalidClient, right: &InvalidClient) {
    assert_eq!(left.kind, right.kind);
    assert_eq!(left.message, right.message);
    assert_eq!(left.challenge, right.challenge);
    assert_eq!(left.mac, right.mac);
    assert_eq!(json::to_string(&left.extra), json::to_string(&right.extra));
}

fn future_items(extra: &BTreeMap<String, json::Value>) -> String {
    json::to_string(&extra["future"])
}

#[test]
fn known_tag_converts_and_keeps_the_base() {
    let base: BaseError = json::from_str(KNOWN).unwrap();
    let details = convert_known(&base).unwrap();
    assert_eq!(details.kind, "invalid_client");
    assert_eq!(details.challenge, "abc");
    assert_eq!(details.mac, b"ab");
    assert!(details.extra.contains_key("hint"));
    assert!(details.extra.contains_key("future"));
    assert_eq!(base.kind, "invalid_client");
    assert!(base.extra.contains_key("challenge"));
}

#[test]
fn unknown_tag_is_rejected_even_when_structurally_compatible() {
    let base: BaseError = json::from_str(UNKNOWN).unwrap();
    let structural: InvalidClient = transcode(&base).unwrap();
    assert_eq!(structural.challenge, "abc");
    assert!(convert_known(&base).is_err());
}

#[test]
fn missing_and_wrong_typed_child_fields_fail() {
    let missing: BaseError = json::from_str(MISSING).unwrap();
    assert!(convert_known(&missing).is_err());
    let wrong: BaseError = json::from_str(WRONG).unwrap();
    assert!(convert_known(&wrong).is_err());
}

#[test]
fn nested_future_data_and_round_trip() {
    let base: BaseError = json::from_str(KNOWN).unwrap();
    let child = convert_known(&base).unwrap();
    let expected_future = future_items(&base.extra);
    assert_eq!(future_items(&child.extra), expected_future);
    assert!(expected_future.contains(r#""label":"a""#));
    assert!(expected_future.contains(r#""n":-3"#));

    let back: BaseError = transcode(&child).unwrap();
    assert_eq!(back.kind, child.kind);
    assert_eq!(
        json::to_string(&to_value(&back.extra["challenge"]).unwrap()),
        json::to_string(&json::Value::String("abc".into()))
    );
    assert_eq!(future_items(&back.extra), expected_future);

    let again: InvalidClient = transcode(&back).unwrap();
    assert_eq!(again.challenge, "abc");
    assert_eq!(again.mac, b"ab");
    assert_eq!(future_items(&again.extra), expected_future);
    assert_same_child(&again, &child);
}

#[test]
fn typed_output_matches_tree_and_text() {
    let base: BaseError = json::from_str(KNOWN).unwrap();
    let direct = convert_known(&base).unwrap();
    let tree: InvalidClient = from_value(&to_value(&base).unwrap()).unwrap();
    let text: InvalidClient = json::from_str(&json::to_string(&base)).unwrap();
    assert_same_child(&direct, &tree);
    assert_same_child(&direct, &text);
}

#[test]
fn sibling_with_identical_fields_is_not_a_cast() {
    let base: BaseError = json::from_str(KNOWN).unwrap();
    let sibling: Sibling = transcode(&base).unwrap();
    assert_eq!(sibling.challenge, "abc");
}
