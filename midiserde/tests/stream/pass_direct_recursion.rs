//! `struct Node { children: Vec<Node> }` compiles, serializes, and streams.
//! `Self` inside the field bound is replaced so the impl does not overflow.
#![deny(warnings)]

#[derive(midiserde::Serialize)]
#[mini(stream)]
struct Node {
    children: Vec<Node>,
}

fn require<T: midiserde::SendSerialize>() {}

fn main() {
    require::<Node>();
    let value = Node {
        children: vec![Node { children: vec![] }],
    };
    assert_eq!(
        midiserde::json::to_string(&value),
        r#"{"children":[{"children":[]}]}"#
    );
}
