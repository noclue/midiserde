//! A generic list that contains `Box<List<T>>` compiles and streams.
#![deny(warnings)]

#[derive(midiserde::Serialize)]
#[mini(stream)]
struct List<T> {
    value: T,
    next: Option<Box<List<T>>>,
}

fn require<T: midiserde::SendSerialize>() {}

fn main() {
    require::<List<u32>>();
    let value = List {
        value: 1u32,
        next: Some(Box::new(List {
            value: 2,
            next: None,
        })),
    };
    assert_eq!(
        midiserde::json::to_string(&value),
        r#"{"value":1,"next":{"value":2,"next":null}}"#
    );
}
