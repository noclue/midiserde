//! A manual `SendSerialize` impl is the way to stream mutually recursive types.
#![deny(warnings)]

#[derive(midiserde::Serialize)]
struct Node {
    edge: Option<Box<Edge>>,
}

#[derive(midiserde::Serialize)]
struct Edge {
    target: Option<Box<Node>>,
}

unsafe impl midiserde::SendSerialize for Node {}
unsafe impl midiserde::SendSerialize for Edge {}

fn require<T: midiserde::SendSerialize>() {}

fn main() {
    require::<Node>();
    require::<Edge>();
}
