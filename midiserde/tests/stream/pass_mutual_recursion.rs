//! Mutually recursive structs compile. `#[mini(stream)]` on both would make
//! each impl depend on the other and overflow, so streaming them is a manual
//! `unsafe impl SendSerialize` (see `pass_mutual_manual`).
#![deny(warnings)]

#[derive(midiserde::Serialize)]
struct Node {
    edge: Option<Box<Edge>>,
}

#[derive(midiserde::Serialize)]
struct Edge {
    target: Option<Box<Node>>,
    weight: u32,
}

fn main() {
    let value = Node {
        edge: Some(Box::new(Edge {
            target: Some(Box::new(Node { edge: None })),
            weight: 4,
        })),
    };
    assert_eq!(
        midiserde::json::to_string(&value),
        r#"{"edge":{"target":{"edge":null},"weight":4}}"#
    );
}
